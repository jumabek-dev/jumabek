use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::configs::{self, VoiceServer};
use crate::voice::bundle;
use crate::voice::check::{Checker, Live, Servers};
use crate::voice::components::{Component, Model, Unit};
use crate::voice::configure::{Change, Existing, HomeConfig, Part, written_by_setup};
use crate::voice::installed::{self, Entry};
use crate::voice::setup::{self, Env, Talk, Terminal, confirmed, megabytes};

const PRUNED: [&str; 8] = [
    "whisper-server",
    "whisper-model-small",
    "whisper-model-medium",
    "whisper-model-turbo",
    "piper",
    "piper-voices",
    "piper-server",
    "ffmpeg",
];
const SPEAKER_NAME: &str = "speaker-campplus";

#[derive(Debug, Clone, Copy, Default)]
pub struct Options {
    pub check: bool,
    pub yes: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Section {
    command: String,
    args: Vec<String>,
    dir: Option<String>,
}

impl Section {
    fn of(server: &VoiceServer) -> Section {
        Section {
            command: server.command.clone(),
            args: server.args.clone(),
            dir: server.dir.clone(),
        }
    }

    fn server(&self) -> VoiceServer {
        VoiceServer {
            command: self.command.clone(),
            args: self.args.clone(),
            dir: self.dir.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Switch {
    before: Section,
    after: Section,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Memo {
    by: String,
    #[serde(default)]
    stt: Option<Switch>,
    #[serde(default)]
    tts: Option<Switch>,
    #[serde(default)]
    switched: Vec<String>,
    #[serde(default)]
    previous: BTreeMap<String, String>,
}

fn memo_path(home: &Path) -> PathBuf {
    home.join("voice").join("previous.json")
}

fn memo(home: &Path) -> Memo {
    std::fs::read_to_string(memo_path(home))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn remember(home: &Path, memo: &Memo) -> Result<(), String> {
    let target = memo_path(home);
    let staging = target.with_extension("json.partial");
    let text = serde_json::to_string_pretty(memo)
        .map_err(|e| format!("cannot note the version before: {e}"))?;
    std::fs::write(&staging, text)
        .and_then(|()| std::fs::rename(&staging, &target))
        .map_err(|e| format!("cannot note the version before: {e}"))
}

#[derive(Debug, Clone)]
struct Step {
    name: String,
    from: String,
    to: String,
    unit: Option<Unit>,
}

#[derive(Debug, Default)]
struct Plan {
    steps: Vec<Step>,
    stt: Option<(VoiceServer, VoiceServer)>,
    tts: Option<(VoiceServer, VoiceServer)>,
    script: bool,
    repair: bool,
    new_speaker: Option<String>,
    notes: Vec<String>,
}

impl Plan {
    fn add(&mut self, unit: &Unit, from: String) {
        if !self.steps.iter().any(|step| step.name == unit.name) {
            self.steps.push(Step {
                name: unit.name.clone(),
                from,
                to: unit.version.clone(),
                unit: Some(unit.clone()),
            });
        }
    }

    fn outdated(&self) -> bool {
        !self.steps.is_empty() || self.repair || self.new_speaker.is_some()
    }
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn resolved(dir: Option<&str>, file: &str) -> PathBuf {
    let file = configs::expand_tilde(file);
    match dir {
        Some(dir) if file.is_relative() => configs::expand_tilde(dir).join(file),
        _ => file,
    }
}

fn after_flag(server: &VoiceServer, flags: &[&str]) -> Option<usize> {
    server
        .args
        .iter()
        .position(|arg| flags.contains(&arg.as_str()))
        .map(|at| at + 1)
        .filter(|at| *at < server.args.len())
}

fn differs(unit: &Unit, found: &Path, wanted: &Path, home: &Path) -> bool {
    !installed::same_path(found, wanted) || !bundle::present(unit, home)
}

fn version_at(home: &Path, path: &Path, fallback: &str) -> String {
    installed::holding(home, path).map_or_else(|| fallback.to_string(), |entry| entry.version)
}

fn plan_recognition(env: &Env, old: &VoiceServer, plan: &mut Plan) {
    let home = &env.home;
    let mut new = old.clone();
    let mut touched = false;
    if let (Some(unit), Some(wanted)) = (&env.catalog.whisper, setup::whisper_program(env)) {
        let command = configs::expand_tilde(&old.command);
        if differs(unit, &command, &wanted, home) {
            plan.add(unit, version_at(home, &command, &unit.version));
            new.command = text(&wanted);
            touched = true;
        }
    }
    if let Some(at) = after_flag(old, &["-m", "--model"]) {
        let file = resolved(old.dir.as_deref(), &old.args[at]);
        let ours = installed::holding(home, &file).and_then(|entry| {
            let size = Model::ALL
                .into_iter()
                .find(|size| entry.component == format!("whisper-model-{}", size.name()))?;
            Some((env.catalog.model(size)?, entry.version))
        });
        if let Some((unit, from)) = ours
            && let Some(part) = unit.parts.first()
        {
            let wanted = unit.dir(home).join(part.file_name());
            if differs(unit, &file, &wanted, home) {
                plan.add(unit, from);
                if configs::expand_tilde(&old.args[at]).is_absolute() {
                    new.args[at] = text(&wanted);
                } else {
                    new.args[at] = part.file_name().to_string();
                    new.dir = Some(text(&unit.dir(home)));
                }
                touched = true;
            }
        }
    }
    if touched {
        plan.stt = Some((old.clone(), new));
    }
}

fn plan_speech(env: &Env, old: &VoiceServer, plan: &mut Plan) {
    let home = &env.home;
    let mut new = old.clone();
    let mut touched = false;
    if let Some(unit) = &env.catalog.speech {
        let command = configs::expand_tilde(&old.command);
        let wanted = bundle::python_in(&unit.dir(home), env.platform);
        if differs(unit, &command, &wanted, home) {
            plan.add(unit, version_at(home, &command, &unit.version));
            new.command = text(&wanted);
            touched = true;
        }
    }
    let script = bundle::script_dir(home).join("server.py");
    let current = old
        .args
        .iter()
        .position(|arg| installed::owns(home, "piper-server", Path::new(arg)));
    if let Some(at) = current {
        let found = PathBuf::from(&old.args[at]);
        if !installed::same_path(&found, &script) || !script.is_file() {
            let folder = |path: &Path| {
                path.parent()
                    .and_then(Path::file_name)
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default()
            };
            plan.steps.push(Step {
                name: "piper-server".to_string(),
                from: folder(&found),
                to: folder(&script),
                unit: None,
            });
            new.args[at] = text(&script);
            let beside = old.dir.as_deref().zip(found.parent());
            if beside.is_some_and(|(dir, parent)| installed::same_path(Path::new(dir), parent)) {
                new.dir = script.parent().map(text);
            }
            plan.script = true;
            touched = true;
        }
    }
    if let Some(at) = after_flag(old, &["--voices"]) {
        let found = resolved(old.dir.as_deref(), &old.args[at]);
        let ours =
            installed::holding(home, &found).filter(|entry| entry.component == "piper-voices");
        if let Some(entry) = ours {
            let unit = &env.catalog.voices;
            let wanted = unit.dir(home);
            if differs(unit, &found, &wanted, home) {
                plan.add(unit, entry.version);
                new.args[at] = text(&wanted);
                touched = true;
            }
        }
    }
    if touched {
        plan.tts = Some((old.clone(), new));
    }
}

fn latest_of(home: &Path, component: &str) -> Option<Entry> {
    installed::load(home)
        .components
        .into_iter()
        .rev()
        .find(|entry| entry.component == component)
}

fn work_out(env: &Env, config: &HomeConfig) -> Plan {
    let home = &env.home;
    let mut plan = Plan::default();
    for (part, recognition) in [(Part::Stt, true), (Part::Tts, false)] {
        let Existing::Ours(server) = config.existing(part, home) else {
            continue;
        };
        let mut found = Plan::default();
        if recognition {
            plan_recognition(env, &server, &mut found);
        } else {
            plan_speech(env, &server, &mut found);
        }
        if found.outdated()
            && let Some(why) = env.machine.lacks(env.platform, recognition)
        {
            plan.notes
                .push(format!("{} is left as it is: {why}", part.title()));
            continue;
        }
        plan.steps.append(&mut found.steps);
        plan.stt = found.stt.or(plan.stt);
        plan.tts = found.tts.or(plan.tts);
        plan.script |= found.script;
    }
    if !env.player_found
        && let Some(unit) = &env.catalog.player
        && let Some(latest) = latest_of(home, &unit.name)
        && (latest.version != unit.version || !bundle::present(unit, home))
    {
        plan.add(unit, latest.version);
    }
    let built_in = config
        .agent("speaker_provider")
        .is_some_and(|provider| provider.eq_ignore_ascii_case("local"))
        && config.agent("speaker_url").is_none();
    if built_in && let Some(latest) = latest_of(home, SPEAKER_NAME) {
        let speaker = &env.catalog.speaker;
        if latest.version != speaker.version {
            plan.new_speaker = Some(latest.version);
        } else {
            plan.repair = !speaker.verified(home);
        }
    }
    plan
}

fn describe_part(part: &Component, talk: &mut dyn Talk) {
    talk.say(format!(
        "    {} {} · {} · {}",
        part.name,
        part.version,
        megabytes(part.size),
        part.licence
    ));
    talk.say(format!("      {}", part.url));
}

fn downloads<'a>(env: &'a Env, plan: &'a Plan) -> Vec<&'a Component> {
    plan.steps
        .iter()
        .filter_map(|step| step.unit.as_ref())
        .filter(|unit| !bundle::present(unit, &env.home))
        .flat_map(|unit| &unit.parts)
        .chain(plan.repair.then_some(&env.catalog.speaker))
        .filter(|part| !part.verified(&env.home))
        .collect()
}

fn describe(env: &Env, plan: &Plan, talk: &mut dyn Talk) {
    for note in &plan.notes {
        talk.say(note.clone());
    }
    for step in &plan.steps {
        let ready = step
            .unit
            .as_ref()
            .is_none_or(|unit| bundle::present(unit, &env.home));
        let how = match (&step.unit, ready) {
            (None, _) => " (comes with JumaBek, nothing to download)",
            (_, true) => " (already downloaded)",
            _ => "",
        };
        talk.say(format!("  {} {} -> {}{how}", step.name, step.from, step.to));
        if let Some(unit) = step.unit.as_ref().filter(|_| !ready) {
            unit.parts.iter().for_each(|part| describe_part(part, talk));
        }
    }
    if plan.repair {
        talk.say(format!(
            "  {} is damaged or missing and is put back",
            SPEAKER_NAME
        ));
        describe_part(&env.catalog.speaker, talk);
    }
    if let Some(from) = &plan.new_speaker {
        talk.say(format!(
            "  {SPEAKER_NAME} {from} -> {} (a different model: every enrolled voice must be \
             enrolled again; it is asked about on its own)",
            env.catalog.speaker.version
        ));
    }
}

async fn fetch_speaker(env: &Env, talk: &mut dyn Talk) -> Result<(), String> {
    let speaker = &env.catalog.speaker;
    setup::install(speaker, &env.home, &mut || true, &mut |_| {}, &mut |at| {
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
    Ok(())
}

async fn switch(
    env: &Env,
    config: &HomeConfig,
    plan: &Plan,
    talk: &mut dyn Talk,
    checker: &dyn Checker,
) -> Result<(), String> {
    for step in &plan.steps {
        let Some(unit) = &step.unit else {
            continue;
        };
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
    if plan.script {
        bundle::write_server_script(&env.home)?;
    }
    if plan.repair {
        fetch_speaker(env, talk).await?;
    }
    if plan.stt.is_none() && plan.tts.is_none() {
        return Ok(());
    }

    let server = |part: Part, planned: &Option<(VoiceServer, VoiceServer)>| {
        planned.as_ref().map(|(_, new)| new.clone()).or_else(|| {
            match config.existing(part, &env.home) {
                Existing::Ours(server) => Path::new(&server.command).is_file().then_some(server),
                _ => None,
            }
        })
    };
    let servers = Servers {
        stt: server(Part::Stt, &plan.stt),
        tts: server(Part::Tts, &plan.tts),
    };
    talk.say("trying the servers with a real request".to_string());
    let lines = checker.check(&servers).await?;
    lines.into_iter().for_each(|line| talk.say(line));

    let changes: Vec<Change> = [(Part::Stt, &plan.stt), (Part::Tts, &plan.tts)]
        .into_iter()
        .filter_map(|(part, planned)| {
            let (_, new) = planned.as_ref()?;
            Some(Change::Repoint {
                part,
                server: new.clone(),
            })
        })
        .collect();
    if let Some(snapshot) = config.save_as(&env.home, &changes, "before-voice-update")? {
        talk.say(format!(
            "written to {} (the file before is snapshot {snapshot})",
            env.home.join("config.toml").display()
        ));
        talk.say("restart JumaBek, or turn voice off and on, to use it".to_string());
    }
    Ok(())
}

fn note_the_switch(env: &Env, plan: &Plan, speaker_from: Option<&str>) -> Result<(), String> {
    let mut memo = memo(&env.home);
    if memo.by != crate::update::CURRENT {
        memo.by = crate::update::CURRENT.to_string();
        memo.stt = None;
        memo.tts = None;
        memo.switched.clear();
    }
    for (slot, planned) in [(&mut memo.stt, &plan.stt), (&mut memo.tts, &plan.tts)] {
        if let Some((old, new)) = planned {
            let before = slot
                .as_ref()
                .map_or_else(|| Section::of(old), |switch| switch.before.clone());
            *slot = Some(Switch {
                before,
                after: Section::of(new),
            });
        }
    }
    let changed = plan
        .steps
        .iter()
        .filter(|step| step.from != step.to)
        .map(|step| (step.name.as_str(), step.from.as_str()))
        .chain(speaker_from.map(|from| (SPEAKER_NAME, from)));
    for (name, from) in changed {
        memo.previous.insert(name.to_string(), from.to_string());
        if !memo.switched.iter().any(|one| one == name) {
            memo.switched.push(name.to_string());
        }
    }
    for step in &plan.steps {
        installed::promote(&env.home, &step.name, &step.to)?;
    }
    remember(&env.home, &memo)
}

fn folder_of(home: &Path, entry: &Entry) -> Option<PathBuf> {
    if !PRUNED.contains(&entry.component.as_str()) {
        return None;
    }
    let folder = entry
        .folder()
        .filter(|folder| installed::belongs(folder, &entry.version))?;
    let voice = home.join("voice");
    let component = voice.join(&entry.component);
    let path = component.join(folder);
    let real = [&voice, &component, &path].into_iter().all(|one| {
        std::fs::symlink_metadata(one)
            .is_ok_and(|found| found.is_dir() && !found.file_type().is_symlink())
    });
    let expected = voice
        .canonicalize()
        .ok()?
        .join(&entry.component)
        .join(folder);
    let found = path.canonicalize().ok()?;
    let inside = found.parent() == Some(component.canonicalize().ok()?.as_path());
    (real && inside && found == expected).then_some(path)
}

fn strings(value: &toml::Value, into: &mut Vec<String>) {
    match value {
        toml::Value::String(text) => into.push(text.clone()),
        toml::Value::Array(items) => items.iter().for_each(|item| strings(item, into)),
        toml::Value::Table(table) => table.iter().for_each(|(_, item)| strings(item, into)),
        _ => {}
    }
}

fn comparable(text: &str) -> String {
    let text = text.replace('\\', "/");
    if cfg!(windows) {
        text.to_lowercase()
    } else {
        text
    }
}

fn referenced(config: &toml::Value, folder: &Path) -> bool {
    let Ok(canonical) = folder.canonicalize() else {
        return true;
    };
    let mut all = Vec::new();
    strings(config, &mut all);
    let dirs: Vec<PathBuf> = all.iter().map(|one| configs::expand_tilde(one)).collect();
    let named = comparable(&text(folder));
    let names_it = |one: &String| {
        let one = comparable(one);
        one.match_indices(&named).any(|(at, _)| {
            one[at + named.len()..]
                .chars()
                .next()
                .is_none_or(|next| next == '/' || next == '"' || next.is_whitespace())
        })
    };
    all.iter().any(names_it)
        || dirs.iter().enumerate().any(|(at, one)| {
            let inside = |path: &Path| {
                path.is_absolute()
                    && path
                        .canonicalize()
                        .is_ok_and(|found| found.starts_with(&canonical))
            };
            inside(one)
                || dirs
                    .iter()
                    .enumerate()
                    .any(|(other, dir)| other != at && dir.is_absolute() && inside(&dir.join(one)))
        })
}

fn only_recorded_files(home: &Path, folder: &Path, entry: &Entry) -> bool {
    let listed: std::collections::HashSet<PathBuf> =
        entry.files.iter().map(|file| home.join(file)).collect();
    bundle::files_under(folder)
        .iter()
        .all(|file| listed.contains(file))
}

fn delete(folder: &Path) -> std::io::Result<()> {
    let mut name = folder.file_name().unwrap_or_default().to_os_string();
    name.push(".removing");
    let aside = folder.with_file_name(name);
    std::fs::rename(folder, &aside)?;
    std::fs::remove_dir_all(&aside).inspect_err(|_| {
        let _ = std::fs::rename(&aside, folder);
    })
}

fn prune(
    env: &Env,
    remove: &dyn Fn(&Path) -> std::io::Result<()>,
    say: &mut dyn FnMut(String),
) -> Result<(), String> {
    let home = &env.home;
    let Some(config) = HomeConfig::read(home)
        .ok()
        .and_then(|config| config.everything())
    else {
        return Ok(());
    };
    let memo = memo(home);
    let record = installed::load(home);
    let catalog = &env.catalog;
    let pinned: Vec<(&str, &str)> = catalog
        .whisper
        .iter()
        .chain(&catalog.speech)
        .chain(&catalog.player)
        .chain([&catalog.voices])
        .chain(catalog.models.iter().map(|(_, unit)| unit))
        .map(|unit| (unit.name.as_str(), unit.version.as_str()))
        .collect();
    let mut kept: Vec<PathBuf> = Vec::new();
    for name in PRUNED {
        let versions: Vec<&Entry> = record
            .components
            .iter()
            .filter(|entry| entry.component == name)
            .collect();
        let Some(current) = versions.last() else {
            continue;
        };
        let previous = memo
            .previous
            .get(name)
            .and_then(|version| record.entry(name, version))
            .filter(|entry| entry.version != current.version)
            .or_else(|| versions.iter().rev().nth(1).copied());
        let pinned = pinned
            .iter()
            .filter(|(unit, _)| *unit == name)
            .filter_map(|(_, version)| record.entry(name, version));
        kept.extend(
            [Some(*current), previous]
                .into_iter()
                .flatten()
                .chain(pinned)
                .filter_map(|entry| folder_of(home, entry))
                .filter_map(|folder| folder.canonicalize().ok()),
        );
    }
    for entry in &record.components {
        let Some(folder) = folder_of(home, entry) else {
            continue;
        };
        let Ok(canonical) = folder.canonicalize() else {
            continue;
        };
        if kept.contains(&canonical) || referenced(&config, &folder) {
            continue;
        }
        if !only_recorded_files(home, &folder, entry) {
            say(format!(
                "left {}: it holds files JumaBek did not put there",
                folder.display()
            ));
            continue;
        }
        match remove(&folder) {
            Ok(()) => {
                installed::forget(home, &entry.component, &entry.version)?;
                say(format!(
                    "removed the old {} {}",
                    entry.component, entry.version
                ));
            }
            Err(e) => say(format!(
                "could not remove {} yet ({e}); it is probably in use and is tried again next time",
                folder.display()
            )),
        }
    }
    Ok(())
}

pub async fn run(
    options: &Options,
    env: &Env,
    talk: &mut dyn Talk,
    checker: &dyn Checker,
) -> Result<(), String> {
    if installed::load(&env.home).components.is_empty() {
        talk.say(
            "JumaBek has installed no voice parts, so there is nothing to update \
             (`jumabek voice setup` installs them)"
                .to_string(),
        );
        return Ok(());
    }
    let config = HomeConfig::read(&env.home)?;
    let plan = work_out(env, &config);
    let asking = env.terminal && !options.yes;
    let may_change = !options.check && (env.terminal || options.yes);

    if !plan.outdated() {
        for note in &plan.notes {
            talk.say(note.clone());
        }
        if plan.notes.is_empty() {
            talk.say("the voice parts JumaBek installed are up to date".to_string());
        }
        if may_change {
            prune(env, &delete, &mut |line| talk.say(line))?;
        }
        return Ok(());
    }

    talk.say("voice parts to update:".to_string());
    describe(env, &plan, talk);
    if !may_change {
        talk.say(if options.check {
            "`jumabek voice update` does it; nothing was changed".to_string()
        } else {
            "there is nobody to ask, so nothing was changed: run `jumabek voice update` in a \
             terminal, or with --yes"
                .to_string()
        });
        return Ok(());
    }

    let mut agreed = !plan.steps.is_empty() || plan.repair;
    if agreed {
        let parts = downloads(env, &plan);
        let total: u64 = parts.iter().map(|part| part.size).sum();
        let unpacked: u64 = plan
            .steps
            .iter()
            .filter_map(|step| step.unit.as_ref())
            .filter(|unit| !bundle::present(unit, &env.home))
            .map(|unit| unit.unpacked)
            .sum();
        if let Some(free) = env.free
            && free < total + unpacked
        {
            return Err(format!(
                "not enough disk space: {} are needed and {} are free; nothing was changed",
                megabytes(total + unpacked),
                megabytes(free)
            ));
        }
        if asking {
            let question = if total == 0 {
                "Switch to them?".to_string()
            } else {
                format!("Download {} and switch to them?", megabytes(total))
            };
            agreed = confirmed(talk, &question);
        }
        if agreed {
            if let Err(e) = switch(env, &config, &plan, talk, checker).await {
                for step in &plan.steps {
                    let _ = installed::promote(&env.home, &step.name, &step.from);
                }
                return Err(format!(
                    "{e}\nthe config was not changed and the version before is still in use"
                ));
            }
            note_the_switch(env, &plan, None)?;
        } else {
            talk.say("nothing was changed".to_string());
        }
    }

    if let Some(from) = &plan.new_speaker {
        if !asking {
            talk.say(
                "the speaker model was not changed: run `jumabek voice update` in a terminal to \
                 decide, because everybody must enrol again afterwards. Speaker recognition may \
                 not work until then"
                    .to_string(),
            );
        } else {
            describe_part(&env.catalog.speaker, talk);
            if confirmed(
                talk,
                "Update the speaker model? Everybody must enrol their voice again afterwards.",
            ) {
                fetch_speaker(env, talk).await?;
                note_the_switch(env, &Plan::default(), Some(from))?;
                talk.say("enrol every voice again: `jumabek voice enroll <name>`".to_string());
                agreed = true;
            } else {
                talk.say("the speaker model was left as it is".to_string());
            }
        }
    }
    if agreed {
        prune(env, &delete, &mut |line| talk.say(line))?;
    }
    Ok(())
}

fn component_at(home: &Path, path: &Path) -> Option<String> {
    installed::holding(home, path).map(|entry| entry.component)
}

fn recorded_folder(home: &Path, path: &Path) -> Option<String> {
    let entry = installed::holding(home, path)?;
    let folder = home
        .join("voice")
        .join(&entry.component)
        .join(entry.folder()?);
    (path.is_dir() && installed::same_path(&folder, path)).then_some(entry.component)
}

fn may_restore(part: Part, before: &Section, now: &Section, home: &Path) -> bool {
    let old = before.server();
    let new = now.server();
    let program = match part {
        Part::Stt => "whisper-server",
        _ => "piper",
    };
    let command = configs::expand_tilde(&old.command);
    if old.args.len() != new.args.len()
        || !command.is_file()
        || !installed::owns(home, program, &command)
        || !written_by_setup(part, &old, home)
    {
        return false;
    }
    let model = match part {
        Part::Stt => after_flag(&new, &["-m", "--model"]),
        _ => None,
    };
    let voices = match part {
        Part::Tts => after_flag(&new, &["--voices"]),
        _ => None,
    };
    let script = match part {
        Part::Tts => new
            .args
            .iter()
            .position(|arg| installed::owns(home, "piper-server", Path::new(arg))),
        _ => None,
    };
    let args_hold = (0..old.args.len()).all(|at| {
        let value = &old.args[at];
        let moved = old.dir != new.dir && configs::expand_tilde(value).is_relative();
        if *value == new.args[at] && !(model == Some(at) && moved) {
            return true;
        }
        if model == Some(at) {
            let file = resolved(old.dir.as_deref(), value);
            let current = resolved(new.dir.as_deref(), &new.args[at]);
            return file.is_file()
                && component_at(home, &file).is_some_and(|found| {
                    found.starts_with("whisper-model-")
                        && component_at(home, &current) == Some(found)
                });
        }
        if voices == Some(at) {
            let dir = resolved(old.dir.as_deref(), value);
            return recorded_folder(home, &dir).as_deref() == Some("piper-voices");
        }
        script == Some(at)
            && Path::new(value).is_file()
            && installed::owns(home, "piper-server", Path::new(value))
    });
    let dir_holds = old.dir == new.dir
        || old.dir.as_deref().is_some_and(|dir| {
            recorded_folder(home, &configs::expand_tilde(dir)).is_some_and(|found| match part {
                Part::Stt => found.starts_with("whisper-model-"),
                _ => found == "piper-server",
            })
        });
    args_hold && dir_holds
}

pub fn roll_back(home: &Path) -> Vec<String> {
    let memo = memo(home);
    if memo.by != crate::update::CURRENT {
        return Vec::new();
    }
    let mut lines = Vec::new();
    let config = match HomeConfig::read(home) {
        Ok(config) => config,
        Err(e) => return vec![format!("{e}; then run `jumabek voice setup`")],
    };
    let mut changes = Vec::new();
    for (part, switch) in [(Part::Stt, &memo.stt), (Part::Tts, &memo.tts)] {
        let Some(switch) = switch else {
            continue;
        };
        let now = config.server(part).map(|server| Section::of(&server));
        if now.as_ref() == Some(&switch.before) {
            continue;
        }
        if let Some(now) = now.filter(|now| *now == switch.after)
            && may_restore(part, &switch.before, &now, home)
        {
            changes.push(Change::Repoint {
                part,
                server: switch.before.server(),
            });
        } else {
            lines.push(format!(
                "{} could not be put back as it was: run `jumabek voice setup {}` and answer y \
                 when asked to replace the section",
                part.title(),
                part.key()
            ));
        }
    }
    match config.save_as(home, &changes, "before-voice-rollback") {
        Ok(Some(_)) => lines.push("the voice settings went back to the version before".to_string()),
        Ok(None) => {}
        Err(e) => lines.push(format!("{e}; run `jumabek voice setup`")),
    }
    for name in &memo.switched {
        if name == SPEAKER_NAME {
            lines.push(
                "the speaker model was updated too: run `jumabek voice setup speaker`".to_string(),
            );
        } else if let Some(version) = memo.previous.get(name)
            && let Err(e) = installed::promote(home, name, version)
        {
            lines.push(e);
        }
    }
    let _ = std::fs::remove_file(memo_path(home));
    lines
}

fn environment() -> Result<Env, String> {
    let mut env = setup::environment()?;
    let search = std::env::var_os("PATH");
    env.player_found = ["ffmpeg", "ffplay"]
        .into_iter()
        .all(|name| installed::on_path(name, search.as_deref()));
    Ok(env)
}

struct Collected(Vec<String>);

impl Talk for Collected {
    fn say(&mut self, line: String) {
        self.0.push(line);
    }

    fn ask(&mut self, _: &str) -> String {
        String::new()
    }

    fn progress(&mut self, _: &crate::embedding::model::Progress) {}
}

pub fn outdated_lines() -> Vec<String> {
    let Ok(env) = environment() else {
        return Vec::new();
    };
    if installed::load(&env.home).components.is_empty() {
        return Vec::new();
    }
    let Ok(config) = HomeConfig::read(&env.home) else {
        return Vec::new();
    };
    let plan = work_out(&env, &config);
    let mut said = Collected(Vec::new());
    if plan.outdated() {
        said.say("voice parts older than this version of JumaBek pins:".to_string());
        describe(&env, &plan, &mut said);
    }
    said.0
}

pub async fn console(options: Options) -> Result<(), String> {
    let env = environment()?;
    let checker = Live {
        logs: env.home.join("logs"),
    };
    run(&options, &env, &mut Terminal::default(), &checker).await
}

#[cfg(test)]
mod tests;
