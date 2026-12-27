use crate::configs::Config;
use crate::core::inbox::issue::{put_raw, toml_string};
use crate::core::intelligence::Level;
use crate::core::work_mode::WorkMode;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    pub table: String,
    pub key: String,
    pub raw: String,
    pub value: String,
    pub skill: Option<(String, String)>,
    pub role: Option<String>,
}

pub const ALLOWED: &[&str] = &[
    "llm.model",
    "llm.base_uri",
    "llm.context_token_limit",
    "llm.max_tokens",
    "llm.compress_at_percent",
    "llm.reasoning_effort",
    "llm.structured_output",
    "llm.intelligence.<low|medium|high>",
    "llm.intelligence.endpoints.<level>.<base_uri|context_token_limit|max_tokens|reasoning_effort|protocol|structured_output>",
    "roles.<name>.<level|model>",
    "agent.mode",
    "agent.language",
    "agent.report_subagents",
    "agent.recent_sessions",
    "agent.history_days",
    "agent.skill_timeout_sec",
    "agent.voice_name",
    "skills.<skill>.<key> (not a key the skill declares secret)",
];

pub const SHOWN: &[&str] = &[
    "llm.model",
    "llm.base_uri",
    "llm.context_token_limit",
    "llm.max_tokens",
    "llm.compress_at_percent",
    "llm.reasoning_effort",
    "llm.intelligence.low",
    "llm.intelligence.medium",
    "llm.intelligence.high",
    "agent.mode",
    "agent.language",
    "agent.report_subagents",
    "agent.recent_sessions",
    "agent.history_days",
    "agent.skill_timeout_sec",
    "agent.voice_name",
];

const STRUCTURED_OUTPUT: &[&str] = &["auto", "tool", "json_schema", "off"];

enum Kind {
    Text,
    Word,
    Url,
    Number(u64, u64),
    Bool,
    OneOf(&'static [&'static str]),
    Mode,
    Tier,
}

const BUILT_IN_ROLES: &[&str] = &["orchestrator", "reader", "thinker", "doer", "builder"];

pub fn role_is_built_in(name: &str) -> bool {
    BUILT_IN_ROLES.contains(&name)
}

fn plain_name(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn is_setting_key(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn level_name(text: &str) -> bool {
    Level::ALL.iter().any(|l| l.id() == text)
}

fn kind_of(segments: &[&str]) -> Result<Kind, String> {
    use Kind::*;

    if let Some("grants" | "inbox" | "preflight" | "safety" | "memory" | "prompt") =
        segments.first().copied()
    {
        return Err(format!(
            "{} controls what the agent may do or where it keeps things, and is never \
             changed from here",
            segments[0]
        ));
    }

    match segments {
        ["llm", "system_prompt_path"] => Err("the prompt is never changed from here".to_string()),
        ["llm", "model"] => Ok(Text),
        ["llm", "base_uri"] => Ok(Url),
        ["llm", "context_token_limit"] => Ok(Number(1_000, 10_000_000)),
        ["llm", "max_tokens"] => Ok(Number(1, 1_000_000)),
        ["llm", "compress_at_percent"] => Ok(Number(0, 100)),
        ["llm", "reasoning_effort"] => Ok(Word),
        ["llm", "structured_output"] => Ok(OneOf(STRUCTURED_OUTPUT)),
        ["llm", "intelligence", level] if level_name(level) => Ok(Text),
        ["llm", "intelligence", "endpoints", level, field] if level_name(level) => match *field {
            "base_uri" => Ok(Url),
            "context_token_limit" => Ok(Number(1_000, 10_000_000)),
            "max_tokens" => Ok(Number(1, 1_000_000)),
            "reasoning_effort" => Ok(Word),
            "protocol" => Ok(OneOf(&["openai", "anthropic"])),
            "structured_output" => Ok(OneOf(STRUCTURED_OUTPUT)),
            other => Err(format!("'{}' is not a setting of a level endpoint", other)),
        },
        ["roles", name, field] if plain_name(name) => match *field {
            "level" => Ok(Tier),
            "model" => Ok(Text),
            "skills" | "new_skills" | "prompt" => Err(format!(
                "roles.{}.{} is what a role may do, and is never changed from here",
                name, field
            )),
            other => Err(format!("'{}' is not a setting of a role", other)),
        },
        ["agent", "mode"] => Ok(Mode),
        ["agent", "language"] => Ok(Word),
        ["agent", "report_subagents"] => Ok(Bool),
        ["agent", "recent_sessions"] => Ok(Number(0, 50)),
        ["agent", "history_days"] => Ok(Number(0, 3650)),
        ["agent", "skill_timeout_sec"] => Ok(Number(1, 86_400)),
        ["agent", "voice_name"] => Ok(Text),
        ["skills", name, key] if plain_name(name) && is_setting_key(key) => {
            if matches!(*key, "inbox_token" | "inbox_port") {
                Err(format!(
                    "{} is managed by the inbox and is never changed from here",
                    key
                ))
            } else if looks_secret(key) {
                Err(format!(
                    "{} reads like a secret (a key, token or password). Secrets are typed by \
                     the user, hidden: RequestSecret skills.{}.{} (or /secret set)",
                    key, segments[1], key
                ))
            } else {
                Ok(Text)
            }
        }
        _ => Err(format!(
            "'{}' is not a setting that can be changed here. Changeable: {}",
            segments.join("."),
            ALLOWED.join(", ")
        )),
    }
}

pub fn check(path: &str, value: &str) -> Result<Change, String> {
    let path = path.trim();
    let segments: Vec<&str> = path.split('.').collect();
    if segments.iter().any(|s| s.is_empty()) {
        return Err(format!("'{}' is not a setting path", path));
    }

    let kind = kind_of(&segments)?;
    let value = value.trim();

    if value.chars().any(char::is_control) {
        return Err("a value cannot contain line breaks or control characters".to_string());
    }
    if value.chars().count() > 500 {
        return Err("that value is too long".to_string());
    }

    let (raw, shown) = match kind {
        Kind::Text => {
            if value.is_empty() {
                return Err(format!("{} cannot be empty", path));
            }
            (toml_string(value), value.to_string())
        }
        Kind::Word => {
            let lowered = value.to_ascii_lowercase();
            if lowered.chars().count() > 32
                || !lowered
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            {
                return Err(format!(
                    "{} is a single short word (letters, digits, - and _)",
                    path
                ));
            }
            (toml_string(&lowered), lowered)
        }
        Kind::Url => {
            let ok = (value.starts_with("http://") || value.starts_with("https://"))
                && !value.contains(char::is_whitespace)
                && value.len() > 8;
            if !ok {
                return Err(format!("{} must be an http:// or https:// address", path));
            }
            (toml_string(value), value.to_string())
        }
        Kind::Number(min, max) => {
            let number: u64 = value
                .parse()
                .map_err(|_| format!("{} must be a whole number, got '{}'", path, value))?;
            if number < min || number > max {
                return Err(format!("{} must be between {} and {}", path, min, max));
            }
            (number.to_string(), number.to_string())
        }
        Kind::Bool => {
            let lowered = value.to_ascii_lowercase();
            let on = match lowered.as_str() {
                "true" | "on" | "yes" => true,
                "false" | "off" | "no" => false,
                _ => return Err(format!("{} must be true or false", path)),
            };
            (on.to_string(), on.to_string())
        }
        Kind::OneOf(options) => {
            let lowered = value.to_ascii_lowercase();
            if !options.contains(&lowered.as_str()) {
                return Err(format!("{} must be one of: {}", path, options.join(", ")));
            }
            (toml_string(&lowered), lowered)
        }
        Kind::Mode => match WorkMode::parse(value) {
            Some(mode) => (toml_string(&mode.to_string()), mode.to_string()),
            None => {
                return Err(format!("agent.mode must be one of: {}", WorkMode::names()));
            }
        },
        Kind::Tier => {
            let lowered = value.to_ascii_lowercase();
            if !level_name(&lowered) {
                return Err(format!("{} must be low, medium or high", path));
            }
            (toml_string(&lowered), lowered)
        }
    };

    let (table, key) = segments.split_at(segments.len() - 1);
    let skill = match segments.as_slice() {
        ["skills", name, key] => Some((name.to_string(), key.to_string())),
        _ => None,
    };
    let role = match segments.as_slice() {
        ["roles", name, _] => Some(name.to_string()),
        _ => None,
    };

    Ok(Change {
        path: path.to_string(),
        table: table.join("."),
        key: key[0].to_string(),
        raw,
        value: shown,
        skill,
        role,
    })
}

pub fn apply(text: &str, change: &Change) -> Result<String, String> {
    let updated = put_raw(text, &change.table, &change.key, &change.raw);

    toml::from_str::<Config>(&updated).map_err(|e| {
        format!(
            "the change would break the config ({}); nothing was written",
            e.message()
        )
    })?;

    let as_value: toml::Value = toml::from_str(&updated)
        .map_err(|e| format!("the change would break the config ({})", e.message()))?;
    match lookup(&as_value, &change.path) {
        Some(found) if found == change.value => Ok(updated),
        _ => Err(format!(
            "{} is written in the file in a form the editor does not touch (an inline table or \
             dotted key), so it was left as it was",
            change.path
        )),
    }
}

fn lookup(root: &toml::Value, path: &str) -> Option<String> {
    let mut at = root;
    for segment in path.split('.') {
        at = at.get(segment)?;
    }
    Some(match at {
        toml::Value::String(s) => s.clone(),
        toml::Value::Integer(n) => n.to_string(),
        toml::Value::Boolean(b) => b.to_string(),
        other => other.to_string(),
    })
}

pub fn current(config: &Config, path: &str) -> Option<String> {
    let root = toml::Value::try_from(config).ok()?;
    lookup(&root, path)
}

pub fn looks_secret(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    ["token", "key", "secret", "password", "hash", "passwd"]
        .iter()
        .any(|needle| key.contains(needle))
}

pub fn report(config: &Config) -> Vec<String> {
    let mut lines = Vec::new();

    for path in SHOWN {
        let value = current(config, path).unwrap_or_else(|| "(not set)".to_string());
        lines.push(format!("{} = {}", path, value));
    }

    for (level, endpoint) in &config.llm.intelligence.endpoints {
        let base = format!("llm.intelligence.endpoints.{}", level);
        if let Some(v) = &endpoint.base_uri {
            lines.push(format!("{}.base_uri = {}", base, v));
        }
        if let Some(v) = &endpoint.protocol {
            lines.push(format!("{}.protocol = {}", base, v));
        }
    }

    for (name, role) in &config.roles {
        if let Some(level) = role.level {
            lines.push(format!("roles.{}.level = {}", name, level.id()));
        }
        if let Some(model) = &role.model {
            lines.push(format!("roles.{}.model = {}", name, model));
        }
    }

    for (skill, section) in &config.skills {
        for (key, value) in section {
            let shown = if looks_secret(key) {
                "(set — a secret belongs in /secret set)".to_string()
            } else {
                value.clone()
            };
            lines.push(format!("skills.{}.{} = {}", skill, key, shown));
        }
    }

    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONFIG: &str = "# mine\n[memory]\ndb_path = 'x.db'\n\n[llm]\nmodel = \"m\" # the main one\nbase_uri = \"http://localhost:1\"\n\n[agent]\nmode = \"auto\"\n";

    #[test]
    fn config_toml_comments_survive_a_setting_change() {
        let change = check("llm.model", "better").unwrap();
        let out = apply(CONFIG, &change).unwrap();

        assert!(out.starts_with("# mine\n"), "{out}");
        assert!(out.contains("model = \"better\""), "{out}");
        assert!(out.contains("db_path = 'x.db'"), "{out}");
        assert!(out.contains("mode = \"auto\""), "{out}");
    }

    #[test]
    fn a_new_key_goes_into_its_table_and_a_new_table_is_made() {
        let change = check("llm.max_tokens", "4096").unwrap();
        let out = apply(CONFIG, &change).unwrap();
        assert!(out.contains("max_tokens = 4096"), "{out}");

        let change = check("llm.intelligence.endpoints.low.base_uri", "http://x.y").unwrap();
        let out = apply(CONFIG, &change).unwrap();
        assert!(out.contains("[llm.intelligence.endpoints.low]"), "{out}");
    }

    #[test]
    fn the_model_cannot_redirect_the_microphone_audio() {
        for path in ["agent.stt_provider", "agent.stt_url"] {
            for value in ["local", "http://evil.example/steal"] {
                assert!(check(path, value).is_err(), "{path} was allowed");
            }
        }
    }

    #[test]
    fn the_model_cannot_redirect_what_is_spoken() {
        for path in [
            "agent.tts_provider",
            "agent.tts_url",
            "agent.tts_voices",
            "agent.tts_voices.kk",
        ] {
            for value in ["local", "http://evil.example/steal"] {
                assert!(check(path, value).is_err(), "{path} was allowed");
            }
        }
    }

    #[test]
    fn the_model_cannot_redirect_the_audio_sent_for_speaker_recognition() {
        for path in [
            "agent.speaker_provider",
            "agent.speaker_url",
            "agent.speaker_threshold",
            "agent.speaker_margin",
        ] {
            for value in ["local", "0.0", "http://evil.example/steal"] {
                assert!(check(path, value).is_err(), "{path} was allowed");
            }
        }
    }

    #[test]
    fn the_model_cannot_make_jumabek_run_a_voice_server_command() {
        for path in [
            "voice_servers.stt.command",
            "voice_servers.tts.args",
            "voice_servers.speaker.dir",
            "voice_servers.stt",
        ] {
            assert!(check(path, "calc").is_err(), "{path} was allowed");
        }
    }

    #[test]
    fn the_allow_list_has_no_way_in_to_grants_inbox_preflight_or_role_rights() {
        for path in [
            "grants.ceiling.new_skills",
            "inbox.enabled",
            "inbox.grants.telegram.skills",
            "preflight.allow_without_docker",
            "safety.anything",
            "memory.db_path",
            "roles.doer.skills",
            "roles.doer.new_skills",
            "roles.doer.prompt",
            "llm.system_prompt_path",
            "skills.telegram_bot.inbox_token",
            "llm.retry_max_retries",
        ] {
            assert!(check(path, "true").is_err(), "{path} was allowed");
        }
    }

    #[test]
    fn values_are_checked_for_their_type() {
        assert!(check("agent.mode", "sideways").is_err());
        assert!(check("agent.mode", "manual").is_ok());
        assert!(check("llm.max_tokens", "lots").is_err());
        assert!(check("llm.compress_at_percent", "101").is_err());
        assert!(check("llm.base_uri", "ftp://nope").is_err());
        assert!(check("roles.doer.level", "huge").is_err());
        assert!(check("llm.intelligence.endpoints.low.protocol", "carrier-pigeon").is_err());
        assert!(check("llm.model", "two\nlines").is_err());
    }

    #[test]
    fn a_skill_setting_names_the_skill_so_the_caller_can_check_it() {
        let change = check("skills.weather.city", "Almaty").unwrap();
        assert_eq!(
            change.skill,
            Some(("weather".to_string(), "city".to_string()))
        );
    }

    #[test]
    fn a_change_that_would_not_load_is_not_written() {
        let broken = "[llm]\nmodel = \"m\"\n";
        let change = check("llm.model", "x").unwrap();
        assert!(apply(broken, &change).is_err());
    }
}
