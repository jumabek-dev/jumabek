use std::path::PathBuf;
use std::sync::Arc;

use super::graph::Limits;
use super::index::Index;
use super::library::NewEntry;
use super::vectors::fake::Meaning;
use super::vectors::{self, ENTRY, SCOPE, Semantic};
use super::{Kb, Settings, actions};
use crate::embedding::{Embedder, Kind, text_tag};
use crate::error::JumabekResult;

struct Home(PathBuf);

impl Home {
    fn new() -> Home {
        let dir = std::env::temp_dir().join(format!("jumabek-kb-vec-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        Home(dir)
    }

    fn settings(&self) -> Settings {
        Settings {
            root: self.0.join("knowledge"),
            db: self.0.join("kb.db"),
            limits: Limits::default(),
        }
    }

    fn open(&self) -> Kb {
        Kb::open(&self.settings()).unwrap()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn scope(kb: &mut Kb, name: &str, parents: &[&str]) -> String {
    let parents: Vec<String> = parents.iter().map(|p| p.to_string()).collect();
    kb.change(|library, limits| {
        library
            .graph
            .create(name, &format!("about {}", name), &parents, limits)
    })
    .unwrap()
}

fn entry(kb: &mut Kb, title: &str, body: &str, scopes: &[&str]) -> String {
    let scopes: Vec<String> = scopes.iter().map(|s| s.to_string()).collect();
    kb.change(|library, limits| {
        library.add_entry(
            &NewEntry {
                title,
                kind: "method",
                body,
                scopes: &scopes,
                sources: &[],
                provenance: "user",
            },
            limits,
        )
    })
    .unwrap()
}

fn tea_and_rust(tag: &'static str) -> Arc<Meaning> {
    Meaning::new(
        tag,
        vec![
            vec!["tea", "beverage", "чай", "お茶", "شاي", "шай"],
            vec!["rust", "borrow", "ржав"],
        ],
    )
}

fn as_embedder(fake: &Arc<Meaning>) -> Arc<dyn Embedder> {
    let embedder: Arc<dyn Embedder> = fake.clone();
    embedder
}

async fn catch_up(home: &Home, fake: &Arc<Meaning>) -> usize {
    vectors::catch_up(home.settings(), as_embedder(fake))
        .await
        .unwrap()
}

async fn asking(fake: &Arc<Meaning>, text: &str) -> Semantic {
    vectors::query_of(&as_embedder(fake), text).await.unwrap()
}

fn tags(home: &Home, kind: &str) -> std::collections::BTreeMap<String, String> {
    Index::open(&home.settings().db)
        .unwrap()
        .vector_tags(kind)
        .unwrap()
}

fn tea_world(home: &Home) -> (Kb, String) {
    let mut kb = home.open();
    let drinks = scope(&mut kb, "drinks", &[]);
    entry(
        &mut kb,
        "Steeping",
        "oolong tea at eighty degrees",
        &["drinks"],
    );
    entry(
        &mut kb,
        "Borrowing",
        "the borrow checker rejects aliasing",
        &["drinks"],
    );
    (kb, drinks)
}

#[tokio::test]
async fn every_entry_and_scope_gets_a_vector_tagged_with_the_model_and_its_text() {
    let home = Home::new();
    let (kb, _) = tea_world(&home);
    let fake = tea_and_rust("fake@1");

    let done = catch_up(&home, &fake).await;

    assert_eq!(done, 3);
    let stored = tags(&home, ENTRY);
    assert_eq!(stored.len(), 2);
    for found in kb.library().entries.values() {
        assert_eq!(
            stored[&found.id],
            text_tag("fake@1", &vectors::entry_passage(found))
        );
    }
    assert_eq!(tags(&home, SCOPE).len(), 1);
}

#[tokio::test]
async fn an_entry_that_did_not_change_is_not_embedded_again_after_a_reindex() {
    let home = Home::new();
    let (mut kb, _) = tea_world(&home);
    let fake = tea_and_rust("fake@1");
    catch_up(&home, &fake).await;
    let before = fake.passages();

    kb.reindex().unwrap();
    let done = catch_up(&home, &fake).await;

    assert_eq!(done, 0);
    assert_eq!(fake.passages(), before);
    assert_eq!(tags(&home, ENTRY).len(), 2);
}

#[tokio::test]
async fn a_changed_fingerprint_keeps_the_vectors_that_are_still_valid() {
    let home = Home::new();
    let (mut kb, _) = tea_world(&home);
    let fake = tea_and_rust("fake@1");
    catch_up(&home, &fake).await;
    let old = tags(&home, ENTRY);

    let fresh = entry(&mut kb, "Kettles", "descaling a kettle", &["drinks"]);
    let done = catch_up(&home, &fake).await;

    assert_eq!(done, 2);
    let now = tags(&home, ENTRY);
    for (id, tag) in &old {
        assert_eq!(&now[id], tag);
    }
    assert!(now.contains_key(&fresh));
}

#[tokio::test]
async fn editing_one_entry_embeds_that_entry_alone() {
    let home = Home::new();
    let (mut kb, _) = tea_world(&home);
    let fake = tea_and_rust("fake@1");
    catch_up(&home, &fake).await;
    let before = fake.passages();
    let id = kb
        .library()
        .entries
        .values()
        .find(|found| found.title == "Steeping")
        .unwrap()
        .id
        .clone();

    kb.change(|library, _| {
        library.edit_entry(&id, |found| {
            found.body = "green tea at seventy degrees".to_string();
            Ok(())
        })
    })
    .unwrap();
    let done = catch_up(&home, &fake).await;

    assert_eq!(done, 1);
    assert_eq!(fake.passages(), before + 1);
}

#[tokio::test]
async fn a_different_model_embeds_everything_again() {
    let home = Home::new();
    let (_kb, _) = tea_world(&home);
    catch_up(&home, &tea_and_rust("fake@1")).await;

    let done = catch_up(&home, &tea_and_rust("fake@2")).await;

    assert_eq!(done, 3);
}

#[tokio::test]
async fn the_vector_of_a_deleted_entry_is_dropped_at_the_next_reindex() {
    let home = Home::new();
    let (mut kb, _) = tea_world(&home);
    catch_up(&home, &tea_and_rust("fake@1")).await;
    let id = kb
        .library()
        .entries
        .values()
        .next()
        .map(|found| found.id.clone())
        .unwrap();

    kb.change(|library, _| library.remove_entry(&id)).unwrap();
    kb.reindex().unwrap();

    assert!(!tags(&home, ENTRY).contains_key(&id));
    assert_eq!(tags(&home, ENTRY).len(), 1);
}

#[tokio::test]
async fn an_entry_with_no_word_in_common_is_found_by_its_meaning() {
    let home = Home::new();
    let (mut kb, _) = tea_world(&home);
    let fake = tea_and_rust("fake@1");
    catch_up(&home, &fake).await;

    let without = kb.search("beverage").unwrap();
    kb.with_semantic(Some(asking(&fake, "beverage").await));
    let with = kb.search("beverage").unwrap();

    assert!(without.is_empty());
    assert_eq!(with.len(), 1);
    assert_eq!(kb.library().entries[&with[0]].title, "Steeping");
}

#[tokio::test]
async fn an_entry_below_the_similarity_floor_is_not_returned() {
    let home = Home::new();
    let (mut kb, _) = tea_world(&home);
    let fake = tea_and_rust("fake@1");
    catch_up(&home, &fake).await;

    kb.with_semantic(Some(asking(&fake, "weather forecast").await));

    assert!(kb.search("weather forecast").unwrap().is_empty());
}

#[tokio::test]
async fn without_a_model_the_results_are_the_full_text_results() {
    let home = Home::new();
    let (mut kb, _) = tea_world(&home);
    let plain = kb.search("oolong").unwrap();
    let fake = tea_and_rust("fake@1");
    catch_up(&home, &fake).await;

    kb.with_semantic(None);
    let after = kb.search("oolong").unwrap();

    assert_eq!(plain.len(), 1);
    assert_eq!(after, plain);
}

#[tokio::test]
async fn an_entry_found_by_words_and_by_meaning_is_returned_once() {
    let home = Home::new();
    let (mut kb, _) = tea_world(&home);
    let fake = tea_and_rust("fake@1");
    catch_up(&home, &fake).await;

    kb.with_semantic(Some(asking(&fake, "borrow").await));
    let found = kb.search("borrow").unwrap();

    let titles: Vec<&str> = found
        .iter()
        .map(|id| kb.library().entries[id].title.as_str())
        .collect();
    assert_eq!(titles, vec!["Borrowing"]);
}

fn searched(kb: &Kb, query: &str, scope: &str) -> String {
    actions::search(kb, query, scope).unwrap()
}

#[tokio::test]
async fn a_hit_by_meaning_stays_inside_the_scope_asked_about() {
    let home = Home::new();
    let mut kb = home.open();
    scope(&mut kb, "drinks", &[]);
    scope(&mut kb, "cafe", &[]);
    entry(&mut kb, "Steeping", "oolong tea", &["drinks"]);
    entry(&mut kb, "Pouring", "pouring tea for guests", &["cafe"]);
    let fake = tea_and_rust("fake@1");
    catch_up(&home, &fake).await;

    kb.with_semantic(Some(asking(&fake, "beverage").await));
    let said = searched(&kb, "beverage", "drinks");

    assert!(said.contains("Steeping"), "{said}");
    assert!(!said.contains("Pouring"), "{said}");
}

#[tokio::test]
async fn a_hit_by_meaning_reaches_an_entry_a_parent_scope_passes_down() {
    let home = Home::new();
    let mut kb = home.open();
    scope(&mut kb, "drinks", &[]);
    scope(&mut kb, "hot", &["drinks"]);
    entry(&mut kb, "Steeping", "oolong tea", &["drinks"]);
    let fake = tea_and_rust("fake@1");
    catch_up(&home, &fake).await;

    kb.with_semantic(Some(asking(&fake, "beverage").await));

    assert!(searched(&kb, "beverage", "drinks.hot").contains("Steeping"));
}

#[tokio::test]
async fn an_entry_excluded_from_a_scope_is_not_found_there_by_meaning() {
    let home = Home::new();
    let mut kb = home.open();
    scope(&mut kb, "drinks", &[]);
    scope(&mut kb, "hot", &["drinks"]);
    let id = entry(&mut kb, "Steeping", "oolong tea", &["drinks"]);
    kb.change(|library, _| library.exclude_entry(&id, "drinks.hot"))
        .unwrap();
    let fake = tea_and_rust("fake@1");
    catch_up(&home, &fake).await;

    kb.with_semantic(Some(asking(&fake, "beverage").await));

    assert!(!searched(&kb, "beverage", "drinks.hot").contains("Steeping"));
    assert!(searched(&kb, "beverage", "drinks").contains("Steeping"));
}

#[tokio::test]
async fn a_trashed_entry_is_not_found_by_meaning() {
    let home = Home::new();
    let (mut kb, _) = tea_world(&home);
    let fake = tea_and_rust("fake@1");
    catch_up(&home, &fake).await;
    let id = kb
        .library()
        .entries
        .values()
        .find(|found| found.title == "Steeping")
        .unwrap()
        .id
        .clone();

    kb.change(|library, _| library.remove_entry(&id)).unwrap();
    kb.with_semantic(Some(asking(&fake, "beverage").await));

    assert!(!searched(&kb, "beverage", "").contains("Steeping"));
}

#[tokio::test]
async fn a_query_in_one_language_finds_entries_written_in_others() {
    let home = Home::new();
    let mut kb = home.open();
    scope(&mut kb, "drinks", &[]);
    entry(&mut kb, "Steeping", "oolong tea", &["drinks"]);
    entry(&mut kb, "お茶の淹れ方", "八十度のお湯で三分", &["drinks"]);
    entry(&mut kb, "إعداد الشاي", "ماء ساخن وأوراق", &["drinks"]);
    entry(&mut kb, "Шай дайындау", "қайнаған су құйыңыз", &["drinks"]);
    entry(&mut kb, "Borrowing", "the borrow checker", &["drinks"]);
    let fake = tea_and_rust("fake@1");
    catch_up(&home, &fake).await;

    kb.with_semantic(Some(asking(&fake, "чай").await));
    let found = kb.search("чай").unwrap();

    let mut titles: Vec<&str> = found
        .iter()
        .map(|id| kb.library().entries[id].title.as_str())
        .collect();
    titles.sort();
    assert_eq!(
        titles,
        vec!["Steeping", "Шай дайындау", "إعداد الشاي", "お茶の淹れ方"]
    );
}

#[tokio::test]
async fn text_in_any_script_gets_a_vector_and_can_be_found_by_its_words() {
    let home = Home::new();
    let mut kb = home.open();
    scope(&mut kb, "mixed", &[]);
    entry(&mut kb, "東京に住んでいる", "東京に住んでいる", &["mixed"]);
    entry(&mut kb, "القهوة العربية", "يحب القهوة العربية", &["mixed"]);
    entry(
        &mut kb,
        "Қазақстанда тұрады",
        "Қазақстанда тұрады",
        &["mixed"],
    );
    let fake = tea_and_rust("fake@1");

    let done = catch_up(&home, &fake).await;

    assert_eq!(done, 4);
    assert_eq!(tags(&home, ENTRY).len(), 3);
    for word in ["東京に住んでいる", "القهوة", "Қазақстанда"] {
        assert_eq!(kb.search(word).unwrap().len(), 1, "{word}");
    }
}

struct Slow(Arc<Meaning>);

impl Embedder for Slow {
    fn model_tag(&self) -> String {
        self.0.model_tag()
    }

    fn embed(&self, texts: &[String], kind: Kind) -> JumabekResult<Vec<Vec<f32>>> {
        std::thread::sleep(std::time::Duration::from_millis(150));
        self.0.embed(texts, kind)
    }
}

#[tokio::test]
async fn embedding_a_big_knowledge_base_leaves_the_runtime_free() {
    let home = Home::new();
    let mut kb = home.open();
    scope(&mut kb, "drinks", &[]);
    for n in 0..40 {
        entry(&mut kb, &format!("Entry {n}"), "oolong tea", &["drinks"]);
    }
    let slow: Arc<dyn Embedder> = Arc::new(Slow(tea_and_rust("fake@1")));
    let work = tokio::spawn(vectors::catch_up(home.settings(), slow));

    let mut ticks = 0;
    while !work.is_finished() {
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        ticks += 1;
    }

    assert_eq!(work.await.unwrap().unwrap(), 41);
    assert!(ticks > 20, "the runtime was blocked: {ticks} ticks");
}

#[test]
fn only_one_catch_up_runs_per_database_at_a_time() {
    let db = PathBuf::from("/never/used/kb-claim-test.db");

    let first = vectors::claim(&db);
    assert!(first.is_some());
    assert!(vectors::claim(&db).is_none());
    drop(first);
    assert!(vectors::claim(&db).is_some());
}

#[tokio::test]
async fn a_task_that_panics_does_not_leave_the_database_claimed() {
    let db = PathBuf::from("/never/used/kb-panic-test.db");
    let held = vectors::claim(&db).unwrap();

    let crashed = tokio::spawn(async move {
        let _held = held;
        panic!("the embedding task died");
    })
    .await;

    assert!(crashed.is_err());
    assert!(vectors::claim(&db).is_some());
}
