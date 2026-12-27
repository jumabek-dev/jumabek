use std::time::Duration;

use colored::Colorize;

use crate::configs::{self, Config};
use crate::core::languages::Language;
use crate::core::preflight;
use crate::core::prompt_version;
use crate::embedding::model::Status;
use crate::error::JumabekResult;
use crate::skill_layer::loader;
use crate::voice::configure::{Part, written_by_setup};
use crate::voice::stt::shown_url;
use crate::voice::{components, installed, servers};

const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Ok,
    Warn,
    Fail,
}

impl Level {
    fn label(&self) -> colored::ColoredString {
        match self {
            Level::Ok => "ok  ".green(),
            Level::Warn => "WARN".yellow(),
            Level::Fail => "FAIL".red().bold(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Check {
    pub level: Level,
    pub name: String,
    pub detail: String,
    pub hint: Option<String>,
}

impl Check {
    fn new(level: Level, name: &str, detail: impl Into<String>) -> Self {
        Check {
            level,
            name: name.to_string(),
            detail: detail.into(),
            hint: None,
        }
    }

    fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }
}

fn check_model() -> Check {
    use crate::embedding::model::{self, ModelSpec, Status};

    let spec = ModelSpec::e5_small();
    let Some(root) = model::models_root() else {
        return Check::new(
            Level::Warn,
            "smart search",
            "cannot resolve the home directory",
        );
    };
    let current = model::status(&model::model_dir(&root, &spec), &spec);

    match current {
        Status::Installed => Check::new(
            Level::Ok,
            "smart search",
            format!("model {} installed; it runs locally", spec.tag()),
        ),
        other => Check::new(
            Level::Warn,
            "smart search",
            format!("{}; search uses plain text only", other.describe(&spec)),
        )
        .with_hint(format!(
            "`jumabek model download` installs it ({})",
            model::APPROX_SIZE
        )),
    }
}

fn check_retrieval(config: &crate::configs::Config) -> Check {
    if config.memory.retrieval {
        Check::new(
            Level::Ok,
            "memory",
            "facts are picked by meaning when the smart search model is installed",
        )
    } else {
        Check::new(
            Level::Ok,
            "memory",
            "every fact is loaded every turn, nothing is ranked",
        )
        .with_hint("set [memory] retrieval = true to pick facts by meaning instead")
    }
}

pub fn summarise(checks: &[Check]) -> (usize, usize, usize) {
    let count = |level: Level| checks.iter().filter(|c| c.level == level).count();
    (count(Level::Ok), count(Level::Warn), count(Level::Fail))
}

pub fn print(checks: &[Check]) {
    println!();
    for check in checks {
        println!(
            "  {} {:<12} {}",
            check.level.label(),
            check.name,
            check.detail
        );
        if let Some(hint) = &check.hint {
            for line in hint.lines() {
                println!("       {}", line.bright_black());
            }
        }
    }

    let (ok, warn, fail) = summarise(checks);
    println!();
    println!("  {} ok, {} warning(s), {} failure(s)", ok, warn, fail);

    if fail == 0 && warn == 0 {
        println!("  {}", "everything is in place".green());
    } else if fail == 0 {
        println!(
            "  {}",
            "JumaBek will run; the warnings above disable parts of it".yellow()
        );
    }
    println!();
}

pub fn lines(checks: &[Check]) -> Vec<String> {
    let mut out = Vec::new();
    for check in checks {
        let label = match check.level {
            Level::Ok => "ok  ",
            Level::Warn => "WARN",
            Level::Fail => "FAIL",
        };
        out.push(format!("{} {:<12} {}", label, check.name, check.detail));
        if let Some(hint) = &check.hint {
            for line in hint.lines() {
                out.push(format!("     {}", line));
            }
        }
    }

    let (ok, warn, fail) = summarise(checks);
    out.push(String::new());
    out.push(format!(
        "{} ok, {} warning(s), {} failure(s)",
        ok, warn, fail
    ));
    if fail == 0 && warn == 0 {
        out.push("everything is in place".to_string());
    } else if fail == 0 {
        out.push("JumaBek will run; the warnings above disable parts of it".to_string());
    }
    out
}

pub async fn run() -> JumabekResult<Vec<Check>> {
    let mut checks = Vec::new();

    let home = configs::jumabek_dir();
    checks.push(match &home {
        Some(dir) => Check::new(Level::Ok, "home", dir.display().to_string()),
        None => Check::new(Level::Fail, "home", "cannot resolve the home directory")
            .with_hint("set HOME (unix) or USERPROFILE (windows)"),
    });

    let config = match Config::load() {
        Ok((config, path)) => {
            checks.push(Check::new(Level::Ok, "config", path.display().to_string()));
            checks.push(check_prompt(&config));
            checks.push(check_api_key(&config));
            Some(config)
        }
        Err(e) => {
            checks.push(Check::new(Level::Fail, "config", e.to_string()));
            None
        }
    };

    checks.extend(check_llm(config.as_ref()).await);
    if let Some(config) = config.as_ref() {
        checks.push(check_intelligence(config));
        checks.push(check_retrieval(config));
    }
    checks.push(check_model());
    for language in Language::ALL {
        checks.push(check_language(language).await);
    }
    checks.push(check_docker().await);
    checks.push(check_ffmpeg().await);
    checks.push(check_skills());
    if let Some(config) = config.as_ref() {
        checks.extend(check_voice_servers(config).await);
        if let Some(home) = home.as_deref() {
            checks.extend(check_voice_setup(config, home));
        }
        if let Some(home) = home.as_deref()
            && servers::built_in_speaker(config)
        {
            checks.push(check_built_in_speaker(home));
        }
    }

    Ok(checks)
}

fn check_built_in_speaker(home: &std::path::Path) -> Check {
    let component = components::SPEAKER;
    match component.status(home) {
        Status::Installed => Check::new(
            Level::Ok,
            "speaker engine",
            format!(
                "built in · model present ({})",
                component.file(home).display()
            ),
        ),
        other => Check::new(
            Level::Warn,
            "speaker engine",
            format!("built in · {}", other.describe(&component.spec())),
        )
        .with_hint("`jumabek voice setup speaker` downloads it"),
    }
}

async fn check_voice_servers(config: &Config) -> Vec<Check> {
    let mut checks: Vec<Check> = config
        .voice_servers_notice
        .iter()
        .map(|notice| Check::new(Level::Warn, "voice config", notice.clone()))
        .collect();
    for endpoint in servers::local_endpoints(config) {
        let name = format!("{} server", endpoint.kind);
        let rejected = endpoint
            .server
            .as_ref()
            .and_then(|server| servers::runnable_here(server).err());
        let autostart = match (&endpoint.server, &rejected) {
            (None, _) => "autostart not configured".to_string(),
            (Some(_), None) => "autostart configured".to_string(),
            (Some(_), Some(why)) => format!("autostart rejected: {why}"),
        };
        let answers = match servers::Address::of(&endpoint.url) {
            Some(address) => address.answers().await,
            None => false,
        };
        checks.push(if answers {
            Check::new(
                if rejected.is_some() {
                    Level::Warn
                } else {
                    Level::Ok
                },
                &name,
                format!("answers at {} · {}", shown_url(&endpoint.url), autostart),
            )
        } else {
            Check::new(
                Level::Warn,
                &name,
                format!("no answer at {} · {}", shown_url(&endpoint.url), autostart),
            )
            .with_hint(format!(
                "an interactive session starts it when [voice_servers.{}] is set; doctor starts nothing",
                endpoint.kind
            ))
        });
    }
    checks
}

fn check_api_key(config: &Config) -> Check {
    if !config.api_key.is_empty() {
        return Check::new(Level::Ok, "API key", "found");
    }

    Check::new(
        Level::Ok,
        "API key",
        "none set — assuming the endpoint wants none",
    )
    .with_hint(
        "right for Ollama, LM Studio and llama.cpp, which ignore it.\n\
         For anything that does want one, run: jumabek secret set llm\n\
         (or /secret set llm inside JumaBek) — otherwise the endpoint answers 401.",
    )
}

fn check_intelligence(config: &Config) -> Check {
    let levels = &config.llm.intelligence;
    let mut problems = levels.problems();

    if !config.llm.protocol.trim().is_empty()
        && crate::core::llm::Protocol::parse(&config.llm.protocol).is_none()
    {
        problems.push(format!(
            "[llm] protocol = '{}' is not 'openai' or 'anthropic'",
            config.llm.protocol.trim()
        ));
    }

    for level in crate::core::intelligence::Level::ALL {
        if let Some(raw) = levels.endpoint(level).and_then(|e| e.protocol.as_deref())
            && crate::core::llm::Protocol::parse(raw).is_none()
        {
            problems.push(format!(
                "[llm.intelligence.endpoints.{}] protocol = '{}' is not 'openai' or 'anthropic'",
                level.id(),
                raw.trim()
            ));
        }
    }

    if !problems.is_empty() {
        return Check::new(Level::Warn, "intelligence", problems.join("; ")).with_hint(
            "name all three of low, medium and high under [llm.intelligence];\n\
             a level left out uses [llm].model",
        );
    }

    if !levels.enabled() {
        return Check::new(
            Level::Warn,
            "intelligence",
            "roles share one model: every role answers with [llm].model",
        )
        .with_hint(
            "name low, medium and high under [llm.intelligence] so the reader,\n\
             doer, thinker, builder and orchestrator can each use their own model",
        );
    }

    let named: Vec<String> = crate::core::intelligence::Level::ALL
        .iter()
        .map(|level| format!("{} {}", level, levels.model(*level)))
        .collect();

    Check::new(
        Level::Ok,
        "intelligence",
        format!("{} · each role uses its own level", named.join(" · ")),
    )
}

struct LlmProbe {
    label: String,
    base_uri: String,
    api_key: String,
    protocol: crate::core::llm::Protocol,
    models: Vec<(String, crate::core::llm::StructuredOutput)>,
}

fn llm_probes(config: &Config) -> Vec<LlmProbe> {
    let global_protocol =
        crate::core::llm::Protocol::parse(&config.llm.protocol).unwrap_or_default();

    let mut probes = vec![LlmProbe {
        label: "LLM".to_string(),
        base_uri: config.llm.base_uri.clone(),
        api_key: config.api_key.clone(),
        protocol: global_protocol,
        models: vec![(config.llm.model.clone(), config.llm.structured_output)],
    }];

    if !config.llm.intelligence.enabled() {
        return probes;
    }

    for level in crate::core::intelligence::Level::ALL {
        let overrides = config.llm.intelligence.endpoint(level);
        let model = config.llm.intelligence.model(level).to_string();
        let structured = overrides
            .and_then(|e| e.structured_output)
            .unwrap_or(config.llm.structured_output);
        let base_uri = overrides
            .and_then(|e| e.base_uri.clone())
            .unwrap_or_else(|| config.llm.base_uri.clone());
        let api_key = config.api_key_for(level).to_string();
        let protocol = overrides
            .and_then(|e| e.protocol.as_deref())
            .and_then(crate::core::llm::Protocol::parse)
            .unwrap_or(global_protocol);

        match probes.iter_mut().find(|p| {
            p.base_uri.trim_end_matches('/') == base_uri.trim_end_matches('/')
                && p.api_key == api_key
                && p.protocol == protocol
        }) {
            Some(existing) => {
                if !existing.models.iter().any(|(name, _)| *name == model) {
                    existing.models.push((model, structured));
                }
            }
            None => probes.push(LlmProbe {
                label: format!("LLM {}", level.id()),
                base_uri,
                api_key,
                protocol,
                models: vec![(model, structured)],
            }),
        }
    }

    probes
}

async fn check_llm(config: Option<&Config>) -> Vec<Check> {
    let Some(config) = config else {
        return vec![
            Check::new(Level::Warn, "LLM", "not checked — no usable config")
                .with_hint("fix the config first, then run jumabek doctor again"),
        ];
    };

    let client = match reqwest::Client::builder().timeout(PROBE_TIMEOUT).build() {
        Ok(client) => client,
        Err(e) => {
            return vec![Check::new(
                Level::Warn,
                "LLM",
                format!("cannot probe: {}", e),
            )];
        }
    };

    let mut checks = Vec::new();
    for probe in llm_probes(config) {
        checks.push(probe_llm_endpoint(&client, &probe).await);
    }
    checks
}

async fn probe_llm_endpoint(client: &reqwest::Client, probe: &LlmProbe) -> Check {
    let endpoint = crate::core::llm::models_endpoint(&probe.base_uri);
    let hint = "point base_uri at any OpenAI- or Anthropic-compatible endpoint (set protocol\n\
                accordingly): a local runner such as Ollama or LM Studio, Ollama Cloud,\n\
                a router or proxy, or a provider directly. An endpoint that wants no API key needs\n\
                none.";

    match client
        .get(&endpoint)
        .bearer_auth(&probe.api_key)
        .send()
        .await
    {
        Ok(response) if response.status().is_success() => {
            let body = response.text().await.unwrap_or_default();
            let missing = probe
                .models
                .iter()
                .map(|(model, _)| model)
                .filter(|model| !body.contains(model.as_str()))
                .collect::<Vec<_>>();

            if missing.is_empty() {
                Check::new(
                    Level::Ok,
                    &probe.label,
                    format!(
                        "{} · {} · protocol {}",
                        probe.base_uri,
                        probe
                            .models
                            .iter()
                            .map(|(model, mode)| format!(
                                "{} (structured_output: {})",
                                model,
                                mode.id()
                            ))
                            .collect::<Vec<_>>()
                            .join(", "),
                        probe.protocol.id()
                    ),
                )
            } else {
                Check::new(
                    Level::Warn,
                    &probe.label,
                    format!(
                        "{} is reachable but does not list {}",
                        probe.base_uri,
                        missing
                            .iter()
                            .map(|m| format!("'{}'", m))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                )
                .with_hint("check the model names against the endpoint's own list")
            }
        }
        Ok(response) => Check::new(
            Level::Warn,
            &probe.label,
            format!("{} answered {}", probe.base_uri, response.status()),
        )
        .with_hint(hint),
        Err(_) => Check::new(
            Level::Warn,
            &probe.label,
            format!("{} is not reachable", probe.base_uri),
        )
        .with_hint(hint),
    }
}

async fn check_language(language: Language) -> Check {
    let mut found = None;
    for candidate in language.runtimes() {
        if let Some(version) = probe(candidate, &["--version"]).await {
            found = Some((candidate, version));
            break;
        }
    }

    let mut missing: Vec<&str> = Vec::new();
    if found.is_none() {
        missing.push(language.runtimes()[0]);
    }
    for tool in language.extra_tools() {
        if probe(tool, &["--version"]).await.is_none() {
            missing.push(tool);
        }
    }

    match (found, missing.is_empty()) {
        (Some((_, version)), true) => Check::new(
            Level::Ok,
            language.label(),
            format!("{} — skills can be written in {}", version, language),
        ),
        (_, _) => Check::new(
            Level::Warn,
            language.label(),
            format!("{} not found", missing.join(", ")),
        )
        .with_hint(format!(
            "JumaBek runs, and can still write skills in the other languages\n\
             {}",
            language.install_hint()
        )),
    }
}

fn check_prompt(config: &Config) -> Check {
    let characters = config.system_prompt.chars().count();
    let path = &config.system_prompt_file;

    match prompt_version::reconcile(path) {
        prompt_version::Status::InSync => Check::new(
            Level::Ok,
            "prompt",
            format!("{} characters, matches this build", characters),
        ),
        prompt_version::Status::Updated => Check::new(
            Level::Ok,
            "prompt",
            format!("updated to {}", prompt_version::VERSION),
        ),
        prompt_version::Status::LocalEdits => Check::new(
            Level::Ok,
            "prompt",
            format!("{} characters, with your edits", characters),
        ),
        prompt_version::Status::BaselineRecorded => Check::new(
            Level::Ok,
            "prompt",
            format!("{} characters, baseline recorded", characters),
        )
        .with_hint(
            "there was nothing to compare against, so this build's prompt was recorded\n\
             as the baseline; the next release will be able to tell what moved",
        ),
        prompt_version::Status::NeedsMerge { base } => Check::new(
            Level::Warn,
            "prompt",
            format!("older than this build ({})", prompt_version::VERSION),
        )
        .with_hint(format!(
            "your prompt.md has local edits and the shipped one has moved since.\n\
             Anything the new prompt describes and yours does not is invisible to\n\
             the model. Compare:\n  {}\n  {}",
            path.display(),
            base.display()
        )),
        prompt_version::Status::Unreadable(detail) => {
            Check::new(Level::Fail, "prompt", detail).with_hint("the agent cannot start without it")
        }
    }
}

async fn check_docker() -> Check {
    let availability = preflight::availability().await;
    if availability.usable {
        Check::new(Level::Ok, "Docker", &availability.detail)
    } else {
        Check::new(Level::Warn, "Docker", &availability.detail).with_hint(
            "new skills are checked in a container before they touch your machine;\n\
             without it building them is refused (or set allow_without_docker = true)",
        )
    }
}

fn check_voice_setup(config: &Config, home: &std::path::Path) -> Vec<Check> {
    let agent = &config.agent;
    let record = installed::load(home);
    let version_of = |component: &str| {
        record
            .components
            .iter()
            .rev()
            .find(|entry| entry.component == component)
            .map(|entry| format!("{} {}", entry.component, entry.version))
    };
    let set = |value: &Option<String>| {
        value
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    let local = |provider: &str| provider.trim().eq_ignore_ascii_case("local");

    let server_part = |part: Part,
                       provider: &str,
                       url: &Option<String>,
                       section: &Option<configs::VoiceServer>,
                       engine: &str| {
        let name = format!("voice: {}", part.title());
        let managed = section
            .as_ref()
            .is_some_and(|server| written_by_setup(part, server, home));
        if local(provider)
            && managed
            && let Some(version) = version_of(engine)
        {
            return Check::new(
                Level::Ok,
                &name,
                format!("installed by JumaBek ({version})"),
            );
        }
        if local(provider) && !managed {
            let at = set(url).unwrap_or_else(|| part.url(part.default_port()));
            return Check::new(
                Level::Ok,
                &name,
                format!("your own server at {}", shown_url(&at)),
            );
        }
        Check::new(Level::Ok, &name, "not set up for this machine").with_hint(format!(
            "`jumabek voice setup {}` sets up local voice",
            part.key()
        ))
    };

    let speaker = {
        let name = format!("voice: {}", Part::Speaker.title());
        if let Some(url) = set(&agent.speaker_url).filter(|_| local(&agent.speaker_provider)) {
            Check::new(
                Level::Ok,
                &name,
                format!("your own server at {}", shown_url(&url)),
            )
        } else if local(&agent.speaker_provider)
            && let Some(version) = version_of(components::SPEAKER.name)
        {
            Check::new(
                Level::Ok,
                &name,
                format!("installed by JumaBek ({version})"),
            )
        } else {
            Check::new(Level::Ok, &name, "not set up for this machine")
                .with_hint("`jumabek voice setup speaker` sets up local voice")
        }
    };

    vec![
        server_part(
            Part::Stt,
            &agent.stt_provider,
            &agent.stt_url,
            &config.voice_servers.stt,
            "whisper-server",
        ),
        server_part(
            Part::Tts,
            &agent.tts_provider,
            &agent.tts_url,
            &config.voice_servers.tts,
            "piper",
        ),
        speaker,
    ]
}

async fn check_ffmpeg() -> Check {
    let program = installed::program("ffmpeg");
    match probe(&program.to_string_lossy(), &["-version"]).await {
        Some(version) => Check::new(Level::Ok, "ffmpeg", version),
        None => Check::new(Level::Warn, "ffmpeg", "not found")
            .with_hint("voice mode needs it for microphone capture; cli mode is unaffected"),
    }
}

fn check_skills() -> Check {
    let Some(dir) = loader::skills_dir() else {
        return Check::new(Level::Warn, "skills", "cannot resolve the skills directory");
    };

    match loader::discover(&dir) {
        Ok(found) if found.is_empty() => {
            Check::new(Level::Warn, "skills", format!("none in {}", dir.display())).with_hint(
                "JumaBek cannot do anything without at least one skill;\n\
                 the installer normally puts shell_executor there",
            )
        }
        Ok(found) => {
            let names: Vec<String> = found
                .iter()
                .filter_map(|p| p.file_stem()?.to_str().map(|s| s.to_string()))
                .collect();
            Check::new(
                Level::Ok,
                "skills",
                format!("{} installed: {}", names.len(), names.join(", ")),
            )
        }
        Err(e) => Check::new(Level::Warn, "skills", e.to_string()),
    }
}

async fn probe(program: &str, args: &[&str]) -> Option<String> {
    let output = tokio::time::timeout(
        PROBE_TIMEOUT,
        tokio::process::Command::new(program).args(args).output(),
    )
    .await
    .ok()?
    .ok()?;

    if !output.status.success() {
        return None;
    }

    let text = String::from_utf8_lossy(&output.stdout);
    Some(
        text.lines()
            .next()
            .unwrap_or_default()
            .trim()
            .chars()
            .take(60)
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn every_local_voice_server_is_reported_with_its_state() {
        let listening = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let up = listening.local_addr().unwrap().port();
        let down = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let piper = std::env::current_exe().unwrap().display().to_string();
        let config: Config = toml::from_str(&format!(
            "[memory]\n[llm]\nmodel = 'm'\nbase_uri = 'http://127.0.0.1:1'\n[agent]\n\
             stt_provider = 'local'\nstt_url = 'http://127.0.0.1:{up}/'\n\
             tts_provider = 'local'\ntts_url = 'http://127.0.0.1:{down}/'\n\
             [voice_servers.tts]\ncommand = '{piper}'"
        ))
        .unwrap();

        let seen: Vec<(Level, String, bool)> = check_voice_servers(&config)
            .await
            .into_iter()
            .map(|check| {
                let configured = !check.detail.contains("not configured");
                (check.level, check.name, configured)
            })
            .collect();

        assert_eq!(
            seen,
            vec![
                (Level::Ok, "stt server".to_string(), false),
                (Level::Warn, "tts server".to_string(), true),
            ]
        );
    }

    #[test]
    fn a_missing_speaker_model_is_a_warning_that_says_how_to_get_it() {
        let home = crate::voice::speakers::scratch::Dir::new();

        let check = check_built_in_speaker(home.path());

        assert!(
            check.level == Level::Warn
                && check
                    .hint
                    .as_deref()
                    .is_some_and(|hint| hint.contains("jumabek voice setup speaker")),
            "{}",
            check.detail
        );
    }

    #[test]
    fn a_speaker_model_of_the_right_size_is_reported_as_present() {
        let home = crate::voice::speakers::scratch::Dir::new();
        let component = components::SPEAKER;
        std::fs::create_dir_all(component.dir(home.path())).unwrap();
        std::fs::File::create(component.file(home.path()))
            .unwrap()
            .set_len(component.size)
            .unwrap();
        std::fs::write(
            component.dir(home.path()).join("REVISION"),
            component.version,
        )
        .unwrap();

        let check = check_built_in_speaker(home.path());

        assert!(check.level == Level::Ok, "{}", check.detail);
    }

    #[tokio::test]
    async fn a_built_in_speaker_engine_is_not_reported_as_a_server() {
        let config: Config = toml::from_str(
            "[memory]\n[llm]\nmodel = 'm'\nbase_uri = 'http://127.0.0.1:1'\n[agent]\n\
             speaker_provider = 'local'",
        )
        .unwrap();

        assert!(check_voice_servers(&config).await.is_empty());
    }

    #[tokio::test]
    async fn a_rejected_voice_server_section_is_a_warning_that_says_why() {
        let listening = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listening.local_addr().unwrap().port();
        let config: Config = toml::from_str(&format!(
            "[memory]\n[llm]\nmodel = 'm'\nbase_uri = 'http://127.0.0.1:1'\n[agent]\n\
             stt_provider = 'local'\nstt_url = 'http://127.0.0.1:{port}/'\n\
             [voice_servers.stt]\ncommand = 'bin/whisper'"
        ))
        .unwrap();

        let check = check_voice_servers(&config).await.remove(0);

        assert!(
            check.level == Level::Warn && check.detail.contains("rejected: command 'bin/whisper'"),
            "{}",
            check.detail
        );
    }

    #[tokio::test]
    async fn doctor_names_a_voice_server_without_its_secret_path() {
        let config: Config = toml::from_str(
            "[memory]\n[llm]\nmodel = 'm'\nbase_uri = 'http://127.0.0.1:1'\n[agent]\n\
             stt_provider = 'local'\nstt_url = 'http://127.0.0.1:1/s3cr3t/v1'",
        )
        .unwrap();

        let check = check_voice_servers(&config).await.remove(0);

        assert!(
            check.detail.contains("127.0.0.1:1/…") && !check.detail.contains("s3cr3t"),
            "{}",
            check.detail
        );
    }

    #[test]
    fn a_clean_report_has_no_warnings_or_failures() {
        let checks = vec![
            Check::new(Level::Ok, "a", "fine"),
            Check::new(Level::Ok, "b", "fine"),
        ];
        assert_eq!(summarise(&checks), (2, 0, 0));
    }

    #[test]
    fn levels_are_counted_separately() {
        let checks = vec![
            Check::new(Level::Ok, "a", "fine"),
            Check::new(Level::Warn, "b", "meh"),
            Check::new(Level::Warn, "c", "meh"),
            Check::new(Level::Fail, "d", "broken"),
        ];
        assert_eq!(summarise(&checks), (1, 2, 1));
    }

    #[tokio::test]
    async fn a_missing_program_is_reported_as_missing() {
        assert!(
            probe("definitely-not-a-real-program-xyz", &["--version"])
                .await
                .is_none()
        );
    }

    #[tokio::test]
    async fn a_present_program_reports_its_version() {
        let version = probe("cargo", &["--version"]).await;
        assert!(version.is_some(), "cargo should be on PATH in this repo");
        assert!(version.unwrap().contains("cargo"));
    }
}
