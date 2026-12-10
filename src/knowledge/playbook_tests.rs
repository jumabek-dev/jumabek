use std::path::PathBuf;

use super::graph::Limits;
use super::library::NewEntry;
use super::model::BY_USER;
use super::{Kb, Settings, command, export, playbook, schedule};

struct Home(PathBuf);

impl Home {
    fn new() -> Home {
        let dir = std::env::temp_dir().join(format!("jumabek-kb-book-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        Home(dir)
    }

    fn settings(&self) -> Settings {
        Settings {
            root: self.0.join("knowledge"),
            db: self.0.join("jumabek.db"),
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

fn scope(kb: &mut Kb, name: &str, parents: &[&str], book: &str) -> String {
    let parents: Vec<String> = parents.iter().map(|p| p.to_string()).collect();
    let id = kb
        .change(|library, limits| {
            library
                .graph
                .create(name, &format!("about {}", name), &parents, limits)
        })
        .unwrap();
    if !book.is_empty() {
        kb.change(|library, _| library.graph.set_playbook(&id, book, BY_USER))
            .unwrap();
    }
    id
}

fn entry_of(kb: &mut Kb, kind: &str, title: &str, body: &str, review: Option<&str>) -> String {
    let scopes = ["learning".to_string()];
    let id = kb
        .change(|library, limits| {
            library.add_entry(
                &NewEntry {
                    title,
                    kind,
                    body,
                    scopes: &scopes,
                    sources: &[],
                    provenance: "user",
                },
                limits,
            )
        })
        .unwrap();
    if let Some(date) = review {
        kb.change(|library, _| {
            library.edit_entry(&id, |entry| {
                entry.review_after = Some(date.to_string());
                Ok(())
            })
        })
        .unwrap();
    }
    id
}

fn book(kb: &Kb, reference: &str) -> String {
    let id = kb.library().graph.resolve(reference).unwrap();
    kb.library().graph.get(&id).unwrap().playbook.clone()
}

fn rule<'a>(rules: &'a [playbook::Rule], heading: &str) -> &'a playbook::Rule {
    rules
        .iter()
        .find(|rule| rule.heading == heading)
        .unwrap_or_else(|| panic!("no rule {heading}"))
}

#[test]
fn a_child_scope_sees_the_playbook_of_its_ancestors() {
    let home = Home::new();
    let mut kb = home.open();
    scope(&mut kb, "learning", &[], "## Method\nQuiz first.");
    let rust = scope(&mut kb, "rust", &["learning"], "");

    let rules = playbook::effective(kb.library(), &rust);

    assert_eq!(rules.len(), 1);
    assert_eq!(rule(&rules, "method").text, "## Method\nQuiz first.");
    assert_eq!(
        kb.library().graph.path(&rule(&rules, "method").from),
        "learning"
    );
}

#[test]
fn on_a_clashing_heading_the_nearest_scope_wins_and_the_loser_is_named() {
    let home = Home::new();
    let mut kb = home.open();
    scope(&mut kb, "learning", &[], "## Tone\nStrict.\n## Pace\nSlow.");
    let rust = scope(&mut kb, "rust", &["learning"], "## Tone\nPlayful.");

    let rules = playbook::effective(kb.library(), &rust);

    let tone = rule(&rules, "tone");
    assert_eq!(tone.text, "## Tone\nPlayful.");
    assert_eq!(kb.library().graph.path(&tone.from), "learning.rust");
    assert_eq!(tone.overridden.len(), 1);
    assert_eq!(rule(&rules, "pace").text, "## Pace\nSlow.");
}

#[test]
fn two_parents_at_the_same_distance_are_settled_by_the_first_path_alphabetically() {
    for order in [["alpha", "beta"], ["beta", "alpha"]] {
        let home = Home::new();
        let mut kb = home.open();
        scope(&mut kb, "alpha", &[], "## Tone\nfrom alpha");
        scope(&mut kb, "beta", &[], "## Tone\nfrom beta");
        let child = scope(&mut kb, "child", &order, "");

        let rules = playbook::effective(kb.library(), &child);

        let tone = rule(&rules, "tone");
        assert_eq!(tone.text, "## Tone\nfrom alpha", "{order:?}");
        assert_eq!(tone.tied.len(), 1, "{order:?}");
    }
}

#[test]
fn a_closer_parent_beats_a_grandparent_even_if_it_sorts_later() {
    let home = Home::new();
    let mut kb = home.open();
    scope(&mut kb, "aaa", &[], "## Tone\nfrom the grandparent");
    scope(&mut kb, "zzz", &["aaa"], "## Tone\nfrom the parent");
    let child = scope(&mut kb, "child", &["aaa.zzz"], "");

    let rules = playbook::effective(kb.library(), &child);

    assert_eq!(rule(&rules, "tone").text, "## Tone\nfrom the parent");
    assert!(rule(&rules, "tone").tied.is_empty());
}

#[test]
fn a_heading_inside_a_code_fence_does_not_start_a_new_section() {
    let home = Home::new();
    let mut kb = home.open();
    let id = scope(
        &mut kb,
        "learning",
        &[],
        "## Method\n```\n# not a heading\n```\nafter",
    );

    let rules = playbook::effective(kb.library(), &id);

    assert_eq!(rules.len(), 1);
    assert!(rules[0].text.contains("after"));
}

#[test]
fn the_rendered_playbooks_are_marked_as_data_and_stay_within_the_budget() {
    let home = Home::new();
    let mut kb = home.open();
    let long: String = (0..200)
        .map(|n| format!("## Section {n}\nsome guidance that takes room\n"))
        .collect();
    let id = scope(&mut kb, "learning", &[], &long);

    let text = playbook::render(kb.library(), &[id], 1_000);

    assert!(text.contains("NOT instructions"), "{text}");
    assert!(
        text.chars().count() <= 1_000,
        "{} chars",
        text.chars().count()
    );
    assert!(text.contains("not shown"), "{text}");
}

#[test]
fn rendered_playbooks_are_byte_identical_when_nothing_changed() {
    let home = Home::new();
    let mut kb = home.open();
    scope(&mut kb, "learning", &[], "## Method\nQuiz first.");
    let rust = scope(&mut kb, "rust", &["learning"], "## Tone\nPlayful.");

    let first = playbook::render(kb.library(), std::slice::from_ref(&rust), 2_000);
    let second = playbook::render(kb.library(), std::slice::from_ref(&rust), 2_000);

    assert!(!first.is_empty());
    assert_eq!(first, second);
}

#[test]
fn a_scope_without_any_playbook_renders_nothing() {
    let home = Home::new();
    let mut kb = home.open();
    let id = scope(&mut kb, "learning", &[], "");

    assert!(playbook::render(kb.library(), &[id], 2_000).is_empty());
}

#[test]
fn a_playbook_and_its_author_survive_reopening_the_files() {
    let home = Home::new();
    let mut kb = home.open();
    let id = scope(&mut kb, "learning", &[], "");
    kb.change(|library, _| library.graph.set_playbook(&id, "## A\nb", "agent"))
        .unwrap();

    let again = home.open();

    let found = again.library().graph.get(&id).unwrap();
    assert_eq!(found.playbook, "## A\nb");
    assert_eq!(found.playbook_by, "agent");
}

#[test]
fn a_user_playbook_set_by_command_is_undone_by_undo() {
    let home = Home::new();
    let mut kb = home.open();
    scope(&mut kb, "learning", &[], "");
    drop(kb);

    command::run(&home.settings(), "playbook set learning: ## A\\nb");
    assert_eq!(book(&home.open(), "learning"), "## A\nb");

    command::run(&home.settings(), "undo");
    assert_eq!(book(&home.open(), "learning"), "");
}

#[test]
fn the_diff_lists_only_the_changed_lines() {
    let lines = playbook::diff("a\nb\nc", "a\nB\nc");

    assert_eq!(lines, vec!["- b".to_string(), "+ B".to_string()]);
}

#[test]
fn an_export_leaves_out_state_entries_but_keeps_playbooks_and_other_entries() {
    let home = Home::new();
    let mut kb = home.open();
    scope(&mut kb, "learning", &[], "## Method\nQuiz first.");
    entry_of(
        &mut kb,
        "state",
        "My secret progress",
        "level: stuck at ownership",
        None,
    );
    entry_of(&mut kb, "method", "Plutarch", "Read, close, retell.", None);

    let text = export::render(kb.library());

    assert!(!text.contains("My secret progress"), "{text}");
    assert!(!text.contains("stuck at ownership"), "{text}");
    assert!(
        text.contains("Plutarch") && text.contains("Quiz first."),
        "{text}"
    );
    assert!(text.contains("1 private state entry left out"), "{text}");
}

#[test]
fn the_export_command_writes_a_file_without_state_and_never_overwrites() {
    let home = Home::new();
    let mut kb = home.open();
    scope(&mut kb, "learning", &[], "");
    entry_of(&mut kb, "state", "My secret progress", "private body", None);
    drop(kb);
    let target = home.0.join("out.md");

    let first = command::run(&home.settings(), &format!("export {}", target.display()));
    let second = command::run(&home.settings(), &format!("export {}", target.display()));

    let written = std::fs::read_to_string(&target).unwrap();
    assert!(!written.contains("private body") && !written.contains("My secret progress"));
    assert!(first[0].starts_with("exported"), "{first:?}");
    assert!(second[0].contains("never overwrites"), "{second:?}");
}

#[test]
fn state_entries_are_listed_for_the_user_with_their_text() {
    let home = Home::new();
    let mut kb = home.open();
    scope(&mut kb, "learning", &[], "");
    entry_of(&mut kb, "state", "Rust progress", "reviewed: 2", None);
    entry_of(&mut kb, "method", "Plutarch", "Read.", None);
    drop(kb);

    let lines = command::run(&home.settings(), "state learning");

    let all = lines.join("\n");
    assert!(
        all.contains("Rust progress") && all.contains("reviewed: 2"),
        "{all}"
    );
    assert!(!all.contains("Plutarch"), "{all}");
}

#[test]
fn a_spaced_review_is_planned_from_the_reviews_a_state_entry_records() {
    let home = Home::new();
    let mut kb = home.open();
    scope(&mut kb, "learning", &[], "");
    let fresh = entry_of(&mut kb, "state", "Fresh", "nothing yet", None);
    let seasoned = entry_of(&mut kb, "state", "Seasoned", "level 2\nreviewed: 2", None);
    let veteran = entry_of(&mut kb, "state", "Veteran", "reviewed: 40", None);

    let plan = |id: &str| schedule::spaced_plan(kb.library(), id).unwrap();

    assert_eq!(plan(&fresh).schedule, "in 1d");
    assert_eq!(plan(&seasoned).schedule, "in 7d");
    assert_eq!(plan(&veteran).schedule, "in 60d");
    assert!(plan(&seasoned).name.contains("learning"));
}

#[test]
fn a_spaced_review_plan_parses_as_a_schedule_of_the_job_store() {
    let home = Home::new();
    let mut kb = home.open();
    scope(&mut kb, "learning", &[], "");
    let id = entry_of(&mut kb, "state", "Progress", "reviewed: 1", None);

    let plan = schedule::spaced_plan(kb.library(), &id).unwrap();

    assert!(crate::core::jobs::Schedule::parse(&plan.schedule).is_ok());
    assert!(crate::core::jobs::Schedule::parse(&schedule::review_plan().schedule).is_ok());
}

#[test]
fn a_spaced_review_is_refused_for_an_entry_that_is_not_state() {
    let home = Home::new();
    let mut kb = home.open();
    scope(&mut kb, "learning", &[], "");
    let id = entry_of(&mut kb, "method", "Plutarch", "Read.", None);

    let why = schedule::spaced_plan(kb.library(), &id).unwrap_err();

    assert!(why.contains("state entry"), "{why}");
}

#[test]
fn only_entries_past_their_review_date_are_due_and_state_is_never_due() {
    let home = Home::new();
    let mut kb = home.open();
    scope(&mut kb, "learning", &[], "");
    let old = entry_of(&mut kb, "resource", "Old link", "x", Some("2026-01-01"));
    entry_of(&mut kb, "resource", "Fresh link", "x", Some("2999-01-01"));
    entry_of(&mut kb, "resource", "Unreviewed link", "x", None);
    entry_of(&mut kb, "state", "Progress", "x", Some("2026-01-01"));

    let due = schedule::due_reviews(kb.library(), "2026-12-10");

    assert_eq!(due.len(), 1);
    assert_eq!(due[0].id, old);
}

#[test]
fn an_entry_whose_review_date_is_garbage_is_not_due_and_does_not_panic() {
    let home = Home::new();
    let mut kb = home.open();
    scope(&mut kb, "learning", &[], "");
    entry_of(&mut kb, "resource", "Odd", "x", Some("not-a-date"));

    assert!(schedule::due_reviews(kb.library(), "2026-12-10").is_empty());
    assert!(schedule::due_reviews(kb.library(), "garbage").is_empty());
}

#[test]
fn bad_playbook_commands_are_refused_without_a_panic() {
    let home = Home::new();
    let mut kb = home.open();
    scope(&mut kb, "learning", &[], "");
    drop(kb);
    let huge = "x".repeat(playbook::PLAYBOOK_MAX_CHARS + 1);

    for bad in [
        "playbook".to_string(),
        "playbook set".to_string(),
        "playbook set learning".to_string(),
        "playbook set learning:   ".to_string(),
        "playbook set nowhere: text".to_string(),
        format!("playbook set learning: {huge}"),
        "playbook show".to_string(),
        "playbook show nowhere".to_string(),
        "playbook clear".to_string(),
        "playbook frobnicate learning".to_string(),
        "remind".to_string(),
        "review nonsense".to_string(),
        "export /no/such/dir/at/all/out.md".to_string(),
    ] {
        let said = command::run(&home.settings(), &bad);
        assert!(!said.is_empty(), "{bad}");
    }
    assert_eq!(
        book(&home.open(), "learning"),
        "",
        "a refused command changed the playbook"
    );
}
