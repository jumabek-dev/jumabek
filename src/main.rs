mod cli_args;
mod configs;
mod core;
mod diag;
mod doctor;
mod error;
mod interfaces;
mod memory;
mod panel;
mod skill_layer;
mod supervisor;
mod token_counter;
mod voice;

use std::sync::Arc;

use clap::Parser;

use cli_args::{Args, Manage, Mode};
use configs::Config;
use core::agent::Agent;
use core::jobs::JobStore;
use core::scheduler::{Notifier, PlainNotifier, Scheduler, SharedNotifier};
use error::{JumabekError, JumabekResult};
use interfaces::UserInterface;
use interfaces::cli::Cli;
use interfaces::tui;
use memory::Memory;
use skill_layer::{SkillRegistry, loader};
use supervisor::Supervisor;
use voice::Voice;

enum Command {
    Task(String),
    Switch(Mode),
    /// `/mode <x>` sets how much the agent may do on its own; bare `/mode` says
    /// what it is now.
    Work(Option<core::work_mode::WorkMode>),
    Decide {
        id: String,
        reply: core::asking::Reply,
    },
    Waiting,
    /// `/agents`: who is there, each under the one that started it.
    Agents,
    /// `/attach <id>`: watch one agent, and send it what is typed.
    Attach(String),
    Detach,
    /// `/watch`: everybody's events, as they happen.
    Watch,
    /// `/stop`, `/pause`, `/resume` an agent by id.
    Steer(Steering, String),
    /// `/sessions`: the topics so far, newest first.
    Sessions,
    /// `/session <id>`: what is written down about one.
    Session(i64),
    /// `/session edit <id> <text>`: replace its summary.
    SessionEdit(i64, String),
    Quit,
    Unknown(String),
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
        // No config, no agent: the scripted cockpit, every figure on it demo data.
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
        build_ui(mode, &config)?
    };
    let notifier = Arc::new(SharedNotifier::new(notifier));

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
        if one_shot.is_none() {
            ui.show_status("memory · starting the local embedding model")
                .await?;
        }

        match memory.start_retrieval().await {
            Ok(0) => {
                if one_shot.is_none() {
                    ui.show_status("memory · retrieval on, every fact already has a vector")
                        .await?;
                }
            }
            Ok(done) => {
                ui.show_status(&format!("memory · retrieval on, {} fact(s) embedded", done))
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

    // The cockpit takes the terminal now, so what was said while starting up is
    // already waiting in it, and a question can be answered while a turn runs.
    let mut running: Option<tui::Running> = cockpit.take().map(|pending| {
        let factory_config = config.clone();
        pending.start(
            Arc::clone(&agent),
            tui::Options {
                version: env!("CARGO_PKG_VERSION").to_string(),
                voice: Arc::new(move |echo| build_voice(&factory_config, echo)),
                voice_on_start: args.voice_in_the_cockpit(),
                since: started_at.clone(),
            },
        )
    });

    while let Some(input) = ui.read_request().await? {
        match parse_command(&input) {
            Command::Quit => break,

            Command::Switch(next) if next == mode => {
                ui.show_status(&format!("already in {} mode", next.as_str()))
                    .await?;
            }

            Command::Switch(next) => match build_ui(next, &config) {
                Ok((replacement, printer)) => {
                    // Leaving the cockpit: the terminal goes back before the
                    // other interface starts writing to it.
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
                ui.show_status(&format!(
                    "work mode {} (one of {})",
                    agent.work_mode().await,
                    core::work_mode::WorkMode::names()
                ))
                .await?;
            }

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
                    for seen in &everybody.history {
                        ui.show_status(&seen_line(seen)).await?;
                    }
                    ui.show_status("watching every agent · /detach to stop")
                        .await?;

                    let printer = Arc::clone(&notifier) as Arc<dyn Notifier>;
                    let watcher = tokio::spawn(async move {
                        while let Some(seen) = everybody.next().await {
                            printer.notify(format!("  {}", seen_line(&seen)));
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

            Command::Unknown(name) => {
                ui.show_error(&format!(
                    "unknown command '{}'. try /mode plan|auto|manual|watch, /interface <cli|voice>, /cli, /voice, \
                     /allow <id>, /deny <id>, /waiting, /agents, /attach <id>, /detach, \
                     /stop <id>, /pause <id>, /resume <id>, /sessions, /session <id>, \
                     /session edit <id> <text>, /quit",
                    name
                ))
                .await?;
            }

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
                // Nothing from a job, an agent working on its own or the inbox
                // may land in the middle of the answer being written. It waits
                // and comes out afterwards, in the order it was said.
                // The cockpit shows them as they happen, beside the answer.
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
                        ui.show_error(
                            "Interrupted. The agents this turn started were told to stop, and \
                             so were the commands they were running. Jobs carry on.",
                        )
                        .await?;
                    }
                }
            }
        }
    }

    // The terminal comes back before anything more is printed.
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

    agent.memory().close().await?;
    watchdog.log_event("shutdown");
    Ok(())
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

        Manage::Agents { once } => {
            let (config, _) = Config::load()?;

            if !config.inbox.enabled {
                return Err(JumabekError::ConfigError(
                    "watching agents needs the inbox open — set [inbox] enabled = true".to_string(),
                ));
            }

            watch_agents(config.inbox.port, *once).await?;
        }

        Manage::Tokens => {
            let (config, _) = Config::load()?;
            let memory = Memory::open(&config.db_path(), "cli").await?;
            let spending = memory.spending().await?;

            println!();
            if spending.is_empty() {
                println!("  no turns have been counted yet");
                println!();
                println!("  Counts appear here once a provider reports them. Everything the");
                println!("  session prints while running is a local estimate, not a bill.");
                println!();
                return Ok(());
            }

            for row in &spending {
                println!("  {} · {}", row.model, row.protocol);
                println!(
                    "       {} turn(s) · {} in · {} out — counted by the provider",
                    row.turns, row.counted_in, row.counted_out
                );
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

        Manage::Inbox => {
            let (config, _) = Config::load()?;
            println!();

            if !config.inbox.enabled {
                println!("  off — set [inbox] enabled = true in config.toml to open it");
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

        Manage::Doctor => {
            let checks = doctor::run().await?;
            doctor::print(&checks);
        }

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
            println!("  backups    {}", home.join("backups").display());
            println!("  workshop   {}", home.join("workshop").display());
            println!("  log        {}", home.join("supervisor.log").display());
            println!();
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

struct Endpoint {
    client: reqwest::Client,
    url: String,
}

impl panel::AsyncPoll for Endpoint {
    async fn once(&mut self) -> Result<panel::Running, String> {
        ask_for_agents(&self.client, &self.url).await
    }
}

async fn ask_for_agents(client: &reqwest::Client, url: &str) -> Result<panel::Running, String> {
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("could not reach {}: {}", url, e))?;

    response
        .json::<panel::Running>()
        .await
        .map_err(|e| format!("{} answered something unreadable: {}", url, e))
}

fn draw_agents(entries: &[core::agents::AgentEntry]) {
    println!();

    if entries.is_empty() {
        println!("  nothing running");
        println!();
        return;
    }

    println!(
        "  {:<10} {:<19} {:>7} {:>6}  DOING",
        "AGENT", "STATE", "ITER", "TIME"
    );

    for entry in entries {
        let indent = "  ".repeat(entry.depth as usize);
        println!(
            "  {:<10} {:<19} {:>7} {:>5}s  {}{}",
            entry.short_id(),
            entry.state.id(),
            entry.iteration,
            entry.seconds,
            indent,
            entry.doing
        );
        println!("  {:<10} {}{}", "", indent, cut(&entry.task, 70));
    }

    println!();
}

fn seen_line(seen: &core::agent::Seen) -> String {
    format!(
        "{} {} · {}",
        &seen.event.agent_id[..seen.event.agent_id.len().min(8)],
        seen.role.as_deref().unwrap_or(seen.kind.id()),
        seen.event.line()
    )
}

fn cut(text: &str, limit: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match flat.char_indices().nth(limit) {
        Some((at, _)) => format!("{}…", &flat[..at]),
        None => flat,
    }
}

async fn watch_agents(port: u16, once: bool) -> JumabekResult<()> {
    let url = format!("http://127.0.0.1:{}/agents", port);
    let client = reqwest::Client::new();

    if once {
        let first = ask_for_agents(&client, &url)
            .await
            .map_err(|why| JumabekError::ConfigError(format!("{} — is jumabek running?", why)))?;
        draw_agents(&first.agents);
        return Ok(());
    }

    panel::watch(url.clone(), Endpoint { client, url }).await
}

fn parse_command(input: &str) -> Command {
    let trimmed = input.trim();

    let Some(rest) = trimmed.strip_prefix('/') else {
        return Command::Task(trimmed.to_string());
    };

    let mut parts = rest.split_whitespace();
    let name = parts.next().unwrap_or("").to_lowercase();
    let argument = parts.next().unwrap_or("");

    match name.as_str() {
        "quit" | "exit" | "q" => Command::Quit,
        "allow" | "deny" | "answer" if argument.is_empty() => Command::Waiting,
        "allow" => Command::Decide {
            id: argument.to_string(),
            reply: core::asking::Reply::Allowed(true),
        },
        "deny" | "refuse" => Command::Decide {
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
                Command::Unknown("answer needs the answer after the id".to_string())
            } else {
                Command::Decide {
                    id: argument.to_string(),
                    reply: core::asking::Reply::Said(said),
                }
            }
        }
        "waiting" | "asks" => Command::Waiting,
        "agents" => Command::Agents,
        "attach" if argument.is_empty() => Command::Unknown("attach needs an agent id".to_string()),
        "attach" => Command::Attach(argument.to_string()),
        "detach" => Command::Detach,
        "watch" => Command::Watch,
        "stop" | "pause" | "resume" if argument.is_empty() => {
            Command::Unknown(format!("{} needs an agent id", name))
        }
        "stop" => Command::Steer(Steering::Stop, argument.to_string()),
        "pause" => Command::Steer(Steering::Pause, argument.to_string()),
        "resume" => Command::Steer(Steering::Resume, argument.to_string()),
        "sessions" | "topics" => Command::Sessions,
        "session" if argument == "edit" => {
            let mut words = rest.split_whitespace().skip(2);
            let id = words
                .next()
                .and_then(|id| id.trim_start_matches('#').parse().ok());
            let text = words.collect::<Vec<_>>().join(" ");

            match id {
                Some(id) if !text.is_empty() => Command::SessionEdit(id, text),
                _ => Command::Unknown("session edit needs an id and the new summary".to_string()),
            }
        }
        "session" => match argument.trim_start_matches('#').parse() {
            Ok(id) => Command::Session(id),
            Err(_) => Command::Unknown("session needs a number: /sessions lists them".to_string()),
        },
        "mode" if argument.is_empty() => Command::Work(None),
        "mode" => match core::work_mode::WorkMode::parse(argument) {
            Some(mode) => Command::Work(Some(mode)),
            None => Command::Unknown(format!(
                "mode {} (the modes are {})",
                argument,
                core::work_mode::WorkMode::names()
            )),
        },
        "interface" => match Mode::parse(argument) {
            Some(mode) => Command::Switch(mode),
            None => Command::Unknown(format!("interface {}", argument)),
        },
        "cli" | "voice" => match Mode::parse(&name) {
            Some(mode) => Command::Switch(mode),
            None => Command::Unknown(name),
        },
        other => Command::Unknown(other.to_string()),
    }
}

/// Ends when the turn that is running should stop: ctrl-c in the cockpit, which
/// holds the terminal in raw mode and so never raises a signal, or the signal in
/// every other interface.
async fn interrupted(cockpit: Option<&tui::Shared>) {
    match cockpit {
        Some(shared) => shared.interrupt.notified().await,
        None => {
            let _ = tokio::signal::ctrl_c().await;
        }
    }
}

fn build_ui(
    mode: Mode,
    config: &Config,
) -> JumabekResult<(Box<dyn UserInterface>, Arc<dyn Notifier>)> {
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
            Box::new(build_voice(config, voice::Echo::Terminal)?),
            Arc::new(PlainNotifier) as Arc<dyn Notifier>,
        )),
    }
}

fn build_voice(config: &Config, echo: voice::Echo) -> JumabekResult<Voice> {
    let key = configs::secrets::groq_api_key()?.ok_or_else(|| {
        JumabekError::ConfigError(
            "voice mode needs a Groq key: set JUMABEK_GROQ_API_KEY, \
             or add [voice] groq_api_key = \"...\" to secrets.toml"
                .to_string(),
        )
    })?;

    Voice::start(
        key,
        config.agent.voice_name.clone(),
        Some(config.agent.language.clone()),
        echo,
    )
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
        assert!(matches!(parse_command("/mode voice"), Command::Unknown(_)));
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
        assert!(matches!(parse_command("/stop"), Command::Unknown(_)));
        assert!(matches!(parse_command("/attach"), Command::Unknown(_)));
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
        assert!(matches!(parse_command("/session"), Command::Unknown(_)));
        assert!(matches!(
            parse_command("/session edit 7"),
            Command::Unknown(_)
        ));
        assert!(matches!(
            parse_command("/session edit"),
            Command::Unknown(_)
        ));
    }

    #[test]
    fn slash_quit_exits() {
        assert!(matches!(parse_command("/quit"), Command::Quit));
        assert!(matches!(parse_command("/q"), Command::Quit));
    }

    #[test]
    fn unknown_slash_commands_are_reported() {
        assert!(matches!(parse_command("/telepathy"), Command::Unknown(_)));
        assert!(matches!(
            parse_command("/mode telepathy"),
            Command::Unknown(_)
        ));
        assert!(matches!(
            parse_command("/interface telepathy"),
            Command::Unknown(_)
        ));
    }

    #[test]
    fn a_path_is_not_mistaken_for_a_command() {
        assert!(matches!(
            parse_command("покажи /etc/hosts"),
            Command::Task(_)
        ));
    }
}
