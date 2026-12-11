use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::command;
use super::graph::Limits;
use super::library::NewEntry;
use super::refactor::{self, Change};
use super::store::{SNAPSHOTS_DIR, SNAPSHOTS_KEPT};
use super::{Kb, Settings};

struct Home(PathBuf);

impl Home {
    fn new() -> Home {
        let dir = std::env::temp_dir().join(format!("jumabek-kb-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        Home(dir)
    }

    fn settings(&self, limits: Limits) -> Settings {
        Settings {
            root: self.0.join("knowledge"),
            db: self.0.join("jumabek.db"),
            limits,
        }
    }

    fn open(&self, limits: Limits) -> Kb {
        Kb::open(&self.settings(limits)).unwrap()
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

fn plutarch_world(home: &Home) -> (Kb, String, String, String, String) {
    let mut kb = home.open(Limits::default());
    let learning = scope(&mut kb, "learning", &[]);
    let rust = scope(&mut kb, "rust", &["learning"]);
    let math = scope(&mut kb, "math", &["learning"]);
    let guitar = scope(&mut kb, "guitar", &["learning"]);
    let _ = (&rust, &math);
    (kb, learning, rust, math, guitar)
}

#[test]
fn a_scope_cannot_become_its_own_ancestor() {
    let home = Home::new();
    let mut kb = home.open(Limits::default());
    let learning = scope(&mut kb, "learning", &[]);
    scope(&mut kb, "rust", &["learning"]);

    let refused = kb.change(|library, limits| {
        library
            .graph
            .reparent(&learning, &["learning.rust".to_string()], limits)
    });

    let why = refused.unwrap_err();
    assert!(why.contains("cycle"), "got: {why}");
    assert!(kb.library().graph.resolve("learning").is_ok());
}

#[test]
fn a_scope_nested_deeper_than_the_limit_is_refused() {
    let home = Home::new();
    let mut kb = home.open(Limits {
        max_depth: 2,
        ..Limits::default()
    });
    scope(&mut kb, "a", &[]);
    scope(&mut kb, "b", &["a"]);

    let refused = kb.change(|library, limits| {
        library
            .graph
            .create("c", "too deep", &["a.b".to_string()], limits)
    });

    assert!(refused.unwrap_err().contains("max_depth"));
}

#[test]
fn a_scope_with_more_parents_than_the_limit_is_refused() {
    let home = Home::new();
    let mut kb = home.open(Limits {
        max_parents: 2,
        ..Limits::default()
    });
    scope(&mut kb, "a", &[]);
    scope(&mut kb, "b", &[]);
    scope(&mut kb, "c", &[]);

    let refused = kb.change(|library, limits| {
        library.graph.create(
            "child",
            "has too many parents",
            &["a".to_string(), "b".to_string(), "c".to_string()],
            limits,
        )
    });

    assert!(refused.unwrap_err().contains("max_parents"));
}

#[test]
fn an_entry_in_more_scopes_than_the_limit_is_refused() {
    let home = Home::new();
    let mut kb = home.open(Limits {
        max_scopes_per_entry: 2,
        ..Limits::default()
    });
    for name in ["a", "b", "c"] {
        scope(&mut kb, name, &[]);
    }

    let refused = kb.change(|library, limits| {
        library.add_entry(
            &NewEntry {
                title: "Everywhere",
                kind: "tip",
                body: "",
                scopes: &["a".to_string(), "b".to_string(), "c".to_string()],
                sources: &[],
                provenance: "user",
            },
            limits,
        )
    });

    assert!(refused.unwrap_err().contains("max_scopes_per_entry"));
    assert!(kb.library().entries.is_empty());
}

#[test]
fn an_entry_without_any_scope_is_refused() {
    let home = Home::new();
    let mut kb = home.open(Limits::default());

    let refused = kb.change(|library, limits| {
        library.add_entry(
            &NewEntry {
                title: "Lost",
                kind: "tip",
                body: "",
                scopes: &[],
                sources: &[],
                provenance: "user",
            },
            limits,
        )
    });

    assert!(refused.unwrap_err().contains("at least one scope"));
}

#[test]
fn a_scope_needs_a_description() {
    let home = Home::new();
    let mut kb = home.open(Limits::default());

    let refused = kb.change(|library, limits| library.graph.create("rust", "  ", &[], limits));

    assert!(refused.unwrap_err().contains("description"));
}

#[test]
fn attaching_a_scope_pulls_the_entries_of_its_ancestors_only() {
    let home = Home::new();
    let (mut kb, learning, rust, _, guitar) = plutarch_world(&home);
    let broad = entry(
        &mut kb,
        "Spaced repetition",
        "review on a schedule",
        &[&learning],
    );
    let narrow = entry(&mut kb, "Borrow checker tips", "read the errors", &[&rust]);

    let library = kb.library();
    let seen_by_rust: Vec<&str> = library
        .inherited(&rust)
        .iter()
        .map(|found| found.entry.id.as_str())
        .collect();
    let seen_by_guitar: Vec<&str> = library
        .inherited(&guitar)
        .iter()
        .map(|found| found.entry.id.as_str())
        .collect();

    assert!(seen_by_rust.contains(&broad.as_str()));
    assert!(seen_by_rust.contains(&narrow.as_str()));
    assert_eq!(seen_by_guitar, vec![broad.as_str()]);
}

#[test]
fn an_entry_excluded_from_a_scope_is_not_inherited_there() {
    let home = Home::new();
    let (mut kb, learning, rust, _, _) = plutarch_world(&home);
    let id = entry(&mut kb, "Plutarch", "retell it", &[&learning]);

    kb.change(|library, _| {
        library.edit_entry(&id, |found| {
            found.exclude.push(rust.clone());
            Ok(())
        })
    })
    .unwrap();

    assert!(kb.library().inherited(&rust).is_empty());
}

#[test]
fn inserting_a_scope_between_moves_the_given_children_and_entries_and_keeps_old_paths() {
    let home = Home::new();
    let (mut kb, learning, rust, math, guitar) = plutarch_world(&home);
    let plutarch = entry(&mut kb, "Plutarch", "read, close, retell", &[&learning]);

    let analytical = kb
        .change(|library, limits| {
            library.insert_between(
                "learning",
                "analytical",
                "subjects learned by reasoning",
                &["learning.rust".to_string(), "learning.math".to_string()],
                std::slice::from_ref(&plutarch),
                limits,
            )
        })
        .unwrap();

    let library = kb.library();
    assert_eq!(library.graph.path(&rust), "learning.analytical.rust");
    assert_eq!(library.graph.path(&math), "learning.analytical.math");
    assert_eq!(library.graph.path(&guitar), "learning.guitar");
    assert_eq!(library.entries[&plutarch].scopes, vec![analytical.clone()]);
    assert_eq!(library.graph.resolve("learning.rust").unwrap(), rust);
    assert_eq!(
        library.graph.resolve("learning.analytical.rust").unwrap(),
        rust
    );
    assert!(
        library
            .inherited(&guitar)
            .iter()
            .all(|found| found.entry.id != plutarch),
        "guitar must no longer inherit Plutarch"
    );
    assert!(
        library
            .inherited(&rust)
            .iter()
            .any(|found| found.entry.id == plutarch)
    );
}

#[test]
fn renaming_a_scope_keeps_the_old_path_as_an_alias() {
    let home = Home::new();
    let (mut kb, _, rust, _, _) = plutarch_world(&home);
    kb.change(|library, _| library.graph.rename(&rust, "rustlang"))
        .unwrap();

    let library = kb.library();
    assert_eq!(library.graph.path(&rust), "learning.rustlang");
    assert_eq!(library.graph.resolve("learning.rust").unwrap(), rust);
}

#[test]
fn deleting_a_scope_moves_its_children_and_entries_to_its_parent() {
    let home = Home::new();
    let mut kb = home.open(Limits::default());
    let learning = scope(&mut kb, "learning", &[]);
    let analytical = scope(&mut kb, "analytical", &["learning"]);
    let rust = scope(&mut kb, "rust", &["learning.analytical"]);
    let plutarch = entry(&mut kb, "Plutarch", "retell it", &[&analytical]);

    kb.change(|library, limits| library.delete_scope("learning.analytical", limits))
        .unwrap();

    let library = kb.library();
    assert!(!library.graph.contains(&analytical));
    assert_eq!(
        library.graph.get(&rust).unwrap().parents,
        vec![learning.clone()]
    );
    assert_eq!(library.entries[&plutarch].scopes, vec![learning]);
    assert_eq!(
        library.graph.resolve("learning.analytical.rust").unwrap(),
        rust
    );
}

#[test]
fn merging_scopes_moves_their_entries_and_keeps_their_paths() {
    let home = Home::new();
    let mut kb = home.open(Limits::default());
    scope(&mut kb, "learning", &[]);
    let rust = scope(&mut kb, "rust", &["learning"]);
    let rustlang = scope(&mut kb, "rustlang", &["learning"]);
    let tip = entry(&mut kb, "Read the errors", "they explain", &[&rustlang]);

    kb.change(|library, limits| {
        library.merge_scopes("learning.rust", &["learning.rustlang".to_string()], limits)
    })
    .unwrap();

    let library = kb.library();
    assert!(!library.graph.contains(&rustlang));
    assert_eq!(library.entries[&tip].scopes, vec![rust.clone()]);
    assert_eq!(library.graph.resolve("learning.rustlang").unwrap(), rust);
}

#[test]
fn a_soft_deleted_entry_can_be_restored() {
    let home = Home::new();
    let (mut kb, _, rust, _, _) = plutarch_world(&home);
    let id = entry(&mut kb, "Borrow checker tips", "read the errors", &[&rust]);

    kb.change(|library, _| library.remove_entry(&id)).unwrap();
    assert!(kb.library().entries.is_empty());
    assert_eq!(kb.trashed().len(), 1);
    assert!(
        home.0
            .join("knowledge")
            .join("trash")
            .join(format!("{}.md", id))
            .exists()
    );

    let back = kb.restore(&id, &[]).unwrap();

    assert_eq!(back.title, "Borrow checker tips");
    assert!(kb.library().entries.contains_key(&id));
    assert!(kb.trashed().is_empty());
}

#[test]
fn restoring_an_entry_whose_scopes_are_gone_asks_for_a_new_scope() {
    let home = Home::new();
    let mut kb = home.open(Limits::default());
    scope(&mut kb, "learning", &[]);
    let lonely = scope(&mut kb, "lonely", &[]);
    let id = entry(&mut kb, "Orphaned", "text", &[&lonely]);
    kb.change(|library, _| library.remove_entry(&id)).unwrap();
    kb.change(|library, limits| library.delete_scope("lonely", limits))
        .unwrap();

    let refused = kb.restore(&id, &[]).unwrap_err();
    assert!(refused.contains("name one"), "got: {refused}");

    kb.restore(&id, &["learning".to_string()]).unwrap();
    assert!(kb.library().entries.contains_key(&id));
}

#[test]
fn an_index_rebuilt_from_the_files_equals_the_live_index() {
    let home = Home::new();
    let (mut kb, learning, rust, _, _) = plutarch_world(&home);
    entry(&mut kb, "Plutarch", "read, close, retell", &[&learning]);
    entry(&mut kb, "Borrow checker tips", "read the errors", &[&rust]);
    let live = kb.index_dump();
    assert!(!live.is_empty());
    drop(kb);

    std::fs::remove_file(home.0.join("jumabek.db")).unwrap();
    for extra in ["jumabek.db-wal", "jumabek.db-shm"] {
        let _ = std::fs::remove_file(home.0.join(extra));
    }
    let reopened = home.open(Limits::default());

    assert_eq!(reopened.index_dump(), live);
}

#[test]
fn a_forced_reindex_matches_what_the_files_say() {
    let home = Home::new();
    let (mut kb, learning, _, _, _) = plutarch_world(&home);
    entry(&mut kb, "Plutarch", "read, close, retell", &[&learning]);
    let live = kb.index_dump();

    kb.reindex().unwrap();

    assert_eq!(kb.index_dump(), live);
}

#[test]
fn a_hand_edit_to_an_entry_file_is_picked_up_on_the_next_open() {
    let home = Home::new();
    let (mut kb, learning, _, _, _) = plutarch_world(&home);
    let id = entry(&mut kb, "Plutarch", "read, close, retell", &[&learning]);
    drop(kb);

    let path = home
        .0
        .join("knowledge")
        .join("entries")
        .join(format!("{}.md", id));
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, text.replace("Plutarch", "Plutarch method")).unwrap();

    let kb = home.open(Limits::default());
    assert_eq!(kb.library().entries[&id].title, "Plutarch method");
    assert!(!kb.search("method").unwrap().is_empty());
}

#[test]
fn a_broken_hand_edited_file_is_reported_and_skipped_without_a_crash() {
    let home = Home::new();
    let (mut kb, learning, _, _, _) = plutarch_world(&home);
    let good = entry(&mut kb, "Plutarch", "retell it", &[&learning]);
    drop(kb);

    let root = home.0.join("knowledge");
    std::fs::write(
        root.join("entries").join("e_broken.md"),
        "no frontmatter at all",
    )
    .unwrap();
    std::fs::write(
        root.join("entries").join("e_badbytes.md"),
        [0xff, 0xfe, 0x00, 0x9f],
    )
    .unwrap();
    std::fs::write(
        root.join("scopes").join("s_nameless.md"),
        "---\ndescription: no name\n---\n",
    )
    .unwrap();

    let kb = home.open(Limits::default());

    assert!(kb.library().entries.contains_key(&good));
    let report = command::run(&home.settings(Limits::default()), "doctor").join("\n");
    assert!(report.contains("e_broken.md"), "got: {report}");
    assert!(report.contains("e_badbytes.md"), "got: {report}");
    assert!(report.contains("s_nameless.md"), "got: {report}");
}

#[test]
fn a_cycle_written_by_hand_is_reported_and_broken_instead_of_looping() {
    let home = Home::new();
    let root = home.0.join("knowledge").join("scopes");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(
        root.join("s_aaaa.md"),
        "---\nname: a\ndescription: first\nparents: [s_bbbb]\n---\n",
    )
    .unwrap();
    std::fs::write(
        root.join("s_bbbb.md"),
        "---\nname: b\ndescription: second\nparents: [s_aaaa]\n---\n",
    )
    .unwrap();

    let kb = home.open(Limits::default());

    assert!(kb.problems().iter().any(|p| p.contains("cycle")));
    assert_eq!(kb.library().graph.len(), 2);
    assert!(!kb.library().graph.path("s_aaaa").is_empty());
}

#[test]
fn the_search_finds_an_entry_in_russian_and_in_english() {
    let home = Home::new();
    let (mut kb, learning, _, _, _) = plutarch_world(&home);
    let russian = entry(
        &mut kb,
        "Метод Плутарха",
        "Прочитайте текст, закройте его и перескажите по памяти файлами",
        &[&learning],
    );
    let english = entry(
        &mut kb,
        "Spaced repetition",
        "Review the cards on growing intervals",
        &[&learning],
    );

    let by_russian_form = kb.search("файл").unwrap();
    let by_other_form = kb.search("плутарх").unwrap();
    let by_english = kb.search("reviewing card").unwrap();

    assert_eq!(by_russian_form, vec![russian.clone()]);
    assert_eq!(by_other_form, vec![russian]);
    assert_eq!(by_english, vec![english]);
}

#[test]
fn the_kb_command_walks_from_an_empty_base_to_a_tree_with_inheritance() {
    let home = Home::new();
    let settings = home.settings(Limits::default());
    let run = |args: &str| command::run(&settings, args).join("\n");

    assert!(run("scope new learning: how to learn things").contains("created learning"));
    assert!(run("scope new rust under learning: the Rust language").contains("learning.rust"));
    assert!(run("scope new guitar under learning: playing guitar").contains("learning.guitar"));
    let added = run("new learning kind=method Plutarch: read it, close it, retell it");
    assert!(added.contains("added e_"), "got: {added}");

    let tree = run("tree learning.rust");
    assert!(tree.contains("inherited from learning"), "got: {tree}");
    assert!(tree.contains("Plutarch"), "got: {tree}");

    let listing = run("list");
    assert!(listing.contains("Plutarch"), "got: {listing}");
    assert!(listing.contains("1 entry"), "got: {listing}");

    let shown = run("show Plutarch");
    assert!(
        shown.contains("read it, close it, retell it"),
        "got: {shown}"
    );

    let doctor = run("doctor");
    assert!(doctor.contains("empty scope"), "got: {doctor}");
}

#[test]
fn an_entry_can_be_edited_moved_and_removed_by_its_full_title_quoted_or_not() {
    let home = Home::new();
    let settings = home.settings(Limits::default());
    let run = |args: &str| command::execute(&settings, args);
    run("scope new learning: how to learn").unwrap();
    run("scope new rust under learning: the Rust language").unwrap();
    run("new learning Bracket test: first body").unwrap();

    run("edit Bracket test body second body").unwrap();
    run("edit \"Bracket test\" kind tip").unwrap();
    run("link Bracket test learning.rust").unwrap();
    run("unlink \"Bracket test\" learning").unwrap();
    let shown = run("show Bracket test").unwrap().join("\n");

    assert!(shown.contains("second body"), "got: {shown}");
    assert!(shown.contains("tip"), "got: {shown}");
    assert!(shown.contains("learning.rust"), "got: {shown}");
    run("rm \"Bracket test\"").unwrap();
    run("restore Bracket test").unwrap();
    assert!(run("list").unwrap().join("\n").contains("Bracket test"));
}

#[test]
fn a_failing_kb_command_returns_an_error_so_the_process_can_exit_non_zero() {
    let home = Home::new();
    let settings = home.settings(Limits::default());

    let unknown_entry = command::execute(&settings, "show nothing like this");
    let refused = command::execute(&settings, "new nowhere A title: body");
    let fine = command::execute(&settings, "list");

    assert!(unknown_entry.unwrap_err().contains("no entry"));
    assert!(refused.is_err());
    assert!(fine.is_ok());
}

#[test]
fn an_unknown_kb_word_prints_the_usage_instead_of_failing() {
    let home = Home::new();

    let lines = command::run(&home.settings(Limits::default()), "frobnicate");

    assert!(lines.iter().any(|line| line.starts_with("/kb list")));
}

#[test]
fn a_source_with_brackets_and_commas_survives_a_save_and_reload() {
    let home = Home::new();
    let (mut kb, learning, _, _, _) = plutarch_world(&home);
    let id = entry(&mut kb, "Sources", "text", &[&learning]);
    let tricky = [
        "https://ex.org/w/Foo_[bar]",
        "a,b",
        "50%2C off",
        "100%",
        "]x[",
    ];
    for source in tricky {
        kb.change(|library, _| {
            library.edit_entry(&id, |found| {
                found.sources.push(source.to_string());
                Ok(())
            })
        })
        .unwrap();
    }
    drop(kb);

    let reopened = home.open(Limits::default());

    assert_eq!(reopened.library().entries[&id].sources, tricky);
}

const LATER: &str = "2030-01-01";

fn findings(kb: &Kb) -> String {
    kb.library().lint_on(kb.limits(), LATER).join("\n")
}

#[test]
fn an_exclusion_hides_the_entry_in_the_scope_and_its_descendants_but_not_in_its_siblings() {
    let home = Home::new();
    let (mut kb, learning, rust, _, guitar) = plutarch_world(&home);
    let acoustic = scope(&mut kb, "acoustic", &["guitar"]);
    let id = entry(&mut kb, "Plutarch", "retell it", &[&learning]);
    kb.change(|library, _| library.exclude_entry(&id, "learning.guitar"))
        .unwrap();

    let library = kb.library();
    let sees = |scope: &str| {
        library
            .inherited(scope)
            .iter()
            .any(|hit| hit.entry.id == id)
    };

    assert!(!sees(&guitar));
    assert!(!sees(&acoustic));
    assert!(sees(&rust));
    assert!(sees(&learning));
}

#[test]
fn an_exclusion_survives_a_reload_from_the_files() {
    let home = Home::new();
    let (mut kb, learning, rust, _, _) = plutarch_world(&home);
    let id = entry(&mut kb, "Plutarch", "retell it", &[&learning]);
    kb.change(|library, _| library.exclude_entry(&id, "learning.rust"))
        .unwrap();
    drop(kb);

    let reopened = home.open(Limits::default());

    assert_eq!(reopened.library().entries[&id].exclude, vec![rust]);
}

#[test]
fn the_user_can_exclude_and_include_an_entry_with_commands() {
    let home = Home::new();
    let settings = home.settings(Limits::default());
    let run = |args: &str| command::execute(&settings, args);
    run("scope new learning: how to learn").unwrap();
    run("scope new rust under learning: the Rust language").unwrap();
    run("new learning Plutarch: retell it").unwrap();

    run("exclude Plutarch learning.rust").unwrap();
    let hidden = run("list learning.rust").unwrap().join("\n");
    let shown = run("show Plutarch").unwrap().join("\n");
    run("include Plutarch learning.rust").unwrap();
    let back = run("list learning.rust").unwrap().join("\n");

    assert!(!hidden.contains("Plutarch"), "got: {hidden}");
    assert!(shown.contains("excluded"), "got: {shown}");
    assert!(back.contains("Plutarch"), "got: {back}");
}

#[test]
fn excluding_in_an_unknown_scope_or_an_unknown_entry_is_refused() {
    let home = Home::new();
    let settings = home.settings(Limits::default());
    let run = |args: &str| command::execute(&settings, args);
    run("scope new learning: how to learn").unwrap();
    run("new learning Plutarch: retell it").unwrap();

    assert!(run("exclude Plutarch nowhere").is_err());
    assert!(run("exclude Nothing learning").is_err());
    assert!(run("exclude").is_err());
    assert!(run("include Plutarch learning").is_err());
}

#[test]
fn a_scope_excluded_twice_is_refused_the_second_time() {
    let home = Home::new();
    let (mut kb, learning, _, _, _) = plutarch_world(&home);
    let id = entry(&mut kb, "Plutarch", "retell it", &[&learning]);
    kb.change(|library, _| library.exclude_entry(&id, "learning.rust"))
        .unwrap();

    let again = kb.change(|library, _| library.exclude_entry(&id, "learning.rust"));

    assert!(again.unwrap_err().contains("already excluded"));
}

#[test]
fn a_scope_merged_away_is_still_resolved_by_its_old_id() {
    let home = Home::new();
    let mut kb = home.open(Limits::default());
    scope(&mut kb, "learning", &[]);
    let rust = scope(&mut kb, "rust", &["learning"]);
    let rustlang = scope(&mut kb, "rustlang", &["learning"]);

    kb.change(|library, limits| {
        library.merge_scopes("learning.rust", &["learning.rustlang".to_string()], limits)
    })
    .unwrap();

    assert_eq!(kb.library().graph.resolve(&rustlang).unwrap(), rust);
    assert_eq!(
        super::actions::live_scope(kb.library(), &rustlang),
        Some(rust)
    );
}

#[test]
fn an_outcome_is_recorded_with_its_entry_and_scope() {
    let home = Home::new();
    let (mut kb, learning, rust, _, _) = plutarch_world(&home);
    let id = entry(&mut kb, "Plutarch", "retell it", &[&learning]);

    let said = super::actions::usage(
        &mut kb,
        &super::actions::Report {
            id: "Plutarch",
            outcome: "Did not fit",
            scope: "learning.rust",
        },
        true,
    )
    .unwrap();

    assert!(said.contains("did-not-fit"), "{said}");
    assert_eq!(
        kb.usage(&id).unwrap(),
        vec![(rust, "did-not-fit".to_string(), 1)]
    );
}

#[test]
fn an_outcome_without_a_scope_is_refused_unless_it_helped() {
    let home = Home::new();
    let (mut kb, learning, _, _, _) = plutarch_world(&home);
    let id = entry(&mut kb, "Plutarch", "retell it", &[&learning]);
    let report = |outcome| super::actions::Report {
        id: "Plutarch",
        outcome,
        scope: "",
    };

    assert!(super::actions::usage(&mut kb, &report("user-rejected"), true).is_err());
    assert!(super::actions::usage(&mut kb, &report("helped"), true).is_ok());

    assert_eq!(kb.usage(&id).unwrap()[0].0, learning);
}

#[test]
fn the_usage_table_survives_a_rebuild_of_the_index() {
    let home = Home::new();
    let (mut kb, learning, _, _, _) = plutarch_world(&home);
    let id = entry(&mut kb, "Plutarch", "retell it", &[&learning]);
    kb.record_usage(&id, &learning, "helped").unwrap();

    kb.reindex().unwrap();

    assert_eq!(kb.usage(&id).unwrap().len(), 1);
}

#[test]
fn the_database_refuses_an_outcome_it_does_not_know() {
    let home = Home::new();
    let kb = home.open(Limits::default());

    assert!(kb.record_usage("e_1", "s_1", "loved-it").is_err());
}

#[test]
fn the_usage_command_counts_outcomes_per_scope() {
    let home = Home::new();
    let settings = home.settings(Limits::default());
    let run = |args: &str| command::execute(&settings, args);
    run("scope new learning: how to learn").unwrap();
    run("new learning Plutarch: retell it").unwrap();
    assert!(
        run("usage Plutarch")
            .unwrap()
            .join("\n")
            .contains("not been used")
    );

    let kb = Kb::open(&settings).unwrap();
    let id = kb.library().resolve_entry("Plutarch").unwrap();
    let scope = kb.library().graph.resolve("learning").unwrap();
    kb.record_usage(&id, &scope, "helped").unwrap();
    kb.record_usage(&id, &scope, "helped").unwrap();

    let counted = run("usage Plutarch").unwrap().join("\n");

    assert!(
        counted.contains("helped") && counted.contains('2'),
        "got: {counted}"
    );
}

#[test]
fn the_doctor_reports_an_entry_that_sits_in_no_existing_scope() {
    let home = Home::new();
    let (mut kb, learning, _, _, _) = plutarch_world(&home);
    let id = entry(&mut kb, "Plutarch", "retell it", &[&learning]);
    let mut library = kb.library().clone();
    library.entries.get_mut(&id).unwrap().scopes = vec!["s_gone".to_string()];

    let found = library.lint_on(kb.limits(), LATER).join("\n");

    assert!(found.contains("orphan: entry"), "got: {found}");
}

#[test]
fn the_doctor_reports_a_scope_with_no_entries_and_no_children() {
    let home = Home::new();
    let mut kb = home.open(Limits::default());
    scope(&mut kb, "learning", &[]);

    assert!(findings(&kb).contains("empty scope: learning"));
}

#[test]
fn the_doctor_reports_two_scopes_that_say_the_same_thing() {
    let home = Home::new();
    let mut kb = home.open(Limits::default());
    scope(&mut kb, "learning", &[]);
    kb.change(|library, limits| {
        for name in ["rust", "rustlang"] {
            library.graph.create(
                name,
                "learning the rust programming language",
                &["learning".to_string()],
                limits,
            )?;
        }
        Ok(())
    })
    .unwrap();

    let found = findings(&kb);
    let line = found
        .lines()
        .find(|line| line.starts_with("similar scopes:"))
        .unwrap_or_default();
    assert!(
        line.contains("learning.rust ") && line.contains("learning.rustlang"),
        "got: {found}"
    );
}

#[test]
fn the_doctor_reports_scopes_whose_names_differ_only_in_punctuation() {
    let home = Home::new();
    let mut kb = home.open(Limits::default());
    scope(&mut kb, "work", &[]);
    scope(&mut kb, "home", &[]);
    kb.change(|library, limits| {
        library.graph.create(
            "side-project",
            "alpha beta gamma",
            &["work".to_string()],
            limits,
        )?;
        library.graph.create(
            "side_project",
            "delta epsilon zeta",
            &["home".to_string()],
            limits,
        )?;
        Ok(())
    })
    .unwrap();

    assert!(findings(&kb).contains("similar scopes"));
}

#[test]
fn the_doctor_reports_two_entries_with_the_same_title() {
    let home = Home::new();
    let (mut kb, learning, rust, _, _) = plutarch_world(&home);
    entry(&mut kb, "Plutarch method", "retell it aloud", &[&learning]);
    entry(
        &mut kb,
        "plutarch method",
        "something else entirely",
        &[&rust],
    );

    assert!(findings(&kb).contains("similar entries"));
}

#[test]
fn the_doctor_reports_two_entries_with_nearly_the_same_text() {
    let home = Home::new();
    let (mut kb, learning, rust, _, _) = plutarch_world(&home);
    entry(
        &mut kb,
        "Method one",
        "read a text then close it and retell it from memory",
        &[&learning],
    );
    entry(
        &mut kb,
        "Another approach",
        "read a text then close it and retell it from memory aloud",
        &[&rust],
    );

    assert!(findings(&kb).contains("similar entries"));
}

#[test]
fn the_doctor_reports_a_scope_that_holds_a_single_entry() {
    let home = Home::new();
    let (mut kb, _, rust, _, _) = plutarch_world(&home);
    let id = entry(&mut kb, "Borrow checker", "ownership", &[&rust]);

    let found = findings(&kb);

    assert!(
        found.contains(&format!(
            "single-entry scope: learning.rust holds only {}",
            id
        )),
        "got: {found}"
    );
}

#[test]
fn the_doctor_reports_an_entry_whose_review_date_has_passed() {
    let home = Home::new();
    let (mut kb, learning, _, _, _) = plutarch_world(&home);
    let id = entry(&mut kb, "Rust book", "the official book", &[&learning]);
    kb.change(|library, _| {
        library.edit_entry(&id, |found| {
            found.review_after = Some("2024-05-01".to_string());
            Ok(())
        })
    })
    .unwrap();

    assert!(findings(&kb).contains("stale:"));
}

#[test]
fn the_doctor_does_not_call_an_entry_stale_before_its_review_date() {
    let home = Home::new();
    let (mut kb, learning, _, _, _) = plutarch_world(&home);
    let id = entry(&mut kb, "Rust book", "the official book", &[&learning]);
    kb.change(|library, _| {
        library.edit_entry(&id, |found| {
            found.review_after = Some("2099-05-01".to_string());
            Ok(())
        })
    })
    .unwrap();

    assert!(!findings(&kb).contains("stale:"));
}

#[test]
fn the_doctor_reports_a_review_date_that_is_not_a_date() {
    let home = Home::new();
    let (mut kb, learning, _, _, _) = plutarch_world(&home);
    let id = entry(&mut kb, "Rust book", "the official book", &[&learning]);
    kb.change(|library, _| {
        library.edit_entry(&id, |found| {
            found.review_after = Some("someday".to_string());
            Ok(())
        })
    })
    .unwrap();

    assert!(findings(&kb).contains("not a date"));
}

#[test]
fn the_doctor_reports_an_exclusion_that_points_at_a_vanished_scope() {
    let home = Home::new();
    let (mut kb, learning, _, _, _) = plutarch_world(&home);
    let id = entry(&mut kb, "Plutarch", "retell it", &[&learning]);
    let mut library = kb.library().clone();
    library.entries.get_mut(&id).unwrap().exclude = vec!["s_gone".to_string()];

    let found = library.lint_on(kb.limits(), LATER).join("\n");

    assert!(found.contains("excludes scope s_gone"), "got: {found}");
}

#[test]
fn a_tidy_knowledge_base_gets_no_findings() {
    let home = Home::new();
    let (mut kb, learning, _, _, _) = plutarch_world(&home);
    entry(
        &mut kb,
        "Plutarch",
        "read a text then retell it",
        &[&learning],
    );
    entry(
        &mut kb,
        "Spacing",
        "review on growing intervals",
        &[&learning],
    );
    entry(
        &mut kb,
        "Ownership",
        "one owner at a time",
        &["learning.rust"],
    );
    entry(
        &mut kb,
        "Traits",
        "shared behaviour across types",
        &["learning.rust"],
    );
    for name in ["math", "guitar"] {
        let target = format!("learning.{}", name);
        entry(
            &mut kb,
            &format!("{} basics", name),
            "start slow",
            &[&target],
        );
        entry(
            &mut kb,
            &format!("{} drills", name),
            "repeat daily",
            &[&target],
        );
    }

    assert_eq!(findings(&kb), "");
}

#[test]
fn the_doctor_command_lists_a_stale_entry_set_with_the_review_edit() {
    let home = Home::new();
    let settings = home.settings(Limits::default());
    let run = |args: &str| command::execute(&settings, args);
    run("scope new learning: how to learn").unwrap();
    run("new learning Rust book: the official book").unwrap();

    run("edit Rust book review 2020-01-01").unwrap();
    let doctor = run("doctor").unwrap().join("\n");

    assert!(doctor.contains("stale:"), "got: {doctor}");
}

#[test]
fn a_review_date_that_is_not_a_date_is_refused_by_the_edit_command() {
    let home = Home::new();
    let settings = home.settings(Limits::default());
    let run = |args: &str| command::execute(&settings, args);
    run("scope new learning: how to learn").unwrap();
    run("new learning Rust book: the official book").unwrap();

    assert!(run("edit Rust book review next week").is_err());
    run("edit Rust book review 2020-01-01").unwrap();
    run("edit Rust book review none").unwrap();
    assert!(!run("doctor").unwrap().join("\n").contains("stale:"));
}

fn agent_entry(kb: &mut Kb, title: &str, scopes: &[&str]) -> String {
    let scopes: Vec<String> = scopes.iter().map(|s| s.to_string()).collect();
    kb.change(|library, limits| {
        library.add_entry(
            &NewEntry {
                title,
                kind: "method",
                body: "agent text",
                scopes: &scopes,
                sources: &[],
                provenance: "agent-derived",
            },
            limits,
        )
    })
    .unwrap()
}

fn used(kb: &Kb, entry: &str, scope: &str, outcome: &str, times: usize) {
    for _ in 0..times {
        kb.record_usage(entry, scope, outcome).unwrap();
    }
}

fn suggestions(kb: &Kb) -> Vec<refactor::Suggestion> {
    refactor::suggest(kb.library(), &kb.all_usage().unwrap(), kb.limits())
}

fn files_of(root: &Path) -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    for tree in ["entries", "scopes", "trash"] {
        if let Ok(listing) = std::fs::read_dir(root.join(tree)) {
            for item in listing.flatten() {
                found.insert(
                    format!("{}/{}", tree, item.file_name().to_string_lossy()),
                    std::fs::read_to_string(item.path()).unwrap(),
                );
            }
        }
    }
    found
}

fn plutarch_used(home: &Home, rust: usize, math: usize, guitar: usize) -> (Kb, String) {
    let (mut kb, _, rust_id, math_id, guitar_id) = plutarch_world(home);
    let plutarch = agent_entry(&mut kb, "Plutarch", &["learning"]);
    used(&kb, &plutarch, &rust_id, "helped", rust);
    used(&kb, &plutarch, &math_id, "helped", math);
    used(&kb, &plutarch, &guitar_id, "did-not-fit", guitar);
    (kb, plutarch)
}

#[test]
fn a_method_that_helped_in_two_sibling_scopes_and_not_in_a_third_gets_an_intermediate_scope() {
    let home = Home::new();
    let (kb, plutarch) = plutarch_used(&home, 2, 1, 1);

    let found = suggestions(&kb);

    assert_eq!(found.len(), 1, "{found:?}");
    let Change::Between {
        name,
        children,
        entries,
        ..
    } = &found[0].change
    else {
        panic!("not an insert-between: {:?}", found[0].change);
    };
    assert_eq!(name, "math-rust");
    assert_eq!(children.len(), 2);
    assert_eq!(entries, &vec![plutarch]);
    assert!(found[0].why.contains("did not fit in learning.guitar"));
}

#[test]
fn a_method_that_fits_only_one_sibling_scope_is_suggested_to_move_down_into_it() {
    let home = Home::new();
    let (kb, plutarch) = plutarch_used(&home, 2, 0, 1);

    let found = suggestions(&kb);

    assert_eq!(found.len(), 1, "{found:?}");
    let Change::Down { entry, from, to } = &found[0].change else {
        panic!("not a move down: {:?}", found[0].change);
    };
    assert_eq!(entry, &plutarch);
    assert_eq!(kb.library().graph.path(from), "learning");
    assert_eq!(kb.library().graph.path(to), "learning.rust");
}

#[test]
fn no_refactoring_is_suggested_when_the_recorded_usage_is_too_thin() {
    let home = Home::new();
    let (kb, _) = plutarch_used(&home, 1, 0, 1);

    assert!(suggestions(&kb).is_empty());
}

#[test]
fn no_refactoring_is_suggested_when_the_method_helped_everywhere() {
    let home = Home::new();
    let (mut kb, _, rust, math, guitar) = plutarch_world(&home);
    let plutarch = agent_entry(&mut kb, "Plutarch", &["learning"]);
    for scope in [&rust, &math, &guitar] {
        used(&kb, &plutarch, scope, "helped", 2);
    }

    assert!(suggestions(&kb).is_empty());
}

#[test]
fn no_refactoring_is_suggested_when_there_is_no_usage_at_all() {
    let home = Home::new();
    let (mut kb, ..) = plutarch_world(&home);
    agent_entry(&mut kb, "Plutarch", &["learning"]);

    assert!(suggestions(&kb).is_empty());
}

#[test]
fn the_preview_of_a_suggestion_shows_the_old_and_the_new_tree_as_a_diff() {
    let home = Home::new();
    let (kb, _) = plutarch_used(&home, 2, 1, 1);

    let shown = refactor::render(kb.library(), &suggestions(&kb), kb.limits()).join("\n");

    assert!(shown.contains("-   · Plutarch"), "{shown}");
    assert!(shown.contains("+   math-rust"), "{shown}");
    assert!(shown.contains("+     · Plutarch"), "{shown}");
    assert!(shown.contains("moves 'Plutarch'"), "{shown}");
}

#[test]
fn applying_a_suggested_refactoring_inserts_the_scope_and_moves_the_entry() {
    let home = Home::new();
    let (mut kb, plutarch) = plutarch_used(&home, 2, 1, 1);

    let done = actions_apply(&mut kb, false).unwrap();

    assert!(done.contains("applied 1 refactoring"), "{done}");
    let library = kb.library();
    assert_eq!(
        library.graph.path(&library.entries[&plutarch].scopes[0]),
        "learning.math-rust"
    );
    assert!(library.graph.resolve("learning.rust").is_ok());
    assert!(suggestions(&kb).is_empty());
}

fn actions_apply(kb: &mut Kb, spare_users_entries: bool) -> Result<String, String> {
    super::actions::refactor_apply(kb, &[], spare_users_entries)
}

#[test]
fn the_agent_leaves_a_suggestion_alone_when_it_would_move_an_entry_the_user_wrote() {
    let home = Home::new();
    let (mut kb, _, rust, math, guitar) = plutarch_world(&home);
    let plutarch = entry(&mut kb, "Plutarch", "by the user", &["learning"]);
    used(&kb, &plutarch, &rust, "helped", 2);
    used(&kb, &plutarch, &math, "helped", 1);
    used(&kb, &plutarch, &guitar, "did-not-fit", 1);

    let refused = actions_apply(&mut kb, true).unwrap_err();

    assert!(refused.contains("written by the user"), "{refused}");
    assert_eq!(kb.library().entries[&plutarch].scopes.len(), 1);
    assert_eq!(kb.snapshots().len(), 0);
    assert!(actions_apply(&mut kb, false).is_ok());
}

#[test]
fn undo_after_a_taxonomy_change_brings_back_the_exact_files_and_index() {
    let home = Home::new();
    let (mut kb, _, rust, math, guitar) = plutarch_world(&home);
    entry(&mut kb, "Plutarch", "retell", &["learning"]);
    entry(&mut kb, "Ownership", "borrow", &["learning.rust"]);
    let files = files_of(kb.root());
    let index = kb.index_dump();
    let library = kb.library().clone();

    kb.restructure("scope merge", |library, limits| {
        library.merge_scopes(&math, std::slice::from_ref(&guitar), limits)
    })
    .unwrap();
    kb.restructure("scope delete", |library, limits| {
        library.delete_scope(&rust, limits)
    })
    .unwrap();
    assert_ne!(files_of(kb.root()), files);

    kb.undo(false).unwrap();
    kb.undo(false).unwrap();

    assert_eq!(files_of(kb.root()), files);
    assert_eq!(kb.index_dump(), index);
    assert_eq!(kb.library(), &library);
}

#[test]
fn undo_brings_an_entry_back_from_the_trash() {
    let home = Home::new();
    let settings = home.settings(Limits::default());
    let run = |args: &str| command::execute(&settings, args);
    run("scope new learning: how to learn").unwrap();
    run("new learning Rust book: the official book").unwrap();

    run("rm Rust book").unwrap();
    assert!(run("list").unwrap().join("\n").contains("0 entries"));
    run("undo").unwrap();

    assert!(run("list").unwrap().join("\n").contains("Rust book"));
    assert!(run("trash").unwrap().join("\n").contains("empty"));
}

#[test]
fn undo_is_refused_when_an_entry_was_added_after_the_taxonomy_change_and_names_it() {
    let home = Home::new();
    let settings = home.settings(Limits::default());
    let run = |args: &str| command::execute(&settings, args);
    run("scope new x: about x").unwrap();
    run("new x Title: body").unwrap();

    let refused = run("undo").unwrap_err();

    assert!(
        refused.contains("entries/") && refused.contains("/kb undo force"),
        "{refused}"
    );
    assert!(run("list").unwrap().join("\n").contains("Title"));
    assert!(run("tree").unwrap().join("\n").contains("x"));
}

#[test]
fn undo_force_restores_even_though_a_later_entry_is_lost() {
    let home = Home::new();
    let settings = home.settings(Limits::default());
    let run = |args: &str| command::execute(&settings, args);
    run("scope new x: about x").unwrap();
    run("new x Title: body").unwrap();

    run("undo force").unwrap();

    assert!(run("tree").unwrap().join("\n").contains("no scopes yet"));
    assert!(run("list").unwrap().join("\n").contains("0 entries"));
}

fn unseal_latest_snapshot(kb: &Kb) {
    let latest = kb.snapshots().into_iter().next().unwrap().0;
    let dir = kb.root().join(SNAPSHOTS_DIR).join(latest);
    std::fs::remove_file(dir.join("after.txt")).unwrap();
    std::fs::write(dir.join("pending-seal"), "").unwrap();
}

#[test]
fn undo_of_a_taxonomy_change_whose_seal_is_missing_is_refused_without_force() {
    let home = Home::new();
    let mut kb = home.open(Limits::default());
    let learning = scope(&mut kb, "learning", &[]);
    kb.restructure("scope delete", |library, limits| {
        library.delete_scope(&learning, limits)
    })
    .unwrap();
    unseal_latest_snapshot(&kb);
    let files = files_of(kb.root());

    let refused = kb.undo(false).unwrap_err();

    assert!(refused.contains("never sealed"), "{refused}");
    assert_eq!(files_of(kb.root()), files);
}

#[test]
fn undo_force_restores_a_taxonomy_change_whose_seal_is_missing() {
    let home = Home::new();
    let mut kb = home.open(Limits::default());
    let learning = scope(&mut kb, "learning", &[]);
    let before = files_of(kb.root());
    kb.restructure("scope delete", |library, limits| {
        library.delete_scope(&learning, limits)
    })
    .unwrap();
    unseal_latest_snapshot(&kb);

    kb.undo(true).unwrap();

    assert_eq!(files_of(kb.root()), before);
}

#[test]
fn undo_with_an_unknown_word_is_refused() {
    let home = Home::new();
    let settings = home.settings(Limits::default());
    command::execute(&settings, "scope new x: about x").unwrap();

    let refused = command::execute(&settings, "undo hard").unwrap_err();

    assert!(refused.contains("/kb undo force"), "{refused}");
}

#[test]
fn undo_with_nothing_to_undo_is_refused_and_changes_nothing() {
    let home = Home::new();
    let mut kb = home.open(Limits::default());
    scope(&mut kb, "learning", &[]);
    let files = files_of(kb.root());

    let refused = kb.undo(false).unwrap_err();

    assert!(refused.contains("nothing to undo"), "{refused}");
    assert_eq!(files_of(kb.root()), files);
    assert!(
        command::execute(&home.settings(Limits::default()), "undo")
            .unwrap_err()
            .contains("nothing to undo")
    );
}

#[test]
fn every_taxonomy_command_takes_a_snapshot_first() {
    let home = Home::new();
    let settings = home.settings(Limits::default());
    let run = |args: &str| command::execute(&settings, args).unwrap();
    run("scope new a: first");
    run("scope new b: second");
    run("scope rename b c");
    run("scope merge a c");
    run("scope new d under a: fourth");
    run("scope rm d");

    let listed = run("snapshots");

    assert_eq!(listed.len(), 6, "{listed:?}");
    assert!(listed[0].contains("scope delete"), "{listed:?}");
    assert!(listed[0].starts_with("next undo"), "{listed:?}");
}

#[test]
fn a_taxonomy_command_that_fails_leaves_no_snapshot() {
    let home = Home::new();
    let settings = home.settings(Limits::default());
    command::execute(&settings, "scope new a: first").unwrap();
    let taken = Kb::open(&settings).unwrap().snapshots().len();

    assert!(command::execute(&settings, "scope rename a bad.name").is_err());
    assert!(command::execute(&settings, "scope rm nowhere").is_err());

    assert_eq!(Kb::open(&settings).unwrap().snapshots().len(), taken);
}

#[test]
fn only_the_latest_snapshots_are_kept() {
    let home = Home::new();
    let settings = home.settings(Limits::default());
    for number in 0..SNAPSHOTS_KEPT + 3 {
        command::execute(&settings, &format!("scope new s{}: scope", number)).unwrap();
    }

    let kb = Kb::open(&settings).unwrap();

    assert_eq!(kb.snapshots().len(), SNAPSHOTS_KEPT);
    assert!(
        kb.snapshots()[0]
            .1
            .contains(&format!("s{}", SNAPSHOTS_KEPT + 2))
    );
}

#[test]
fn a_refactor_with_an_unknown_id_or_a_bad_word_is_refused_without_a_panic() {
    let home = Home::new();
    let (kb, _) = plutarch_used(&home, 2, 1, 1);
    drop(kb);
    let settings = home.settings(Limits::default());

    let unknown = command::execute(&settings, "refactor apply r_nope").unwrap_err();
    let word = command::execute(&settings, "refactor sideways").unwrap_err();
    let empty = command::execute(&settings, "refactor apply ,,").unwrap();

    assert!(unknown.contains("no suggestion 'r_nope'"), "{unknown}");
    assert!(word.contains("use /kb refactor"), "{word}");
    assert!(
        empty.join("\n").contains("applied 1 refactoring"),
        "{empty:?}"
    );
}

#[test]
fn the_refactor_command_lists_a_batch_with_a_preview_and_says_so_when_there_is_nothing() {
    let home = Home::new();
    let settings = home.settings(Limits::default());
    let nothing = command::execute(&settings, "refactor").unwrap().join("\n");
    assert!(nothing.contains("no refactoring is suggested"), "{nothing}");

    let (kb, _) = plutarch_used(&home, 2, 1, 1);
    drop(kb);
    let shown = command::execute(&settings, "refactor").unwrap().join("\n");

    assert!(shown.contains("1 refactoring suggestion"), "{shown}");
    assert!(shown.contains("+   math-rust"), "{shown}");
    assert!(shown.contains("nothing changes until"), "{shown}");
}

#[test]
fn the_journal_names_each_taxonomy_change_once() {
    let home = Home::new();
    let settings = home.settings(Limits::default());

    let (_, journal) = command::execute_logged(&settings, "scope new a: first");
    let (_, plain) = command::execute_logged(&settings, "list");

    assert_eq!(journal, vec!["scope new a".to_string()]);
    assert!(plain.is_empty());
}

#[test]
fn an_agent_scope_change_that_would_move_the_users_entry_is_refused() {
    let home = Home::new();
    let (mut kb, _, rust, math, _) = plutarch_world(&home);
    let ownership = entry(&mut kb, "Ownership", "by the user", &["learning.rust"]);

    let merged = super::actions::scope_op(
        &mut kb,
        &super::actions::ScopeOp {
            op: "merge",
            scope: &math,
            name: "",
            description: "",
            parents: &[],
            children: &[],
            entries: &[],
            from: std::slice::from_ref(&rust),
        },
    );

    assert!(merged.unwrap_err().contains("written by the user"));
    assert_eq!(kb.library().entries[&ownership].scopes, vec![rust]);
    assert_eq!(kb.snapshots().len(), 0);
}

fn fitting(kb: &Kb, task: &str, attached: &[String]) -> Vec<String> {
    super::suggest::suggest(kb.library(), task, attached, super::suggest::SUGGEST_LIMIT)
        .into_iter()
        .map(|hit| hit.path)
        .collect()
}

#[test]
fn a_scope_named_in_the_task_is_suggested() {
    let home = Home::new();
    let (kb, _, _, _, _) = plutarch_world(&home);

    assert_eq!(fitting(&kb, "teach me rust", &[]), vec!["learning.rust"]);
}

#[test]
fn a_task_unrelated_to_every_scope_gets_no_suggestion() {
    let home = Home::new();
    let (kb, _, _, _, _) = plutarch_world(&home);

    assert!(fitting(&kb, "what is the weather today", &[]).is_empty());
}

#[test]
fn an_attached_scope_is_not_suggested_again() {
    let home = Home::new();
    let (kb, _, rust, _, _) = plutarch_world(&home);

    assert!(fitting(&kb, "teach me rust", &[rust]).is_empty());
}

#[test]
fn a_scope_that_matches_more_of_the_task_is_ranked_first() {
    let home = Home::new();
    let (mut kb, _, _, _, _) = plutarch_world(&home);
    kb.change(|library, limits| {
        library.graph.create(
            "borrowck",
            "rust borrow checker lifetimes ownership",
            &["learning".to_string()],
            limits,
        )
    })
    .unwrap();

    assert_eq!(
        fitting(&kb, "rust borrow checker lifetimes", &[]),
        vec!["learning.borrowck", "learning.rust"]
    );
}

#[test]
fn an_entry_title_makes_its_scope_fit_the_task() {
    let home = Home::new();
    let (mut kb, _, _, _, _) = plutarch_world(&home);
    entry(
        &mut kb,
        "Chord shapes cheatsheet",
        "x",
        &["learning.guitar"],
    );
    entry(&mut kb, "Barre chords practice", "x", &["learning.guitar"]);
    entry(&mut kb, "Chord changes drill", "x", &["learning.guitar"]);

    assert_eq!(
        fitting(&kb, "practice chords drill", &[]),
        vec!["learning.guitar"]
    );
}

#[test]
fn an_empty_task_or_an_empty_knowledge_base_suggests_nothing() {
    let home = Home::new();
    let kb = home.open(Limits::default());
    assert!(fitting(&kb, "teach me rust", &[]).is_empty());

    let other = Home::new();
    let (kb, _, _, _, _) = plutarch_world(&other);
    assert!(fitting(&kb, "", &[]).is_empty());
    assert!(fitting(&kb, "   ?! ", &[]).is_empty());
}

#[test]
fn suggestions_never_exceed_the_limit() {
    let home = Home::new();
    let mut kb = home.open(Limits::default());
    for name in ["alpha", "beta", "gamma", "delta", "omega"] {
        kb.change(|library, limits| {
            library
                .graph
                .create(name, "shared topic words", &[], limits)
        })
        .unwrap();
    }

    let found = fitting(&kb, "alpha beta gamma delta omega", &[]);

    assert_eq!(found.len(), super::suggest::SUGGEST_LIMIT);
}

#[test]
fn kb_match_lists_fitting_scopes_and_says_nothing_was_attached() {
    let home = Home::new();
    plutarch_world(&home);
    let settings = home.settings(Limits::default());

    let said = command::run(&settings, "match teach me rust").join("\n");

    assert!(said.contains("learning.rust"), "{said}");
    assert!(said.contains("nothing was attached"), "{said}");
}

#[test]
fn kb_match_without_a_task_is_refused_with_its_usage() {
    let home = Home::new();
    let settings = home.settings(Limits::default());

    let said = command::run(&settings, "match   ").join("\n");

    assert!(said.contains("/kb match"), "{said}");
}

#[test]
fn kb_open_in_the_plain_terminal_points_to_the_cockpit() {
    let home = Home::new();
    let settings = home.settings(Limits::default());

    let said = command::run(&settings, "open").join("\n");

    assert!(said.contains("cockpit"), "{said}");
}

#[test]
fn the_scope_lines_mark_a_scope_under_two_parents_as_shown_before() {
    let home = Home::new();
    let (mut kb, _, _, _, _) = plutarch_world(&home);
    scope(&mut kb, "music", &[]);
    kb.change(|library, limits| {
        let guitar = library.graph.resolve("learning.guitar")?;
        let music = library.graph.resolve("music")?;
        library.graph.add_parent(&guitar, &music, limits)
    })
    .unwrap();

    let lines = super::view::scope_lines(kb.library(), &[]);
    let guitars: Vec<_> = lines.iter().filter(|line| line.name == "guitar").collect();

    assert_eq!(guitars.len(), 2);
    assert!(guitars[0].also.is_none());
    assert!(guitars[1].also.is_some());
}

#[test]
fn the_scope_lines_mark_attached_scopes_and_count_own_and_inherited_entries() {
    let home = Home::new();
    let (mut kb, _, rust, _, _) = plutarch_world(&home);
    entry(&mut kb, "Plutarch", "x", &["learning"]);
    entry(&mut kb, "Ownership", "x", &["learning.rust"]);

    let lines = super::view::scope_lines(kb.library(), &[rust]);
    let rust_line = lines.iter().find(|line| line.name == "rust").unwrap();

    assert!(rust_line.attached);
    assert_eq!((rust_line.own, rust_line.inherited), (1, 1));
    assert!(
        !lines
            .iter()
            .find(|line| line.name == "math")
            .unwrap()
            .attached
    );
}

#[test]
fn the_entry_lines_of_a_scope_include_what_it_inherits_and_say_from_where() {
    let home = Home::new();
    let (mut kb, _, _, _, _) = plutarch_world(&home);
    entry(&mut kb, "Plutarch", "x", &["learning"]);
    entry(&mut kb, "Ownership", "x", &["learning.rust"]);

    let lines = super::view::entry_lines(kb.library(), "learning.rust").unwrap();

    assert_eq!(lines.len(), 2);
    let own = lines.iter().find(|line| line.title == "Ownership").unwrap();
    let up = lines.iter().find(|line| line.title == "Plutarch").unwrap();
    assert!(own.from.is_empty());
    assert_eq!(up.from, "learning");
}

#[test]
fn the_entry_lines_of_an_unknown_scope_are_refused() {
    let home = Home::new();
    let (kb, _, _, _, _) = plutarch_world(&home);

    assert!(super::view::entry_lines(kb.library(), "no.such").is_err());
    assert!(super::view::entry_lines(kb.library(), "").is_err());
}

#[test]
fn the_scope_lines_of_an_empty_knowledge_base_are_empty() {
    let home = Home::new();
    let kb = home.open(Limits::default());

    assert!(super::view::scope_lines(kb.library(), &[]).is_empty());
}
