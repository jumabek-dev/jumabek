use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use super::actions::live_scope;
use super::index::Index;
use super::library::Library;
use super::model::{Entry, STATE_KIND, Scope};
use super::suggest::Suggestion;
use super::{Kb, Settings};
use crate::embedding::{self, Embedder, Kind, cosine, text_tag};

pub const ENTRY: &str = "entry";
pub const SCOPE: &str = "scope";
pub const ENTRY_MIN_SIMILARITY: f32 = 0.83;
pub const SCOPE_MIN_SIMILARITY: f32 = 0.82;
pub const SMALL_KB_SCOPE_MIN_SIMILARITY: f32 = 0.86;
pub const NAMED_SCOPE_MIN_SIMILARITY: f32 = 0.76;
pub const BEST_BAND: f32 = 0.03;
pub const MEDIAN_MARGIN: f32 = 0.04;
pub const CROWD: usize = 4;
const RANK_OFFSET: f32 = 60.0;
const BATCH: usize = 16;
const TITLES_IN_SCOPE: usize = 30;
const PLAYBOOK_HEAD: usize = 400;

static RUNNING: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

#[derive(Debug, Clone)]
pub struct Semantic {
    pub query: String,
    pub model_tag: String,
    pub vector: Vec<f32>,
}

#[derive(Debug, Clone)]
pub struct Job {
    pub kind: &'static str,
    pub id: String,
    pub tag: String,
    pub text: String,
}

pub struct StoredVector {
    pub kind: String,
    pub id: String,
    pub tag: String,
    pub vector: Vec<f32>,
}

pub fn entry_passage(entry: &Entry) -> String {
    format!("{}\n{}", entry.title, entry.body)
}

pub fn scope_passage(library: &Library, scope: &Scope) -> String {
    let mut parts = vec![library.graph.path(&scope.id)];
    parts.extend(scope.aliases.iter().cloned());
    parts.push(scope.description.clone());
    parts.push(scope.playbook.trim().chars().take(PLAYBOOK_HEAD).collect());
    parts.extend(
        library
            .own(&scope.id)
            .into_iter()
            .filter(|entry| entry.kind != STATE_KIND)
            .take(TITLES_IN_SCOPE)
            .map(|entry| entry.title.clone()),
    );
    parts.retain(|part| !part.trim().is_empty());
    parts.join("\n")
}

fn wanted(library: &Library, model_tag: &str) -> Vec<Job> {
    let entries = library.entries.values().map(|entry| {
        let text = entry_passage(entry);
        Job {
            kind: ENTRY,
            id: entry.id.clone(),
            tag: text_tag(model_tag, &text),
            text,
        }
    });
    let scopes = library.graph.scopes().map(|scope| {
        let text = scope_passage(library, scope);
        Job {
            kind: SCOPE,
            id: scope.id.clone(),
            tag: text_tag(model_tag, &text),
            text,
        }
    });
    entries.chain(scopes).collect()
}

pub fn entry_tags(library: &Library, model_tag: &str) -> BTreeMap<String, String> {
    library
        .entries
        .values()
        .map(|entry| (entry.id.clone(), text_tag(model_tag, &entry_passage(entry))))
        .collect()
}

pub fn scope_tags(library: &Library, model_tag: &str) -> BTreeMap<String, String> {
    library
        .graph
        .scopes()
        .map(|scope| {
            (
                scope.id.clone(),
                text_tag(model_tag, &scope_passage(library, scope)),
            )
        })
        .collect()
}

pub fn pending(index: &Index, library: &Library, model_tag: &str) -> Result<Vec<Job>, String> {
    let stored_entries = index.vector_tags(ENTRY)?;
    let stored_scopes = index.vector_tags(SCOPE)?;
    Ok(wanted(library, model_tag)
        .into_iter()
        .filter(|job| {
            let stored = if job.kind == ENTRY {
                &stored_entries
            } else {
                &stored_scopes
            };
            stored.get(&job.id) != Some(&job.tag)
        })
        .collect())
}

pub fn rank(rows: Vec<(String, Vec<f32>)>, query: &[f32], floor: f32) -> Vec<(String, f32)> {
    let mut scored: Vec<(String, f32)> = rows
        .into_iter()
        .map(|(id, vector)| {
            let similarity = cosine(&vector, query);
            (id, similarity)
        })
        .filter(|(_, similarity)| *similarity >= floor)
        .collect();
    scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    if let Some(best) = scored.first().map(|hit| hit.1) {
        scored.retain(|hit| hit.1 >= best - BEST_BAND);
    }
    scored
}

fn median(scores: &mut [f32]) -> f32 {
    scores.sort_by(f32::total_cmp);
    scores.get(scores.len() / 2).copied().unwrap_or(0.0)
}

fn names_scope(task: &str, scope: &Scope) -> bool {
    let lowered = task.to_lowercase();
    let spoken: BTreeSet<String> = lowered
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_string)
        .collect();
    std::iter::once(&scope.name)
        .chain(scope.aliases.iter())
        .map(|name| name.to_lowercase())
        .any(|name| name.chars().count() >= 3 && spoken.contains(&name))
}

pub fn fuse(lexical: &[String], semantic: &[(String, f32)], limit: usize) -> Vec<String> {
    let mut scores: BTreeMap<&str, f32> = BTreeMap::new();
    for (position, id) in lexical.iter().enumerate() {
        *scores.entry(id).or_insert(0.0) += 1.0 / (RANK_OFFSET + position as f32 + 1.0);
    }
    for (position, (id, _)) in semantic.iter().enumerate() {
        *scores.entry(id).or_insert(0.0) += 1.0 / (RANK_OFFSET + position as f32 + 1.0);
    }
    let mut fused: Vec<(&str, f32)> = scores.into_iter().collect();
    fused.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    fused
        .into_iter()
        .take(limit)
        .map(|(id, _)| id.to_string())
        .collect()
}

pub async fn query_of(embedder: &Arc<dyn Embedder>, text: &str) -> Option<Semantic> {
    let mut made = embedding::embed(embedder, vec![text.to_string()], Kind::Query)
        .await
        .ok()?;
    let vector = made.pop()?;
    Some(Semantic {
        query: text.to_string(),
        model_tag: embedder.model_tag(),
        vector,
    })
}

pub fn ready_scopes(
    db: &Path,
    library: &Library,
    model_tag: &str,
) -> Option<Vec<(String, Vec<f32>)>> {
    let tags = scope_tags(library, model_tag);
    if tags.is_empty() {
        return None;
    }
    let rows = Index::open_read(db)?.read_vectors(SCOPE, &tags).ok()?;
    (rows.len() == tags.len()).then_some(rows)
}

pub fn rank_scopes(
    library: &Library,
    rows: Vec<(String, Vec<f32>)>,
    query: &[f32],
    task: &str,
    attached: &[String],
    limit: usize,
) -> Vec<Suggestion> {
    let taken: BTreeSet<String> = attached
        .iter()
        .filter_map(|id| live_scope(library, id))
        .collect();
    let mut every: Vec<f32> = rows.iter().map(|(_, v)| cosine(v, query)).collect();
    let crowded = every.len() >= CROWD;
    let middle = median(&mut every);
    let open: Vec<(String, Vec<f32>)> = rows
        .into_iter()
        .filter(|(id, _)| !taken.contains(id))
        .collect();
    let floor = if crowded {
        SCOPE_MIN_SIMILARITY
    } else {
        SMALL_KB_SCOPE_MIN_SIMILARITY
    };
    let mut ranked = rank(open.clone(), query, floor);
    if crowded
        && ranked
            .first()
            .is_some_and(|hit| hit.1 < middle + MEDIAN_MARGIN)
    {
        ranked.clear();
    }
    let mut chosen: Vec<(String, f32)> = open
        .iter()
        .filter(|(id, _)| {
            library
                .graph
                .get(id)
                .is_some_and(|scope| names_scope(task, scope))
        })
        .map(|(id, vector)| (id.clone(), cosine(vector, query)))
        .filter(|(_, similarity)| *similarity >= NAMED_SCOPE_MIN_SIMILARITY)
        .collect();
    chosen.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    for hit in ranked {
        if !chosen.iter().any(|(seen, _)| *seen == hit.0) {
            chosen.push(hit);
        }
    }
    chosen
        .into_iter()
        .take(limit)
        .filter_map(|(id, similarity)| {
            let scope = library.graph.get(&id)?;
            Some(Suggestion {
                scope: id.clone(),
                path: library.graph.path(&id),
                description: scope.description.clone(),
                score: (similarity * 100.0).round().max(0.0) as usize,
            })
        })
        .collect()
}

pub struct Claim(PathBuf);

pub fn claim(db: &Path) -> Option<Claim> {
    let taken = RUNNING
        .lock()
        .map(|mut running| running.insert(db.to_path_buf()))
        .unwrap_or(false);
    taken.then(|| Claim(db.to_path_buf()))
}

impl Drop for Claim {
    fn drop(&mut self) {
        if let Ok(mut running) = RUNNING.lock() {
            running.remove(&self.0);
        }
    }
}

fn gone(why: tokio::task::JoinError) -> String {
    format!("the knowledge index task failed: {}", why)
}

pub async fn catch_up(settings: Settings, embedder: Arc<dyn Embedder>) -> Result<usize, String> {
    let model_tag = embedder.model_tag();
    let db = settings.db.clone();
    let jobs = tokio::task::spawn_blocking(move || {
        let kb = Kb::open(&settings)?;
        kb.pending_vectors(&model_tag)
    })
    .await
    .map_err(gone)??;

    let mut done = 0;
    for chunk in jobs.chunks(BATCH) {
        let texts: Vec<String> = chunk.iter().map(|job| job.text.clone()).collect();
        let made = embedding::embed(&embedder, texts, Kind::Passage)
            .await
            .map_err(|e| e.to_string())?;
        if made.len() != chunk.len() {
            return Err(format!(
                "asked for {} vectors and got {}",
                chunk.len(),
                made.len()
            ));
        }
        let rows: Vec<StoredVector> = chunk
            .iter()
            .zip(made)
            .map(|(job, vector)| StoredVector {
                kind: job.kind.to_string(),
                id: job.id.clone(),
                tag: job.tag.clone(),
                vector,
            })
            .collect();
        let db = db.clone();
        tokio::task::spawn_blocking(move || Index::open(&db)?.store_vectors(&rows))
            .await
            .map_err(gone)??;
        done += chunk.len();
    }
    Ok(done)
}

#[cfg(test)]
pub mod fake {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::error::JumabekResult;

    pub struct Meaning {
        tag: &'static str,
        concepts: Vec<Vec<&'static str>>,
        pub passages: AtomicUsize,
        pub queries: AtomicUsize,
    }

    impl Meaning {
        pub fn new(tag: &'static str, concepts: Vec<Vec<&'static str>>) -> Arc<Meaning> {
            Arc::new(Meaning {
                tag,
                concepts,
                passages: AtomicUsize::new(0),
                queries: AtomicUsize::new(0),
            })
        }

        pub fn passages(&self) -> usize {
            self.passages.load(Ordering::SeqCst)
        }

        pub fn queries(&self) -> usize {
            self.queries.load(Ordering::SeqCst)
        }
    }

    impl Embedder for Meaning {
        fn model_tag(&self) -> String {
            self.tag.to_string()
        }

        fn embed(&self, texts: &[String], kind: Kind) -> JumabekResult<Vec<Vec<f32>>> {
            let counter = match kind {
                Kind::Passage => &self.passages,
                Kind::Query => &self.queries,
            };
            counter.fetch_add(texts.len(), Ordering::SeqCst);
            Ok(texts
                .iter()
                .map(|text| {
                    let lowered = text.to_lowercase();
                    self.concepts
                        .iter()
                        .map(|words| {
                            if words.iter().any(|word| lowered.contains(word)) {
                                1.0
                            } else {
                                0.0
                            }
                        })
                        .collect()
                })
                .collect())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hit_both_searches_found_beats_one_only_one_found() {
        let lexical = vec!["a".to_string(), "b".to_string()];
        let semantic = vec![("b".to_string(), 0.9), ("c".to_string(), 0.85)];

        assert_eq!(fuse(&lexical, &semantic, 10), vec!["b", "a", "c"]);
    }

    #[test]
    fn fusing_stops_at_the_limit() {
        let lexical: Vec<String> = (0..5).map(|n| n.to_string()).collect();

        assert_eq!(fuse(&lexical, &[], 2).len(), 2);
    }

    #[test]
    fn ranking_drops_what_is_below_the_floor_and_orders_the_rest() {
        let rows = vec![
            ("far".to_string(), vec![0.0, 1.0]),
            ("near".to_string(), vec![1.0, 0.1]),
            ("exact".to_string(), vec![1.0, 0.0]),
        ];

        let ranked = rank(rows, &[1.0, 0.0], 0.8);

        let ids: Vec<&str> = ranked.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(ids, vec!["exact", "near"]);
    }

    #[test]
    fn a_hit_far_behind_the_best_one_is_dropped_even_above_the_floor() {
        let rows = vec![
            ("best".to_string(), vec![1.0, 0.0]),
            ("behind".to_string(), vec![1.0, 0.5]),
        ];

        let ranked = rank(rows, &[1.0, 0.0], 0.5);

        assert_eq!(ranked.len(), 1);
    }

    fn scopes_world() -> Library {
        let mut library = Library::default();
        for name in ["rust", "tea", "chess", "garden"] {
            library
                .graph
                .create(name, "d", &[], &super::super::graph::Limits::default())
                .unwrap();
        }
        library
    }

    fn rows_for(library: &Library, scores: &[(&str, Vec<f32>)]) -> Vec<(String, Vec<f32>)> {
        scores
            .iter()
            .map(|(name, v)| (library.graph.resolve(name).unwrap(), v.clone()))
            .collect()
    }

    #[test]
    fn with_many_scopes_a_top_score_that_barely_beats_the_median_suggests_nothing() {
        let library = scopes_world();
        let close = vec![0.99, 0.14];
        let rows = rows_for(
            &library,
            &[
                ("rust", vec![1.0, 0.0]),
                ("tea", close.clone()),
                ("chess", close.clone()),
                ("garden", close),
            ],
        );

        let found = rank_scopes(&library, rows, &[1.0, 0.05], "something else", &[], 3);

        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn a_scope_named_in_the_task_is_kept_next_to_the_semantic_hits() {
        let library = scopes_world();
        let rows = rows_for(
            &library,
            &[
                ("rust", vec![1.0, 0.0]),
                ("tea", vec![0.0, 1.0]),
                ("chess", vec![0.78, 0.6258]),
                ("garden", vec![0.0, 1.0]),
            ],
        );

        let found = rank_scopes(&library, rows, &[1.0, 0.0], "a game of chess", &[], 3);

        let paths: Vec<&str> = found.iter().map(|hit| hit.path.as_str()).collect();
        assert_eq!(paths, vec!["chess", "rust"]);
    }

    #[test]
    fn a_scope_named_in_the_task_but_far_in_meaning_is_not_suggested() {
        let library = scopes_world();
        let rows = rows_for(
            &library,
            &[
                ("rust", vec![1.0, 0.0]),
                ("tea", vec![0.0, 1.0]),
                ("chess", vec![0.7, 0.7141]),
                ("garden", vec![0.0, 1.0]),
            ],
        );

        let found = rank_scopes(&library, rows, &[1.0, 0.0], "a game of chess", &[], 3);

        let paths: Vec<&str> = found.iter().map(|hit| hit.path.as_str()).collect();
        assert_eq!(paths, vec!["rust"]);
    }

    fn small_world() -> Library {
        let mut library = Library::default();
        for name in ["rust", "tea", "chess"] {
            library
                .graph
                .create(name, "d", &[], &super::super::graph::Limits::default())
                .unwrap();
        }
        library
    }

    fn small_rows(library: &Library, top: Vec<f32>) -> Vec<(String, Vec<f32>)> {
        rows_for(
            library,
            &[
                ("rust", top),
                ("tea", vec![0.0, 1.0]),
                ("chess", vec![0.0, 1.0]),
            ],
        )
    }

    #[test]
    fn with_few_scopes_a_middling_score_suggests_nothing() {
        let library = small_world();
        let rows = small_rows(&library, vec![0.84, 0.5426]);

        let found = rank_scopes(&library, rows, &[1.0, 0.0], "something else", &[], 3);

        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn with_few_scopes_a_clearly_close_score_is_suggested() {
        let library = small_world();
        let rows = small_rows(&library, vec![0.87, 0.493]);

        let found = rank_scopes(&library, rows, &[1.0, 0.0], "something else", &[], 3);

        let paths: Vec<&str> = found.iter().map(|hit| hit.path.as_str()).collect();
        assert_eq!(paths, vec!["rust"]);
    }

    #[test]
    fn scopes_named_in_the_task_are_never_pushed_out_by_semantic_hits() {
        let library = scopes_world();
        let rows = rows_for(
            &library,
            &[
                ("rust", vec![1.0, 0.0]),
                ("tea", vec![0.99, 0.1]),
                ("chess", vec![0.78, 0.6258]),
                ("garden", vec![0.78, 0.6258]),
            ],
        );

        let found = rank_scopes(&library, rows, &[1.0, 0.0], "chess and garden", &[], 2);

        let mut paths: Vec<&str> = found.iter().map(|hit| hit.path.as_str()).collect();
        paths.sort();
        assert_eq!(paths, vec!["chess", "garden"]);
    }
}
