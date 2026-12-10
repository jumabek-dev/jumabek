use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use super::graph::Graph;
use super::library::Library;
use super::model::{Entry, Scope};

pub const ENTRIES_DIR: &str = "entries";
pub const SCOPES_DIR: &str = "scopes";
pub const TRASH_DIR: &str = "trash";

pub struct Store {
    root: PathBuf,
}

pub struct Loaded {
    pub library: Library,
    pub problems: Vec<String>,
    pub fingerprint: String,
}

fn markdown_files(dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(listing) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<(String, PathBuf)> = listing
        .filter_map(|item| item.ok())
        .map(|item| item.path())
        .filter(|path| path.is_file() && path.extension().is_some_and(|ext| ext == "md"))
        .filter_map(|path| {
            let stem = path.file_stem()?.to_string_lossy().to_string();
            Some((stem, path))
        })
        .collect();
    files.sort();
    files
}

fn fnv(text: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{:016x}", hash)
}

fn write_file(path: &Path, text: &str) -> Result<(), String> {
    let staging = path.with_extension("md.tmp");
    std::fs::write(&staging, text)
        .and_then(|_| std::fs::rename(&staging, path))
        .map_err(|e| format!("cannot write {}: {}", path.display(), e))
}

impl Store {
    pub fn new(root: PathBuf) -> Store {
        Store { root }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn entries_dir(&self) -> PathBuf {
        self.root.join(ENTRIES_DIR)
    }

    pub fn scopes_dir(&self) -> PathBuf {
        self.root.join(SCOPES_DIR)
    }

    pub fn trash_dir(&self) -> PathBuf {
        self.root.join(TRASH_DIR)
    }

    pub fn ensure(&self) -> Result<(), String> {
        for dir in [self.entries_dir(), self.scopes_dir(), self.trash_dir()] {
            std::fs::create_dir_all(&dir)
                .map_err(|e| format!("cannot create {}: {}", dir.display(), e))?;
        }
        Ok(())
    }

    pub fn fingerprint(&self) -> String {
        let mut seen = String::new();
        for dir in [self.scopes_dir(), self.entries_dir()] {
            for (name, path) in markdown_files(&dir) {
                let stamp = std::fs::metadata(&path)
                    .map(|meta| {
                        let nanos = meta
                            .modified()
                            .ok()
                            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                            .map(|since| since.as_nanos())
                            .unwrap_or(0);
                        format!("{}:{}", meta.len(), nanos)
                    })
                    .unwrap_or_default();
                seen.push_str(&format!("{}/{}/{};", dir.display(), name, stamp));
            }
        }
        fnv(&seen)
    }

    pub fn load(&self) -> Loaded {
        let mut problems = Vec::new();
        let fingerprint = self.fingerprint();

        let mut scopes = Vec::new();
        for (id, path) in markdown_files(&self.scopes_dir()) {
            match std::fs::read_to_string(&path)
                .map_err(|e| e.to_string())
                .and_then(|text| Scope::parse(&id, &text))
            {
                Ok(scope) => scopes.push(scope),
                Err(why) => problems.push(format!("{}/{}.md: {}; skipped", SCOPES_DIR, id, why)),
            }
        }
        let (graph, graph_problems) = Graph::from_scopes(scopes);
        problems.extend(graph_problems);

        let mut library = Library {
            graph,
            ..Library::default()
        };
        for (id, path) in markdown_files(&self.entries_dir()) {
            match std::fs::read_to_string(&path)
                .map_err(|e| e.to_string())
                .and_then(|text| Entry::parse(&id, &text))
            {
                Ok(entry) => {
                    library.entries.insert(id, entry);
                }
                Err(why) => problems.push(format!("{}/{}.md: {}; skipped", ENTRIES_DIR, id, why)),
            }
        }

        Loaded {
            library,
            problems,
            fingerprint,
        }
    }

    pub fn persist(&self, before: &Library, after: &Library) -> Result<(), String> {
        self.ensure()?;

        for scope in after.graph.scopes() {
            if before.graph.get(&scope.id) != Some(scope) {
                write_file(
                    &self.scopes_dir().join(format!("{}.md", scope.id)),
                    &scope.render(),
                )?;
            }
        }
        for scope in before.graph.scopes() {
            if !after.graph.contains(&scope.id) {
                self.to_trash(&self.scopes_dir(), &scope.id)?;
            }
        }
        for entry in after.entries.values() {
            if before.entries.get(&entry.id) != Some(entry) {
                write_file(
                    &self.entries_dir().join(format!("{}.md", entry.id)),
                    &entry.render(),
                )?;
            }
        }
        for entry in before.entries.values() {
            if !after.entries.contains_key(&entry.id) {
                self.to_trash(&self.entries_dir(), &entry.id)?;
            }
        }
        Ok(())
    }

    fn to_trash(&self, from: &Path, id: &str) -> Result<(), String> {
        let name = format!("{}.md", id);
        let source = from.join(&name);
        if !source.exists() {
            return Ok(());
        }
        std::fs::rename(&source, self.trash_dir().join(&name))
            .map_err(|e| format!("cannot move {} to the trash: {}", source.display(), e))
    }

    pub fn trashed(&self) -> (Vec<Entry>, Vec<String>) {
        let mut entries = Vec::new();
        let mut problems = Vec::new();
        for (id, path) in markdown_files(&self.trash_dir()) {
            if !id.starts_with(super::model::ENTRY_PREFIX) {
                continue;
            }
            match std::fs::read_to_string(&path)
                .map_err(|e| e.to_string())
                .and_then(|text| Entry::parse(&id, &text))
            {
                Ok(entry) => entries.push(entry),
                Err(why) => problems.push(format!("{}/{}.md: {}", TRASH_DIR, id, why)),
            }
        }
        (entries, problems)
    }

    pub fn bring_back(&self, entry: &Entry) -> Result<(), String> {
        write_file(
            &self.entries_dir().join(format!("{}.md", entry.id)),
            &entry.render(),
        )?;
        let trashed = self.trash_dir().join(format!("{}.md", entry.id));
        if trashed.exists() {
            std::fs::remove_file(&trashed)
                .map_err(|e| format!("cannot clear {}: {}", trashed.display(), e))?;
        }
        Ok(())
    }
}
