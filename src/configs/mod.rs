pub mod secrets;
pub mod settings;

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::core::intelligence::Level;
use crate::core::task::InterfaceMode;
use crate::error::{JumabekError, JumabekResult};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub memory: MemorySection,
    pub llm: LlmSection,
    pub agent: AgentSection,
    #[serde(default)]
    pub preflight: PreflightSection,
    #[serde(default)]
    pub knowledge: KnowledgeSection,
    #[serde(default)]
    pub inbox: InboxSection,
    #[serde(default)]
    pub skills: std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>,
    #[serde(default)]
    pub roles: std::collections::BTreeMap<String, RoleSection>,
    #[serde(default)]
    pub grants: GrantsSection,
    #[serde(default)]
    pub voice_servers: VoiceServersSection,

    #[serde(skip)]
    pub system_prompt: String,
    #[serde(skip)]
    pub system_prompt_file: PathBuf,
    #[serde(skip)]
    pub api_key: String,
    #[serde(skip)]
    pub level_api_keys: std::collections::BTreeMap<String, String>,
    #[serde(skip)]
    pub files: Option<ConfigFiles>,
    #[serde(skip)]
    pub voice_servers_notice: Option<String>,
}

#[derive(Default, Deserialize)]
struct HomeOnly {
    #[serde(default)]
    voice_servers: VoiceServersSection,
}

fn home_voice_servers(
    active: &Path,
    own: VoiceServersSection,
    home: Option<&Path>,
) -> (VoiceServersSection, Option<String>) {
    let same = |a: &Path, b: &Path| match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    };
    if home.is_some_and(|home| same(active, home)) {
        return (own, None);
    }

    let shown = home.map_or_else(
        || "the JumaBek home directory".to_string(),
        |path| path.display().to_string(),
    );
    let mut notice = (own != VoiceServersSection::default()).then(|| {
        format!(
            "[voice_servers] in {} is ignored: it is read only from {}",
            active.display(),
            shown
        )
    });

    let text = home.and_then(|path| std::fs::read_to_string(path).ok());
    let section = match text.as_deref().map(toml::from_str::<HomeOnly>) {
        Some(Ok(read)) => read.voice_servers,
        Some(Err(e)) => {
            notice
                .get_or_insert_with(|| format!("[voice_servers] cannot be read from {shown}: {e}"));
            VoiceServersSection::default()
        }
        None => VoiceServersSection::default(),
    };

    (section, notice)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigFiles {
    pub config: PathBuf,
    pub secrets: PathBuf,
}

impl ConfigFiles {
    pub fn locate() -> JumabekResult<ConfigFiles> {
        let config = find_file("config.toml")?;
        let secrets =
            find_file("secrets.toml").unwrap_or_else(|_| config.with_file_name("secrets.toml"));
        Ok(ConfigFiles { config, secrets })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceServersSection {
    #[serde(default)]
    pub stt: Option<VoiceServer>,
    #[serde(default)]
    pub tts: Option<VoiceServer>,
    #[serde(default)]
    pub speaker: Option<VoiceServer>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceServer {
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub dir: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RoleSection {
    #[serde(default)]
    pub prompt: String,
    #[serde(default)]
    pub skills: Vec<String>,
    #[serde(default)]
    pub new_skills: bool,
    #[serde(default)]
    pub level: Option<Level>,
    #[serde(default)]
    pub model: Option<String>,
}

impl RoleSection {
    pub fn grant(&self) -> crate::core::task::Grant {
        crate::core::task::Grant {
            skills: self.skills.clone(),
            new_skills: self.new_skills,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GrantsSection {
    #[serde(default = "default_ceiling")]
    pub ceiling: crate::core::task::Grant,
}

impl Default for GrantsSection {
    fn default() -> Self {
        GrantsSection {
            ceiling: default_ceiling(),
        }
    }
}

fn default_ceiling() -> crate::core::task::Grant {
    crate::core::task::Grant {
        skills: vec!["*".to_string()],
        new_skills: false,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemorySection {
    #[serde(default = "default_db_path")]
    pub db_path: String,
    #[serde(default = "default_true")]
    pub retrieval: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlmSection {
    pub model: String,
    pub base_uri: String,
    #[serde(default = "default_prompt_path")]
    pub system_prompt_path: String,
    #[serde(default = "default_context_limit")]
    pub context_token_limit: u32,
    #[serde(default = "default_compress_at_percent")]
    pub compress_at_percent: u32,
    #[serde(default = "default_retry_max_retries")]
    pub retry_max_retries: u32,
    #[serde(default = "default_retry_initial_delay_ms")]
    pub retry_initial_delay_ms: u64,
    #[serde(default = "default_request_timeout")]
    pub request_timeout_sec: u64,
    #[serde(default)]
    pub reasoning_effort: String,
    #[serde(default)]
    pub protocol: String,
    #[serde(default)]
    pub structured_output: crate::core::llm::StructuredOutput,
    #[serde(default = "default_max_tokens")]
    pub max_tokens: u32,
    #[serde(default)]
    pub intelligence: IntelligenceSection,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IntelligenceSection {
    #[serde(default)]
    pub low: String,
    #[serde(default)]
    pub medium: String,
    #[serde(default)]
    pub high: String,
    #[serde(default)]
    pub default: String,
    #[serde(default)]
    pub endpoints: std::collections::BTreeMap<String, LevelEndpoint>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LevelEndpoint {
    #[serde(default)]
    pub base_uri: Option<String>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    pub structured_output: Option<crate::core::llm::StructuredOutput>,
    #[serde(default)]
    pub context_token_limit: Option<u32>,
    #[serde(default)]
    pub protocol: Option<String>,
    #[serde(default)]
    pub max_tokens: Option<u32>,
}

impl IntelligenceSection {
    pub fn enabled(&self) -> bool {
        Level::ALL
            .iter()
            .all(|level| !self.model(*level).is_empty())
    }

    pub fn model(&self, level: Level) -> &str {
        match level {
            Level::Low => self.low.trim(),
            Level::Medium => self.medium.trim(),
            Level::High => self.high.trim(),
        }
    }

    pub fn endpoint(&self, level: Level) -> Option<&LevelEndpoint> {
        self.endpoints.get(level.id())
    }

    pub fn problems(&self) -> Vec<String> {
        let named: Vec<Level> = Level::ALL
            .iter()
            .copied()
            .filter(|level| !self.model(*level).is_empty())
            .collect();

        if named.is_empty() {
            return Vec::new();
        }

        let mut problems = Vec::new();

        for level in Level::ALL {
            if self.model(level).is_empty() {
                problems.push(format!(
                    "[llm.intelligence] names some levels but not '{}', so roles on that level use [llm].model",
                    level
                ));
            }
        }

        problems
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentSection {
    #[serde(default)]
    pub mode: crate::core::work_mode::WorkMode,
    #[serde(default = "default_max_fix_iterations")]
    pub max_fix_iterations: u32,
    #[serde(default = "default_interface")]
    pub interface: String,
    #[serde(default = "default_skill_timeout")]
    pub skill_timeout_sec: u64,
    #[serde(default)]
    pub voice_name: Option<String>,
    #[serde(default = "default_stt_provider")]
    pub stt_provider: String,
    #[serde(default)]
    pub stt_url: Option<String>,
    #[serde(default = "default_tts_provider")]
    pub tts_provider: String,
    #[serde(default)]
    pub tts_url: Option<String>,
    #[serde(default)]
    pub tts_voices: std::collections::BTreeMap<String, String>,
    #[serde(default = "default_speaker_provider")]
    pub speaker_provider: String,
    #[serde(default)]
    pub speaker_url: Option<String>,
    #[serde(default)]
    pub speaker_threshold: Option<f32>,
    #[serde(default)]
    pub speaker_margin: Option<f32>,
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default = "default_recent_sessions")]
    pub recent_sessions: u32,
    #[serde(default = "default_history_days")]
    pub history_days: u32,
    /// When a sub-agent of the root finishes while the root is idle, the root
    /// takes a short turn of its own to tell the user the outcome.
    #[serde(default = "default_true")]
    pub report_subagents: bool,
}

fn default_stt_provider() -> String {
    "groq".to_string()
}

fn default_speaker_provider() -> String {
    "off".to_string()
}

fn default_tts_provider() -> String {
    "system".to_string()
}

fn default_history_days() -> u32 {
    30
}

fn default_recent_sessions() -> u32 {
    5
}

fn default_compress_at_percent() -> u32 {
    70
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InboxSection {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_inbox_port")]
    pub port: u16,
    #[serde(default = "default_inbox_timeout")]
    pub ask_timeout_sec: u64,
    #[serde(default)]
    pub grants: std::collections::BTreeMap<String, crate::core::task::Grant>,
}

impl Default for InboxSection {
    fn default() -> Self {
        InboxSection {
            enabled: false,
            port: default_inbox_port(),
            ask_timeout_sec: default_inbox_timeout(),
            grants: std::collections::BTreeMap::new(),
        }
    }
}

fn default_inbox_port() -> u16 {
    20129
}

fn default_inbox_timeout() -> u64 {
    300
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreflightSection {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_image")]
    pub image: String,
    #[serde(default)]
    pub images: std::collections::BTreeMap<String, String>,
    #[serde(default = "default_build_cpu")]
    pub build_cpu: String,
    #[serde(default = "default_build_memory")]
    pub build_memory: String,
    #[serde(default = "default_run_cpu")]
    pub run_cpu: String,
    #[serde(default = "default_run_memory")]
    pub run_memory: String,
    #[serde(default = "default_build_timeout")]
    pub build_timeout_sec: u64,
    #[serde(default)]
    pub allow_without_docker: bool,
}

impl Default for PreflightSection {
    fn default() -> Self {
        PreflightSection {
            enabled: true,
            image: default_image(),
            images: std::collections::BTreeMap::new(),
            build_cpu: default_build_cpu(),
            build_memory: default_build_memory(),
            run_cpu: default_run_cpu(),
            run_memory: default_run_memory(),
            build_timeout_sec: default_build_timeout(),
            allow_without_docker: false,
        }
    }
}

impl PreflightSection {
    pub fn image_for(&self, language: crate::core::languages::Language) -> &str {
        if let Some(named) = self.images.get(language.id()) {
            return named;
        }
        if language.needs_sdk() {
            return &self.image;
        }
        language.default_image()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KnowledgeSection {
    #[serde(default = "default_kb_max_depth")]
    pub max_depth: usize,
    #[serde(default = "default_kb_max_parents")]
    pub max_parents: usize,
    #[serde(default = "default_kb_max_scopes_per_entry")]
    pub max_scopes_per_entry: usize,
    #[serde(default = "default_true")]
    pub suggest: bool,
}

impl Default for KnowledgeSection {
    fn default() -> Self {
        KnowledgeSection {
            max_depth: default_kb_max_depth(),
            max_parents: default_kb_max_parents(),
            max_scopes_per_entry: default_kb_max_scopes_per_entry(),
            suggest: true,
        }
    }
}

fn default_kb_max_depth() -> usize {
    5
}
fn default_kb_max_parents() -> usize {
    3
}
fn default_kb_max_scopes_per_entry() -> usize {
    4
}

fn default_true() -> bool {
    true
}
fn default_image() -> String {
    "rust:1-slim".to_string()
}
fn default_build_cpu() -> String {
    "2".to_string()
}
fn default_build_memory() -> String {
    "2g".to_string()
}
fn default_run_cpu() -> String {
    "0.5".to_string()
}
fn default_run_memory() -> String {
    "256m".to_string()
}
fn default_build_timeout() -> u64 {
    600
}

fn default_db_path() -> String {
    "~/.jumabek/jumabek.db".to_string()
}
fn default_prompt_path() -> String {
    "./prompt.md".to_string()
}
fn default_context_limit() -> u32 {
    128_000
}
fn default_retry_max_retries() -> u32 {
    3
}
fn default_request_timeout() -> u64 {
    180
}
fn default_max_tokens() -> u32 {
    8192
}
fn default_retry_initial_delay_ms() -> u64 {
    1000
}
fn default_max_fix_iterations() -> u32 {
    5
}
fn default_interface() -> String {
    "tui".to_string()
}
fn default_skill_timeout() -> u64 {
    360
}
fn default_language() -> String {
    "ru".to_string()
}

pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

pub fn jumabek_dir() -> Option<PathBuf> {
    home_dir().map(|home| home.join(".jumabek"))
}

pub fn expand_tilde(raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\"))
        && let Some(home) = home_dir()
    {
        return home.join(rest);
    }
    PathBuf::from(raw)
}

pub fn find_file(filename: &str) -> JumabekResult<PathBuf> {
    let mut checked = Vec::new();

    for dir in [Some(PathBuf::from(".")), jumabek_dir()]
        .into_iter()
        .flatten()
    {
        let path = dir.join(filename);
        if path.exists() {
            return Ok(path);
        }
        checked.push(path.display().to_string());
    }

    Err(JumabekError::ConfigError(format!(
        "{} not found. Checked: {}",
        filename,
        checked.join(", ")
    )))
}

impl Config {
    pub fn load() -> JumabekResult<(Self, PathBuf)> {
        Self::load_from(&ConfigFiles::locate()?)
    }

    pub fn load_from(files: &ConfigFiles) -> JumabekResult<(Self, PathBuf)> {
        let home = jumabek_dir().map(|home| home.join("config.toml"));
        Self::load_with_home(files, home.as_deref())
    }

    pub fn load_with_home(
        files: &ConfigFiles,
        home: Option<&Path>,
    ) -> JumabekResult<(Self, PathBuf)> {
        let path = files.config.clone();

        let text = std::fs::read_to_string(&path).map_err(|e| {
            JumabekError::ConfigError(format!("cannot read {}: {}", path.display(), e))
        })?;

        let mut config: Config = toml::from_str(&text).map_err(|e| {
            JumabekError::ConfigError(format!("invalid config at {}: {}", path.display(), e))
        })?;

        let base = path.parent().unwrap_or(Path::new("."));
        config.system_prompt_file = resolve_prompt_path(base, &config.llm.system_prompt_path);
        config.system_prompt = load_system_prompt(&config.system_prompt_file)?;
        let stored = secrets::load_from(&files.secrets)?;
        config.api_key = secrets::resolve_api_key_from(stored.as_ref());

        for level in Level::ALL {
            let key = secrets::resolve_api_key_for_from(stored.as_ref(), level);
            if !key.is_empty() {
                config.level_api_keys.insert(level.id().to_string(), key);
            }
        }

        config.files = Some(files.clone());
        let own = std::mem::take(&mut config.voice_servers);
        (config.voice_servers, config.voice_servers_notice) = home_voice_servers(&path, own, home);
        Ok((config, path))
    }

    pub fn api_key_for(&self, level: Level) -> &str {
        self.level_api_keys
            .get(level.id())
            .map(String::as_str)
            .unwrap_or(&self.api_key)
    }

    pub fn settings_for_skill(&self, name: &str) -> std::collections::BTreeMap<String, String> {
        let mut merged = self.skills.get(name).cloned().unwrap_or_default();

        let stored = match &self.files {
            Some(files) => secrets::load_from(&files.secrets),
            None => secrets::load(),
        };

        if let Ok(Some(secrets)) = stored
            && let Some(section) = secrets.skills.get(name)
        {
            for (key, value) in section {
                merged.insert(key.clone(), value.clone());
            }
        }

        merged
    }

    pub fn db_path(&self) -> PathBuf {
        expand_tilde(&self.memory.db_path)
    }

    pub fn interface_mode(&self) -> JumabekResult<InterfaceMode> {
        match self.agent.interface.to_lowercase().as_str() {
            "cli" => Ok(InterfaceMode::Cli),
            "tui" => Ok(InterfaceMode::Tui),
            "voice" => Ok(InterfaceMode::Voice),
            other => Err(JumabekError::ConfigError(format!(
                "unknown interface '{}', expected 'tui', 'cli' or 'voice'",
                other
            ))),
        }
    }
}

fn resolve_prompt_path(base: &Path, raw: &str) -> PathBuf {
    let candidate = expand_tilde(raw);
    if candidate.is_absolute() {
        candidate
    } else {
        base.join(candidate)
    }
}

fn load_system_prompt(path: &Path) -> JumabekResult<String> {
    let text = std::fs::read_to_string(path).map_err(|e| {
        JumabekError::ConfigError(format!(
            "cannot read system prompt at {}: {}",
            path.display(),
            e
        ))
    })?;

    if text.trim().is_empty() {
        return Err(JumabekError::ConfigError(format!(
            "system prompt at {} is empty",
            path.display()
        )));
    }

    Ok(text)
}

#[cfg(test)]
mod agent_section_tests {
    use super::*;
    use crate::core::work_mode::WorkMode;

    const OLD_FILE: &str = r#"
[memory]
db_path = "x.db"

[llm]
model = "m"
base_uri = "http://localhost:1"

[agent]
max_iterations = 10
group_iteration_budget = 40
discussion_turns = 6
max_fix_iterations = 3
"#;

    #[test]
    fn a_config_that_still_has_the_removed_limits_loads() {
        let config: Config = toml::from_str(OLD_FILE).expect("an old config was refused");

        assert_eq!(config.agent.max_fix_iterations, 3);
    }

    #[test]
    fn a_config_that_says_nothing_about_the_mode_works_manually() {
        let config: Config = toml::from_str(OLD_FILE).unwrap();

        assert_eq!(config.agent.mode, WorkMode::Manual);
    }

    #[test]
    fn the_mode_is_read_from_the_agent_section() {
        let text = OLD_FILE.replace("max_fix_iterations = 3", "mode = \"plan\"");
        let config: Config = toml::from_str(&text).unwrap();

        assert_eq!(config.agent.mode, WorkMode::Plan);
    }

    #[test]
    fn a_mode_nobody_knows_is_refused_rather_than_guessed() {
        let text = OLD_FILE.replace("max_fix_iterations = 3", "mode = \"yolo\"");

        assert!(toml::from_str::<Config>(&text).is_err());
    }
}

#[cfg(test)]
mod session_config_tests {
    use super::*;

    const MINIMAL: &str = "[memory]\n[llm]\nmodel = 'm'\nbase_uri = 'http://x'\n";

    #[test]
    fn an_old_file_that_still_carries_messages_over_loads_and_gets_the_new_defaults() {
        let old: Config = toml::from_str(&format!("{MINIMAL}[agent]\ncarry_over_messages = 30\n"))
            .expect("an old [agent] table no longer loads");

        assert_eq!(old.llm.compress_at_percent, 70);
        assert_eq!(old.agent.recent_sessions, 5);
    }

    #[test]
    fn sub_agent_reports_are_told_to_the_user_unless_switched_off() {
        let on: Config = toml::from_str(&format!("{MINIMAL}[agent]\n")).unwrap();
        assert!(on.agent.report_subagents);

        let off: Config =
            toml::from_str(&format!("{MINIMAL}[agent]\nreport_subagents = false\n")).unwrap();
        assert!(!off.agent.report_subagents);
    }
}

#[cfg(test)]
mod intelligence_tests {
    use super::*;

    fn section(low: &str, medium: &str, high: &str, default: &str) -> IntelligenceSection {
        IntelligenceSection {
            low: low.to_string(),
            medium: medium.to_string(),
            high: high.to_string(),
            default: default.to_string(),
            endpoints: std::collections::BTreeMap::new(),
        }
    }

    #[test]
    fn a_config_that_names_nothing_keeps_the_single_model() {
        let none = section("", "", "", "");
        assert!(!none.enabled());
        assert!(none.problems().is_empty(), "silence is not a mistake");
    }

    #[test]
    fn naming_all_three_turns_switching_on() {
        let all = section("haiku", "sonnet", "opus", "");
        assert!(all.enabled());
        assert!(all.problems().is_empty());
        assert_eq!(all.model(Level::High), "opus");
    }

    #[test]
    fn naming_only_some_is_reported_rather_than_half_applied() {
        let half = section("haiku", "", "opus", "");
        assert!(
            !half.enabled(),
            "switching ran with a level that has no model"
        );
        assert_eq!(half.problems().len(), 1);
        assert!(half.problems()[0].contains("medium"));
    }

    #[test]
    fn an_old_file_that_still_names_a_default_level_loads_and_the_default_is_ignored() {
        let old: IntelligenceSection =
            toml::from_str("low = 'a'\nmedium = 'b'\nhigh = 'c'\ndefault = 'low'\n")
                .expect("an old [llm.intelligence] table no longer loads");

        assert!(old.enabled());
        assert!(old.problems().is_empty(), "{:?}", old.problems());
    }

    #[test]
    fn a_role_may_name_a_level_and_a_model_of_its_own() {
        let role: RoleSection =
            toml::from_str("level = 'low'\nmodel = 'tiny'\n").expect("the role did not parse");

        assert_eq!(role.level, Some(Level::Low));
        assert_eq!(role.model.as_deref(), Some("tiny"));
    }

    #[test]
    fn a_role_that_names_a_level_nobody_knows_is_refused() {
        assert!(toml::from_str::<RoleSection>("level = 'genius'\n").is_err());
    }

    #[test]
    fn a_level_without_an_endpoint_override_has_none() {
        let plain = section("a", "b", "c", "");
        assert!(plain.endpoint(Level::Low).is_none());
    }

    #[test]
    fn a_level_with_an_endpoint_override_is_found_by_its_own_name() {
        let mut with_endpoint = section("a", "b", "c", "");
        with_endpoint.endpoints.insert(
            "low".to_string(),
            LevelEndpoint {
                base_uri: Some("http://localhost:11434/v1".to_string()),
                reasoning_effort: Some("none".to_string()),
                structured_output: None,
                context_token_limit: None,
                protocol: None,
                max_tokens: None,
            },
        );

        let found = with_endpoint.endpoint(Level::Low).expect("low was set");
        assert_eq!(found.base_uri.as_deref(), Some("http://localhost:11434/v1"));
        assert!(with_endpoint.endpoint(Level::Medium).is_none());
    }

    #[test]
    fn a_level_can_override_protocol_and_max_tokens() {
        let mut with_endpoint = section("a", "b", "c", "");
        with_endpoint.endpoints.insert(
            "high".to_string(),
            LevelEndpoint {
                base_uri: None,
                reasoning_effort: None,
                structured_output: None,
                context_token_limit: None,
                protocol: Some("anthropic".to_string()),
                max_tokens: Some(16_000),
            },
        );

        let found = with_endpoint.endpoint(Level::High).expect("high was set");
        assert_eq!(found.protocol.as_deref(), Some("anthropic"));
        assert_eq!(found.max_tokens, Some(16_000));
    }
}
