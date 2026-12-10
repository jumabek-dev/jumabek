pub mod actions;
pub mod command;
pub mod graph;
pub mod index;
pub mod library;
pub mod model;
pub mod store;

#[cfg(test)]
mod tests;

use std::path::PathBuf;

use crate::configs::{self, Config};
use graph::Limits;
use index::Index;
use library::Library;
use model::Entry;
use store::Store;

pub const SEARCH_LIMIT: usize = 20;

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

    pub fn search(&self, query: &str) -> Result<Vec<String>, String> {
        self.index.search(query, SEARCH_LIMIT)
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
