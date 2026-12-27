mod cli_args;
mod configs;
mod core;
mod diag;
mod doctor;
mod embedding;
mod error;
mod interfaces;
mod knowledge;
mod memory;
mod skill_layer;
mod supervisor;
#[cfg(test)]
mod test_support;
mod token_counter;
mod update;
mod voice;

use std::sync::Arc;

use clap::Parser;

use cli_args::{Args, Manage, Mode, SecretAction};
use configs::Config;
use core::agent::Agent;
use core::jobs::JobStore;
use core::scheduler::{Notifier, PlainNotifier, Scheduler, SharedNotifier};
use error::{JumabekError, JumabekResult};
use interfaces::UserInterface;
use interfaces::cli::Cli;
use interfaces::tui;
use juma_tui::commands::{self, Surface};
use memory::Memory;
use skill_layer::{SkillRegistry, loader};
use supervisor::Supervisor;
use voice::Voice;

enum Command {
    Task(String),
    Switch(Mode),
    Work(Option<core::work_mode::WorkMode>),
    Decide {
        id: String,
        reply: core::asking::Reply,
    },
    Waiting,
    Agents,
    Attach(String),
    Detach,
    Watch,
    Steer(Steering, String),
    Sessions,
    Session(i64),
    SessionEdit(i64, String),
    SecretSet(String),
    SecretList,
    SecretRemove(String),
    SecretAnswer(String),
    SetSetting {
        path: String,
        value: String,
    },
    ShowConfig,
    Help(Option<String>),
    Skills,
    Doctor,
    Backups,
    Restore(String),
    Memory(String),
    Project(String),
    Kb(String),
    Mic,
    VoiceEnroll(String),
    VoiceSpeakers,
    VoiceForget(String),
    Update {
        check: bool,
    },
    Quit,
    Refused(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Steering {
    Stop,
    Pause,
    Resume,
}

#[tokio::main]
async fn main() -> JumabekResult<()> {
    let args = Args::parse();

    if let Some(command) = &args.command {
        return manage(command).await;
    }

    if args.demo {
        return Ok(juma_tui::term::run_demo(
            env!("CARGO_PKG_VERSION"),
            juma_tui::theme::from_env(),
        )?);
    }

    if let Some(flag) = args.flag_like_task() {
        return Err(JumabekError::ConfigError(format!(
            "'{}' was read as the text of a task, not as an option. Anything after `--` is \
             treated as a task. For voice mode use: jumabek --voice",
            flag
        )));
    }

    let (mut config, config_path) = Config::load()?;

    let prompt_status = core::prompt_version::reconcile(&config.system_prompt_file);
    if prompt_status == core::prompt_version::Status::Updated {
        config.system_prompt = core::prompt_version::RELEASE.to_string();
    }

    let one_shot = args.one_shot_task();
    let requested = args.requested_mode();
    let configured = match requested {
        Some(_) => core::task::InterfaceMode::Cli,
        None => config.interface_mode()?,
    };
    let is_terminal = {
        use std::io::IsTerminal;
        std::io::stdin().is_terminal() && std::io::stdout().is_terminal()
    };
    let mut mode =
        cli_args::choose_interface(requested, configured, one_shot.is_some(), is_terminal);

    let started_at = chrono::Utc::now().to_rfc3339();
    let mut cockpit: Option<tui::Pending> = None;
    let mut cockpit_shared: Option<Arc<tui::Shared>> = None;
    let (mut ui, notifier) = if mode == Mode::Tui {
        let (cockpit_ui, pending) = tui::channel();
        let notifier = pending.notifier();
        cockpit_shared = Some(cockpit_ui.shared());
        cockpit = Some(pending);
        (Box::new(cockpit_ui) as Box<dyn UserInterface>, notifier)
    } else {
        build_ui(mode)?
    };
    let notifier = Arc::new(SharedNotifier::new(notifier));

    let mut servers = voice::servers::for_session(
        &config,
        one_shot.is_some(),
        Arc::clone(&notifier) as Arc<dyn Notifier>,
    );

    if !config.llm.intelligence.enabled() {
        ui.show_status(
            "warning · roles share one model: [llm.intelligence] does not name low, medium and \
             high, so every role answers with [llm].model",
        )
        .await?;
    }

    if one_shot.is_none() {
        ui.banner().await?;
        ui.show_status(&format!("config {}", config_path.display()))
            .await?;
        ui.show_status(&format!("interface {}", mode.as_str()))
            .await?;
        ui.show_status(&format!(
            "work mode {}",
            args.work_mode.unwrap_or(config.agent.mode)
        ))
        .await?;
        ui.show_status(&format!("{} · {}", config.llm.base_uri, config.llm.model))
            .await?;

        if let Some(note) = prompt_status.note() {
            ui.show_status(&note).await?;
        }
    }

    let watchdog = Supervisor::open()?;
    watchdog.log_event(&format!("startup in {} mode", mode.as_str()));

    let mut memory = Memory::open(&config.db_path(), mode.as_interface_mode().as_str()).await?;

    if config.memory.retrieval {
        match memory.start_retrieval().await {
            Ok(None) => {}
            Ok(Some(0)) => {
                if one_shot.is_none() {
                    ui.show_status("memory · smart search on, every fact already has a vector")
                        .await?;
                }
            }
            Ok(Some(done)) => {
                ui.show_status(&format!(
                    "memory · smart search on, {} fact(s) embedded",
                    done
                ))
                .await?;
            }
            Err(e) => {
                ui.show_error(&format!("{} Carrying on with every fact loaded.", e))
                    .await?;
            }
        }
    }
    let mut registry = SkillRegistry::new();
    let skill_timeout = std::time::Duration::from_secs(config.agent.skill_timeout_sec);
    let loaded = loader::load_default(&mut registry, skill_timeout, &|name| {
        config.settings_for_skill(name)
    })
    .await?;

    if one_shot.is_none() {
        ui.show_status(&format!(
            "session {} · {} skill(s): {}",
            memory.session_id(),
            loaded,
            registry
                .list()
                .iter()
                .map(|m| m.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ))
        .await?;
    }

    let agent = Agent::new(config.clone(), memory, registry, mode.as_interface_mode())?;
    if let Some(wanted) = args.work_mode {
        agent.set_work_mode(wanted).await;
    }
    agent.notify_through(Arc::clone(&notifier) as Arc<dyn Notifier>);

    if let Some(task) = one_shot {
        let result = agent.handle(ui.as_mut(), task).await;
        agent.memory().close().await?;
        return result;
    }

    let scheduler = Arc::new(Scheduler::new(
        Arc::clone(&agent),
        Arc::clone(&notifier) as Arc<dyn Notifier>,
    ));
    Arc::clone(&scheduler).spawn();

    agent.answer_urgent_notes(Arc::clone(&notifier) as Arc<dyn Notifier>);

    let resumed = agent.resume_agents().await;
    if resumed > 0 {
        ui.show_status(&format!(
            "{} agent(s) from the last run picked up where they were · /agents to see them",
            resumed
        ))
        .await?;
    }

    if is_terminal {
        let notice = Arc::clone(&notifier);
        tokio::spawn(async move {
            if let Some(line) = update::startup_notice_now().await {
                notice.notify(line);
            }
        });
    }

    let mut attached: Option<(String, tokio::task::JoinHandle<()>)> = None;

    let mut listening: Option<Arc<core::inbox::Inbox>> = None;

    if let Some((inbox, problems)) = core::inbox::Inbox::build(
        &config,
        Arc::clone(&agent),
        Arc::clone(&notifier) as Arc<dyn Notifier>,
    ) {
        for problem in &problems {
            ui.show_error(problem).await?;
        }

        let callers = inbox.callers();
        if callers.is_empty() {
            ui.show_error("inbox is not listening — no usable token")
                .await?;
        } else {
            ui.show_status(&format!(
                "inbox on 127.0.0.1:{} for {}",
                inbox.port(),
                callers.join(", ")
            ))
            .await?;

            let serving = Arc::new(inbox);
            listening = Some(Arc::clone(&serving));
            tokio::spawn(async move {
                if let Err(e) = Arc::clone(&serving).serve().await {
                    diag::report(format!("[inbox] {}", e));
                }
            });
        }
    }

    core::reload::watch(
        Arc::clone(&agent),
        listening,
        Arc::clone(&notifier) as Arc<dyn Notifier>,
    );

    match agent.jobs().all().await {
        Ok(jobs) if !jobs.is_empty() => {
            ui.show_status(&format!("{} background job(s) scheduled", jobs.len()))
                .await?;
        }
        Ok(_) => {}
        Err(e) => {
            ui.show_error(&format!("cannot read background jobs: {}", e))
                .await?
        }
    }

    let mut running: Option<tui::Running> = cockpit.take().map(|pending| {
        pending.start(
            Arc::clone(&agent),
            tui::Options {
                version: env!("CARGO_PKG_VERSION").to_string(),
                voice: Arc::new(build_voice),
                voice_on_start: args.voice_in_the_cockpit(),
                since: started_at.clone(),
            },
        )
    });

    loop {
        if mode == Mode::Cli {
            ui.offer_hints(interfaces::hints::gather(&agent).await);
        }
        let request = tokio::select! {
            request = ui.read_request() => request?,
            _ = leaving_voice(mode == Mode::Voice && servers.supervising()) => None,
        };
        let Some(input) = request else {
            break;
        };
        match parse_command(&input) {
            Command::Quit => break,

            Command::Switch(next) if next == mode => {
                ui.show_status(&format!("already in {} mode", next.as_str()))
                    .await?;
            }

            Command::Switch(next) => match build_ui(next) {
                Ok((replacement, printer)) => {
                    if let Some(screen) = running.take() {
                        let _ = screen.shutdown().await;
                        cockpit_shared = None;
                    }
                    ui = replacement;
                    notifier.replace(printer);
                    mode = next;
                    agent.set_mode(mode.as_interface_mode()).await;
                    ui.show_status(&format!("switched to {} mode", mode.as_str()))
                        .await?;
                }
                Err(e) => {
                    ui.show_error(&format!("cannot switch to {}: {}", next.as_str(), e))
                        .await?;
                }
            },

            Command::Work(None) => {
                let now = agent.work_mode().await.to_string();
                ui.show_response(&fenced(&commands::mode_lines(&now)))
                    .await?;
            }

            Command::Help(about) => {
                let lines = match about {
                    None => commands::overview(Surface::Console),
                    Some(word) => commands::detail(&word, Surface::Console),
                };
                ui.show_response(&fenced(&lines)).await?;
            }

            Command::Skills => {
                let skills = agent.glance().await.skills;
                if skills.is_empty() {
                    ui.show_status("no skills installed").await?;
                }
                for name in &skills {
                    ui.show_status(name).await?;
                }
                if !skills.is_empty() {
                    ui.show_status(&format!("{} installed", skills.len()))
                        .await?;
                }
            }

            Command::Doctor => match doctor::run().await {
                Ok(checks) => {
                    for line in doctor::lines(&checks) {
                        ui.show_status(&line).await?;
                    }
                }
                Err(e) => {
                    ui.show_error(&format!("the checks could not run: {}", e))
                        .await?
                }
            },

            Command::Backups => {
                for line in interfaces::tui::backup_lines() {
                    ui.show_status(&line).await?;
                }
            }

            Command::Restore(id) => {
                let go = ui
                    .ask_permission(
                        &format!("go back to snapshot {}", id),
                        "What is installed now is replaced; the present state is saved first, \
                         so a restore can be undone.",
                        "medium",
                    )
                    .await?;
                if go {
                    match agent.restore_snapshot(&id).await {
                        Ok(lines) => {
                            for line in lines {
                                ui.show_status(&line).await?;
                            }
                        }
                        Err(why) => ui.show_error(&why).await?,
                    }
                }
            }

            Command::Memory(query) => {
                let lines = interfaces::tui::memory_lines(&agent, &query).await;
                ui.show_response(&fenced(&lines)).await?;
            }

            Command::Project(args) => {
                let lines = core::project::command_lines(&args);
                ui.show_response(&fenced(&lines)).await?;
            }

            Command::Kb(args) => {
                let lines = agent.kb_command(&args).await;
                ui.show_response(&fenced(&lines)).await?;
            }

            Command::Mic => {
                let level =
                    tokio::task::spawn_blocking(|| voice::mic::level_check(commands::MIC_SECONDS))
                        .await;
                match level {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => ui.show_error(&e.to_string()).await?,
                    Err(e) => ui.show_error(&e.to_string()).await?,
                }
            }

            Command::VoiceEnroll(name) => {
                if let Err(e) = run_speaker_enrolment(ui.as_mut(), &name).await {
                    ui.show_error(&e.to_string()).await?;
                }
            }

            Command::VoiceSpeakers => {
                let listed = Config::load()
                    .and_then(|(config, _)| voice::console::book_of(&config))
                    .and_then(|book| voice::console::speakers_lines(&book));
                match listed {
                    Ok(lines) => ui.show_response(&fenced(&lines)).await?,
                    Err(e) => ui.show_error(&e.to_string()).await?,
                }
            }

            Command::VoiceForget(name) => {
                let said = Config::load()
                    .and_then(|(config, _)| voice::console::book_of(&config))
                    .and_then(|book| voice::console::forget_line(&book, &name));
                match said {
                    Ok(line) => ui.show_status(&line).await?,
                    Err(e) => ui.show_error(&e.to_string()).await?,
                }
            }

            Command::Update { check } => match update::lookup_lines().await {
                Err(why) => ui.show_error(&why).await?,
                Ok((lines, found)) => {
                    for line in lines {
                        ui.show_status(&line).await?;
                    }
                    if let Some(found) = found {
                        if check {
                            ui.show_status("/update installs it").await?;
                        } else if ui
                            .ask_permission(
                                &format!("update JumaBek to {}", found.latest),
                                "Your settings and skills are saved first. Restart JumaBek \
                                 afterwards to use the new version.",
                                "low",
                            )
                            .await?
                        {
                            match update::install_in_session(&found).await {
                                Ok(lines) => {
                                    for line in lines {
                                        ui.show_status(&line).await?;
                                    }
                                }
                                Err(why) => ui.show_error(&why).await?,
                            }
                        }
                    }
                }
            },

            Command::Work(Some(next)) => {
                agent.set_work_mode(next).await;
                ui.show_status(&format!("work mode {}", next)).await?;
            }

            Command::Waiting => {
                let open = agent.outstanding().await;
                ui.show_response(&format!(
                    "{}\n\n`/allow <id>` · `/deny <id>` · `/answer <id> <what you want to say>`",
                    core::asking::as_text(&open)
                ))
                .await?;
            }

            Command::Decide { id, reply } => {
                let what = match &reply {
                    core::asking::Reply::Allowed(true) => "allowed".to_string(),
                    core::asking::Reply::Allowed(false) => "refused".to_string(),
                    core::asking::Reply::Said(said) => format!("answered '{}' to", said),
                    core::asking::Reply::Secret(_) => "entered a secret for".to_string(),
                };

                match agent.decide(&id, reply).await {
                    Some(said) => ui.show_status(&format!("{} {}", what, said)).await?,
                    None => {
                        ui.show_error(&format!(
                            "'{}' could not be settled that way — already answered, out of \
                             patience, or a verdict where words were wanted. Waiting now:\n{}",
                            id,
                            core::asking::as_text(&agent.outstanding().await)
                        ))
                        .await?
                    }
                }
            }

            Command::Agents => {
                let tree = agent.agent_tree().await;
                if tree.is_empty() {
                    ui.show_status("no agents on record").await?;
                }
                for entry in tree {
                    ui.show_status(&format!(
                        "{}{} {} · {} · {} · {}",
                        "  ".repeat(entry.depth as usize),
                        entry.short_id(),
                        entry.kind.id(),
                        entry.role.as_deref().unwrap_or("-"),
                        entry.state.id(),
                        entry.doing
                    ))
                    .await?;
                }
            }

            Command::Attach(wanted) => match agent.subscribe(&wanted).await {
                Ok(mut watching) => {
                    if let Some((_, old)) = attached.take() {
                        old.abort();
                    }

                    let id = watching.history.first().map(|event| event.agent_id.clone());
                    let Some(id) = id.or_else(|| Some(wanted.clone())) else {
                        continue;
                    };

                    for event in &watching.history {
                        ui.show_status(&event.line()).await?;
                    }
                    ui.show_status(&format!(
                        "attached to {} · what you type now goes to it · /detach to leave",
                        wanted
                    ))
                    .await?;

                    let printer = Arc::clone(&notifier) as Arc<dyn Notifier>;
                    let watcher = tokio::spawn(async move {
                        while let Some(event) = watching.next().await {
                            printer.notify(format!("  {}", event.line()));
                        }
                    });
                    attached = Some((id, watcher));
                }
                Err(e) => ui.show_error(&e.to_string()).await?,
            },

            Command::Watch => match agent.subscribe_all(15).await {
                Ok(mut everybody) => {
                    if let Some((_, old)) = attached.take() {
                        old.abort();
                    }
                    let mut narrator = core::narrate::Narrator::default();
                    for seen in &everybody.history {
                        ui.show_status(&narrator.line(seen).plain()).await?;
                    }
                    ui.show_status("watching every agent · /detach to stop")
                        .await?;

                    let printer = Arc::clone(&notifier) as Arc<dyn Notifier>;
                    let watcher = tokio::spawn(async move {
                        while let Some(seen) = everybody.next().await {
                            printer.notify(format!("  {}", narrator.line(&seen).plain()));
                        }
                    });
                    attached = Some(("*".to_string(), watcher));
                }
                Err(e) => ui.show_error(&e.to_string()).await?,
            },

            Command::Detach => match attached.take() {
                Some((_, watcher)) => {
                    watcher.abort();
                    ui.show_status("detached").await?;
                }
                None => ui.show_status("not attached to anything").await?,
            },

            Command::Steer(how, wanted) => {
                let done = match how {
                    Steering::Stop => agent.stop_agent(&wanted).await.map(|count| {
                        format!(
                            "stopping {} and {} below it",
                            wanted,
                            count.saturating_sub(1)
                        )
                    }),
                    Steering::Pause => agent
                        .pause_agent(&wanted)
                        .await
                        .map(|id| format!("{} pauses at its next checkpoint", id)),
                    Steering::Resume => agent
                        .resume_agent(&wanted)
                        .await
                        .map(|id| format!("{} carries on", id)),
                };
                match done {
                    Ok(said) => ui.show_status(&said).await?,
                    Err(why) => ui.show_error(&why).await?,
                }
            }

            Command::Sessions => {
                let listed = match agent.list_sessions(20).await {
                    Ok(listed) => listed,
                    Err(e) => {
                        ui.show_error(&e.to_string()).await?;
                        continue;
                    }
                };
                if listed.is_empty() {
                    ui.show_status("no sessions on record").await?;
                }
                for row in listed {
                    ui.show_status(&format!(
                        "#{} {} · {} · {}",
                        row.id,
                        row.title,
                        row.started_at.chars().take(10).collect::<String>(),
                        row.ended_at.map_or("active", |_| "ended")
                    ))
                    .await?;
                }
            }

            Command::Session(id) => match agent.session_report(id).await {
                Ok(Some(report)) => ui.show_response(&report).await?,
                Ok(None) => {
                    ui.show_error(&format!("there is no session #{}", id))
                        .await?
                }
                Err(e) => ui.show_error(&e.to_string()).await?,
            },

            Command::SessionEdit(id, text) => match agent.edit_session(id, &text).await {
                Ok(said) => ui.show_status(&said).await?,
                Err(why) => ui.show_error(&why).await?,
            },

            Command::SecretSet(target) => match configs::secrets::Target::parse(&target) {
                Err(why) => ui.show_error(&why).await?,
                Ok(parsed) => match agent.enter_secret(ui.as_mut(), &parsed, "").await {
                    Ok(notes) => {
                        ui.show_status(&format!("secret {} saved", parsed.name()))
                            .await?;
                        for note in notes {
                            ui.show_status(&note).await?;
                        }
                    }
                    Err(why) => ui.show_error(&why).await?,
                },
            },

            Command::SecretList => {
                for line in agent.secret_lines().await {
                    ui.show_status(&line).await?;
                }
            }

            Command::SecretRemove(target) => match configs::secrets::Target::parse(&target) {
                Err(why) => ui.show_error(&why).await?,
                Ok(parsed) => match agent.remove_secret(&parsed).await {
                    Ok(notes) => {
                        ui.show_status(&format!("secret {} removed", parsed.name()))
                            .await?;
                        for note in notes {
                            ui.show_status(&note).await?;
                        }
                    }
                    Err(why) => ui.show_error(&why).await?,
                },
            },

            Command::SecretAnswer(id) => {
                let asked = agent.outstanding().await.into_iter().find(|w| w.id == id);
                match asked.map(|w| w.ask) {
                    Some(core::asking::Ask::Secret { target, why }) => {
                        let typed = ui.read_secret(&target, &why).await?;
                        let reply = core::asking::Reply::Secret(typed.unwrap_or_default());
                        if agent.decide(&id, reply).await.is_none() {
                            ui.show_error("that request is gone: already answered or stopped")
                                .await?;
                        }
                    }
                    _ => {
                        ui.show_error(&format!("nothing is waiting for a secret as '{}'", id))
                            .await?
                    }
                }
            }

            Command::SetSetting { path, value } => {
                match agent.change_setting(&path, &value).await {
                    Ok(done) => {
                        ui.show_status(&format!(
                            "setting changed · {}: {} -> {}",
                            done.path, done.old, done.new
                        ))
                        .await?;
                        for note in done.notes {
                            ui.show_status(&note).await?;
                        }
                    }
                    Err(why) => ui.show_error(&why).await?,
                }
            }

            Command::ShowConfig => {
                let report = agent.config_report().await;
                for line in report.lines() {
                    ui.show_status(line).await?;
                }
            }

            Command::Refused(said) => ui.show_error(&said).await?,

            Command::Task(_) if attached.as_ref().is_some_and(|(id, _)| id == "*") => {
                ui.show_error("watching everybody: /attach <id> to talk to one agent")
                    .await?;
            }

            Command::Task(task) if attached.is_some() => {
                let id = attached
                    .as_ref()
                    .map(|(id, _)| id.clone())
                    .unwrap_or_default();
                match agent.send_as_user(&id, &task).await {
                    Ok(_) => {}
                    Err(why) => ui.show_error(&why).await?,
                }
            }

            Command::Task(task) => {
                let holding = cockpit_shared.is_none();
                if holding {
                    notifier.hold();
                }

                let outcome = tokio::select! {
                    result = agent.handle(ui.as_mut(), task) => Some(result),
                    _ = interrupted(cockpit_shared.as_deref()) => None,
                };

                if holding {
                    notifier.release();
                }

                match outcome {
                    Some(Ok(())) => {}
                    Some(Err(e)) => ui.show_error(&e.to_string()).await?,
                    None => {
                        agent.interrupt().await;
                        let notice = "Interrupted. The agents this turn started were told to \
                                      stop, and so were the commands they were running. Jobs \
                                      carry on.";
                        if mode == Mode::Voice {
                            ui.show_status(notice).await?;
                        } else {
                            ui.show_error(notice).await?;
                        }
                    }
                }
            }
        }
    }

    if let Some(screen) = running.take()
        && let Err(e) = screen.shutdown().await
    {
        eprintln!("the cockpit stopped on an error: {}", e);
    }

    let dropped = agent.agents().running().await;
    if !dropped.is_empty() {
        let said = format!(
            "{} agent(s) were still working. They pick up where they were the next time this \
             starts: {}",
            dropped.len(),
            dropped
                .iter()
                .map(|entry| entry.short_id())
                .collect::<Vec<_>>()
                .join(", ")
        );
        if mode == Mode::Tui {
            println!("{}", said);
        } else {
            ui.show_error(&said).await?;
        }
    }

    servers.stop();
    agent.memory().close().await?;
    watchdog.log_event("shutdown");
    Ok(())
}

async fn leaving_voice(listening_for_it: bool) {
    if !listening_for_it || voice::servers::claimed_ctrl_c().await.is_err() {
        std::future::pending::<()>().await;
    }
}

async fn manage(command: &Manage) -> JumabekResult<()> {
    let watchdog = Supervisor::open()?;

    match command {
        Manage::Skills => {
            let dir = loader::skills_dir().ok_or_else(|| {
                JumabekError::ConfigError("cannot resolve home directory".to_string())
            })?;
            let found = loader::discover(&dir)?;

            if found.is_empty() {
                println!("  no skills installed in {}", dir.display());
                return Ok(());
            }

            println!("  {} skill(s) in {}", found.len(), dir.display());
            for path in found {
                let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                let name = path
                    .file_stem()
                    .and_then(|n| n.to_str())
                    .unwrap_or("?")
                    .to_string();
                let previous = path.with_extension("previous");
                let mark = if previous.exists() {
                    "  (has a previous version)"
                } else {
                    ""
                };
                println!("    {:<24} {:>7} KB{}", name, size / 1024, mark);
            }
        }

        Manage::Remove { name } => {
            let dir = loader::skills_dir().ok_or_else(|| {
                JumabekError::ConfigError("cannot resolve home directory".to_string())
            })?;

            let binary = dir.join(if cfg!(windows) {
                format!("{}.exe", name)
            } else {
                name.clone()
            });

            if !binary.is_file() {
                return Err(JumabekError::ConfigError(format!(
                    "no skill called '{}' in {}",
                    name,
                    dir.display()
                )));
            }

            watchdog.snapshot(&format!("before-removing-{}", name))?;
            std::fs::remove_file(&binary)?;
            watchdog.log_event(&format!("removed skill {}", name));
            println!("  removed {} (a snapshot was taken first)", name);
        }

        Manage::Jobs => {
            let (config, _) = Config::load()?;
            let jobs = JobStore::open(&config.db_path())?.all().await?;

            if jobs.is_empty() {
                println!("  no background jobs");
                return Ok(());
            }

            println!();
            for job in jobs {
                println!("  {:<4} {:<8} {}", job.id, job.state.as_str(), job.name);
                println!("       {}", job.schedule.describe());
                println!(
                    "       ran {} time(s){}",
                    job.runs,
                    match &job.last_run {
                        Some(last) => format!(", last at {}", last),
                        None => ", never".to_string(),
                    }
                );
                if let Some(result) = &job.last_result {
                    println!(
                        "       last result: {}",
                        result.lines().next().unwrap_or("")
                    );
                }
                println!("       may use: {}", job.grant.describe());
                println!();
            }
        }

        Manage::JobStop { id } => {
            let (config, _) = Config::load()?;
            if JobStore::open(&config.db_path())?.remove(*id).await? {
                watchdog.log_event(&format!("stopped background job {}", id));
                println!("  stopped job {}", id);
            } else {
                return Err(JumabekError::ConfigError(format!("there is no job {}", id)));
            }
        }

        Manage::Agents => {
            println!("  the agents panel is part of the cockpit now.");
            println!("  run `jumabek` and press F5 (or type /agents) to see who is working,");
            println!("  select one and press enter to watch it and talk to it.");
        }

        Manage::Tokens => {
            let (config, _) = Config::load()?;
            let memory = Memory::open(&config.db_path(), "cli").await?;
            let spending = memory.spending().await?;

            println!();
            if spending.is_empty() {
                println!("  no turns have been counted yet");
                println!();
                println!("  Counts appear here once a turn has run. A number marked ~ is a local");
                println!("  estimate, not a bill: the provider did not report it.");
                println!();
                return Ok(());
            }

            for row in &spending {
                println!("  {} · {}", row.model, row.protocol);
                println!(
                    "       {} turn(s) · {} in · {} out — counted by the provider",
                    row.turns - row.estimated_turns,
                    row.counted_in,
                    row.counted_out
                );
                if row.estimated_turns > 0 {
                    println!(
                        "       {} turn(s) — the provider counted nothing, so these are estimates",
                        row.estimated_turns
                    );
                }
                println!(
                    "       {} in — guessed locally before sending",
                    row.guessed_in
                );

                if row.turns_that_reported_caching == 0 {
                    println!("       caching: this endpoint reports nothing either way");
                } else {
                    println!(
                        "       caching: {} read, {} written, over {} of {} turn(s)",
                        row.cache_read, row.cache_write, row.turns_that_reported_caching, row.turns
                    );
                }
                println!();
            }

            let report = memory.usage_report("").await?;
            println!("  by role");
            for role in &report.roles {
                let approx = if role.estimated_turns > 0 { "~" } else { "" };
                println!(
                    "       {:<14}{:>5} turn(s) · {}{} in · {}{} out",
                    if role.role.is_empty() {
                        "earlier"
                    } else {
                        &role.role
                    },
                    role.turns,
                    approx,
                    role.input,
                    approx,
                    role.output
                );
            }
            println!();

            if let (Some(last), Some(average)) = (report.last, report.average) {
                let total = |part: core::usage::Composition| {
                    part.prompt + part.skills + part.context + part.other
                };
                for (name, part) in [("last turn", last), ("average", average)] {
                    println!(
                        "  {name}: {} in = prompt {} · skills {} · context {} · other {} (estimate)",
                        total(part),
                        part.prompt,
                        part.skills,
                        part.context,
                        part.other
                    );
                }
                println!();
            }

            let agents = memory.agent_spending(10).await?;
            if !agents.is_empty() {
                println!("  busiest agents");
                for agent in &agents {
                    println!(
                        "       {:<10}{:<14}{:>5} turn(s) · {}{} in · {}{} out",
                        agent.agent_id.chars().take(8).collect::<String>(),
                        agent.role,
                        agent.turns,
                        if agent.estimated_turns > 0 { "~" } else { "" },
                        agent.input,
                        if agent.estimated_turns > 0 { "~" } else { "" },
                        agent.output
                    );
                }
                println!();
            }
        }

        Manage::Rights => {
            let (config, _) = Config::load()?;
            let written = core::board::Board::open(&config.db_path())?
                .expansions()
                .await?;

            println!();
            if written.is_empty() {
                println!("  nobody has been granted anything beyond what config.toml says");
            } else {
                for line in written {
                    println!("  {}", line);
                }
            }
            println!();
            println!(
                "  ceiling: {} — nothing at runtime can go past it",
                config.grants.ceiling.describe()
            );
            println!();
        }

        Manage::Secret { action } => secret_command(action)?,

        Manage::Inbox {
            switch: Some(switch),
        } => {
            let files = configs::ConfigFiles::locate()?;
            let text = std::fs::read_to_string(&files.config)?;
            let on = switch == "on";
            let updated = core::inbox::issue::put_raw(
                &text,
                "inbox",
                "enabled",
                if on { "true" } else { "false" },
            );
            toml::from_str::<Config>(&updated).map_err(|e| {
                JumabekError::ConfigError(format!(
                    "the config would no longer load: {}",
                    e.message()
                ))
            })?;
            watchdog.snapshot_config(&format!("before-inbox-{}", switch), &files.config)?;
            std::fs::write(&files.config, updated)?;
            watchdog.log_event(&format!("inbox switched {}", switch));
            println!(
                "  inbox {} — restart JumaBek for it to take effect (a snapshot of the config \
                 was taken first)",
                switch
            );
        }

        Manage::Inbox { switch: None } => {
            let (config, _) = Config::load()?;
            println!();

            if !config.inbox.enabled {
                println!("  off — run `jumabek inbox on` to open it, then restart");
                println!();
                println!("  It listens on 127.0.0.1 only. Anything that knocks needs a token");
                println!("  from secrets.toml and a grant from config.toml saying what it may do.");
                return Ok(());
            }

            let keyring = core::inbox::keyring::Keyring::build(
                &configs::secrets::inbox_tokens(),
                &config.inbox.grants,
            );

            println!("  on — 127.0.0.1:{}", config.inbox.port);
            println!("  ask timeout {}s", config.inbox.ask_timeout_sec);
            println!();

            if keyring.is_empty() {
                println!("  nobody can knock: no usable token");
            } else {
                for name in keyring.names() {
                    let grant = config.inbox.grants.get(name);
                    println!(
                        "  {:<16} {}",
                        name,
                        grant.map(|g| g.describe()).unwrap_or_default()
                    );
                }
            }

            for problem in keyring.problems() {
                println!("  ! {}", problem);
            }

            println!();
            println!("  POST /notify  something happened, no answer expected");
            println!("  POST /ask     a request, the answer comes back in the response");
            println!("  GET  /health  is it listening");
        }

        Manage::Profile => {
            let (config, _) = Config::load()?;
            let memory = Memory::open(&config.db_path(), "cli").await?;
            let facts = memory.known_facts().await?;
            let notes = core::profile::read_notes();
            memory.close().await?;

            if facts.is_empty() && notes.is_empty() {
                println!("  nothing remembered yet");
                return Ok(());
            }

            println!();
            let rendered = memory::facts::render(&facts);
            if !rendered.is_empty() {
                for line in rendered.lines() {
                    println!("  {}", line);
                }
            }
            if !notes.is_empty() {
                println!();
                for line in notes.lines() {
                    println!("  {}", line);
                }
            }
            println!();
            if let Some(path) = core::profile::notes_path() {
                println!("  notes are yours to edit: {}", path.display());
            }
        }

        Manage::ForgetSubject { subject } => {
            let (config, _) = Config::load()?;
            let memory = Memory::open(&config.db_path(), "cli").await?;
            let removed = memory.forget(subject, None).await?;
            memory.close().await?;

            watchdog.log_event(&format!("forgot {} fact(s) about {}", removed, subject));
            println!("  forgot {} fact(s) about '{}'", removed, subject);
        }

        Manage::Mic { seconds } => {
            voice::mic::level_check(*seconds)?;
        }

        Manage::Voice { action } => match action {
            cli_args::VoiceAction::Setup { part, yes, model } => {
                use voice::components::Model;
                use voice::configure::Part;

                let options = voice::setup::Options {
                    part: part.map(|part| match part {
                        cli_args::VoicePart::Stt => Part::Stt,
                        cli_args::VoicePart::Tts => Part::Tts,
                        cli_args::VoicePart::Speaker => Part::Speaker,
                    }),
                    yes: *yes,
                    model: model.map(|model| match model {
                        cli_args::VoiceModel::Small => Model::Small,
                        cli_args::VoiceModel::Medium => Model::Medium,
                        cli_args::VoiceModel::Turbo => Model::Turbo,
                    }),
                };
                voice::setup::console(options)
                    .await
                    .map_err(JumabekError::ConfigError)?;
            }
            cli_args::VoiceAction::Update { check, yes } => {
                voice::update::console(voice::update::Options {
                    check: *check,
                    yes: *yes,
                })
                .await
                .map_err(JumabekError::ConfigError)?;
            }
            cli_args::VoiceAction::Enroll { name, file } => {
                let (config, _) = Config::load()?;
                let settings = voice::console::settings_of(&config)?;
                let book = voice::console::book_of(&config)?;
                let said = voice::console::enroll(&settings, &book, name, file, &|line| {
                    println!("  {}", line)
                })
                .await?;
                watchdog.log_event(&format!("enrolled the voice of {}", name));
                println!("  {}", said);
            }
            cli_args::VoiceAction::Speakers => {
                let (config, _) = Config::load()?;
                let book = voice::console::book_of(&config)?;
                for line in voice::console::speakers_lines(&book)? {
                    println!("  {}", line);
                }
            }
            cli_args::VoiceAction::Forget { name } => {
                let (config, _) = Config::load()?;
                let book = voice::console::book_of(&config)?;
                println!("  {}", voice::console::forget_line(&book, name)?);
            }
        },

        Manage::Doctor => {
            let checks = doctor::run().await?;
            doctor::print(&checks);
        }

        Manage::Model { action } => match action {
            None | Some(cli_args::ModelAction::Status) => embedding::console::status(),
            Some(cli_args::ModelAction::Download) => embedding::console::download()
                .await
                .map_err(JumabekError::ConfigError)?,
            Some(cli_args::ModelAction::Remove) => {
                embedding::console::remove().map_err(JumabekError::ConfigError)?
            }
            Some(cli_args::ModelAction::Offer) => embedding::console::offer()
                .await
                .map_err(JumabekError::ConfigError)?,
        },

        Manage::Update {
            check,
            yes,
            rollback,
        } => update::console(*check, *yes, *rollback)
            .await
            .map_err(JumabekError::ConfigError)?,

        Manage::Where => {
            let Some(home) = configs::jumabek_dir() else {
                return Err(JumabekError::ConfigError(
                    "cannot resolve the home directory".to_string(),
                ));
            };
            println!();
            println!("  home       {}", home.display());
            println!("  config     {}", home.join("config.toml").display());
            println!("  prompt     {}", home.join("prompt.md").display());
            println!("  secrets    {}", home.join("secrets.toml").display());
            println!("  database   {}", home.join("jumabek.db").display());
            println!("  skills     {}", home.join("skills").display());
            println!("  knowledge  {}", home.join("knowledge").display());
            println!("  backups    {}", home.join("backups").display());
            println!("  workshop   {}", home.join("workshop").display());
            println!("  log        {}", home.join("supervisor.log").display());
            match std::env::current_dir() {
                Ok(cwd) => match core::project::find_root(&cwd) {
                    Some(root) => println!(
                        "  project    {}",
                        core::project::project_dir(&root).display()
                    ),
                    None => println!("  project    none (no .jumabek/ or .git above here)"),
                },
                Err(e) => println!("  project    unknown ({})", e),
            }
            println!();
        }

        Manage::Kb { args } => {
            let lines = match knowledge::command::command_result(&args.join(" ")) {
                Ok(lines) => lines,
                Err(why) => {
                    eprintln!("  {}", why);
                    std::process::exit(1);
                }
            };
            for line in lines {
                println!("  {}", line);
            }
        }

        Manage::Backups => {
            let snapshots = watchdog.list()?;
            if snapshots.is_empty() {
                println!("  no snapshots yet");
                return Ok(());
            }
            println!("  {} snapshot(s), newest first", snapshots.len());
            for snapshot in snapshots {
                println!(
                    "    {:<40} {:>2} file(s)  {}",
                    snapshot.id,
                    snapshot.files.len(),
                    snapshot.reason
                );
            }
        }

        Manage::Restore { id } => {
            let snapshot = watchdog.restore(id)?;
            println!(
                "  restored {} ({} file(s)) — the previous state was saved first",
                snapshot.id,
                snapshot.files.len()
            );
        }
    }

    Ok(())
}

fn secret_command(action: &SecretAction) -> JumabekResult<()> {
    use configs::secrets::{self, Target};

    let path = configs::ConfigFiles::locate()
        .map(|files| files.secrets)
        .or_else(|_| {
            configs::jumabek_dir()
                .map(|dir| dir.join("secrets.toml"))
                .ok_or_else(|| {
                    JumabekError::ConfigError("cannot resolve the home directory".into())
                })
        })?;
    let parse = |text: &str| Target::parse(text).map_err(JumabekError::ConfigError);

    match action {
        SecretAction::Set { target } => {
            let target = parse(target)?;
            println!("  {}", target.describe());
            let typed = interfaces::read_hidden_line("  value (hidden): ")?;
            let Some(value) = typed else {
                return Err(JumabekError::ConfigError(
                    "nothing was entered, nothing was stored".to_string(),
                ));
            };
            secrets::write(&path, &target, &value)?;
            println!(
                "  {} saved. A running JumaBek picks it up within a few seconds.",
                target.name()
            );
        }

        SecretAction::List => {
            let stored = secrets::load_from(&path)?;
            let mut declared: Vec<(String, String)> = Vec::new();
            if let Some(dir) = loader::skills_dir() {
                for binary in loader::discover(&dir).unwrap_or_default() {
                    if let Some(cached) = skill_layer::metadata_cache::load(&binary) {
                        for spec in cached.metadata.settings.iter().filter(|s| s.secret) {
                            declared.push((cached.metadata.name.clone(), spec.key.clone()));
                        }
                    }
                }
            }
            println!();
            for line in secrets::list_lines(stored.as_ref(), &declared) {
                println!("  {}", line);
            }
            println!();
        }

        SecretAction::Remove { target } => {
            let target = parse(target)?;
            secrets::remove(&path, &target)?;
            println!("  {} removed", target.name());
        }
    }

    Ok(())
}

fn fenced(lines: &[String]) -> String {
    format!("```\n{}\n```", lines.join("\n"))
}

fn parse_command(input: &str) -> Command {
    let trimmed = input.trim();

    let Some(rest) = trimmed.strip_prefix('/') else {
        return Command::Task(trimmed.to_string());
    };

    let mut parts = rest.split_whitespace();
    let typed = parts.next().unwrap_or("").to_lowercase();
    let argument = parts.next().unwrap_or("");

    let Some(cmd) = commands::find(&typed) else {
        return Command::Refused(commands::unknown(&typed, Surface::Console));
    };
    if !cmd.scope.covers(Surface::Console) {
        return Command::Refused(commands::elsewhere(cmd, Surface::Console));
    }
    let usage = || Command::Refused(commands::usage_error(cmd));

    match cmd.name {
        "quit" => Command::Quit,
        "allow" | "deny" | "answer" if argument.is_empty() => Command::Waiting,
        "allow" => Command::Decide {
            id: argument.to_string(),
            reply: core::asking::Reply::Allowed(true),
        },
        "deny" => Command::Decide {
            id: argument.to_string(),
            reply: core::asking::Reply::Allowed(false),
        },
        "answer" => {
            let said = rest
                .split_whitespace()
                .skip(2)
                .collect::<Vec<_>>()
                .join(" ");

            if said.is_empty() {
                usage()
            } else {
                Command::Decide {
                    id: argument.to_string(),
                    reply: core::asking::Reply::Said(said),
                }
            }
        }
        "waiting" => Command::Waiting,
        "secret" => {
            let words: Vec<&str> = rest.split_whitespace().skip(1).collect();
            match words.as_slice() {
                ["set", target] => Command::SecretSet(target.to_string()),
                ["set"] => Command::Refused(
                    "secret set needs a name: llm, voice, or skills.<skill>.<key> (/secret list \
                     shows them)"
                        .to_string(),
                ),
                ["set", ..] => Command::Refused(
                    "never type a secret on the command line: /secret set <name> asks for it hidden"
                        .to_string(),
                ),
                [] | ["list"] => Command::SecretList,
                ["remove", target] => Command::SecretRemove(target.to_string()),
                ["answer", id] => Command::SecretAnswer(id.to_string()),
                _ => usage(),
            }
        }
        "config" => Command::ShowConfig,
        "set" => {
            let path = argument.to_string();
            let value = rest
                .split_whitespace()
                .skip(2)
                .collect::<Vec<_>>()
                .join(" ");
            if path.is_empty() || value.is_empty() {
                usage()
            } else {
                Command::SetSetting { path, value }
            }
        }
        "agents" => Command::Agents,
        "attach" if argument.is_empty() => usage(),
        "attach" => Command::Attach(argument.to_string()),
        "detach" => Command::Detach,
        "watch" => Command::Watch,
        "stop" | "pause" | "resume" if argument.is_empty() => usage(),
        "stop" => Command::Steer(Steering::Stop, argument.to_string()),
        "pause" => Command::Steer(Steering::Pause, argument.to_string()),
        "resume" => Command::Steer(Steering::Resume, argument.to_string()),
        "sessions" => Command::Sessions,
        "session" if argument == "edit" => {
            let mut words = rest.split_whitespace().skip(2);
            let id = words
                .next()
                .and_then(|id| id.trim_start_matches('#').parse().ok());
            let text = words.collect::<Vec<_>>().join(" ");

            match id {
                Some(id) if !text.is_empty() => Command::SessionEdit(id, text),
                _ => usage(),
            }
        }
        "session" => match argument.trim_start_matches('#').parse() {
            Ok(id) => Command::Session(id),
            Err(_) => usage(),
        },
        "mode" if argument.is_empty() => Command::Work(None),
        "mode" => match core::work_mode::WorkMode::parse(argument) {
            Some(mode) => Command::Work(Some(mode)),
            None => Command::Refused(format!(
                "'{}' is not a work mode: the modes are {} (/mode explains them)",
                argument,
                core::work_mode::WorkMode::names()
            )),
        },
        "interface" => match Mode::parse(argument) {
            Some(mode) => Command::Switch(mode),
            None => usage(),
        },
        "voice" if !argument.is_empty() => {
            let name = rest
                .split_whitespace()
                .skip(2)
                .collect::<Vec<_>>()
                .join(" ");
            match argument {
                "speakers" if name.is_empty() => Command::VoiceSpeakers,
                "enroll" if !name.is_empty() => Command::VoiceEnroll(name),
                "forget" if !name.is_empty() => Command::VoiceForget(name),
                _ => usage(),
            }
        }
        "cli" | "voice" => match Mode::parse(cmd.name) {
            Some(mode) => Command::Switch(mode),
            None => usage(),
        },
        "help" if argument.is_empty() => Command::Help(None),
        "help" => Command::Help(Some(argument.to_string())),
        "skills" => Command::Skills,
        "doctor" => Command::Doctor,
        "backups" => Command::Backups,
        "restore" if argument.is_empty() => usage(),
        "restore" => Command::Restore(argument.to_string()),
        "memory" => {
            let query = rest
                .split_whitespace()
                .skip(1)
                .collect::<Vec<_>>()
                .join(" ");
            if query.is_empty() {
                usage()
            } else {
                Command::Memory(query)
            }
        }
        "project" => Command::Project(
            rest.split_whitespace()
                .skip(1)
                .collect::<Vec<_>>()
                .join(" "),
        ),
        "kb" => Command::Kb(
            rest.split_once(char::is_whitespace)
                .map(|(_, args)| args.trim().to_string())
                .unwrap_or_default(),
        ),
        "accept" => Command::Kb(format!(
            "accept {}",
            rest.split_once(char::is_whitespace)
                .map(|(_, scope)| scope.trim())
                .unwrap_or_default()
        )),
        "mic" => Command::Mic,
        "update" => match argument {
            "" => Command::Update { check: false },
            "check" => Command::Update { check: true },
            _ => usage(),
        },
        _ => Command::Refused(commands::unknown(&typed, Surface::Console)),
    }
}

async fn interrupted(cockpit: Option<&tui::Shared>) {
    match cockpit {
        Some(shared) => shared.interrupt.notified().await,
        None => {
            let _ = voice::servers::claimed_ctrl_c().await;
        }
    }
}

fn build_ui(mode: Mode) -> JumabekResult<(Box<dyn UserInterface>, Arc<dyn Notifier>)> {
    match mode {
        Mode::Tui => Err(JumabekError::ConfigError(
            "the cockpit starts with the program: restart with --interface tui".to_string(),
        )),
        Mode::Cli => {
            let mut cli = Cli::new()?;
            let notifier = cli
                .notifier()
                .unwrap_or_else(|| Arc::new(PlainNotifier) as Arc<dyn Notifier>);
            Ok((Box::new(cli), notifier))
        }
        Mode::Voice => Ok((
            Box::new(build_voice(voice::Echo::Terminal)?),
            Arc::new(PlainNotifier) as Arc<dyn Notifier>,
        )),
    }
}

fn build_voice(echo: voice::Echo) -> JumabekResult<Voice> {
    let (config, _) = Config::load()?;

    let provider = voice::stt::Provider::from_config(
        &config.agent.stt_provider,
        config.agent.stt_url.as_deref(),
        configs::secrets::groq_api_key,
    )?;

    let speech = voice::tts::Provider::from_config(
        &config.agent.tts_provider,
        config.agent.tts_url.as_deref(),
        &config.agent.tts_voices,
        config.agent.voice_name.as_deref(),
        &config.agent.language,
    )?;

    let speaker = match voice::speaker::Settings::from_config(
        &config.agent.speaker_provider,
        config.agent.speaker_url.as_deref(),
        config.agent.speaker_threshold,
        config.agent.speaker_margin,
    )? {
        Some(settings) => {
            let book = Arc::new(voice::speakers::Book::open(&config.db_path())?);
            Some(voice::speaker::Identifier::new(&settings, book)?)
        }
        None => None,
    };

    Voice::start(
        provider,
        speech,
        Some(config.agent.language.clone()),
        echo,
        speaker,
    )
}

async fn run_speaker_enrolment(ui: &mut dyn UserInterface, name: &str) -> JumabekResult<()> {
    let (config, _) = Config::load()?;
    let settings = voice::console::settings_of(&config)?;
    let book = voice::console::book_of(&config)?;
    let (lines, mut heard) = tokio::sync::mpsc::unbounded_channel::<String>();
    let say = move |line: String| {
        let _ = lines.send(line);
    };
    let mut work = std::pin::pin!(voice::console::enroll(&settings, &book, name, &[], &say));
    let done = loop {
        tokio::select! {
            Some(line) = heard.recv() => ui.show_status(&line).await?,
            done = &mut work => break done,
        }
    };
    while let Ok(line) = heard.try_recv() {
        ui.show_status(&line).await?;
    }
    ui.show_status(&done?).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_is_a_task() {
        assert!(matches!(
            parse_command("сколько файлов"),
            Command::Task(t) if t == "сколько файлов"
        ));
    }

    #[test]
    fn slash_commands_switch_the_interface() {
        assert!(matches!(
            parse_command("/interface voice"),
            Command::Switch(Mode::Voice)
        ));
        assert!(matches!(
            parse_command("/voice"),
            Command::Switch(Mode::Voice)
        ));
        assert!(matches!(parse_command("/cli"), Command::Switch(Mode::Cli)));
    }

    #[test]
    fn slash_mode_picks_how_much_the_agent_may_do_alone() {
        use crate::core::work_mode::WorkMode;

        assert!(matches!(
            parse_command("/mode plan"),
            Command::Work(Some(WorkMode::Plan))
        ));
        assert!(matches!(
            parse_command("/mode AUTO"),
            Command::Work(Some(WorkMode::Auto))
        ));
        assert!(matches!(parse_command("/mode"), Command::Work(None)));
    }

    #[test]
    fn slash_mode_no_longer_means_the_interface() {
        assert!(matches!(parse_command("/mode voice"), Command::Refused(_)));
    }

    #[test]
    fn the_commands_for_watching_and_steering_agents_are_read() {
        assert!(matches!(parse_command("/agents"), Command::Agents));
        assert!(matches!(
            parse_command("/attach ab12"),
            Command::Attach(id) if id == "ab12"
        ));
        assert!(matches!(parse_command("/detach"), Command::Detach));
        assert!(matches!(
            parse_command("/stop ab12"),
            Command::Steer(Steering::Stop, id) if id == "ab12"
        ));
        assert!(matches!(
            parse_command("/pause ab12"),
            Command::Steer(Steering::Pause, _)
        ));
        assert!(matches!(
            parse_command("/resume ab12"),
            Command::Steer(Steering::Resume, _)
        ));
    }

    #[test]
    fn steering_an_agent_without_saying_which_is_reported_not_guessed() {
        assert!(matches!(parse_command("/stop"), Command::Refused(_)));
        assert!(matches!(parse_command("/attach"), Command::Refused(_)));
    }

    #[test]
    fn session_commands_list_show_and_edit() {
        assert!(matches!(parse_command("/sessions"), Command::Sessions));
        assert!(matches!(parse_command("/session 7"), Command::Session(7)));
        assert!(matches!(
            parse_command("/session edit 7 the printer is at home now"),
            Command::SessionEdit(7, text) if text == "the printer is at home now"
        ));
    }

    #[test]
    fn a_session_command_without_what_it_needs_is_refused() {
        assert!(matches!(parse_command("/session"), Command::Refused(_)));
        assert!(matches!(
            parse_command("/session edit 7"),
            Command::Refused(_)
        ));
        assert!(matches!(
            parse_command("/session edit"),
            Command::Refused(_)
        ));
    }

    #[test]
    fn slash_project_carries_what_follows_it_to_the_handler() {
        assert!(matches!(
            parse_command("/project"),
            Command::Project(args) if args.is_empty()
        ));
        assert!(matches!(
            parse_command("/project add Deploy: main only"),
            Command::Project(args) if args == "add Deploy: main only"
        ));
        assert!(matches!(
            parse_command("/project init"),
            Command::Project(args) if args == "init"
        ));
    }

    #[test]
    fn slash_quit_exits() {
        assert!(matches!(parse_command("/quit"), Command::Quit));
        assert!(matches!(parse_command("/q"), Command::Quit));
    }

    #[test]
    fn unknown_slash_commands_are_reported() {
        assert!(matches!(parse_command("/telepathy"), Command::Refused(_)));
        assert!(matches!(
            parse_command("/mode telepathy"),
            Command::Refused(_)
        ));
        assert!(matches!(
            parse_command("/interface telepathy"),
            Command::Refused(_)
        ));
    }

    #[test]
    fn an_unknown_command_is_not_sent_to_the_agent_and_suggests_the_closest() {
        match parse_command("/atach ab12") {
            Command::Refused(said) => {
                assert!(said.contains("unknown command /atach"), "{said}");
                assert!(said.contains("did you mean /attach"), "{said}");
                assert!(said.contains("/help lists all"), "{said}");
            }
            _ => panic!("a word that is no command was run"),
        }
    }

    #[test]
    fn a_command_missing_its_argument_shows_its_usage_and_where_to_find_the_value() {
        for (line, usage, lists) in [
            ("/attach", "/attach <agent>", "/agents lists them"),
            ("/restore", "/restore <backup>", "/backups lists them"),
            ("/set", "/set <path> <value>", "/config lists the paths"),
            ("/memory", "/memory <words>", "something to look for"),
        ] {
            match parse_command(line) {
                Command::Refused(said) => {
                    assert!(said.contains(usage), "{said}");
                    assert!(said.contains(lists), "{said}");
                }
                _ => panic!("{line} was run without its argument"),
            }
        }
    }

    #[test]
    fn a_cockpit_screen_asked_for_in_the_terminal_says_where_it_lives() {
        for line in ["/tree", "/activity", "/status"] {
            match parse_command(line) {
                Command::Refused(said) => assert!(said.contains("cockpit"), "{said}"),
                _ => panic!("{line} did something in the terminal"),
            }
        }
    }

    #[test]
    fn every_command_the_cockpit_shares_with_the_terminal_is_read_here() {
        for cmd in commands::COMMANDS
            .iter()
            .filter(|c| c.scope.covers(Surface::Console))
        {
            let line = format!("/{} 1 x", cmd.name);
            if let Command::Refused(said) = parse_command(&line) {
                assert!(
                    !said.contains("unknown command"),
                    "/{} is registered for the terminal but not read: {said}",
                    cmd.name
                );
            }
        }
    }

    #[test]
    fn the_new_commands_are_read() {
        assert!(matches!(parse_command("/help"), Command::Help(None)));
        assert!(matches!(
            parse_command("/help attach"),
            Command::Help(Some(word)) if word == "attach"
        ));
        assert!(matches!(
            parse_command("/update check"),
            Command::Update { check: true }
        ));
        assert!(matches!(
            parse_command("/update"),
            Command::Update { check: false }
        ));
        assert!(matches!(
            parse_command("/restore 2026-01-01"),
            Command::Restore(id) if id == "2026-01-01"
        ));
        assert!(matches!(parse_command("/doctor"), Command::Doctor));
        assert!(matches!(parse_command("/mic"), Command::Mic));
    }

    #[test]
    fn a_path_is_not_mistaken_for_a_command() {
        assert!(matches!(
            parse_command("покажи /etc/hosts"),
            Command::Task(_)
        ));
    }
}
