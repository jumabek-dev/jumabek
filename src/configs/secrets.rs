use serde::{Deserialize, Serialize};

use crate::configs::find_file;
use crate::core::intelligence::Level;
use crate::error::{JumabekError, JumabekResult};

pub const ENV_API_KEY: &str = "JUMABEK_API_KEY";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Secrets {
    #[serde(default)]
    pub llm: LlmSecrets,
    #[serde(default)]
    pub voice: Option<VoiceSecrets>,
    #[serde(default)]
    pub inbox: Option<InboxSecrets>,
    #[serde(default)]
    pub skills: std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct InboxSecrets {
    #[serde(default)]
    pub tokens: std::collections::BTreeMap<String, String>,
}

pub fn inbox_tokens() -> std::collections::BTreeMap<String, String> {
    load()
        .ok()
        .flatten()
        .and_then(|s| s.inbox)
        .map(|inbox| inbox.tokens)
        .unwrap_or_default()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LlmSecrets {
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub levels: std::collections::BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceSecrets {
    pub groq_api_key: String,
}

pub fn load() -> JumabekResult<Option<Secrets>> {
    let Ok(path) = find_file("secrets.toml") else {
        return Ok(None);
    };

    load_from(&path)
}

/// The secrets file at an exact path; `None` when there is no file there yet.
pub fn load_from(path: &std::path::Path) -> JumabekResult<Option<Secrets>> {
    if !path.is_file() {
        return Ok(None);
    }

    warn_if_world_readable(path);

    let text = std::fs::read_to_string(path)
        .map_err(|e| JumabekError::ConfigError(format!("cannot read {}: {}", path.display(), e)))?;

    let secrets: Secrets = toml::from_str(&text).map_err(|e| {
        JumabekError::ConfigError(format!("invalid secrets at {}: {}", path.display(), e))
    })?;

    Ok(Some(secrets))
}

/// A secret the user can type: which one, never its value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// `[llm] api_key`
    Llm,
    /// `[llm.levels] <level>`
    LlmLevel(Level),
    /// `[voice] groq_api_key`
    Voice,
    /// `[skills.<name>] <key>`
    Skill { name: String, key: String },
}

impl Target {
    /// `llm`, `llm.<level>`, `voice` or `skills.<name>.<key>`.
    pub fn parse(text: &str) -> Result<Target, String> {
        let text = text.trim();
        let parts: Vec<&str> = text.split('.').collect();

        match parts.as_slice() {
            ["llm"] => Ok(Target::Llm),
            ["llm", level] => Level::ALL
                .iter()
                .copied()
                .find(|l| l.id() == *level)
                .map(Target::LlmLevel)
                .ok_or_else(|| format!("'{}' is not a level: low, medium or high", level)),
            ["voice"] | ["voice", "groq"] => Ok(Target::Voice),
            ["skills", name, key] => {
                if !crate::core::workshop::is_valid_module_name(name) {
                    return Err(format!("'{}' is not a skill name", name));
                }
                if !is_key_name(key) {
                    return Err(format!(
                        "'{}' is not a setting name: lowercase letters, digits and underscores",
                        key
                    ));
                }
                Ok(Target::Skill {
                    name: name.to_string(),
                    key: key.to_string(),
                })
            }
            _ => Err(format!(
                "'{}' is not a secret I know: use llm, llm.<low|medium|high>, voice or \
                 skills.<skill>.<key>",
                text
            )),
        }
    }

    pub fn name(&self) -> String {
        match self {
            Target::Llm => "llm".to_string(),
            Target::LlmLevel(level) => format!("llm.{}", level.id()),
            Target::Voice => "voice".to_string(),
            Target::Skill { name, key } => format!("skills.{}.{}", name, key),
        }
    }

    /// What it is, in a sentence the person typing it can use.
    pub fn describe(&self) -> String {
        match self {
            Target::Llm => "the API key for the language model".to_string(),
            Target::LlmLevel(level) => {
                format!("the API key for the {} level model", level.id())
            }
            Target::Voice => "the Groq API key for voice".to_string(),
            Target::Skill { name, key } => format!("{} for the {} skill", key, name),
        }
    }

    /// The `[table]` and key it lives under in secrets.toml.
    fn place(&self) -> (String, String) {
        match self {
            Target::Llm => ("llm".to_string(), "api_key".to_string()),
            Target::LlmLevel(level) => ("llm.levels".to_string(), level.id().to_string()),
            Target::Voice => ("voice".to_string(), "groq_api_key".to_string()),
            Target::Skill { name, key } => (format!("skills.{}", name), key.clone()),
        }
    }

    pub fn is_set_in(&self, secrets: &Secrets) -> bool {
        self.value_in(secrets).is_some_and(|v| !v.trim().is_empty())
    }

    /// What the file holds for this target. Only ever handed to the one who
    /// is allowed to read it.
    pub fn value_in<'a>(&self, secrets: &'a Secrets) -> Option<&'a str> {
        match self {
            Target::Llm => secrets.llm.api_key.as_deref(),
            Target::LlmLevel(level) => secrets.llm.levels.get(level.id()).map(String::as_str),
            Target::Voice => secrets.voice.as_ref().map(|v| v.groq_api_key.as_str()),
            Target::Skill { name, key } => secrets
                .skills
                .get(name)
                .and_then(|s| s.get(key))
                .map(String::as_str),
        }
    }
}

fn is_key_name(key: &str) -> bool {
    !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && !key.starts_with(|c: char| c.is_ascii_digit())
}

/// Every secret that is set, by name. Never a value.
pub fn names_set(secrets: &Secrets) -> Vec<String> {
    let mut names = Vec::new();
    if Target::Llm.is_set_in(secrets) {
        names.push(Target::Llm.name());
    }
    for level in Level::ALL {
        if Target::LlmLevel(level).is_set_in(secrets) {
            names.push(Target::LlmLevel(level).name());
        }
    }
    if Target::Voice.is_set_in(secrets) {
        names.push(Target::Voice.name());
    }
    for (name, section) in &secrets.skills {
        for (key, value) in section {
            if !value.trim().is_empty() {
                names.push(format!("skills.{}.{}", name, key));
            }
        }
    }
    names
}

/// One line per secret worth showing: its name and whether it is set. Never a
/// value. `declared` is the (skill, key) pairs skills say they need as secrets.
pub fn list_lines(stored: Option<&Secrets>, declared: &[(String, String)]) -> Vec<String> {
    let empty = Secrets {
        llm: LlmSecrets::default(),
        voice: None,
        inbox: None,
        skills: Default::default(),
    };
    let stored = stored.unwrap_or(&empty);

    let mut names: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    names.insert(Target::Llm.name());
    names.insert(Target::Voice.name());
    for (skill, key) in declared {
        names.insert(format!("skills.{}.{}", skill, key));
    }
    names.extend(names_set(stored));

    names
        .into_iter()
        .filter(|name| !name.ends_with(".inbox_token"))
        .map(|name| {
            let set = Target::parse(&name).is_ok_and(|t| t.is_set_in(stored));
            let from_env = !set
                && ((name == "llm" && env_is_set(ENV_API_KEY))
                    || (name == "voice" && env_is_set("JUMABEK_GROQ_API_KEY")));
            let state = if set {
                "set"
            } else if from_env {
                "set (from the environment)"
            } else {
                "not set"
            };
            format!("{:<44} {}", name, state)
        })
        .collect()
}

fn env_is_set(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| !v.trim().is_empty())
}

/// Writes one secret into the file at `path`, creating it (readable by its
/// owner only, where the platform has such a thing) if it is not there yet.
/// Everything else in the file stays as it was.
pub fn write(path: &std::path::Path, target: &Target, value: &str) -> JumabekResult<()> {
    let value = value.trim();
    if value.is_empty() {
        return Err(JumabekError::ConfigError("nothing was typed".to_string()));
    }
    if value.chars().any(char::is_control) {
        return Err(JumabekError::ConfigError(
            "a secret cannot contain line breaks or control characters".to_string(),
        ));
    }

    let (table, key) = target.place();
    edit(path, |text| {
        crate::core::inbox::issue::put_entry(text, &table, &key, value)
    })
}

/// Takes one secret out of the file. Not being there is not an error.
pub fn remove(path: &std::path::Path, target: &Target) -> JumabekResult<()> {
    if !path.is_file() {
        return Ok(());
    }
    let (table, key) = target.place();
    edit(path, |text| {
        crate::core::inbox::issue::remove_entry(text, &table, &key)
    })
}

fn edit(path: &std::path::Path, change: impl FnOnce(&str) -> String) -> JumabekResult<()> {
    // A file that is there but cannot be read is not an empty one: writing
    // over it would destroy what it holds.
    let existing = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => {
            return Err(JumabekError::ConfigError(format!(
                "cannot read {}: {}; nothing was written",
                path.display(),
                e
            )));
        }
    };
    let updated = change(&existing);

    // Never leave a file the next load could not read.
    toml::from_str::<Secrets>(&updated).map_err(|e| {
        JumabekError::ConfigError(format!(
            "secrets.toml would no longer parse after this change ({}); nothing was written",
            e.message()
        ))
    })?;

    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }

    write_private(path, &updated)
        .map_err(|e| JumabekError::ConfigError(format!("cannot write {}: {}", path.display(), e)))
}

#[cfg(unix)]
fn write_private(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(text.as_bytes())?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
fn write_private(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    std::fs::write(path, text)
}

pub fn groq_api_key() -> JumabekResult<Option<String>> {
    if let Ok(key) = std::env::var("JUMABEK_GROQ_API_KEY") {
        let key = key.trim().to_string();
        if !key.is_empty() {
            return Ok(Some(key));
        }
    }

    Ok(load()?
        .and_then(|s| s.voice)
        .map(|v| v.groq_api_key.trim().to_string())
        .filter(|k| !k.is_empty()))
}

pub fn resolve_api_key_from(stored: Option<&Secrets>) -> String {
    if let Ok(key) = std::env::var(ENV_API_KEY) {
        let key = key.trim().to_string();
        if !key.is_empty() {
            return key;
        }
    }

    stored
        .and_then(|secrets| secrets.llm.api_key.clone())
        .map(|key| key.trim().to_string())
        .unwrap_or_default()
}

pub fn resolve_api_key_for_from(stored: Option<&Secrets>, level: Level) -> String {
    let env_var = format!("JUMABEK_API_KEY_{}", level.id().to_ascii_uppercase());
    if let Ok(key) = std::env::var(&env_var) {
        let key = key.trim().to_string();
        if !key.is_empty() {
            return key;
        }
    }

    let per_level = stored
        .and_then(|secrets| secrets.llm.levels.get(level.id()).cloned())
        .map(|key| key.trim().to_string())
        .filter(|key| !key.is_empty());

    match per_level {
        Some(key) => key,
        None => resolve_api_key_from(stored),
    }
}

#[cfg(unix)]
fn warn_if_world_readable(path: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;

    if let Ok(meta) = std::fs::metadata(path) {
        let mode = meta.permissions().mode();
        if mode & 0o077 != 0 {
            eprintln!(
                "[configs] warning: {} is readable by other users (mode {:o}); run: chmod 600 {}",
                path.display(),
                mode & 0o777,
                path.display()
            );
        }
    }
}

#[cfg(not(unix))]
fn warn_if_world_readable(_path: &std::path::Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Secrets {
        toml::from_str(text).expect("secrets should parse")
    }

    #[test]
    fn a_secrets_file_that_cannot_be_read_is_never_written_over() {
        let dir = std::env::temp_dir().join(format!("jumabek-unreadable-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("secrets.toml");
        let bytes = [0xff, 0xfe, 0x00, 0x9f];
        std::fs::write(&path, bytes).unwrap();

        let wrote = write(&path, &Target::Llm, "sk-new");
        let removed = remove(&path, &Target::Llm);

        assert!(wrote.is_err() && removed.is_err());
        assert_eq!(std::fs::read(&path).unwrap(), bytes, "the file was changed");
    }

    #[test]
    fn a_secrets_file_without_a_key_is_a_statement_not_a_syntax_error() {
        assert_eq!(parse("[llm]\n").llm.api_key, None);
        assert_eq!(parse("[inbox.tokens]\n").llm.api_key, None);
        assert_eq!(parse("").llm.api_key, None);
    }

    #[test]
    fn a_key_that_is_there_is_still_read() {
        assert_eq!(
            parse("[llm]\napi_key = \"sk-abc\"\n")
                .llm
                .api_key
                .as_deref(),
            Some("sk-abc")
        );
    }

    #[test]
    fn inbox_tokens_survive_a_file_with_no_llm_section() {
        let secrets = parse("[inbox.tokens]\ntelegram = \"0123456789012345678901234\"\n");
        assert!(secrets.inbox.unwrap().tokens.contains_key("telegram"));
    }

    #[test]
    fn a_level_key_is_read_from_its_own_table() {
        let secrets = parse("[llm.levels]\nmedium = \"ollama-cloud-key\"\n");
        assert_eq!(
            secrets.llm.levels.get("medium").map(String::as_str),
            Some("ollama-cloud-key")
        );
        assert!(!secrets.llm.levels.contains_key("low"));
    }
}
