use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use super::graph::Graph;
use super::library::Library;
use super::model::{Entry, Scope};

pub const ENTRIES_DIR: &str = "entries";
pub const SCOPES_DIR: &str = "scopes";
pub const TRASH_DIR: &str = "trash";
pub const SNAPSHOTS_DIR: &str = "snapshots";
pub const SNAPSHOTS_KEPT: usize = 20;

const TREES: [&str; 3] = [ENTRIES_DIR, SCOPES_DIR, TRASH_DIR];
const LABEL_FILE: &str = "label.txt";
const AFTER_FILE: &str = "after.txt";
const PENDING_FILE: &str = "pending-seal";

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

pub fn fnv(text: &str) -> String {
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

    fn snapshots_dir(&self) -> PathBuf {
        self.root.join(SNAPSHOTS_DIR)
    }

    fn snapshot_names(&self) -> Vec<String> {
        let Ok(listing) = std::fs::read_dir(self.snapshots_dir()) else {
            return Vec::new();
        };
        let mut names: Vec<String> = listing
            .filter_map(|item| item.ok())
            .filter(|item| item.path().is_dir())
            .map(|item| item.file_name().to_string_lossy().to_string())
            .collect();
        names.sort();
        names
    }

    pub fn snapshot(&self, label: &str) -> Result<String, String> {
        let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%S%6f").to_string();
        let mut name = stamp.clone();
        let mut again = 0;
        while self.snapshots_dir().join(&name).exists() {
            again += 1;
            name = format!("{}-{}", stamp, again);
        }
        let target = self.snapshots_dir().join(&name);
        let failed = |e: std::io::Error| format!("cannot take a snapshot: {}", e);
        for tree in TREES {
            let dir = target.join(tree);
            std::fs::create_dir_all(&dir).map_err(failed)?;
            for (stem, path) in markdown_files(&self.root.join(tree)) {
                std::fs::copy(&path, dir.join(format!("{}.md", stem))).map_err(failed)?;
            }
        }
        std::fs::write(target.join(LABEL_FILE), label.replace('\n', " ")).map_err(failed)?;

        let names = self.snapshot_names();
        let surplus = names.len().saturating_sub(SNAPSHOTS_KEPT);
        for old in names.iter().take(surplus) {
            let _ = std::fs::remove_dir_all(self.snapshots_dir().join(old));
        }
        Ok(name)
    }

    pub fn discard_snapshot(&self, name: &str) {
        let _ = std::fs::remove_dir_all(self.snapshots_dir().join(name));
    }

    pub fn snapshots(&self) -> Vec<(String, String)> {
        self.snapshot_names()
            .into_iter()
            .rev()
            .map(|name| {
                let label =
                    std::fs::read_to_string(self.snapshots_dir().join(&name).join(LABEL_FILE))
                        .unwrap_or_default();
                (name, label)
            })
            .collect()
    }

    fn contents(&self) -> BTreeMap<String, String> {
        let mut found = BTreeMap::new();
        for tree in TREES {
            for (stem, path) in markdown_files(&self.root.join(tree)) {
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                found.insert(format!("{}/{}.md", tree, stem), fnv(&text));
            }
        }
        found
    }

    pub fn expect_seal(&self, name: &str) -> Result<(), String> {
        std::fs::write(self.snapshots_dir().join(name).join(PENDING_FILE), "")
            .map_err(|e| format!("cannot mark the snapshot: {}", e))
    }

    pub fn seal_snapshot(&self, name: &str) -> Result<(), String> {
        let text: String = self
            .contents()
            .iter()
            .map(|(file, hash)| format!("{}\t{}\n", file, hash))
            .collect();
        let dir = self.snapshots_dir().join(name);
        std::fs::write(dir.join(AFTER_FILE), text)
            .map_err(|e| format!("cannot seal the snapshot: {}", e))?;
        let _ = std::fs::remove_file(dir.join(PENDING_FILE));
        Ok(())
    }

    fn lacks_expected_seal(&self, name: &str) -> bool {
        let dir = self.snapshots_dir().join(name);
        dir.join(PENDING_FILE).exists() && !dir.join(AFTER_FILE).exists()
    }

    fn changed_since(&self, name: &str) -> Option<Vec<String>> {
        let sealed =
            std::fs::read_to_string(self.snapshots_dir().join(name).join(AFTER_FILE)).ok()?;
        let expected: BTreeMap<String, String> = sealed
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .map(|(file, hash)| (file.to_string(), hash.to_string()))
            .collect();
        let live = self.contents();
        let mut differing: Vec<String> = live
            .iter()
            .filter(|(file, hash)| expected.get(*file) != Some(*hash))
            .map(|(file, _)| file.clone())
            .collect();
        differing.extend(
            expected
                .keys()
                .filter(|file| !live.contains_key(*file))
                .cloned(),
        );
        Some(differing)
    }

    pub fn restore_latest_snapshot(&self, force: bool) -> Result<String, String> {
        let Some((name, label)) = self.snapshots().into_iter().next() else {
            return Err("there is nothing to undo: no snapshot has been taken".to_string());
        };
        if !force && self.lacks_expected_seal(&name) {
            return Err(format!(
                "the snapshot of '{}' was never sealed, so undo cannot tell whether it would \
                 destroy later changes; /kb undo force restores anyway",
                label
            ));
        }
        if !force
            && let Some(differing) = self.changed_since(&name)
            && !differing.is_empty()
        {
            let shown: Vec<&str> = differing.iter().take(5).map(String::as_str).collect();
            return Err(format!(
                "undo would also destroy {} changed since '{}': {}{}; /kb undo force restores \
                 anyway",
                if differing.len() == 1 {
                    "1 file".to_string()
                } else {
                    format!("{} files", differing.len())
                },
                label,
                shown.join(", "),
                if differing.len() > shown.len() {
                    ", ..."
                } else {
                    ""
                }
            ));
        }
        let source = self.snapshots_dir().join(&name);
        let failed = |e: std::io::Error| format!("cannot restore the snapshot: {}", e);
        for tree in TREES {
            let live = self.root.join(tree);
            std::fs::create_dir_all(&live).map_err(failed)?;
            for (_, path) in markdown_files(&live) {
                std::fs::remove_file(&path).map_err(failed)?;
            }
            for (stem, path) in markdown_files(&source.join(tree)) {
                std::fs::copy(&path, live.join(format!("{}.md", stem))).map_err(failed)?;
            }
        }
        self.discard_snapshot(&name);
        Ok(label)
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
