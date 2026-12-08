//! Keys, tokens and settings supplied without anyone editing a file.
//!
//! The policy follows the work mode. In `auto` the model has full control of
//! secrets (it can set, read, remove and list them with `RequestSecret`) and
//! applies the settings on the allow-list in `configs::settings`, saying so; its
//! values are kept out of events, logs and memory. In `manual` only the user
//! changes them: a secret is typed into a field that does not echo it and goes
//! straight into secrets.toml, the model hears only that it was set, and a
//! setting is applied once the user says yes. Every change to config.toml is
//! made line by line, after a snapshot.

use std::collections::BTreeMap;
use std::path::Path;

use jumabek_sdk::{ModuleMetadata, SettingSpec};

use super::*;
use crate::configs::ConfigFiles;
use crate::configs::secrets::{self, Target};
use crate::configs::settings::{self, Change};
use crate::core::asking::{Ask, Reply};
use crate::core::task::Hidden;
use crate::supervisor::Supervisor;

/// The settings a skill declares required that have no value yet.
pub(super) fn missing_settings<'a>(
    declared: &'a [SettingSpec],
    values: &BTreeMap<String, String>,
) -> Vec<&'a SettingSpec> {
    declared
        .iter()
        .filter(|spec| {
            spec.required
                && values
                    .get(&spec.key)
                    .is_none_or(|value| value.trim().is_empty())
        })
        .collect()
}

/// What the model is told in place of a call that would only have failed.
pub(super) fn setup_needed_text(skill: &str, missing: &[&SettingSpec]) -> String {
    let needs = missing
        .iter()
        .map(|spec| {
            let what = if spec.secret { "secret" } else { "setting" };
            if spec.description.trim().is_empty() {
                format!("{} ({})", spec.key, what)
            } else {
                format!("{} ({}) — {}", spec.key, what, spec.description.trim())
            }
        })
        .collect::<Vec<_>>()
        .join("; ");

    format!(
        "[SETUP NEEDED] {skill} needs: {needs}. Use RequestSecret (target skills.{skill}.<key>) \
         for a secret and SetSetting (path skills.{skill}.<key>) for a setting; then call it again."
    )
}

fn supervisor_for(config: &Path) -> JumabekResult<Supervisor> {
    // Tests keep their snapshots beside their own config, not in the real home.
    #[cfg(test)]
    if let Some(dir) = config.parent()
        && crate::configs::jumabek_dir().as_deref() != Some(dir)
    {
        return Supervisor::at(dir);
    }
    let _ = config;
    Supervisor::open()
}

/// Starts the one line that carries a secret the model asked to read.
const SECRET_VALUE_MARK: &str = "[SECRET VALUE] ";

/// `text` with the value of any `[SECRET VALUE] name = value` line taken out,
/// for what is written to memory: the model has it for this turn, the record
/// and its search index never do.
pub(super) fn withhold_secret_values(text: &str) -> String {
    if !text.contains(SECRET_VALUE_MARK) {
        return text.to_string();
    }
    text.lines()
        .map(|line| match line.find(SECRET_VALUE_MARK) {
            Some(at) => {
                let rest = &line[at + SECRET_VALUE_MARK.len()..];
                let name = rest.split(" = ").next().unwrap_or("");
                format!(
                    "{}{}{} = (withheld from the record)",
                    &line[..at],
                    SECRET_VALUE_MARK,
                    name
                )
            }
            None => line.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The assistant's raw reply, with any secret value the model wrote in an
/// action left out. A reply that cannot be read back to do that is not kept.
pub(super) fn withhold_written_secrets(raw: &str) -> String {
    fn scrub(value: &mut serde_json::Value) {
        match value {
            serde_json::Value::Object(map) => {
                let secret_action = map.get("type").and_then(|t| t.as_str()).is_some_and(|t| {
                    [
                        "RequestSecret",
                        "AskForSecret",
                        "RequestKey",
                        "RequestApiKey",
                    ]
                    .contains(&t)
                });
                if secret_action && map.contains_key("value") {
                    map.insert("value".to_string(), "(withheld)".into());
                }
                map.values_mut().for_each(scrub);
            }
            serde_json::Value::Array(items) => items.iter_mut().for_each(scrub),
            _ => {}
        }
    }

    match serde_json::from_str::<serde_json::Value>(raw) {
        Ok(mut json) => {
            scrub(&mut json);
            json.to_string()
        }
        Err(_) if raw.contains("Secret") || raw.contains("RequestKey") => {
            "(reply not kept: it may carry a secret)".to_string()
        }
        Err(_) => raw.to_string(),
    }
}

/// What a change did, for the one who asked.
pub struct Changed {
    pub path: String,
    pub old: String,
    pub new: String,
    pub notes: Vec<String>,
}

impl Agent {
    /// `[SETUP NEEDED] ...` when the skill declares a required setting that has
    /// no value, `None` when it can be called.
    pub(super) async fn setup_needed(&self, metadata: &ModuleMetadata) -> Option<String> {
        if metadata.settings.is_empty() {
            return None;
        }
        let values = self.config.read().await.settings_for_skill(&metadata.name);
        let missing = missing_settings(&metadata.settings, &values);
        if missing.is_empty() {
            None
        } else {
            Some(setup_needed_text(&metadata.name, &missing))
        }
    }

    async fn files_in_use(&self) -> JumabekResult<ConfigFiles> {
        match self.config.read().await.files.clone() {
            Some(files) => Ok(files),
            None => ConfigFiles::locate(),
        }
    }

    /// Whether an installed skill declares `key` a secret.
    async fn skill_declares_secret(&self, skill: &str, key: &str) -> bool {
        // Compared the way the skill's environment names them, so `PASSPHRASE`
        // and `pass-phrase` are the same key as `pass_phrase`.
        let wanted = crate::skill_layer::environment::normalise(key);
        self.registry.read().await.get(skill).is_some_and(|s| {
            s.get_metadata().settings.iter().any(|spec| {
                spec.secret && crate::skill_layer::environment::normalise(&spec.key) == wanted
            })
        })
    }

    /// Takes whatever the files now say into use, and says what that changed.
    async fn after_files_changed(&self) -> Result<Vec<String>, String> {
        self.reload()
            .await
            .map_err(|e| format!("it was saved but could not be applied yet: {}", e))
    }

    // ----------------------------------------------------------------- secrets

    /// Stores a secret the user typed. The value goes into secrets.toml and
    /// nowhere else; what comes back is only what the change set off.
    pub async fn store_secret(&self, target: &Target, value: &str) -> Result<Vec<String>, String> {
        let files = self.files_in_use().await.map_err(|e| e.to_string())?;
        secrets::write(&files.secrets, target, value).map_err(|e| e.to_string())?;
        self.after_files_changed().await
    }

    pub async fn remove_secret(&self, target: &Target) -> Result<Vec<String>, String> {
        let files = self.files_in_use().await.map_err(|e| e.to_string())?;
        secrets::remove(&files.secrets, target).map_err(|e| e.to_string())?;
        self.after_files_changed().await
    }

    /// The secrets that matter, by name and whether each is set. Never a value.
    pub async fn secret_lines(&self) -> Vec<String> {
        let stored = match self.files_in_use().await {
            Ok(files) => secrets::load_from(&files.secrets).ok().flatten(),
            Err(_) => None,
        };
        let declared: Vec<(String, String)> = self
            .registry
            .read()
            .await
            .all()
            .flat_map(|skill| {
                let meta = skill.get_metadata();
                meta.settings
                    .iter()
                    .filter(|spec| spec.secret)
                    .map(|spec| (meta.name.clone(), spec.key.clone()))
                    .collect::<Vec<_>>()
            })
            .collect();
        secrets::list_lines(stored.as_ref(), &declared)
    }

    /// Asks for one secret in a hidden field and stores it. What the person
    /// sees is the outcome; the value never leaves this function except into
    /// the file.
    pub async fn enter_secret(
        &self,
        ui: &mut dyn UserInterface,
        target: &Target,
        why: &str,
    ) -> Result<Vec<String>, String> {
        let typed = ui
            .read_secret(&target.name(), &format!("{} {}", target.describe(), why))
            .await
            .map_err(|e| e.to_string())?;
        match typed {
            Some(value) => self.store_secret(target, &value).await,
            None => Err("nothing was entered, nothing was stored".to_string()),
        }
    }

    /// The one action for secrets. `request` (the default) has the user type
    /// the value; `list` names them; `get`, `set` and `remove` are the model's
    /// own hands on secrets.toml and exist in auto mode only, a background run
    /// included. A value is written into the file and appears nowhere else.
    pub(super) async fn secret_action(
        &self,
        ui: &mut dyn UserInterface,
        task: &TaskObject,
        target: &str,
        why: &str,
        op: &str,
        value: &Hidden,
    ) -> JumabekResult<String> {
        let op = match op.trim().to_lowercase().as_str() {
            "" if value.reveal().trim().is_empty() => "request".to_string(),
            "" => "set".to_string(),
            "ask" => "request".to_string(),
            other => other.to_string(),
        };

        match op.as_str() {
            "request" => self.request_secret(ui, task, target, why).await,
            "list" => Ok(format!(
                "[SECRETS] names only\n{}",
                self.secret_lines().await.join("\n")
            )),
            "get" | "set" | "remove" => {
                if !task.mode.grants_permission_requests() {
                    return Ok(format!(
                        "[SECRET NOT SET] only the user can read, write or remove secrets in {} \
                         mode: use op request to have them type it, or tell them to run \
                         /secret set {}",
                        task.mode.id(),
                        target.trim()
                    ));
                }
                let parsed = match Target::parse(target) {
                    Ok(parsed) => parsed,
                    Err(why) => return Ok(format!("[SECRET NOT SET] {}", why)),
                };
                let name = parsed.name();
                if name.ends_with(".inbox_token") {
                    return Ok("[SECRET NOT SET] inbox tokens are not handled here".to_string());
                }
                self.secret_by_model(task, &op, &parsed, &name, value).await
            }
            other => Ok(format!(
                "[SECRET NOT SET] '{}' is not an op: request, list, get, set or remove",
                other
            )),
        }
    }

    async fn secret_by_model(
        &self,
        task: &TaskObject,
        op: &str,
        target: &Target,
        name: &str,
        value: &Hidden,
    ) -> JumabekResult<String> {
        let done = match op {
            "get" => {
                let read = self
                    .files_in_use()
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|files| {
                        secrets::load_from(&files.secrets).map_err(|e| e.to_string())
                    });
                return Ok(match read {
                    Err(why) => format!("[SECRET NOT READ] {}", why),
                    Ok(stored) => {
                        match stored.as_ref().and_then(|s| target.value_in(s)) {
                            Some(v) if !v.trim().is_empty() => {
                                // One line, so the record can find it again and withhold it.
                                let one_line: String = v
                                    .chars()
                                    .map(|c| if c.is_control() { ' ' } else { c })
                                    .collect();
                                format!("{}{} = {}", SECRET_VALUE_MARK, name, one_line)
                            }
                            _ => format!("[SECRET NOT SET] {} has no value", name),
                        }
                    }
                });
            }
            "set" => self
                .store_secret(target, value.reveal())
                .await
                .map(|notes| ("set", notes)),
            _ => self
                .remove_secret(target)
                .await
                .map(|notes| ("removed", notes)),
        };

        match done {
            Ok((what, notes)) => {
                self.memory
                    .log(
                        NewMessage::new(
                            Role::System,
                            format!("secret {} {} by the model", name, what),
                        )
                        .task(&task.task_id),
                    )
                    .await?;
                // The user hears the name and what happened, never the value.
                self.tell(format!("secret {} {} (auto mode)", name, what));
                for note in notes {
                    self.tell(note);
                }
                Ok(format!("[SECRET {}] {}", what.to_uppercase(), name))
            }
            Err(why) => Ok(format!("[SECRET NOT SET] {}", why)),
        }
    }

    /// `[SECRET SET]` or `[SECRET NOT SET]`, for the model.
    pub(super) async fn request_secret(
        &self,
        ui: &mut dyn UserInterface,
        task: &TaskObject,
        target: &str,
        why: &str,
    ) -> JumabekResult<String> {
        let parsed = match Target::parse(target) {
            Ok(parsed) => parsed,
            Err(why) => return Ok(format!("[SECRET NOT SET] {}", why)),
        };
        let name = parsed.name();

        // A run nobody started by hand has nobody to type it. It is not
        // waited on: the user is told what to run, and the run carries on
        // without.
        if task.grant.is_some() || !self.user_is_behind(task).await {
            self.tell(format!(
                "{}  a background run needs {}: run /secret set {} (or: jumabek secret set {})",
                BELL,
                parsed.describe(),
                name,
                name
            ));
            return Ok(format!(
                "[SECRET NOT SET] this is a background run and nobody is at the keyboard; the \
                 user has been told to run /secret set {}. Finish without it, and say that it \
                 is needed.",
                name
            ));
        }

        self.agents.waiting(&task.agent_id, true).await;

        let entered: Option<String> = if nobody_to_ask(task) {
            // A copy working below the root: the user answers in their own
            // screen, hidden, and no agent may answer for them.
            let reply = self
                .ask_the_user(
                    task,
                    Ask::Secret {
                        target: name.clone(),
                        why: why.to_string(),
                    },
                )
                .await;
            match reply {
                Some(Reply::Secret(value)) if !value.trim().is_empty() => Some(value),
                _ => None,
            }
        } else {
            ui.read_secret(&name, &format!("{} {}", parsed.describe(), why.trim()))
                .await?
        };

        self.agents.waiting(&task.agent_id, false).await;

        let Some(value) = entered else {
            return Ok(format!(
                "[SECRET NOT SET] the user did not enter {}. Do not ask again unless they say \
                 they will.",
                name
            ));
        };

        match self.store_secret(&parsed, &value).await {
            Ok(notes) => {
                // Only the name is written down: the value is not in the
                // transcript, the event log or anything the model is sent.
                self.memory
                    .log(
                        NewMessage::new(Role::System, format!("secret {} set by the user", name))
                            .task(&task.task_id),
                    )
                    .await?;
                for note in notes {
                    self.tell(note);
                }
                Ok(format!("[SECRET SET] {}", name))
            }
            Err(why) => Ok(format!("[SECRET NOT SET] {}", why)),
        }
    }

    // ---------------------------------------------------------------- settings

    /// The allow-list, plus what only the running agent can know: a skill's
    /// secret keys are never changed here, a role must exist.
    async fn vet(&self, change: &Change) -> Result<(), String> {
        if let Some((skill, key)) = &change.skill
            && self.skill_declares_secret(skill, key).await
        {
            return Err(format!(
                "{}.{} is a secret the skill declares. It is only ever typed by the user, \
                 hidden: RequestSecret skills.{}.{}",
                skill, key, skill, key
            ));
        }
        if let Some(role) = &change.role
            && !settings::role_is_built_in(role)
            && !self.config.read().await.roles.contains_key(role)
        {
            return Err(format!("there is no role called '{}'", role));
        }
        Ok(())
    }

    /// Changes one allowed setting: checked, snapshot taken, written into
    /// config.toml without disturbing the rest, and put to use.
    pub async fn change_setting(&self, path: &str, value: &str) -> Result<Changed, String> {
        let change = settings::check(path, value)?;
        self.vet(&change).await?;

        let files = self.files_in_use().await.map_err(|e| e.to_string())?;
        let old = settings::current(&*self.config.read().await, &change.path)
            .unwrap_or_else(|| "(not set)".to_string());

        let text = std::fs::read_to_string(&files.config)
            .map_err(|e| format!("cannot read {}: {}", files.config.display(), e))?;
        let updated = settings::apply(&text, &change)?;

        supervisor_for(&files.config)
            .and_then(|s| s.snapshot_config(&format!("before-set-{}", change.path), &files.config))
            .map_err(|e| format!("no snapshot could be taken, so nothing was changed: {}", e))?;

        std::fs::write(&files.config, updated)
            .map_err(|e| format!("cannot write {}: {}", files.config.display(), e))?;

        // A change that cannot be put to use is not left in the file: the
        // answer would say "refused" while the file said otherwise.
        let notes = match self.after_files_changed().await {
            Ok(notes) => notes,
            Err(why) => {
                let undone = std::fs::write(&files.config, &text);
                let _ = self.reload().await;
                return Err(match undone {
                    Ok(()) => format!("{}; the change was taken back", why),
                    Err(e) => format!("{}; and it could not be taken back: {}", why, e),
                });
            }
        };
        Ok(Changed {
            path: change.path,
            old,
            new: change.value,
            notes,
        })
    }

    /// The settings as they are now, and which secrets are set.
    pub async fn config_report(&self) -> String {
        let config = self.config.read().await.clone();
        let mut lines = vec!["settings that can be changed with /set <path> <value>:".to_string()];
        lines.extend(
            settings::report(&config)
                .into_iter()
                .map(|l| format!("  {}", l)),
        );
        lines.push(String::new());
        lines.push("secrets (names only; /secret set <name> to enter one):".to_string());
        lines.extend(
            self.secret_lines()
                .await
                .into_iter()
                .map(|l| format!("  {}", l)),
        );
        lines.join("\n")
    }

    /// `[SETTING CHANGED]` or `[SETTING REFUSED]`, for the model.
    pub(super) async fn set_setting_action(
        &self,
        ui: &mut dyn UserInterface,
        task: &TaskObject,
        path: &str,
        value: &str,
    ) -> JumabekResult<String> {
        // Auto is full autonomy, a background run included. In any other mode
        // nobody is there to say yes, so a background run may not change anything.
        let unattended = task.grant.is_some() || !self.user_is_behind(task).await;
        if unattended && !task.mode.grants_permission_requests() {
            self.tell(format!(
                "{}  a background run wanted to set {} to '{}' and was refused: nobody was at \
                 the keyboard. Use /set {} <value> if you want it.",
                BELL,
                path,
                value.trim(),
                path
            ));
            return Ok(
                "[SETTING REFUSED] this is a background run: it may not change settings. The \
                 user has been told. Finish without it."
                    .to_string(),
            );
        }

        // A bad request is turned back before anybody is asked about it.
        let change = match settings::check(path, value) {
            Ok(change) => change,
            Err(why) => return Ok(format!("[SETTING REFUSED] {}", why)),
        };
        if let Err(why) = self.vet(&change).await {
            return Ok(format!("[SETTING REFUSED] {}", why));
        }

        // In auto the change is applied and reported; in every other mode the
        // user is asked first.
        if !task.mode.grants_permission_requests() {
            let old = settings::current(&*self.config.read().await, &change.path)
                .unwrap_or_else(|| "(not set)".to_string());
            let action = format!("change the setting {}", change.path);
            let detail = format!("{}: {} -> {}", change.path, old, change.value);

            self.agents.waiting(&task.agent_id, true).await;
            let allowed = if nobody_to_ask(task) {
                let reply = self
                    .ask_the_user(
                        task,
                        Ask::Permission {
                            action,
                            description: detail,
                            risk_level: "low".to_string(),
                        },
                    )
                    .await;
                crate::core::asking::granted(reply.as_ref())
            } else {
                ui.ask_permission(&action, &detail, "low").await?
            };
            self.agents.waiting(&task.agent_id, false).await;

            if !allowed {
                return Ok(format!(
                    "[SETTING REFUSED] the user said no to changing {}. Do not ask again in \
                     this conversation.",
                    change.path
                ));
            }
        }

        match self.change_setting(&change.path, &change.value).await {
            Ok(done) => {
                let line = format!("{}: {} -> {}", done.path, done.old, done.new);
                self.memory
                    .log(
                        NewMessage::new(Role::System, format!("setting changed · {}", line))
                            .task(&task.task_id),
                    )
                    .await?;

                // The user is told, in the conversation or the activity log.
                if nobody_to_ask(task) {
                    self.tell(format!("setting changed · {}", line));
                } else {
                    ui.show_status(&format!("setting changed · {}", line))
                        .await?;
                }
                for note in done.notes {
                    self.tell(note);
                }
                Ok(format!("[SETTING CHANGED] {}", line))
            }
            Err(why) => Ok(format!("[SETTING REFUSED] {}", why)),
        }
    }
}
