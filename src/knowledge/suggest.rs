use std::collections::{BTreeMap, BTreeSet};

use super::actions::live_scope;
use super::library::Library;
use super::model::STATE_KIND;

pub const SUGGEST_LIMIT: usize = 3;
const MIN_SCORE: usize = 3;
const NAME_WEIGHT: usize = 3;
const TEXT_WEIGHT: usize = 1;
const STEM: usize = 5;
const SHORTEST_WORD: usize = 3;
const STOP_WORDS: [&str; 24] = [
    "the", "and", "for", "with", "how", "what", "this", "that", "about", "please", "from", "into",
    "can", "you", "are", "was", "что", "как", "это", "для", "про", "при", "или", "мне",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub scope: String,
    pub path: String,
    pub description: String,
    pub score: usize,
}

fn words(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
        .filter(|word| word.chars().count() >= SHORTEST_WORD)
        .filter(|word| !STOP_WORDS.contains(&word.as_str()))
        .map(|word| word.chars().take(STEM).collect())
        .collect()
}

fn weigh(into: &mut BTreeMap<String, usize>, text: &str, weight: usize) {
    for word in words(text) {
        let seen = into.entry(word).or_insert(0);
        *seen = (*seen).max(weight);
    }
}

pub fn suggest(
    library: &Library,
    task: &str,
    attached: &[String],
    limit: usize,
) -> Vec<Suggestion> {
    let wanted = words(task);
    if wanted.is_empty() || limit == 0 {
        return Vec::new();
    }
    let taken: BTreeSet<String> = attached
        .iter()
        .filter_map(|id| live_scope(library, id))
        .collect();

    let mut found: Vec<Suggestion> = Vec::new();
    for scope in library.graph.scopes() {
        if taken.contains(&scope.id) {
            continue;
        }
        let mut known = BTreeMap::new();
        weigh(&mut known, &scope.description, TEXT_WEIGHT);
        for entry in library.own(&scope.id) {
            if entry.kind != STATE_KIND {
                weigh(&mut known, &entry.title, TEXT_WEIGHT);
            }
        }
        weigh(&mut known, &scope.name, NAME_WEIGHT);
        for alias in &scope.aliases {
            weigh(&mut known, alias, NAME_WEIGHT);
        }
        let score: usize = wanted.iter().filter_map(|word| known.get(word)).sum();
        if score >= MIN_SCORE {
            found.push(Suggestion {
                scope: scope.id.clone(),
                path: library.graph.path(&scope.id),
                description: scope.description.clone(),
                score,
            });
        }
    }
    found.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.path.cmp(&b.path)));
    found.truncate(limit);
    found
}

pub fn lines(found: &[Suggestion]) -> Vec<String> {
    if found.is_empty() {
        return vec!["no scope fits this: nothing to suggest".to_string()];
    }
    let mut lines: Vec<String> = found
        .iter()
        .map(|hit| format!("{}  {}", hit.path, hit.description))
        .collect();
    lines.push(
        "/kb attach <scope> puts one in front of the model; nothing was attached".to_string(),
    );
    lines
}

pub fn note(found: &[Suggestion], cockpit: bool) -> Option<String> {
    let first = found.first()?;
    let paths: Vec<&str> = found.iter().map(|hit| hit.path.as_str()).collect();
    let (label, which) = if found.len() == 1 {
        ("scope", "it")
    } else {
        ("scopes", "all of them")
    };
    let how = if cockpit {
        format!(
            "press Ctrl-Y or type /kb accept to attach {}; /kb attach {} for one",
            which, first.path
        )
    } else {
        format!(
            "type /kb accept to attach {}; /kb attach {} for one",
            which, first.path
        )
    };
    Some(format!(
        "{} that may fit this: {} ({})",
        label,
        paths.join(", "),
        how
    ))
}
