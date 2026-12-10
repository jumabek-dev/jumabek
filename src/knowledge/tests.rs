use std::path::PathBuf;

use super::command;
use super::graph::Limits;
use super::library::NewEntry;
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
