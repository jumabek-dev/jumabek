use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Record {
    #[serde(default)]
    pub components: Vec<Entry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub component: String,
    pub version: String,
    pub files: Vec<String>,
}

fn path(home: &Path) -> PathBuf {
    home.join("voice").join("installed.json")
}

pub fn load(home: &Path) -> Record {
    std::fs::read_to_string(path(home))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

impl Record {
    pub fn entry(&self, component: &str, version: &str) -> Option<&Entry> {
        self.components
            .iter()
            .find(|entry| entry.component == component && entry.version == version)
    }

    pub fn latest(&self, prefix: &str) -> Option<&Entry> {
        self.components
            .iter()
            .rev()
            .find(|entry| entry.component.starts_with(prefix))
    }
}

pub fn resolve(home: &Path, file: &str) -> Option<PathBuf> {
    let relative = Path::new(file);
    let plain = relative
        .components()
        .all(|part| matches!(part, Component::Normal(_)));
    if !plain || !relative.starts_with("voice") {
        return None;
    }
    let path = home.join(relative);
    let root = home.join("voice").canonicalize().ok()?;
    path.canonicalize().ok()?.starts_with(root).then_some(path)
}

pub fn owns(home: &Path, component: &str, program: &Path) -> bool {
    let canonical = program.canonicalize().ok();
    load(home)
        .components
        .iter()
        .filter(|entry| entry.component == component)
        .flat_map(|entry| &entry.files)
        .any(|file| {
            let listed = home.join(file);
            let inside = Path::new(file).starts_with("voice")
                && Path::new(file)
                    .components()
                    .all(|part| matches!(part, Component::Normal(_)));
            let same = listed == program
                || canonical.is_some()
                    && resolve(home, file).and_then(|found| found.canonicalize().ok()) == canonical;
            inside && same
        })
}

pub fn present(home: &Path, component: &str, version: &str) -> bool {
    load(home).entry(component, version).is_some_and(|entry| {
        !entry.files.is_empty() && entry.files.iter().all(|file| resolve(home, file).is_some())
    })
}

pub fn add(home: &Path, component: &str, version: &str, files: &[PathBuf]) -> Result<(), String> {
    let mut record = load(home);
    record
        .components
        .retain(|entry| entry.component != component || entry.version != version);
    record.components.push(Entry {
        component: component.to_string(),
        version: version.to_string(),
        files: files
            .iter()
            .filter_map(|file| file.strip_prefix(home).ok())
            .map(|file| file.to_string_lossy().replace('\\', "/"))
            .collect(),
    });
    let target = path(home);
    let staging = target.with_extension("json.partial");
    let text = serde_json::to_string_pretty(&record)
        .map_err(|e| format!("cannot write the install record: {e}"))?;
    std::fs::create_dir_all(home.join("voice"))
        .and_then(|()| std::fs::write(&staging, text))
        .and_then(|()| std::fs::rename(&staging, &target))
        .map_err(|e| format!("cannot write the install record: {e}"))
}

pub fn on_path(name: &str, search: Option<&OsStr>) -> bool {
    let file = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    };
    search.is_some_and(|search| {
        std::env::split_paths(search)
            .any(|folder| folder.is_absolute() && folder.join(&file).is_file())
    })
}

pub fn program_in(home: Option<&Path>, search: Option<&OsStr>, name: &str) -> PathBuf {
    if on_path(name, search) {
        return PathBuf::from(name);
    }
    home.and_then(|home| {
        load(home)
            .latest("ffmpeg")?
            .files
            .iter()
            .filter_map(|file| resolve(home, file))
            .find(|file| file.file_stem().is_some_and(|stem| stem == name) && file.is_file())
    })
    .unwrap_or_else(|| PathBuf::from(name))
}

pub fn program(name: &str) -> PathBuf {
    program_in(
        crate::configs::jumabek_dir().as_deref(),
        std::env::var_os("PATH").as_deref(),
        name,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::voice::speakers::scratch::Dir;

    fn recorded(home: &Path, files: &[String]) {
        let entry = Entry {
            component: "ffmpeg".to_string(),
            version: "1".to_string(),
            files: files.to_vec(),
        };
        let record = Record {
            components: vec![entry],
        };
        std::fs::create_dir_all(home.join("voice")).unwrap();
        std::fs::write(path(home), serde_json::to_string(&record).unwrap()).unwrap();
    }

    fn outside(file: impl Fn(&Path) -> String) -> (PathBuf, bool) {
        let dir = Dir::new();
        let home = dir.path().join("home");
        std::fs::create_dir_all(dir.path().join("outside")).unwrap();
        std::fs::create_dir_all(home.join("voice")).unwrap();
        std::fs::write(dir.path().join("outside").join("ffmpeg.exe"), "x").unwrap();
        recorded(&home, &[file(dir.path())]);
        (
            program_in(Some(&home), None, "ffmpeg"),
            present(&home, "ffmpeg", "1"),
        )
    }

    #[test]
    fn a_record_with_an_absolute_path_is_neither_run_nor_installed() {
        let found = outside(|root| {
            root.join("outside")
                .join("ffmpeg.exe")
                .to_string_lossy()
                .into_owned()
        });

        assert_eq!(found, (PathBuf::from("ffmpeg"), false));
    }

    #[test]
    fn a_record_that_climbs_out_of_the_voice_folder_is_neither_run_nor_installed() {
        let found = outside(|_| "voice/../../outside/ffmpeg.exe".to_string());

        assert_eq!(found, (PathBuf::from("ffmpeg"), false));
    }

    #[test]
    fn a_record_without_files_is_not_installed() {
        let home = Dir::new();
        recorded(home.path(), &[]);

        assert!(!present(home.path(), "ffmpeg", "1"));
    }

    #[test]
    fn a_recorded_program_inside_the_voice_folder_is_found() {
        let home = Dir::new();
        let file = home.path().join("voice").join("ffmpeg.exe");
        recorded(home.path(), &["voice/ffmpeg.exe".to_string()]);
        std::fs::write(&file, "x").unwrap();

        assert_eq!(program_in(Some(home.path()), None, "ffmpeg"), file);
    }
}
