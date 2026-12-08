use std::path::{Path, PathBuf};

use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::configs;
use crate::error::{JumabekError, JumabekResult};

pub const KEEP_SNAPSHOTS: usize = 10;
const MANIFEST: &str = "snapshot.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Snapshot {
    pub id: String,
    pub created_at: String,
    pub reason: String,
    pub files: Vec<String>,
}

/// How often a file that cannot be replaced yet is tried, and how long between.
const RESTORE_TRIES: u32 = 4;
const RESTORE_WAIT: std::time::Duration = std::time::Duration::from_millis(400);

/// A restore that did not finish: which files are already back, which one
/// stopped it and which were never tried.
#[derive(Debug, Clone)]
pub struct RestoreFailure {
    pub snapshot: String,
    pub put_back: Vec<String>,
    pub failed: Option<String>,
    pub not_done: Vec<String>,
    /// The snapshot of the state from just before, if it got that far.
    pub saved_before: Option<String>,
    pub cause: String,
}

impl std::fmt::Display for RestoreFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Some(failed) = &self.failed else {
            return write!(f, "nothing was restored: {}", self.cause);
        };
        write!(
            f,
            "restore of {} stopped half way. Put back: {}. Failed on {} ({}). Not done: {}.",
            self.snapshot,
            list_or_none(&self.put_back),
            failed,
            self.cause,
            list_or_none(&self.not_done)
        )?;
        if let Some(saved) = &self.saved_before {
            write!(f, " The state from before is saved as {}.", saved)?;
        }
        Ok(())
    }
}

fn list_or_none(names: &[String]) -> String {
    if names.is_empty() {
        "nothing".to_string()
    } else {
        names.join(", ")
    }
}

pub struct Supervisor {
    root: PathBuf,
}

impl Supervisor {
    pub fn open() -> JumabekResult<Self> {
        let root = configs::jumabek_dir().ok_or_else(|| {
            JumabekError::ConfigError("cannot resolve home directory".to_string())
        })?;
        std::fs::create_dir_all(root.join("backups"))?;
        Ok(Supervisor { root })
    }

    #[cfg(test)]
    pub fn at(root: impl Into<PathBuf>) -> JumabekResult<Self> {
        let root = root.into();
        std::fs::create_dir_all(root.join("backups"))?;
        Ok(Supervisor { root })
    }

    fn backups_dir(&self) -> PathBuf {
        self.root.join("backups")
    }

    fn log_path(&self) -> PathBuf {
        self.root.join("supervisor.log")
    }

    pub fn log_event(&self, event: &str) {
        let line = format!("{} {}\n", Utc::now().to_rfc3339(), event);
        if let Err(e) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.log_path())
            .and_then(|mut file| std::io::Write::write_all(&mut file, line.as_bytes()))
        {
            crate::diag::report(format!("[supervisor] cannot write the event log: {}", e));
        }
    }

    /// An id no earlier snapshot has: two taken in the same second for the same
    /// reason must not overwrite each other.
    fn fresh_id(&self, reason: &str) -> String {
        let base = format!(
            "{}_{}",
            Utc::now().format("%Y%m%dT%H%M%S"),
            sanitise(reason)
        );
        let mut id = base.clone();
        let mut n = 2;
        while self.backups_dir().join(&id).exists() {
            id = format!("{}-{}", base, n);
            n += 1;
        }
        id
    }

    pub fn snapshot(&self, reason: &str) -> JumabekResult<Snapshot> {
        let id = self.fresh_id(reason);
        let target = self.backups_dir().join(&id);
        std::fs::create_dir_all(&target)?;

        let mut files = Vec::new();

        for name in ["config.toml", "prompt.md"] {
            let source = self.root.join(name);
            if source.is_file() {
                std::fs::copy(&source, target.join(name))?;
                files.push(name.to_string());
            }
        }

        let skills = self.root.join("skills");
        if skills.is_dir() {
            let copied = copy_dir(&skills, &target.join("skills"))?;
            for name in copied {
                files.push(format!("skills/{}", name));
            }
        }

        let snapshot = Snapshot {
            id: id.clone(),
            created_at: Utc::now().to_rfc3339(),
            reason: reason.to_string(),
            files,
        };

        std::fs::write(
            target.join(MANIFEST),
            serde_json::to_string_pretty(&snapshot).map_err(|e| {
                JumabekError::InternalError(format!("cannot write manifest: {}", e))
            })?,
        )?;

        self.log_event(&format!(
            "snapshot {} taken ({} file(s)): {}",
            snapshot.id,
            snapshot.files.len(),
            reason
        ));

        self.prune(KEEP_SNAPSHOTS)?;
        Ok(snapshot)
    }

    /// A snapshot of one config file wherever it lives, kept with the others so
    /// `/backups` lists it and `/restore` brings it back as config.toml.
    pub fn snapshot_config(&self, reason: &str, config: &Path) -> JumabekResult<Snapshot> {
        let id = self.fresh_id(reason);
        let target = self.backups_dir().join(&id);
        std::fs::create_dir_all(&target)?;
        std::fs::copy(config, target.join("config.toml"))?;

        let snapshot = Snapshot {
            id,
            created_at: Utc::now().to_rfc3339(),
            reason: reason.to_string(),
            files: vec!["config.toml".to_string()],
        };

        std::fs::write(
            target.join(MANIFEST),
            serde_json::to_string_pretty(&snapshot).map_err(|e| {
                JumabekError::InternalError(format!("cannot write manifest: {}", e))
            })?,
        )?;

        self.log_event(&format!("snapshot {} taken: {}", snapshot.id, reason));
        self.prune(KEEP_SNAPSHOTS)?;
        Ok(snapshot)
    }

    pub fn list(&self) -> JumabekResult<Vec<Snapshot>> {
        let dir = self.backups_dir();
        if !dir.is_dir() {
            return Ok(Vec::new());
        }

        let mut snapshots = Vec::new();
        for entry in std::fs::read_dir(&dir)? {
            let path = entry?.path();
            let manifest = path.join(MANIFEST);
            if !manifest.is_file() {
                continue;
            }
            let text = std::fs::read_to_string(&manifest)?;
            if let Ok(snapshot) = serde_json::from_str::<Snapshot>(&text) {
                snapshots.push(snapshot);
            }
        }

        snapshots.sort_by(|a, b| b.id.cmp(&a.id));
        Ok(snapshots)
    }

    pub fn restore(&self, id: &str) -> JumabekResult<Snapshot> {
        self.restore_steps(id)
            .map_err(|failure| JumabekError::InternalError(failure.to_string()))
    }

    /// Like `restore`, but a failure says exactly what was already put back and
    /// what was not, so a half-done restore is never reported as "nothing
    /// happened". A file that cannot be replaced (a skill still running on
    /// Windows) is retried a few times before giving up.
    pub fn restore_steps(&self, id: &str) -> Result<Snapshot, Box<RestoreFailure>> {
        self.restore_with(id, &|from, to| std::fs::copy(from, to).map(|_| ()))
    }

    fn restore_with(
        &self,
        id: &str,
        copy: &dyn Fn(&Path, &Path) -> std::io::Result<()>,
    ) -> Result<Snapshot, Box<RestoreFailure>> {
        let before_anything = |cause: String| {
            Box::new(RestoreFailure {
                snapshot: id.to_string(),
                put_back: Vec::new(),
                failed: None,
                not_done: Vec::new(),
                saved_before: None,
                cause,
            })
        };

        let source = self.backups_dir().join(id);
        let manifest = source.join(MANIFEST);

        if !manifest.is_file() {
            return Err(before_anything(format!("no snapshot called '{}'", id)));
        }

        let text = std::fs::read_to_string(&manifest)
            .map_err(|e| before_anything(format!("cannot read the manifest: {}", e)))?;
        let snapshot: Snapshot = serde_json::from_str(&text)
            .map_err(|e| before_anything(format!("broken manifest: {}", e)))?;

        let saved = self
            .snapshot("before-restore")
            .map_err(|e| before_anything(format!("the present state could not be saved: {}", e)))?;

        let wanted: Vec<&String> = snapshot
            .files
            .iter()
            .filter(|relative| source.join(relative).is_file())
            .collect();
        let mut put_back: Vec<String> = Vec::new();

        for (at, relative) in wanted.iter().enumerate() {
            let from = source.join(relative);
            let to = self.root.join(relative);

            let mut outcome = match to.parent() {
                Some(parent) => std::fs::create_dir_all(parent),
                None => Ok(()),
            };
            if outcome.is_ok() {
                for attempt in 0..RESTORE_TRIES {
                    outcome = copy(&from, &to);
                    if outcome.is_ok() {
                        break;
                    }
                    if attempt + 1 < RESTORE_TRIES {
                        std::thread::sleep(RESTORE_WAIT);
                    }
                }
            }

            if let Err(e) = outcome {
                let failure = RestoreFailure {
                    snapshot: snapshot.id.clone(),
                    put_back,
                    failed: Some((*relative).clone()),
                    not_done: wanted[at + 1..].iter().map(|r| (*r).clone()).collect(),
                    saved_before: Some(saved.id),
                    cause: e.to_string(),
                };
                self.log_event(&format!("restore of {} stopped: {}", snapshot.id, failure));
                return Err(Box::new(failure));
            }
            put_back.push((*relative).clone());
        }

        let removed = match self.remove_skills_absent_from(&snapshot) {
            Ok(removed) => removed,
            Err((stuck, cause)) => {
                let failure = RestoreFailure {
                    snapshot: snapshot.id.clone(),
                    put_back,
                    failed: stuck
                        .first()
                        .map(|name| format!("removing skills/{}", name)),
                    not_done: stuck
                        .iter()
                        .skip(1)
                        .map(|name| format!("removing skills/{}", name))
                        .collect(),
                    saved_before: Some(saved.id),
                    cause,
                };
                self.log_event(&format!("restore of {} stopped: {}", snapshot.id, failure));
                return Err(Box::new(failure));
            }
        };

        self.log_event(&format!(
            "restored snapshot {} ({} file(s) put back, {} removed)",
            snapshot.id,
            snapshot.files.len(),
            removed
        ));

        Ok(snapshot)
    }

    /// Skills that are not in the snapshot are taken away. On failure: the
    /// names that could not be removed, and why.
    fn remove_skills_absent_from(
        &self,
        snapshot: &Snapshot,
    ) -> Result<usize, (Vec<String>, String)> {
        let skills = self.root.join("skills");
        if !skills.is_dir() {
            return Ok(0);
        }

        let kept: Vec<&str> = snapshot
            .files
            .iter()
            .filter_map(|f| f.strip_prefix("skills/"))
            .collect();

        let entries = std::fs::read_dir(&skills).map_err(|e| (Vec::new(), e.to_string()))?;
        let mut removed = 0;
        let mut stuck: Vec<String> = Vec::new();
        let mut cause = String::new();
        for entry in entries {
            let path = entry.map_err(|e| (Vec::new(), e.to_string()))?.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if kept.contains(&name) {
                continue;
            }
            match std::fs::remove_file(&path) {
                Ok(()) => removed += 1,
                Err(e) => {
                    cause = e.to_string();
                    stuck.push(name.to_string());
                }
            }
        }

        if stuck.is_empty() {
            Ok(removed)
        } else {
            Err((stuck, cause))
        }
    }

    pub fn prune(&self, keep: usize) -> JumabekResult<usize> {
        let snapshots = self.list()?;
        if snapshots.len() <= keep {
            return Ok(0);
        }

        let mut removed = 0;
        for snapshot in snapshots.into_iter().skip(keep) {
            let path = self.backups_dir().join(&snapshot.id);
            if std::fs::remove_dir_all(&path).is_ok() {
                removed += 1;
            }
        }

        if removed > 0 {
            self.log_event(&format!("pruned {} old snapshot(s)", removed));
        }

        Ok(removed)
    }
}

fn sanitise(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();

    cleaned.trim_matches('-').chars().take(40).collect()
}

fn copy_dir(from: &Path, to: &Path) -> JumabekResult<Vec<String>> {
    std::fs::create_dir_all(to)?;

    let mut copied = Vec::new();
    for entry in std::fs::read_dir(from)? {
        let path = entry?.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        std::fs::copy(&path, to.join(name))?;
        copied.push(name.to_string());
    }

    copied.sort();
    Ok(copied)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("jb_supervisor_{}", name));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("skills")).unwrap();
        std::fs::write(dir.join("config.toml"), "original config").unwrap();
        std::fs::write(dir.join("prompt.md"), "original prompt").unwrap();
        std::fs::write(dir.join("skills/alpha.exe"), b"v1").unwrap();
        dir
    }

    #[test]
    fn a_snapshot_captures_skills_config_and_prompt() {
        let dir = scratch("capture");
        let supervisor = Supervisor::at(&dir).unwrap();

        let snapshot = supervisor.snapshot("before-build").unwrap();

        assert!(snapshot.files.contains(&"config.toml".to_string()));
        assert!(snapshot.files.contains(&"prompt.md".to_string()));
        assert!(snapshot.files.contains(&"skills/alpha.exe".to_string()));
        assert!(snapshot.reason.contains("before-build"));
    }

    #[test]
    fn two_snapshots_in_one_second_never_overwrite_each_other() {
        let dir = scratch("same_second");
        let supervisor = Supervisor::at(&dir).unwrap();
        let config = dir.join("config.toml");

        let first = supervisor.snapshot_config("before-set-x", &config).unwrap();
        std::fs::write(&config, "changed config").unwrap();
        let second = supervisor.snapshot_config("before-set-x", &config).unwrap();
        let third = supervisor.snapshot("before-set-x").unwrap();

        assert_ne!(first.id, second.id);
        assert_ne!(second.id, third.id);
        let kept = |id: &str| {
            std::fs::read_to_string(dir.join("backups").join(id).join("config.toml")).unwrap()
        };
        assert_eq!(
            kept(&first.id),
            "original config",
            "the first was overwritten"
        );
        assert_eq!(kept(&second.id), "changed config");
        assert_eq!(supervisor.list().unwrap().len(), 3);
    }

    #[test]
    fn secrets_are_never_copied_into_a_backup() {
        let dir = scratch("secrets");
        std::fs::write(dir.join("secrets.toml"), "api_key = \"leak me\"").unwrap();
        std::fs::write(dir.join("jumabek.db"), b"user history").unwrap();

        let supervisor = Supervisor::at(&dir).unwrap();
        let snapshot = supervisor.snapshot("check").unwrap();

        assert!(
            !snapshot.files.iter().any(|f| f.contains("secrets")),
            "secrets ended up in a backup: {:?}",
            snapshot.files
        );

        let copied = std::fs::read_dir(dir.join("backups").join(&snapshot.id))
            .unwrap()
            .filter_map(|e| e.ok())
            .any(|e| e.file_name().to_string_lossy().contains("secrets"));
        assert!(!copied, "a secrets file was written into the backup folder");
    }

    #[test]
    fn restore_puts_the_old_skill_back() {
        let dir = scratch("restore");
        let supervisor = Supervisor::at(&dir).unwrap();

        let snapshot = supervisor.snapshot("good-state").unwrap();

        std::fs::write(dir.join("skills/alpha.exe"), b"v2-broken").unwrap();
        std::fs::write(dir.join("config.toml"), "mangled").unwrap();

        supervisor.restore(&snapshot.id).unwrap();

        assert_eq!(
            std::fs::read(dir.join("skills/alpha.exe")).unwrap(),
            b"v1".to_vec()
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("config.toml")).unwrap(),
            "original config"
        );
    }

    #[test]
    fn restoring_first_saves_what_it_is_about_to_overwrite() {
        let dir = scratch("safety_net");
        let supervisor = Supervisor::at(&dir).unwrap();
        let good = supervisor.snapshot("good").unwrap();

        std::fs::write(dir.join("skills/alpha.exe"), b"v2").unwrap();
        supervisor.restore(&good.id).unwrap();

        let snapshots = supervisor.list().unwrap();
        assert!(
            snapshots.iter().any(|s| s.reason == "before-restore"),
            "no way back from the restore: {:?}",
            snapshots.iter().map(|s| &s.reason).collect::<Vec<_>>()
        );
    }

    #[test]
    fn restore_removes_a_skill_that_did_not_exist_back_then() {
        let dir = scratch("undo_add");
        let supervisor = Supervisor::at(&dir).unwrap();

        let before = supervisor.snapshot("before-adding").unwrap();

        std::fs::write(dir.join("skills/beta.exe"), b"new skill").unwrap();
        assert!(dir.join("skills/beta.exe").exists());

        supervisor.restore(&before.id).unwrap();

        assert!(
            !dir.join("skills/beta.exe").exists(),
            "the added skill survived the rollback"
        );
        assert!(
            dir.join("skills/alpha.exe").exists(),
            "the original skill was wiped too"
        );
    }

    #[test]
    fn a_partial_restore_reports_what_was_put_back() {
        let dir = scratch("partial");
        std::fs::write(dir.join("skills/beta.exe"), b"b1").unwrap();
        let supervisor = Supervisor::at(&dir).unwrap();
        let good = supervisor.snapshot("good-state").unwrap();

        // A running skill cannot be replaced: stands in for the locked .exe.
        let locked = |from: &Path, to: &Path| {
            if to.ends_with("alpha.exe") {
                Err(std::io::Error::other("file is in use"))
            } else {
                std::fs::copy(from, to).map(|_| ())
            }
        };
        let failure = supervisor
            .restore_with(&good.id, &locked)
            .expect_err("a locked file was restored");

        assert_eq!(failure.failed.as_deref(), Some("skills/alpha.exe"));
        assert!(failure.cause.contains("in use"));
        assert!(failure.saved_before.is_some());
        let mut accounted: Vec<String> = failure
            .put_back
            .iter()
            .chain(failure.failed.iter())
            .chain(failure.not_done.iter())
            .cloned()
            .collect();
        accounted.sort();
        let mut all = good.files.clone();
        all.sort();
        assert_eq!(accounted, all, "a file is neither put back nor reported");

        let said = failure.to_string();
        assert!(said.contains("Put back:") && said.contains("skills/alpha.exe"));
        assert!(!said.contains("nothing was restored"));
    }

    #[test]
    fn restoring_something_that_does_not_exist_says_so() {
        let dir = scratch("missing");
        let supervisor = Supervisor::at(&dir).unwrap();
        let err = supervisor.restore("20990101T000000_nope").unwrap_err();
        assert!(err.to_string().contains("no snapshot"), "{}", err);
    }

    #[test]
    fn old_snapshots_are_pruned_newest_first() {
        let dir = scratch("prune");
        let supervisor = Supervisor::at(&dir).unwrap();

        for i in 0..5 {
            std::fs::create_dir_all(dir.join("backups").join(format!("2026010{}T000000_x", i)))
                .unwrap();
            let manifest = Snapshot {
                id: format!("2026010{}T000000_x", i),
                created_at: "2026-01-01T00:00:00Z".to_string(),
                reason: "x".to_string(),
                files: Vec::new(),
            };
            std::fs::write(
                dir.join("backups")
                    .join(format!("2026010{}T000000_x", i))
                    .join(MANIFEST),
                serde_json::to_string(&manifest).unwrap(),
            )
            .unwrap();
        }

        supervisor.prune(2).unwrap();
        let left = supervisor.list().unwrap();

        assert_eq!(left.len(), 2);
        assert_eq!(left[0].id, "20260104T000000_x", "kept the wrong ones");
    }

    #[test]
    fn events_survive_in_their_own_file() {
        let dir = scratch("log");
        let supervisor = Supervisor::at(&dir).unwrap();

        supervisor.log_event("startup");
        supervisor.log_event("shutdown");

        let log = std::fs::read_to_string(dir.join("supervisor.log")).unwrap();
        assert!(log.contains("startup"));
        assert!(log.contains("shutdown"));
        assert_eq!(log.lines().count(), 2);
    }

    #[test]
    fn a_reason_cannot_escape_the_backups_folder() {
        assert_eq!(sanitise("../../etc/passwd"), "etc-passwd");
        assert_eq!(sanitise("before build"), "before-build");
    }
}
