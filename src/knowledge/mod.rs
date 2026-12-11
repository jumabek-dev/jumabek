pub mod actions;
pub mod command;
pub mod doctor;
pub mod export;
pub mod graph;
pub mod index;
pub mod library;
pub mod model;
pub mod playbook;
pub mod refactor;
pub mod schedule;
pub mod store;
pub mod suggest;
pub mod vectors;
pub mod view;

#[cfg(test)]
mod playbook_tests;
#[cfg(test)]
mod real_model_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod vector_tests;

use std::collections::BTreeSet;
use std::path::PathBuf;

use crate::configs::{self, Config};
use graph::Limits;
use index::Index;
use library::Library;
use model::Entry;
use store::Store;
use vectors::Semantic;

pub const SEARCH_LIMIT: usize = 20;
pub const OUTCOMES: [&str; 3] = ["helped", "did-not-fit", "user-rejected"];

#[derive(Debug, Clone)]
pub struct Settings {
    pub root: PathBuf,
    pub db: PathBuf,
    pub limits: Limits,
}

impl Settings {
    pub fn from_config(config: &Config) -> Result<Settings, String> {
        Ok(Settings {
            root: home()?.join("knowledge"),
            db: config.db_path(),
            limits: Limits::from(&config.knowledge),
        })
    }

    pub fn locate() -> Result<Settings, String> {
        match Config::load() {
            Ok((config, _)) => Settings::from_config(&config),
            Err(_) => Ok(Settings {
                root: home()?.join("knowledge"),
                db: home()?.join("jumabek.db"),
                limits: Limits::default(),
            }),
        }
    }
}

fn home() -> Result<PathBuf, String> {
    configs::jumabek_dir().ok_or_else(|| "cannot resolve the home directory".to_string())
}

pub struct Kb {
    store: Store,
    index: Index,
    limits: Limits,
    library: Library,
    problems: Vec<String>,
    journal: Vec<String>,
    semantic: Option<Semantic>,
}

impl Kb {
    pub fn open(settings: &Settings) -> Result<Kb, String> {
        let store = Store::new(settings.root.clone());
        store.ensure()?;
        let index = Index::open(&settings.db)?;
        let mut kb = Kb {
            store,
            index,
            limits: settings.limits,
            library: Library::default(),
            problems: Vec::new(),
            journal: Vec::new(),
            semantic: None,
        };
        kb.refresh()?;
        Ok(kb)
    }

    fn refresh(&mut self) -> Result<(), String> {
        let loaded = self.store.load();
        self.index.sync(&loaded)?;
        self.library = loaded.library;
        self.problems = loaded.problems;
        Ok(())
    }

    pub fn reindex(&mut self) -> Result<(), String> {
        let loaded = self.store.load();
        self.index.rebuild(&loaded.library, &loaded.fingerprint)?;
        self.library = loaded.library;
        self.problems = loaded.problems;
        Ok(())
    }

    pub fn library(&self) -> &Library {
        &self.library
    }

    pub fn problems(&self) -> &[String] {
        &self.problems
    }

    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    pub fn root(&self) -> &std::path::Path {
        self.store.root()
    }

    pub fn change<T>(
        &mut self,
        operation: impl FnOnce(&mut Library, &Limits) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut next = self.library.clone();
        let result = operation(&mut next, &self.limits)?;
        self.store.persist(&self.library, &next)?;
        self.refresh()?;
        Ok(result)
    }

    pub fn restructure<T>(
        &mut self,
        label: &str,
        operation: impl FnOnce(&mut Library, &Limits) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut next = self.library.clone();
        let result = operation(&mut next, &self.limits)?;
        let snapshot = self.store.snapshot(label)?;
        if let Err(why) = self.store.expect_seal(&snapshot) {
            self.store.discard_snapshot(&snapshot);
            return Err(why);
        }
        if let Err(why) = self.store.persist(&self.library, &next) {
            let rolled_back = self.store.restore_latest_snapshot(true).is_ok();
            self.reindex()?;
            return Err(if rolled_back {
                format!("{}; the files were put back as they were", why)
            } else {
                why
            });
        }
        let sealed = self.store.seal_snapshot(&snapshot);
        self.refresh()?;
        self.journal.push(label.to_string());
        if let Err(why) = sealed {
            self.journal.push(format!(
                "warning: {}; /kb undo will need force for '{}'",
                why, label
            ));
        }
        Ok(result)
    }

    pub fn undo(&mut self, force: bool) -> Result<String, String> {
        let label = self.store.restore_latest_snapshot(force)?;
        self.reindex()?;
        self.journal.push(format!("undo: {}", label));
        Ok(label)
    }

    pub fn snapshots(&self) -> Vec<(String, String)> {
        self.store.snapshots()
    }

    pub fn take_journal(&mut self) -> Vec<String> {
        std::mem::take(&mut self.journal)
    }

    pub fn all_usage(&self) -> Result<Vec<(String, String, String, usize)>, String> {
        self.index.all_usage()
    }

    pub fn record_usage(&self, entry: &str, scope: &str, outcome: &str) -> Result<(), String> {
        self.index.record_usage(entry, scope, outcome)
    }

    pub fn usage(&self, entry: &str) -> Result<Vec<(String, String, usize)>, String> {
        self.index.usage(entry)
    }

    pub fn with_semantic(&mut self, semantic: Option<Semantic>) {
        self.semantic = semantic;
    }

    pub fn pending_vectors(&self, model_tag: &str) -> Result<Vec<vectors::Job>, String> {
        vectors::pending(&self.index, &self.library, model_tag)
    }

    pub fn search(&self, query: &str) -> Result<Vec<String>, String> {
        self.search_within(query, None)
    }

    pub fn search_within(
        &self,
        query: &str,
        allowed: Option<&BTreeSet<String>>,
    ) -> Result<Vec<String>, String> {
        let permitted = |id: &String| allowed.is_none_or(|set| set.contains(id));
        let lexical: Vec<String> = self
            .index
            .search(query, SEARCH_LIMIT)?
            .into_iter()
            .filter(permitted)
            .collect();
        let Some(semantic) = self.semantic.as_ref().filter(|s| s.query == query) else {
            return Ok(lexical);
        };

        let tags = vectors::entry_tags(&self.library, &semantic.model_tag);
        let rows = self
            .index
            .read_vectors(vectors::ENTRY, &tags)?
            .into_iter()
            .filter(|(id, _)| permitted(id))
            .collect();
        let mut meaning = vectors::rank(rows, &semantic.vector, vectors::ENTRY_MIN_SIMILARITY);
        meaning.truncate(SEARCH_LIMIT);
        Ok(vectors::fuse(&lexical, &meaning, SEARCH_LIMIT))
    }

    pub fn trashed(&self) -> Vec<Entry> {
        self.store.trashed().0
    }

    pub fn restore(&mut self, reference: &str, scopes: &[String]) -> Result<Entry, String> {
        let (trashed, _) = self.store.trashed();
        let wanted = reference.trim();
        let lowered = wanted.to_lowercase();
        let found: Vec<&Entry> = trashed
            .iter()
            .filter(|entry| {
                entry.id == wanted
                    || entry.id.starts_with(wanted)
                    || entry.title.to_lowercase() == lowered
            })
            .collect();
        let mut entry = match found.as_slice() {
            [] => return Err(format!("nothing in the trash matches '{}'", wanted)),
            [one] => (*one).clone(),
            _ => {
                return Err(format!(
                    "'{}' matches several trashed entries; use the id (/kb trash lists them)",
                    wanted
                ));
            }
        };
        if self.library.entries.contains_key(&entry.id) {
            return Err(format!("{} already exists again", entry.id));
        }

        let graph = &self.library.graph;
        entry.scopes = if scopes.is_empty() {
            entry
                .scopes
                .into_iter()
                .filter(|id| graph.contains(id))
                .collect()
        } else {
            graph.resolve_all(scopes)?
        };
        if entry.scopes.is_empty() {
            return Err(format!(
                "the scopes of {} are gone; name one: /kb restore {} <scope>",
                entry.id, entry.id
            ));
        }
        if entry.scopes.len() > self.limits.max_scopes_per_entry {
            return Err(format!(
                "{} would be in {} scopes (limit {})",
                entry.id,
                entry.scopes.len(),
                self.limits.max_scopes_per_entry
            ));
        }

        self.store.bring_back(&entry)?;
        self.refresh()?;
        Ok(entry)
    }

    #[cfg(test)]
    pub fn index_dump(&self) -> Vec<String> {
        self.index.dump()
    }
}
