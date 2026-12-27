use std::path::{Path, PathBuf};

use crate::configs::VoiceServer;
use crate::embedding::model::{self, Progress};
use crate::voice::bundle::{self, Machine};
use crate::voice::check::{Checker, Live, Servers};
use crate::voice::components::{Catalog, Component, Model, Platform, Unit};
use crate::voice::configure::{self, Change, Existing, HomeConfig, Part, argument};
use crate::voice::installed;

const TRIES: usize = 3;

#[derive(Debug, Clone, Copy, Default)]
pub struct Options {
    pub part: Option<Part>,
    pub yes: bool,
    pub model: Option<Model>,
}

pub struct Env {
    pub home: PathBuf,
    pub platform: Platform,
    pub catalog: Catalog,
    pub terminal: bool,
    pub free: Option<u64>,
    pub machine: Machine,
    pub player_found: bool,
    pub threads: usize,
}

pub trait Talk: Send {
    fn say(&mut self, line: String);
    fn ask(&mut self, question: &str) -> String;
    fn progress(&mut self, at: &Progress);
}

#[derive(Default)]
struct Plan {
    units: Vec<Unit>,
    changes: Vec<Change>,
    servers: Servers,
    speaker: bool,
    speech: bool,
    ports: Vec<u16>,
}

impl Plan {
    fn want(&mut self, unit: &Unit) {
        if !self.units.iter().any(|one| one.name == unit.name) {
            self.units.push(unit.clone());
        }
    }
}

pub(crate) fn confirmed(talk: &mut dyn Talk, question: &str) -> bool {
    crate::update::asked_yes(&talk.ask(&format!("{question} [y/N] ")))
}

fn choose(talk: &mut dyn Talk, options: usize, preset: usize) -> Option<usize> {
    for _ in 0..TRIES {
        let answer = talk.ask(&format!("Choice [{preset}]: "));
        let answer = answer.trim();
        if answer.is_empty() {
            return Some(preset);
        }
        if let Some(found) = answer
            .parse()
            .ok()
            .filter(|found| (1..=options).contains(found))
        {
            return Some(found);
        }
        talk.say(format!("answer with a number from 1 to {options}"));
    }
    None
}

fn asked_url(talk: &mut dyn Talk, part: Part) -> Option<String> {
    let preset = part.url(part.default_port());
    for _ in 0..TRIES {
        let answer = talk.ask(&format!("Address of your server [{preset}]: "));
        let answer = answer.trim();
        let url = if answer.is_empty() { &preset } else { answer };
        if reqwest::Url::parse(url)
            .is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.host_str().is_some())
        {
            return Some(url.to_string());
        }
        talk.say("that is not an http:// or https:// address".to_string());
    }
    None
}

fn model_of(env: &Env, server: &VoiceServer) -> Option<Model> {
    let file = argument(server, "-m").or_else(|| argument(server, "--model"))?;
    env.catalog
        .models
        .iter()
        .find(|(_, unit)| unit.parts.iter().any(|part| part.file_name() == file))
        .map(|(model, _)| *model)
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn with_model(old: &VoiceServer, desired: &VoiceServer) -> VoiceServer {
    let mut server = old.clone();
    server.dir = desired.dir.clone();
    let file = argument(desired, "-m").unwrap_or_default().to_string();
    match server
        .args
        .iter()
        .position(|arg| arg == "-m" || arg == "--model")
        .filter(|at| at + 1 < server.args.len())
    {
        Some(at) => server.args[at + 1] = file,
        None => server.args.extend(["-m".to_string(), file]),
    }
    if argument(&server, "--request-path").is_none()
        && let Some(secret) = argument(desired, "--request-path")
    {
        server
            .args
            .extend(["--request-path".to_string(), secret.to_string()]);
    }
    server
}

pub(crate) fn whisper_program(env: &Env) -> Option<PathBuf> {
    let whisper = env.catalog.whisper.as_ref()?.dir(&env.home);
    Some(if env.platform == Platform::WindowsX64 {
        whisper.join("Release").join("whisper-server.exe")
    } else {
        whisper
            .join("whisper-bin-ubuntu-x64")
            .join("whisper-server")
    })
}

fn recognition_server(env: &Env, model: Model, port: u16, secret: &str) -> Option<VoiceServer> {
    let program = whisper_program(env)?;
    let unit = env.catalog.model(model)?;
    let file = unit.parts.first()?.file_name();
    let port = port.to_string();
    let threads = env.threads.to_string();
    Some(VoiceServer {
        command: text(&program),
        args: [
            "-m",
            file,
            "-l",
            "auto",
            "--host",
            "127.0.0.1",
            "--port",
            &port,
            "--request-path",
            secret,
            "--inference-path",
            "/v1/audio/transcriptions",
            "-t",
            &threads,
        ]
        .map(String::from)
        .to_vec(),
        dir: Some(text(&unit.dir(&env.home))),
    })
}

fn speech_server(env: &Env, port: u16) -> Option<VoiceServer> {
    let speech = env.catalog.speech.as_ref()?;
    let script = bundle::script_dir(&env.home);
    Some(VoiceServer {
        command: text(&bundle::python_in(&speech.dir(&env.home), env.platform)),
        args: [
            "-I".to_string(),
            "-B".to_string(),
            "-X".to_string(),
            "utf8".to_string(),
            text(&script.join("server.py")),
            "--port".to_string(),
            port.to_string(),
            "--voices".to_string(),
            text(&env.catalog.voices.dir(&env.home)),
        ]
        .to_vec(),
        dir: Some(text(&script)),
    })
}

fn menu_of_models(env: &Env, talk: &mut dyn Talk, preset: Model) -> Option<Model> {
    talk.say("recognition model (measured on an i7-14700 with 20 threads, one voice):".to_string());
    for (at, model) in Model::ALL.into_iter().enumerate() {
        let size = env
            .catalog
            .model(model)
            .map_or(0, |unit| unit.parts.iter().map(|part| part.size).sum());
        talk.say(format!(
            "  {}) {:<7}{:>9} · {}",
            at + 1,
            model.name(),
            megabytes(size),
            model.measured()
        ));
    }
    talk.say("Kazakh recognition is weak in all of them.".to_string());
    let preset = Model::ALL.iter().position(|model| *model == preset)? + 1;
    choose(talk, Model::ALL.len(), preset).map(|found| Model::ALL[found - 1])
}

fn decide_speaker(env: &Env, asking: bool, talk: &mut dyn Talk, plan: &mut Plan) {
    if asking {
        let answer = talk.ask("Set up the built-in speaker recognition? [Y/n] ");
        if !answer.trim().is_empty() && !crate::update::asked_yes(&answer) {
            return;
        }
    }
    plan.speaker = !env.catalog.speaker.verified(&env.home);
    plan.changes.push(Change::BuiltInSpeaker);
}

fn decide(
    part: Part,
    options: &Options,
    env: &Env,
    config: &HomeConfig,
    talk: &mut dyn Talk,
    plan: &mut Plan,
) {
    let asking = env.terminal && !options.yes;
    let title = part.title();
    let existing = config.existing(part, &env.home);
    talk.say(format!("-- {title} --"));
    if let Existing::Theirs(what) = &existing {
        if !asking {
            talk.say(format!("kept {what}; nothing is downloaded for {title}"));
            return;
        }
        if !confirmed(talk, &format!("You already have {what}. Replace it?")) {
            talk.say(format!("kept {what}"));
            return;
        }
    }
    if part == Part::Speaker {
        decide_speaker(env, asking, talk, plan);
        return;
    }

    let offered = match part {
        Part::Stt => env.catalog.whisper.is_some(),
        _ => env.catalog.speech.is_some(),
    };
    let choice = if asking {
        if offered {
            talk.say("  1) recommended: JumaBek downloads it and runs it".to_string());
        } else {
            talk.say(format!(
                "  1) not offered: there is no download for {}",
                env.platform.name()
            ));
        }
        talk.say("  2) my own server".to_string());
        talk.say("  3) skip".to_string());
        choose(talk, 3, if offered { 1 } else { 3 }).unwrap_or(3)
    } else {
        1
    };

    match choice {
        1 if !offered => talk.say(format!(
            "a download of {title} is not offered on {}; run this in a terminal to give the address \
             of your own server",
            env.platform.name()
        )),
        1 => fetch(part, options, env, config, existing, talk, plan),
        2 => {
            let Some(url) = asked_url(talk, part) else {
                return;
            };
            let remove_server = config.server(part).is_some()
                && (matches!(existing, Existing::Theirs(_))
                    || confirmed(
                        talk,
                        &format!(
                            "Remove [voice_servers.{}], so JumaBek no longer starts its server?",
                            part.key()
                        ),
                    ));
            plan.changes.push(Change::Own {
                part,
                url,
                remove_server,
            });
        }
        _ => talk.say("skipped".to_string()),
    }
}

fn fetch(
    part: Part,
    options: &Options,
    env: &Env,
    config: &HomeConfig,
    existing: Existing,
    talk: &mut dyn Talk,
    plan: &mut Plan,
) {
    let asking = env.terminal && !options.yes;
    if let Some(why) = env.machine.lacks(env.platform, part == Part::Stt) {
        talk.say(why);
        return;
    }
    let old = match existing {
        Existing::Ours(server) => Some(server),
        _ => None,
    };
    let port = match &old {
        Some(server) => argument(server, "--port")
            .and_then(|port| port.parse().ok())
            .unwrap_or_else(|| part.default_port()),
        None => configure::free_port(part.default_port(), &plan.ports),
    };
    let current = old.as_ref().and_then(|server| model_of(env, server));
    let mut model = options.model.or(current);
    if part == Part::Stt && asking && options.model.is_none() {
        model = menu_of_models(env, talk, current.unwrap_or(Model::Small));
    }
    let model = model.unwrap_or(Model::Small);
    let desired = match part {
        Part::Stt => {
            let secret = old
                .as_ref()
                .and_then(|server| argument(server, "--request-path"))
                .map_or_else(configure::secret_path, str::to_string);
            recognition_server(env, model, port, &secret)
        }
        _ => speech_server(env, port),
    };
    let Some(desired) = desired else {
        return;
    };
    let desired = match &old {
        Some(old) if part == Part::Stt && current != Some(model) => with_model(old, &desired),
        _ => desired,
    };

    let key = part.key();
    let switching = part == Part::Stt && options.model.is_some() && options.model != current;
    let kept = old.as_ref().filter(|old| {
        !switching
            && **old != desired
            && !(asking
                && confirmed(
                    talk,
                    &format!(
                        "[voice_servers.{key}] differs from what would be written now. Replace it?"
                    ),
                ))
    });
    let (server, model, url) = match kept {
        Some(kept) => {
            talk.say(format!("kept [voice_servers.{key}] as it is"));
            if part == Part::Stt && argument(kept, "--request-path").is_none() {
                talk.say(format!(
                    "warning: this recognition server is unprotected, any web page can reach it. \
                     To renew it, run `jumabek voice setup {key}` in a terminal and answer y when \
                     asked to replace [voice_servers.{key}]"
                ));
            }
            let url = config.agent(&format!("{key}_url"));
            (kept.clone(), current, url)
        }
        None => (desired, Some(model), None),
    };

    match part {
        Part::Stt => {
            if let Some(whisper) = &env.catalog.whisper {
                plan.want(whisper);
            }
            if let Some(unit) = model.and_then(|model| env.catalog.model(model)) {
                plan.want(unit);
            }
        }
        _ => {
            if let Some(speech) = &env.catalog.speech {
                plan.want(speech);
            }
            plan.want(&env.catalog.voices);
            plan.speech = true;
        }
    }
    if !env.player_found {
        match &env.catalog.player {
            Some(player) => plan.want(player),
            None => talk.say(
                "ffmpeg and ffplay are needed to hear and to speak, and are not on PATH: \
                 install them with your package manager (sudo apt install ffmpeg, \
                 sudo dnf install ffmpeg or brew install ffmpeg)"
                    .to_string(),
            ),
        }
    }

    plan.ports.push(port);
    let url = url
        .filter(|_| argument(&server, "--request-path").is_none())
        .unwrap_or_else(|| part.url_of(&server, port));
    plan.changes.push(Change::Local {
        part,
        url,
        server: (old.as_ref() != Some(&server)).then(|| server.clone()),
    });
    match part {
        Part::Stt => plan.servers.stt = Some(server),
        _ => plan.servers.tts = Some(server),
    }
}

pub(crate) fn megabytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1_000_000.0)
}

fn show_downloads(env: &Env, pending: &[Unit], speaker: bool, talk: &mut dyn Talk) -> (u64, u64) {
    let mut parts: Vec<&Component> = pending.iter().flat_map(|unit| &unit.parts).collect();
    if speaker {
        parts.push(&env.catalog.speaker);
    }
    parts.retain(|part| !part.verified(&env.home));
    talk.say("to be downloaded:".to_string());
    for part in &parts {
        talk.say(format!(
            "  {} {} · {} · {}",
            part.name,
            part.version,
            megabytes(part.size),
            part.licence
        ));
        talk.say(format!("    {}", part.url));
    }
    let total: u64 = parts.iter().map(|part| part.size).sum();
    let unpacked: u64 = pending.iter().map(|unit| unit.unpacked).sum();
    talk.say(format!(
        "total {} into {}",
        megabytes(total),
        env.home.display()
    ));
    (total, total + unpacked)
}

fn helper(part: Part, env: &Env, config: &HomeConfig) -> Option<VoiceServer> {
    match config.existing(part, &env.home) {
        Existing::Ours(server) => Path::new(&server.command).is_file().then_some(server),
        _ => None,
    }
}

pub async fn run(
    options: &Options,
    env: &Env,
    talk: &mut dyn Talk,
    checker: &dyn Checker,
) -> Result<(), String> {
    if !env.terminal && !options.yes {
        talk.say(
            "there is nobody to ask, so nothing was downloaded or changed: run it in a terminal, \
             or with --yes to take the recommended choice"
                .to_string(),
        );
        return Ok(());
    }
    let config = HomeConfig::read(&env.home)?;
    let mut plan = Plan::default();
    for part in Part::ALL {
        if options.part.is_none_or(|wanted| wanted == part) {
            decide(part, options, env, &config, talk, &mut plan);
        }
    }

    config.rewrite(&plan.changes)?;
    for change in &plan.changes {
        if let Some(line) = config.provider_change(change) {
            talk.say(line);
        }
    }

    let pending: Vec<Unit> = plan
        .units
        .iter()
        .filter(|unit| !bundle::present(unit, &env.home))
        .cloned()
        .collect();
    if !pending.is_empty() || plan.speaker {
        let (total, needed) = show_downloads(env, &pending, plan.speaker, talk);
        if let Some(free) = env.free
            && free < needed
        {
            return Err(format!(
                "not enough disk space: {} are needed and {} are free; nothing was downloaded",
                megabytes(needed),
                megabytes(free)
            ));
        }
        if !options.yes && !confirmed(talk, &format!("Download {}?", megabytes(total))) {
            talk.say("nothing was downloaded or changed".to_string());
            return Ok(());
        }
    }

    for unit in &pending {
        let mut said = Vec::new();
        let done = bundle::install(
            unit,
            &env.home,
            env.platform,
            &mut |line| said.push(line),
            &mut |at| talk.progress(at),
        )
        .await;
        said.into_iter().for_each(|line| talk.say(line));
        done?;
    }
    if plan.speaker {
        let speaker = &env.catalog.speaker;
        install(speaker, &env.home, &mut || true, &mut |_| {}, &mut |at| {
            talk.progress(at)
        })
        .await?;
        installed::add(
            &env.home,
            speaker.name,
            speaker.version,
            &[speaker.file(&env.home)],
        )?;
        talk.say(format!("{} is installed", speaker.name));
    }
    if plan.speech {
        bundle::write_server_script(&env.home)?;
    }

    let mut servers = plan.servers.clone();
    if servers.stt.is_some() || servers.tts.is_some() {
        if servers.tts.is_none() {
            servers.tts = helper(Part::Tts, env, &config);
        }
        if servers.stt.is_none() {
            servers.stt = helper(Part::Stt, env, &config);
        }
        talk.say("trying the servers with a real request".to_string());
        let lines = checker
            .check(&servers)
            .await
            .map_err(|e| format!("{e}\nthe config was not changed"))?;
        lines.into_iter().for_each(|line| talk.say(line));
    }

    if let Some(snapshot) = config.save(&env.home, &plan.changes)? {
        talk.say(format!(
            "written to {} (the file before is snapshot {snapshot})",
            env.home.join("config.toml").display()
        ));
        talk.say("restart JumaBek, or turn voice off and on, to use it".to_string());
    } else {
        talk.say("the config already says this; it was not changed".to_string());
    }
    Ok(())
}

pub fn description(component: &Component, home: &Path) -> Vec<String> {
    vec![
        format!("what      {} ({})", component.name, component.version),
        format!("from      {}", component.url),
        format!(
            "size      {:.1} MB ({} bytes)",
            component.size as f64 / 1_000_000.0,
            component.size
        ),
        format!("licence   {}", component.licence),
        format!("into      {}", component.file(home).display()),
    ]
}

pub async fn install(
    component: &Component,
    home: &Path,
    consent: &mut (dyn FnMut() -> bool + Send),
    say: &mut (dyn FnMut(String) + Send),
    progress: &mut (dyn FnMut(&Progress) + Send),
) -> Result<bool, String> {
    if component.verified(home) {
        say(format!(
            "{} is already installed and its checksum is right: {}",
            component.name,
            component.file(home).display()
        ));
        return Ok(true);
    }
    for line in description(component, home) {
        say(line);
    }
    if !consent() {
        say("nothing was downloaded".to_string());
        return Ok(false);
    }
    model::download(&component.spec(), &component.dir(home), progress).await?;
    say(format!(
        "installed and verified: {}",
        component.file(home).display()
    ));
    Ok(true)
}

#[derive(Default)]
pub(crate) struct Terminal {
    shown: Option<u64>,
}

impl Talk for Terminal {
    fn say(&mut self, line: String) {
        println!("  {line}");
    }

    fn ask(&mut self, question: &str) -> String {
        use std::io::{BufRead, Write};

        print!("  {question}");
        let _ = std::io::stdout().flush();
        let mut answer = String::new();
        let _ = std::io::stdin().lock().read_line(&mut answer);
        answer
    }

    fn progress(&mut self, at: &Progress) {
        use std::io::Write;

        let percent = (at.done * 100).checked_div(at.total).unwrap_or(100);
        if self.shown.replace(percent) == Some(percent) {
            return;
        }
        print!("\r  downloading {percent:>3}%");
        if at.done >= at.total {
            println!();
        }
        let _ = std::io::stdout().flush();
    }
}

pub(crate) fn environment() -> Result<Env, String> {
    use std::io::IsTerminal;

    let home = crate::configs::jumabek_dir()
        .ok_or_else(|| "cannot resolve the home directory".to_string())?;
    let platform = Platform::current();
    let search = std::env::var_os("PATH");
    let found = |name| {
        let program = installed::program_in(Some(&home), search.as_deref(), name);
        program.is_absolute() || installed::on_path(name, search.as_deref())
    };
    Ok(Env {
        platform,
        catalog: Catalog::for_platform(platform).revised_for(&home),
        terminal: std::io::stdin().is_terminal(),
        free: bundle::free_space(&home),
        machine: Machine::inspect(),
        player_found: found("ffmpeg") && found("ffplay"),
        threads: configure::threads(std::thread::available_parallelism().map_or(4, |n| n.get())),
        home,
    })
}

pub async fn console(options: Options) -> Result<(), String> {
    let env = environment()?;
    let checker = Live {
        logs: env.home.join("logs"),
    };
    let mut talk = Terminal::default();
    run(&options, &env, &mut talk, &checker).await?;

    let here = Path::new("config.toml");
    let own = env.home.join("config.toml");
    if here.is_file() && here.canonicalize().ok() != own.canonicalize().ok() {
        talk.say(format!(
            "note: JumaBek started in this folder reads ./config.toml, not {}",
            own.display()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use sha2::{Digest, Sha256};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use crate::voice::speakers::scratch::Dir;

    const BODY: &[u8] = b"a stand-in for the speaker model";

    #[derive(Clone, Copy)]
    enum Serves {
        Whole,
        HalfThenStalls,
    }

    async fn server(serves: Serves) -> (String, Arc<AtomicUsize>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/tag/tiny.onnx", listener.local_addr().unwrap());
        let asked = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&asked);
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                count.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut request = [0u8; 4096];
                    let _ = socket.read(&mut request).await;
                    let head = format!(
                        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                        BODY.len()
                    );
                    let _ = socket.write_all(head.as_bytes()).await;
                    match serves {
                        Serves::Whole => {
                            let _ = socket.write_all(BODY).await;
                        }
                        Serves::HalfThenStalls => {
                            let _ = socket.write_all(&BODY[..BODY.len() / 2]).await;
                            let _ = socket.flush().await;
                            tokio::time::sleep(Duration::from_secs(60)).await;
                        }
                    }
                });
            }
        });
        (url, asked)
    }

    fn component(url: String, size: u64, body: &[u8]) -> Component {
        Component {
            name: "tiny",
            version: "tiny-1",
            url: url.leak(),
            size,
            sha256: model::hex(&Sha256::digest(body)).leak(),
            licence: "none",
            destination: "models/tiny",
        }
    }

    async fn run(
        component: &Component,
        home: &Path,
        agree: bool,
    ) -> (Result<bool, String>, String) {
        let mut said = String::new();
        let done = install(
            component,
            home,
            &mut || agree,
            &mut |line| {
                said.push_str(&line);
                said.push('\n');
            },
            &mut |_| {},
        )
        .await;
        (done, said)
    }

    fn files_under(path: &Path) -> Vec<std::path::PathBuf> {
        let Ok(entries) = std::fs::read_dir(path) else {
            return Vec::new();
        };
        entries
            .flatten()
            .flat_map(|entry| {
                if entry.path().is_dir() {
                    files_under(&entry.path())
                } else {
                    vec![entry.path()]
                }
            })
            .collect()
    }

    const CONFIG: &str = r#"# kept at the top
[memory]
db_path = "jumabek.db"
context_limit_tokens = 1000

[llm]
base_uri = "http://127.0.0.1:1/v1"
system_prompt_path = "./prompt.md"
model = "m"

[agent]
# about the language
language = "ru" # trailing
"#;

    #[derive(Default)]
    struct Script {
        answers: Vec<&'static str>,
        said: String,
    }

    impl Talk for Script {
        fn say(&mut self, line: String) {
            self.said.push_str(&line);
            self.said.push('\n');
        }

        fn ask(&mut self, question: &str) -> String {
            self.said.push_str(question);
            self.said.push('\n');
            if self.answers.is_empty() {
                String::new()
            } else {
                self.answers.remove(0).to_string()
            }
        }

        fn progress(&mut self, _: &Progress) {}
    }

    struct Verdict(Result<(), &'static str>);

    #[async_trait::async_trait]
    impl Checker for Verdict {
        async fn check(&self, _: &Servers) -> Result<Vec<String>, String> {
            self.0.map(|()| Vec::new()).map_err(str::to_string)
        }
    }

    fn catalog(base: &str) -> Catalog {
        let file = |name: &str| {
            let mut part = component(format!("{base}/{name}"), BODY.len() as u64, BODY);
            part.name = name.to_string().leak();
            part.destination = format!("voice/downloads/{name}").leak();
            part
        };
        let unit = |name: &str| Unit {
            name: name.to_string(),
            version: "tiny-1".to_string(),
            parts: vec![file(name)],
            kind: crate::voice::components::Kind::Files,
            unpacked: 0,
        };
        Catalog {
            whisper: Some(unit("whisper-server")),
            models: Model::ALL
                .map(|model| (model, unit(&format!("ggml-{}.bin", model.name()))))
                .to_vec(),
            speech: Some(unit("piper")),
            voices: unit("piper-voices"),
            player: None,
            speaker: file("speaker.onnx"),
        }
    }

    struct Scene {
        home: Dir,
        env: Env,
        asked: Arc<AtomicUsize>,
    }

    async fn scene(config: &str) -> Scene {
        let home = Dir::new();
        std::fs::write(home.path().join("config.toml"), config).unwrap();
        let (url, asked) = server(Serves::Whole).await;
        let base = url.rsplit_once('/').unwrap().0;
        let env = Env {
            home: home.path().to_path_buf(),
            platform: Platform::WindowsX64,
            catalog: catalog(base),
            terminal: true,
            free: Some(u64::MAX),
            machine: Machine::default(),
            player_found: true,
            threads: 4,
        };
        Scene { home, env, asked }
    }

    impl Scene {
        fn config(&self) -> String {
            std::fs::read_to_string(self.home.path().join("config.toml")).unwrap()
        }

        fn asked(&self) -> usize {
            self.asked.load(Ordering::SeqCst)
        }

        fn lay_down_programs(&self) {
            let home = self.home.path();
            let catalog = &self.env.catalog;
            let programs = [
                (catalog.whisper.as_ref(), ["Release", "whisper-server.exe"]),
                (catalog.speech.as_ref(), ["python", "python.exe"]),
            ];
            for (unit, [folder, name]) in programs {
                let Some(unit) = unit.filter(|unit| bundle::present(unit, home)) else {
                    continue;
                };
                let dir = unit.dir(home).join(folder);
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(dir.join(name), "program").unwrap();
                let files = bundle::files_under(&unit.dir(home));
                installed::add(home, &unit.name, &unit.version, &files).unwrap();
            }
        }

        async fn setup(
            &self,
            options: Options,
            answers: &[&'static str],
            verdict: Result<(), &'static str>,
        ) -> (Result<(), String>, String) {
            let mut talk = Script {
                answers: answers.to_vec(),
                said: String::new(),
            };
            let done = super::run(&options, &self.env, &mut talk, &Verdict(verdict)).await;
            self.lay_down_programs();
            (done, talk.said)
        }
    }

    fn yes() -> Options {
        Options {
            yes: true,
            ..Options::default()
        }
    }

    fn only(part: Part) -> Options {
        Options {
            part: Some(part),
            ..Options::default()
        }
    }

    #[tokio::test]
    async fn without_a_terminal_and_without_yes_nothing_is_downloaded_or_changed() {
        let mut scene = scene(CONFIG).await;
        scene.env.terminal = false;

        let (done, said) = scene.setup(Options::default(), &[], Ok(())).await;

        assert_eq!(done, Ok(()));
        assert!(said.contains("--yes"), "{said}");
        assert_eq!(files_under(scene.home.path()).len(), 1);
        assert_eq!(scene.config(), CONFIG);
    }

    #[tokio::test]
    async fn refusing_the_whole_download_fetches_nothing_and_changes_nothing() {
        let scene = scene(CONFIG).await;

        let (done, said) = scene
            .setup(Options::default(), &["", "", "", "", "n"], Ok(()))
            .await;

        assert_eq!(done, Ok(()));
        assert!(said.contains("total"), "{said}");
        assert_eq!(scene.asked(), 0);
        assert_eq!(scene.config(), CONFIG);
    }

    #[tokio::test]
    async fn your_own_server_is_written_as_an_address_without_download_or_autostart() {
        let scene = scene(CONFIG).await;

        let (done, _) = scene
            .setup(only(Part::Stt), &["2", "http://127.0.0.1:9000/t"], Ok(()))
            .await;

        assert_eq!(done, Ok(()));
        let written = scene.config();
        assert!(
            written.contains("stt_url = \"http://127.0.0.1:9000/t\""),
            "{written}"
        );
        assert!(!written.contains("voice_servers"), "{written}");
        assert_eq!(scene.asked(), 0);
    }

    #[tokio::test]
    async fn skipping_every_part_changes_nothing() {
        let scene = scene(CONFIG).await;

        let (done, _) = scene
            .setup(Options::default(), &["3", "3", "n"], Ok(()))
            .await;

        assert_eq!(done, Ok(()));
        assert_eq!(scene.asked(), 0);
        assert_eq!(scene.config(), CONFIG);
    }

    #[tokio::test]
    async fn a_wrong_hash_stops_the_setup_and_leaves_the_config() {
        let mut scene = scene(CONFIG).await;
        scene.env.catalog.whisper.as_mut().unwrap().parts[0].sha256 = "0".repeat(64).leak();

        let (done, _) = scene.setup(yes(), &[], Ok(())).await;

        assert!(done.unwrap_err().contains("checksum"));
        assert_eq!(scene.config(), CONFIG);
    }

    #[tokio::test]
    async fn too_little_disk_space_is_reported_before_anything_is_fetched() {
        let mut scene = scene(CONFIG).await;
        scene.env.free = Some(1);

        let (done, _) = scene.setup(yes(), &[], Ok(())).await;

        assert!(done.unwrap_err().contains("not enough disk space"));
        assert_eq!(scene.asked(), 0);
    }

    #[tokio::test]
    async fn an_interrupted_install_never_looks_installed() {
        let home = Dir::new();
        let (url, _) = server(Serves::HalfThenStalls).await;
        let unit = Unit {
            name: "tiny".to_string(),
            version: "tiny-1".to_string(),
            parts: vec![component(url, BODY.len() as u64, BODY)],
            kind: crate::voice::components::Kind::Files,
            unpacked: 0,
        };

        let mut say = |_| {};
        let mut progress = |_: &Progress| {};
        let cut = tokio::time::timeout(
            Duration::from_millis(700),
            bundle::install(
                &unit,
                home.path(),
                Platform::WindowsX64,
                &mut say,
                &mut progress,
            ),
        )
        .await;

        assert!(cut.is_err(), "the install finished");
        assert!(!bundle::present(&unit, home.path()));
    }

    #[tokio::test]
    async fn a_finished_setup_keeps_the_comments_of_the_config() {
        let scene = scene(CONFIG).await;

        let (done, said) = scene.setup(yes(), &[], Ok(())).await;

        assert_eq!(done, Ok(()), "{said}");
        let written = scene.config();
        for kept in ["# kept at the top", "# about the language", "# trailing"] {
            assert!(written.contains(kept), "{written}");
        }
        assert!(written.contains("[voice_servers.stt]"), "{written}");
    }

    #[tokio::test]
    async fn the_config_from_before_is_kept_as_a_snapshot() {
        let scene = scene(CONFIG).await;

        scene.setup(yes(), &[], Ok(())).await.0.unwrap();

        let saved: Vec<String> = files_under(&scene.home.path().join("backups"))
            .into_iter()
            .filter(|file| file.ends_with("config.toml"))
            .map(|file| std::fs::read_to_string(file).unwrap())
            .collect();
        assert_eq!(saved, [CONFIG]);
    }

    #[tokio::test]
    async fn a_second_run_downloads_nothing() {
        let scene = scene(CONFIG).await;
        scene.setup(yes(), &[], Ok(())).await.0.unwrap();
        let first = scene.asked();

        scene.setup(yes(), &[], Ok(())).await.0.unwrap();

        assert_eq!(scene.asked(), first);
    }

    #[tokio::test]
    async fn an_existing_server_section_is_kept_when_yes_was_given() {
        let theirs = format!("{CONFIG}\n[voice_servers.stt]\ncommand = \"/opt/mine\"\n");
        let scene = scene(&theirs).await;

        let options = Options {
            part: Some(Part::Stt),
            ..yes()
        };
        let (done, said) = scene.setup(options, &[], Ok(())).await;

        assert_eq!(done, Ok(()));
        assert!(said.contains("kept"), "{said}");
        assert_eq!(scene.config(), theirs);
    }

    #[tokio::test]
    async fn the_users_own_address_is_kept_when_yes_was_given() {
        let theirs = format!("{CONFIG}tts_url = \"http://127.0.0.1:5000/speak\"\n");
        let scene = scene(&theirs).await;

        let options = Options {
            part: Some(Part::Tts),
            ..yes()
        };
        let (done, _) = scene.setup(options, &[], Ok(())).await;

        assert_eq!(done, Ok(()));
        assert_eq!(scene.config(), theirs);
    }

    #[tokio::test]
    async fn a_failed_server_check_leaves_the_config_unchanged() {
        let scene = scene(CONFIG).await;

        let (done, _) = scene.setup(yes(), &[], Err("it broke · log there")).await;

        assert!(done.unwrap_err().contains("not changed"));
        assert_eq!(scene.config(), CONFIG);
    }

    #[tokio::test]
    async fn the_model_menu_shows_the_size_of_every_model() {
        let scene = scene(CONFIG).await;

        let (_, said) = scene.setup(only(Part::Stt), &["", "", "n"], Ok(())).await;

        let sized = said
            .lines()
            .filter(|line| line.contains("MB · word errors"))
            .count();
        assert_eq!(sized, Model::ALL.len(), "{said}");
    }

    #[tokio::test]
    async fn a_provider_that_will_change_is_named_before_the_download_question() {
        let groq = format!("{CONFIG}stt_provider = \"groq\"\n");
        let scene = scene(&groq).await;

        let (_, said) = scene.setup(only(Part::Stt), &["", "", "n"], Ok(())).await;

        let change = said.find("stt_provider: groq -> local");
        assert!(
            change.is_some_and(|at| at < said.find("Download ").unwrap()),
            "{said}"
        );
    }

    #[tokio::test]
    async fn a_config_with_windows_line_endings_keeps_them() {
        let scene = scene(&CONFIG.replace('\n', "\r\n")).await;

        scene.setup(yes(), &[], Ok(())).await.0.unwrap();

        let written = scene.config();
        assert_eq!(
            written.matches('\n').count(),
            written.matches("\r\n").count()
        );
    }

    #[tokio::test]
    async fn a_config_that_cannot_be_edited_is_refused_before_downloading() {
        let inline = CONFIG.split("[agent]").next().unwrap();
        let inline = format!("agent = {{ language = \"ru\" }}\n{inline}");
        let scene = scene(&inline).await;

        let (done, _) = scene.setup(yes(), &[], Ok(())).await;

        assert!(done.is_err());
        assert_eq!(scene.asked(), 0);
    }

    #[tokio::test]
    async fn an_explicit_model_switches_a_section_that_setup_wrote() {
        let scene = scene(CONFIG).await;
        scene.setup(yes(), &[], Ok(())).await.0.unwrap();

        let options = Options {
            part: Some(Part::Stt),
            model: Some(Model::Turbo),
            ..yes()
        };
        scene.setup(options, &[], Ok(())).await.0.unwrap();

        let written = scene.config();
        assert!(written.contains("ggml-turbo.bin"), "{written}");
    }

    #[tokio::test]
    async fn the_recognition_address_carries_the_secret_the_server_is_given() {
        let scene = scene(CONFIG).await;
        scene.setup(yes(), &[], Ok(())).await.0.unwrap();

        let config = HomeConfig::read(scene.home.path()).unwrap();
        let server = config.server(Part::Stt).unwrap();
        let secret = argument(&server, "--request-path").unwrap();

        assert!(secret.len() > 32);
        assert_eq!(
            config.agent("stt_url").unwrap(),
            format!(
                "http://127.0.0.1:{}{secret}/v1/audio/transcriptions",
                argument(&server, "--port").unwrap()
            )
        );
    }

    async fn installed_scene() -> Scene {
        let scene = scene(CONFIG).await;
        scene.setup(yes(), &[], Ok(())).await.0.unwrap();
        scene
    }

    fn rewrite_config(scene: &Scene, change: impl Fn(String) -> String) -> String {
        let changed = change(scene.config());
        std::fs::write(scene.home.path().join("config.toml"), &changed).unwrap();
        changed
    }

    fn switch_to_turbo() -> Options {
        Options {
            part: Some(Part::Stt),
            model: Some(Model::Turbo),
            ..yes()
        }
    }

    #[tokio::test]
    async fn a_foreign_program_under_the_voice_folder_is_not_replaced() {
        let scene = scene(CONFIG).await;
        let mine = scene.home.path().join("voice").join("mine");
        std::fs::create_dir_all(&mine).unwrap();
        std::fs::write(mine.join("my-server.exe"), "mine").unwrap();
        let command = mine.join("my-server.exe");
        let theirs = rewrite_config(&scene, |text| {
            format!(
                "{text}\n[voice_servers.stt]\ncommand = '{}'\nargs = [\"--port\", \"9123\"]\n",
                command.display()
            )
        });

        let options = Options {
            model: Some(Model::Small),
            ..switch_to_turbo()
        };
        let (_, said) = scene.setup(options, &[], Ok(())).await;

        assert!(said.contains("kept"), "{said}");
        assert_eq!(scene.config(), theirs);
    }

    #[tokio::test]
    async fn switching_the_model_keeps_the_arguments_the_user_added() {
        let scene = installed_scene().await;
        rewrite_config(&scene, |text| {
            text.replace("\"-l\", \"auto\"", "\"-l\", \"auto\", \"--my-flag\"")
        });

        scene.setup(switch_to_turbo(), &[], Ok(())).await.0.unwrap();

        let written = scene.config();
        assert!(
            written.contains("--my-flag") && written.contains("ggml-turbo.bin"),
            "{written}"
        );
    }

    #[tokio::test]
    async fn a_kept_section_without_a_secret_path_is_said_to_be_unprotected() {
        let scene = installed_scene().await;
        rewrite_config(&scene, |text| {
            text.replace("\"--request-path\"", "\"--other\"")
        });

        let (_, said) = scene.setup(yes(), &[], Ok(())).await;

        assert!(said.contains("unprotected"), "{said}");
    }

    #[tokio::test]
    async fn refusing_consent_downloads_nothing() {
        let home = Dir::new();
        let (url, asked) = server(Serves::Whole).await;
        let tiny = component(url, BODY.len() as u64, BODY);

        let (done, said) = run(&tiny, home.path(), false).await;

        assert_eq!(done, Ok(false));
        assert!(
            said.contains(tiny.url) && said.contains("licence"),
            "{said}"
        );
        assert_eq!(asked.load(Ordering::SeqCst), 0);
        assert!(files_under(home.path()).is_empty());
    }

    #[tokio::test]
    async fn an_agreed_download_is_put_in_place() {
        let home = Dir::new();
        let (url, _) = server(Serves::Whole).await;
        let tiny = component(url, BODY.len() as u64, BODY);

        let (done, _) = run(&tiny, home.path(), true).await;

        assert_eq!(done, Ok(true));
        assert_eq!(std::fs::read(tiny.file(home.path())).unwrap(), BODY);
    }

    #[tokio::test]
    async fn a_wrong_hash_is_refused_and_leaves_no_file() {
        let home = Dir::new();
        let (url, _) = server(Serves::Whole).await;
        let tiny = component(url, BODY.len() as u64, b"something else");

        let (done, _) = run(&tiny, home.path(), true).await;

        assert!(done.unwrap_err().contains("checksum"));
        assert!(files_under(home.path()).is_empty());
    }

    #[tokio::test]
    async fn a_wrong_size_is_refused_and_leaves_no_file() {
        let home = Dir::new();
        let (url, _) = server(Serves::Whole).await;
        let tiny = component(url, BODY.len() as u64 - 1, BODY);

        let (done, _) = run(&tiny, home.path(), true).await;

        assert!(done.unwrap_err().contains("bigger than pinned"));
        assert!(files_under(home.path()).is_empty());
    }

    #[tokio::test]
    async fn a_valid_file_that_is_already_there_is_not_downloaded_again() {
        let home = Dir::new();
        let (url, asked) = server(Serves::Whole).await;
        let tiny = component(url, BODY.len() as u64, BODY);
        run(&tiny, home.path(), true).await.0.unwrap();

        let (done, said) = run(&tiny, home.path(), true).await;

        assert_eq!(done, Ok(true));
        assert!(said.contains("already installed"), "{said}");
        assert_eq!(asked.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn an_interrupted_download_leaves_no_usable_file() {
        let home = Dir::new();
        let (url, _) = server(Serves::HalfThenStalls).await;
        let tiny = component(url, BODY.len() as u64, BODY);

        let cut = tokio::time::timeout(Duration::from_millis(700), run(&tiny, home.path(), true));

        assert!(cut.await.is_err(), "the download finished");
        assert!(!tiny.file(home.path()).exists());
        assert!(!tiny.verified(home.path()));
    }
}
