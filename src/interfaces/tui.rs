use std::collections::HashMap;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use juma_tui::app::{
    ActivityLine, Answer, App, Ask as Question, Cockpit as Panels, Effect, Event, FeedKind,
    FeedLine, HISTORY_PAGE, KbEntryRow, KbScopeRow, Member, PastKind, PastPage, PastRow, Request,
    RoleLine, SessionRow, UsageView, VoicePhase,
};
use juma_tui::commands;
use juma_tui::term::{self, Term};
use juma_tui::theme::{self, Theme};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::{Notify, oneshot};
use tokio::task::JoinHandle;

use crate::core::agent::{Agent, Glance, Overview, Seen};
use crate::core::asking::{Ask, Reply, Wanted};
use crate::core::narrate::Narrator;
use crate::core::scheduler::Notifier;
use crate::core::task::Choice;
use crate::core::work_mode::WorkMode;
use crate::error::{JumabekError, JumabekResult};
use crate::interfaces::UserInterface;
use crate::memory::Memory;
use crate::memory::chat::Kind as ChatKind;
use crate::voice::sentences::Lang;
use crate::voice::{Echo, Note, Voice};

const WAITING_POLL: Duration = Duration::from_millis(250);
const PANELS_EVERY: u32 = 12;

pub type VoiceFactory = Arc<dyn Fn(Echo) -> JumabekResult<Voice> + Send + Sync>;

pub struct Shared {
    pub interrupt: Notify,
    quit: AtomicBool,
    stop_reader: Arc<AtomicBool>,
}

impl Shared {
    pub fn quitting(&self) -> bool {
        self.quit.load(Ordering::SeqCst)
    }

    fn quit_now(&self) {
        self.quit.store(true, Ordering::SeqCst);
        self.stop_reader.store(true, Ordering::Relaxed);
        self.interrupt.notify_waiters();
    }
}

fn give_back_the_terminal() {
    crate::diag::clear();
    term::clear_background_panic();
    term::restore();
}

struct ScreenGuard(Arc<Shared>);

impl Drop for ScreenGuard {
    fn drop(&mut self) {
        self.0.quit_now();
        give_back_the_terminal();
    }
}

enum Incoming {
    Event(Event),
    Ask {
        request: Request,
        reply: oneshot::Sender<Answer>,
    },
    VoiceOff,
}

type Spoken = (String, Option<Lang>);

type Speaker = Arc<Mutex<Option<UnboundedSender<Spoken>>>>;

pub struct TuiUi {
    screen: UnboundedSender<Incoming>,
    lines: UnboundedReceiver<String>,
    shared: Arc<Shared>,
    speaker: Speaker,
    asked: u32,
}

pub struct Pending {
    incoming: UnboundedReceiver<Incoming>,
    screen: UnboundedSender<Incoming>,
    lines: UnboundedSender<String>,
    shared: Arc<Shared>,
    speaker: Speaker,
}

pub fn channel() -> (TuiUi, Pending) {
    let (screen, incoming) = unbounded_channel();
    let (lines_tx, lines) = unbounded_channel();
    let shared = Arc::new(Shared {
        interrupt: Notify::new(),
        quit: AtomicBool::new(false),
        stop_reader: Arc::new(AtomicBool::new(false)),
    });
    let speaker: Speaker = Arc::new(Mutex::new(None));
    (
        TuiUi {
            screen: screen.clone(),
            lines,
            shared: Arc::clone(&shared),
            speaker: Arc::clone(&speaker),
            asked: 0,
        },
        Pending {
            incoming,
            screen,
            lines: lines_tx,
            shared,
            speaker,
        },
    )
}

impl TuiUi {
    pub fn shared(&self) -> Arc<Shared> {
        Arc::clone(&self.shared)
    }

    fn show(&self, event: Event) {
        let _ = self.screen.send(Incoming::Event(event));
    }

    fn speak(&self, text: &str, stated: Option<Lang>) {
        if let Ok(guard) = self.speaker.lock()
            && let Some(speaker) = guard.as_ref()
        {
            let _ = speaker.send((text.to_string(), stated));
        }
    }
}

#[async_trait::async_trait]
impl UserInterface for TuiUi {
    async fn read_request(&mut self) -> JumabekResult<Option<String>> {
        self.show(Event::Busy(false));
        if self.shared.quitting() {
            return Ok(None);
        }
        let line = self.lines.recv().await;
        if self.shared.quitting() {
            return Ok(None);
        }
        if line.is_some() {
            self.show(Event::Busy(true));
        }
        Ok(line)
    }

    async fn show_response(&mut self, text: &str) -> JumabekResult<()> {
        self.show_reply(text, None).await
    }

    async fn show_reply(&mut self, text: &str, stated: Option<Lang>) -> JumabekResult<()> {
        self.show(Event::Say(text.to_string()));
        self.speak(text, stated);
        Ok(())
    }

    async fn stream_begin(&mut self) -> JumabekResult<()> {
        self.show(Event::StreamBegin);
        Ok(())
    }

    async fn stream_update(&mut self, whole: &str) -> JumabekResult<()> {
        self.show(Event::StreamUpdate(whole.to_string()));
        Ok(())
    }

    async fn stream_end(&mut self, keep: Option<&str>) -> JumabekResult<()> {
        self.stream_end_reply(keep, None).await
    }

    async fn stream_end_reply(
        &mut self,
        keep: Option<&str>,
        stated: Option<Lang>,
    ) -> JumabekResult<()> {
        self.show(Event::StreamEnd(keep.map(str::to_string)));
        if let Some(text) = keep {
            self.speak(text, stated);
        }
        Ok(())
    }

    fn streams(&self) -> bool {
        true
    }

    async fn show_status(&mut self, text: &str) -> JumabekResult<()> {
        self.show(Event::Info(text.to_string()));
        Ok(())
    }

    async fn show_error(&mut self, text: &str) -> JumabekResult<()> {
        self.show(Event::Error(text.to_string()));
        Ok(())
    }

    async fn ask_permission(
        &mut self,
        action: &str,
        description: &str,
        risk_level: &str,
    ) -> JumabekResult<bool> {
        self.asked += 1;
        let (reply, answer) = oneshot::channel();
        let request = Request {
            id: format!("ui{}", self.asked),
            who: "juma".to_string(),
            ask: Question::Permission {
                action: action.to_string(),
                detail: description.to_string(),
                risk: risk_level.to_string(),
            },
            blocking: true,
            local: true,
        };
        if self.screen.send(Incoming::Ask { request, reply }).is_err() {
            return Ok(false);
        }
        Ok(matches!(answer.await, Ok(Answer::Allow(true))))
    }

    async fn read_secret(&mut self, target: &str, why: &str) -> JumabekResult<Option<String>> {
        self.asked += 1;
        let (reply, answer) = oneshot::channel();
        let request = Request {
            id: format!("ui{}", self.asked),
            who: "juma".to_string(),
            ask: Question::Secret {
                target: target.to_string(),
                why: why.to_string(),
            },
            blocking: true,
            local: true,
        };
        if self.screen.send(Incoming::Ask { request, reply }).is_err() {
            return Ok(None);
        }
        Ok(match answer.await {
            Ok(Answer::Secret(value)) if !value.is_empty() => Some(value),
            _ => None,
        })
    }

    async fn prompt_choice(&mut self, message: &str, options: &[Choice]) -> JumabekResult<String> {
        if options.is_empty() {
            return Err(JumabekError::InternalError(
                "prompt_choice called with no options".to_string(),
            ));
        }
        self.asked += 1;
        let (reply, answer) = oneshot::channel();
        let request = Request {
            id: format!("ui{}", self.asked),
            who: "juma".to_string(),
            ask: Question::Words {
                message: message.to_string(),
                options: options
                    .iter()
                    .map(|o| (o.label.clone(), o.value.clone()))
                    .collect(),
                free: false,
            },
            blocking: true,
            local: true,
        };
        if self.screen.send(Incoming::Ask { request, reply }).is_err() {
            return Ok(options[0].value.clone());
        }
        match answer.await {
            Ok(Answer::Said(value)) => Ok(value),
            _ => Ok(options[0].value.clone()),
        }
    }
}

struct CockpitNotifier {
    screen: UnboundedSender<Incoming>,
    speaker: Speaker,
}

impl Notifier for CockpitNotifier {
    fn reply(&self, text: String) {
        let _ = self.screen.send(Incoming::Event(Event::Say(text.clone())));
        if let Ok(guard) = self.speaker.lock()
            && let Some(speaker) = guard.as_ref()
        {
            let _ = speaker.send((text, None));
        }
    }

    fn notify(&self, text: String) {
        let text = text.replace('\u{7}', "");
        let text = text.trim_end();
        if !text.trim().is_empty() {
            let _ = self
                .screen
                .send(Incoming::Event(Event::Info(text.to_string())));
        }
    }
}

pub struct Options {
    pub version: String,
    pub voice: VoiceFactory,
    pub voice_on_start: bool,
    pub since: String,
}

pub struct Running {
    task: Option<JoinHandle<io::Result<()>>>,
    shared: Arc<Shared>,
}

impl Pending {
    pub fn notifier(&self) -> Arc<dyn Notifier> {
        Arc::new(CockpitNotifier {
            screen: self.screen.clone(),
            speaker: Arc::clone(&self.speaker),
        })
    }

    pub fn start(self, agent: Arc<Agent>, options: Options) -> Running {
        let shared = Arc::clone(&self.shared);

        let remarks = self.screen.clone();
        crate::diag::install(Arc::new(move |line| {
            let _ = remarks.send(Incoming::Event(Event::Activity(ActivityLine::note(&line))));
        }));
        let panics = self.screen.clone();
        term::install_panic_hook();
        term::on_background_panic(Arc::new(move |message| {
            let _ = panics.send(Incoming::Event(Event::Activity(ActivityLine::note(
                &message,
            ))));
        }));

        let task = tokio::spawn(run(self, agent, options));
        Running {
            task: Some(task),
            shared,
        }
    }
}

impl Running {
    pub async fn shutdown(mut self) -> io::Result<()> {
        self.shared.quit_now();
        let Some(task) = self.task.take() else {
            return Ok(());
        };
        match task.await {
            Ok(result) => result,
            Err(e) if e.is_panic() => {
                let payload = e.into_panic();
                let said = payload
                    .downcast_ref::<&str>()
                    .map(|s| s.to_string())
                    .or_else(|| payload.downcast_ref::<String>().cloned())
                    .unwrap_or_else(|| "no message".to_string());
                Err(io::Error::other(format!("the screen panicked: {}", said)))
            }
            Err(e) => Err(io::Error::other(e.to_string())),
        }
    }

    fn abandon(&mut self, restore: impl FnOnce()) {
        if let Some(task) = self.task.take() {
            task.abort();
            self.shared.quit_now();
            crate::diag::clear();
            term::clear_background_panic();
            restore();
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.abandon(term::restore);
    }
}

struct VoiceRun {
    voice: Arc<Voice>,
    listener: JoinHandle<()>,
    speaker: JoinHandle<()>,
}

struct Screen {
    app: App,
    agent: Arc<Agent>,
    lines: UnboundedSender<String>,
    shared: Arc<Shared>,
    to_screen: UnboundedSender<Incoming>,
    speaker: Speaker,
    local: HashMap<String, oneshot::Sender<Answer>>,
    voice: Option<VoiceRun>,
    factory: VoiceFactory,
    since: String,
    feeder: Option<JoinHandle<()>>,
    sessions_query: Option<String>,
    narrator: Narrator,
}

async fn past_page(memory: &Memory, before: Option<i64>) -> Result<PastPage, String> {
    memory
        .chat_before(before, HISTORY_PAGE)
        .await
        .map(|page| PastPage {
            rows: page
                .rows
                .into_iter()
                .map(|row| PastRow {
                    id: row.id,
                    kind: match row.kind {
                        ChatKind::Said => PastKind::Said,
                        ChatKind::Reply => PastKind::Reply,
                        ChatKind::Call => PastKind::Call,
                    },
                    text: row.text,
                })
                .collect(),
            has_more: page.has_more,
        })
        .map_err(|e| e.to_string())
}

const SESSIONS_SHOWN: u32 = 40;
const AGENTS_EVERY: u32 = 4;

async fn run(pending: Pending, agent: Arc<Agent>, options: Options) -> io::Result<()> {
    let Pending {
        mut incoming,
        screen,
        lines,
        shared,
        speaker,
    } = pending;

    let _guard = ScreenGuard(Arc::clone(&shared));
    let mut term = term::enter()?;

    let theme = theme::from_env();
    let stop = Arc::clone(&shared.stop_reader);
    let (raw_tx, mut raw) = unbounded_channel();
    let reader = term::spawn_reader(Arc::clone(&stop), move |event| raw_tx.send(event).is_ok());

    let mut feed = agent.subscribe_all(15).await.ok();
    let mut screen = Screen {
        app: App::new(options.version),
        agent,
        lines,
        shared: Arc::clone(&shared),
        to_screen: screen,
        speaker,
        local: HashMap::new(),
        voice: None,
        factory: options.voice,
        since: options.since,
        feeder: None,
        sessions_query: None,
        narrator: Narrator::default(),
    };
    if let Some(feed) = &feed {
        for seen in &feed.history {
            let line = screen.narrator.line(seen);
            screen.note(Event::Activity(line));
        }
    }
    screen.load_past(None).await;
    screen.refresh().await;
    screen.refresh_agents().await;
    screen.poll_waiting().await;
    if options.voice_on_start {
        screen.toggle_voice().await;
    }

    let result = screen
        .event_loop(&mut term, &theme, &mut incoming, &mut raw, &mut feed)
        .await;

    shared.quit_now();
    screen.stop_voice();
    screen.stop_feed();
    give_back_the_terminal();
    let _ = reader.join();
    result
}

impl Screen {
    async fn event_loop(
        &mut self,
        term: &mut Term,
        theme: &Theme,
        incoming: &mut UnboundedReceiver<Incoming>,
        raw: &mut UnboundedReceiver<term::RawEvent>,
        feed: &mut Option<Overview>,
    ) -> io::Result<()> {
        let mut tick = tokio::time::interval(term::TICK);
        let mut poll = tokio::time::interval(WAITING_POLL);
        let mut polls = 0u32;

        while !self.app.quit && !self.shared.quitting() {
            term::draw(term, &mut self.app, theme)?;
            tokio::select! {
                Some(event) = raw.recv() => {
                    let effects = term::handle(&mut self.app, event);
                    self.run(effects).await;
                }
                Some(message) = incoming.recv() => self.receive(message).await,
                seen = next_seen(feed) => match seen {
                    Some(seen) => {
                        let line = self.narrator.line(&seen);
                        self.note(Event::Activity(line));
                    }
                    None => *feed = None,
                },
                _ = tick.tick() => {
                    self.app.tick();
                    if let Some(run) = &self.voice {
                        let level = run.voice.level();
                        self.note(Event::MicLevel(level));
                    }
                }
                _ = poll.tick() => {
                    self.poll_waiting().await;
                    polls += 1;
                    if polls.is_multiple_of(PANELS_EVERY) {
                        self.refresh().await;
                    }
                    let watching = self.app.view == juma_tui::app::View::Agents
                        || self.app.attached.is_some();
                    if polls.is_multiple_of(PANELS_EVERY)
                        || (watching && polls.is_multiple_of(AGENTS_EVERY))
                    {
                        self.refresh_agents().await;
                    }
                }
            }
        }
        Ok(())
    }

    fn note(&mut self, event: Event) {
        let _ = self.app.apply(event);
    }

    async fn receive(&mut self, message: Incoming) {
        match message {
            Incoming::Event(event) => {
                let effects = self.app.apply(event);
                self.run(effects).await;
            }
            Incoming::Ask { request, reply } => {
                self.local.insert(request.id.clone(), reply);
                self.note(Event::Ask(request));
            }
            Incoming::VoiceOff => {
                if self.voice.is_some() {
                    self.stop_voice();
                    self.note(Event::Info("voice off".to_string()));
                }
            }
        }
    }

    async fn run(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::Line(line) => {
                    let _ = self.lines.send(line);
                }
                Effect::Decide { id, answer } => self.decide(&id, answer).await,
                Effect::SetMode(None) => {
                    let now = self.agent.work_mode().await;
                    self.note(Event::Info(commands::mode_lines(&now.to_string()).join(
                        "
",
                    )));
                }
                Effect::SetMode(Some(asked)) => match WorkMode::parse(&asked) {
                    Some(mode) => {
                        self.agent.set_work_mode(mode).await;
                        self.note(Event::WorkMode(mode.to_string()));
                        self.note(Event::Info(format!("work mode {}", mode)));
                    }
                    None => self.note(Event::Error(format!(
                        "'{}' is not a work mode: the modes are {} (/mode explains them)",
                        asked,
                        WorkMode::names()
                    ))),
                },
                Effect::ToggleVoice => self.toggle_voice().await,
                Effect::Interrupt => self.shared.interrupt.notify_waiters(),
                Effect::Quit => {
                    self.shared.quit_now();
                    let _ = self.lines.send("/quit".to_string());
                }
                Effect::Attach(id) => self.attach(&id).await,
                Effect::Detach => self.stop_feed(),
                Effect::SendTo { agent, text } => {
                    if let Err(why) = self.agent.send_as_user(&agent, &text).await {
                        self.note(Event::Error(why));
                    }
                }
                Effect::Pause(id) => {
                    match self.agent.pause_agent(&id).await {
                        Ok(id) => self.note(Event::Info(format!(
                            "{} pauses at its next checkpoint",
                            short(&id)
                        ))),
                        Err(why) => self.note(Event::Error(why)),
                    }
                    self.refresh_agents().await;
                }
                Effect::Resume(id) => {
                    match self.agent.resume_agent(&id).await {
                        Ok(id) => self.note(Event::Info(format!("{} carries on", short(&id)))),
                        Err(why) => self.note(Event::Error(why)),
                    }
                    self.refresh_agents().await;
                }
                Effect::Stop(id) => {
                    match self.agent.stop_agent(&id).await {
                        Ok(count) => self.note(Event::Info(format!(
                            "stopping {} and {} below it",
                            short(&id),
                            count.saturating_sub(1)
                        ))),
                        Err(why) => self.note(Event::Error(why)),
                    }
                    self.refresh_agents().await;
                }
                Effect::Sessions(query) => self.load_sessions(query).await,
                Effect::ShowSession(id) => self.show_session(id).await,
                Effect::ResumeSession(id) => {
                    let said = self.agent.resume_session_as_user(id).await;
                    let first = said.lines().next().unwrap_or("").to_string();
                    if said.starts_with("[SESSION ERROR]") {
                        self.note(Event::Error(first));
                    } else {
                        self.note(Event::Info(first));
                    }
                    let query = self.sessions_query.clone();
                    self.load_sessions(query).await;
                }
                Effect::EditSummary { id, text } => {
                    match self.agent.edit_session(id, &text).await {
                        Ok(said) => self.note(Event::Info(said)),
                        Err(why) => self.note(Event::Error(why)),
                    }
                    let query = self.sessions_query.clone();
                    self.load_sessions(query).await;
                    self.show_session(id).await;
                }
                Effect::Doctor => {
                    let to_screen = self.to_screen.clone();
                    tokio::spawn(async move {
                        let lines = match crate::doctor::run().await {
                            Ok(checks) => crate::doctor::lines(&checks),
                            Err(e) => vec![format!("the checks could not run: {}", e)],
                        };
                        report(&to_screen, "doctor", lines);
                    });
                }
                Effect::Backups => {
                    let to_screen = self.to_screen.clone();
                    tokio::spawn(async move {
                        let lines = tokio::task::spawn_blocking(backup_lines)
                            .await
                            .unwrap_or_else(|e| vec![format!("could not read them: {}", e)]);
                        report(&to_screen, "backups", lines);
                    });
                }
                Effect::Restore(id) => {
                    self.note(Event::Info(
                        "restoring... anything you type runs after it is done".to_string(),
                    ));
                    let to_screen = self.to_screen.clone();
                    let agent = Arc::clone(&self.agent);
                    tokio::spawn(async move {
                        let lines = match agent.restore_snapshot(&id).await {
                            Ok(lines) => lines,
                            Err(said) => vec![said],
                        };
                        report(&to_screen, "restore", lines);
                    });
                }
                Effect::Memory(query) => {
                    let lines = memory_lines(&self.agent, &query).await;
                    self.note(Event::Report {
                        title: "memory".to_string(),
                        lines,
                    });
                }
                Effect::Project(args) => {
                    let lines = tokio::task::spawn_blocking(move || {
                        crate::core::project::command_lines(&args)
                    })
                    .await
                    .unwrap_or_else(|e| vec![format!("could not read the project: {}", e)]);
                    self.note(Event::Report {
                        title: "project".to_string(),
                        lines,
                    });
                }
                Effect::Kb(args) => {
                    let to_screen = self.to_screen.clone();
                    spawn_kb(Arc::clone(&self.agent), args, move |lines| {
                        report(&to_screen, "kb", lines)
                    });
                }
                Effect::KbAccept(scope) => {
                    let to_screen = self.to_screen.clone();
                    spawn_kb(
                        Arc::clone(&self.agent),
                        format!("accept {}", scope),
                        move |lines| {
                            let _ = to_screen.send(Incoming::Event(Event::Info(lines.join("\n"))));
                        },
                    );
                }
                Effect::KbScopes => self.load_kb_scopes().await,
                Effect::KbEntries(scope) => self.load_kb_entries(scope).await,
                Effect::MorePast(before) => self.load_past(Some(before)).await,
                Effect::Mic => self.mic_check(),
                Effect::UpdateCheck { ask } => {
                    let to_screen = self.to_screen.clone();
                    tokio::spawn(async move {
                        match crate::update::lookup_lines().await {
                            Ok((lines, found)) => {
                                report(&to_screen, "update", lines);
                                if ask && let Some(found) = found {
                                    let _ = to_screen.send(Incoming::Event(Event::UpdateAvailable {
                                        text: format!(
                                            "Install JumaBek {} now? Your settings and skills are saved first. Restart afterwards.",
                                            found.latest
                                        ),
                                        version: found.latest,
                                    }));
                                }
                            }
                            Err(why) => report(&to_screen, "update", vec![why]),
                        }
                    });
                }
                Effect::Update => {
                    self.note(Event::Info(
                        "updating... anything you type runs after it is done".to_string(),
                    ));
                    let to_screen = self.to_screen.clone();
                    tokio::spawn(async move {
                        let lines = match crate::update::lookup_lines().await {
                            Ok((_, Some(found))) => crate::update::install_in_session(&found)
                                .await
                                .unwrap_or_else(|why| vec![why]),
                            Ok((lines, None)) => lines,
                            Err(why) => vec![why],
                        };
                        report(&to_screen, "update", lines);
                    });
                }
                Effect::Core(line) => {
                    let _ = self.lines.send(line);
                }
            }
        }
    }

    fn stop_feed(&mut self) {
        if let Some(feeder) = self.feeder.take() {
            feeder.abort();
        }
    }

    async fn attach(&mut self, id: &str) {
        self.stop_feed();
        let mut watching = match self.agent.subscribe(id).await {
            Ok(watching) => watching,
            Err(e) => {
                self.note(Event::Error(e.to_string()));
                return;
            }
        };
        for event in &watching.history {
            self.note(Event::AgentLine {
                agent: id.to_string(),
                line: feed_line(event),
            });
        }
        let to_screen = self.to_screen.clone();
        let agent = id.to_string();
        self.feeder = Some(tokio::spawn(async move {
            while let Some(event) = watching.next().await {
                let line = Event::AgentLine {
                    agent: agent.clone(),
                    line: feed_line(&event),
                };
                if to_screen.send(Incoming::Event(line)).is_err() {
                    return;
                }
            }
        }));
        self.refresh_agents().await;
    }

    async fn refresh_agents(&mut self) {
        let user_only: std::collections::HashSet<String> = self
            .agent
            .outstanding()
            .await
            .into_iter()
            .filter(|wanted| wanted.user_only)
            .map(|wanted| wanted.asked_by)
            .collect();
        let rows = self
            .agent
            .agent_tree()
            .await
            .into_iter()
            .map(|entry| juma_tui::app::AgentRow {
                awaiting_user: user_only.contains(&entry.agent_id),
                depth: entry.depth,
                kind: entry.kind.id().to_string(),
                role: entry.role.clone().unwrap_or_default(),
                state: entry.state.id().to_string(),
                doing: entry.doing.clone(),
                secs: entry.seconds,
                id: entry.agent_id,
            })
            .collect();
        self.note(Event::Agents(rows));
    }

    async fn load_past(&mut self, before: Option<i64>) {
        match past_page(self.agent.memory(), before).await {
            Ok(page) => self.note(Event::Past(page)),
            Err(why) => {
                self.note(Event::PastFailed);
                self.note(Event::Error(why));
            }
        }
    }

    async fn load_sessions(&mut self, query: Option<String>) {
        let query = query.filter(|q| !q.trim().is_empty());
        self.sessions_query = query.clone();
        let rows: Result<Vec<SessionRow>, String> = match &query {
            None => self
                .agent
                .list_sessions(SESSIONS_SHOWN)
                .await
                .map(|rows| {
                    rows.into_iter()
                        .map(|row| SessionRow {
                            id: row.id,
                            title: row.title,
                            started: row.started_at,
                            ended: row.ended_at.is_some(),
                            summary: first_line(&row.summary),
                        })
                        .collect()
                })
                .map_err(|e| e.to_string()),
            Some(q) => self
                .agent
                .find_sessions(q, SESSIONS_SHOWN)
                .await
                .map(|hits| {
                    hits.into_iter()
                        .map(|hit| SessionRow {
                            id: hit.id,
                            title: hit.title,
                            started: hit.started_at,
                            ended: true,
                            summary: first_line(&hit.excerpt),
                        })
                        .collect()
                })
                .map_err(|e| e.to_string()),
        };
        match rows {
            Ok(rows) => self.note(Event::Sessions(rows)),
            Err(why) => self.note(Event::Error(why)),
        }
    }

    async fn load_kb_scopes(&mut self) {
        match self.agent.kb_scope_lines().await {
            Ok(lines) => {
                let rows = lines
                    .into_iter()
                    .map(|line| KbScopeRow {
                        id: line.id,
                        name: line.name,
                        path: line.path,
                        description: line.description,
                        depth: line.depth,
                        own: line.own,
                        inherited: line.inherited,
                        also: line.also,
                        attached: line.attached,
                    })
                    .collect();
                self.note(Event::KbScopes(rows));
                let first = self.app.kb.current().map(|row| row.id.clone());
                if let Some(id) = first
                    && self.app.kb.problem.is_none()
                {
                    self.load_kb_entries(id).await;
                }
            }
            Err(why) => self.note(Event::KbProblem(why)),
        }
    }

    async fn load_kb_entries(&mut self, scope: String) {
        match self.agent.kb_entry_lines(&scope).await {
            Ok(lines) => {
                let rows = lines
                    .into_iter()
                    .map(|line| KbEntryRow {
                        id: line.id,
                        title: line.title,
                        kind: line.kind,
                        provenance: line.provenance,
                        from: line.from,
                        due: line.due,
                    })
                    .collect();
                self.note(Event::KbEntries { scope, rows });
            }
            Err(why) => self.note(Event::KbProblem(why)),
        }
    }

    async fn show_session(&mut self, id: i64) {
        let text = match self.agent.session_report(id).await {
            Ok(Some(report)) => report,
            Ok(None) => format!("there is no session #{}", id),
            Err(e) => e.to_string(),
        };
        self.note(Event::SessionDetail { id, text });
    }

    fn mic_check(&mut self) {
        if self.voice.is_some() {
            self.note(Event::Report {
                title: "mic".to_string(),
                lines: vec![
                    "the microphone is in use by voice mode".to_string(),
                    "turn it off with /voice, then run /mic again".to_string(),
                ],
            });
            return;
        }
        let to_screen = self.to_screen.clone();
        tokio::task::spawn_blocking(move || {
            let sender = to_screen.clone();
            let mut say = move |line: String| {
                let _ = sender.send(Incoming::Event(Event::ReportLine(line)));
            };
            if let Err(e) = crate::voice::mic::level_report(commands::MIC_SECONDS, &mut say) {
                let _ = to_screen.send(Incoming::Event(Event::ReportLine(format!(
                    "the microphone check failed: {}",
                    e
                ))));
            }
        });
    }

    async fn decide(&mut self, id: &str, answer: Answer) {
        if let Some(reply) = self.local.remove(id) {
            let _ = reply.send(answer);
            return;
        }
        let reply = match answer {
            Answer::Allow(yes) => Reply::Allowed(yes),
            Answer::Said(text) => Reply::Said(text),
            Answer::Secret(value) => Reply::Secret(value),
        };
        if self.agent.decide(id, reply).await.is_none() {
            self.note(Event::Refused {
                id: id.to_string(),
                why: format!(
                    "'{}' could not be settled that way: already answered, out of patience, or \
                     a verdict where words were wanted",
                    id
                ),
            });
        }
    }

    async fn poll_waiting(&mut self) {
        let waiting: Vec<Request> = self
            .agent
            .outstanding()
            .await
            .iter()
            .map(to_request)
            .collect();
        self.note(Event::Outstanding(waiting));

        let gone: Vec<String> = self
            .local
            .iter()
            .filter(|(_, reply)| reply.is_closed())
            .map(|(id, _)| id.clone())
            .collect();
        for id in gone {
            self.local.remove(&id);
            self.note(Event::Withdraw(id));
        }
    }

    async fn refresh(&mut self) {
        let glance = self.agent.glance().await;
        let usage = self.agent.memory().usage_report(&self.since).await.ok();
        let (snapshots, choices) = tokio::task::spawn_blocking(|| {
            let backups = super::hints::backups();
            (
                backups.as_ref().map(|all| all.len()),
                (
                    backups.unwrap_or_default(),
                    super::hints::settings(),
                    super::hints::secrets(),
                    super::hints::speakers(),
                ),
            )
        })
        .await
        .unwrap_or_default();
        let mut shown = panels(glance, usage, snapshots);
        let speakers;
        (shown.backups, shown.settings, shown.secrets, speakers) = choices;
        self.note(Event::Speakers(speakers));
        self.note(Event::Cockpit(shown));
    }

    async fn toggle_voice(&mut self) {
        if self.voice.is_some() {
            self.stop_voice();
            self.note(Event::Info("voice off".to_string()));
            return;
        }

        self.note(Event::Info("voice: starting the microphone".to_string()));
        let to_screen = self.to_screen.clone();
        let echo = Echo::Notes(Arc::new(move |note| {
            let phase = match note {
                Note::SpeechFailed(message) | Note::RecognitionFailed(message) => {
                    let _ = to_screen.send(Incoming::Event(Event::Error(message)));
                    None
                }
                Note::Fingerprint(message) => {
                    let _ = to_screen.send(Incoming::Event(Event::Info(message)));
                    None
                }
                Note::Listening | Note::Spoken => Some(VoicePhase::Listening),
                Note::Transcribing { .. } => Some(VoicePhase::Transcribing),
                Note::Speaking(_) => Some(VoicePhase::Speaking),
                Note::Nothing | Note::Heard(_) => None,
            };
            if let Some(phase) = phase {
                let _ = to_screen.send(Incoming::Event(Event::Voice(phase)));
            }
        }));
        let factory = Arc::clone(&self.factory);
        let started = tokio::task::spawn_blocking(move || factory(echo)).await;
        let voice = match started {
            Ok(Ok(voice)) => Arc::new(voice),
            Ok(Err(e)) => {
                self.note(Event::Error(e.to_string()));
                return;
            }
            Err(e) => {
                self.note(Event::Error(format!("the microphone did not start: {}", e)));
                return;
            }
        };

        let (say, mut to_say) = unbounded_channel::<Spoken>();
        let talker = Arc::clone(&voice);
        let speaker = tokio::spawn(async move {
            while let Some((text, stated)) = to_say.recv().await {
                let _ = talker.say_markdown(&text, stated).await;
            }
        });
        if let Ok(mut slot) = self.speaker.lock() {
            *slot = Some(say);
        }

        let hearer = Arc::clone(&voice);
        let to_screen = self.to_screen.clone();
        let listener = tokio::spawn(async move {
            loop {
                match hearer.listen().await {
                    Ok(Some(text)) if Voice::is_exit_word(&text) => {
                        let _ = to_screen.send(Incoming::VoiceOff);
                        return;
                    }
                    Ok(Some(text)) => {
                        if to_screen.send(Incoming::Event(Event::Heard(text))).is_err() {
                            return;
                        }
                    }
                    Ok(None) => {}
                    Err(e) => {
                        let _ = to_screen.send(Incoming::Event(Event::Error(e.to_string())));
                        let _ = to_screen.send(Incoming::VoiceOff);
                        return;
                    }
                }
            }
        });

        self.voice = Some(VoiceRun {
            voice,
            listener,
            speaker,
        });
        self.note(Event::Voice(VoicePhase::Listening));
        self.note(Event::Info(
            "voice on: speak, or say выход / exit to turn it off".to_string(),
        ));
    }

    fn stop_voice(&mut self) {
        if let Ok(mut slot) = self.speaker.lock() {
            *slot = None;
        }
        if let Some(run) = self.voice.take() {
            run.listener.abort();
            run.speaker.abort();
            run.voice.hush();
            self.note(Event::Voice(VoicePhase::Off));
        }
    }
}

async fn next_seen(feed: &mut Option<Overview>) -> Option<Seen> {
    match feed {
        Some(feed) => feed.next().await,
        None => std::future::pending().await,
    }
}

fn short(id: &str) -> String {
    id.chars().take(4).collect()
}

fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or("").trim().to_string()
}

fn feed_line(event: &crate::core::events::Event) -> FeedLine {
    use crate::core::events::EventKind;
    FeedLine {
        kind: match event.kind {
            EventKind::Llm => FeedKind::Llm,
            EventKind::Action => FeedKind::Action,
            EventKind::Result => FeedKind::Result,
            EventKind::Status => FeedKind::Status,
            EventKind::Inbound => FeedKind::Inbound,
        },
        text: event.text.clone(),
    }
}

pub async fn memory_lines(agent: &Agent, query: &str) -> Vec<String> {
    let needle = query.to_lowercase();
    let mut lines = Vec::new();

    match agent.memory().known_facts().await {
        Ok(facts) => {
            let found: Vec<_> = facts
                .into_iter()
                .filter(|f| {
                    [&f.subject, &f.key, &f.value]
                        .iter()
                        .any(|part| part.to_lowercase().contains(&needle))
                })
                .collect();
            lines.push(format!("facts matching \"{}\": {}", query, found.len()));
            for fact in found.iter().take(20) {
                lines.push(format!(
                    "  {} · {} = {}",
                    fact.subject, fact.key, fact.value
                ));
            }
        }
        Err(e) => lines.push(format!("facts could not be read: {}", e)),
    }

    lines.push(String::new());
    match agent.memory().search(query, 10).await {
        Ok(hits) => {
            lines.push(format!(
                "earlier messages matching \"{}\": {}",
                query,
                hits.len()
            ));
            for hit in hits {
                let day: String = hit.created_at.chars().take(10).collect();
                lines.push(format!(
                    "  #{} {} {}: {}",
                    hit.session_id,
                    day,
                    hit.role,
                    first_line(&hit.content)
                ));
            }
        }
        Err(e) => lines.push(format!("past messages could not be searched: {}", e)),
    }
    lines
}

pub fn spawn_kb(
    agent: Arc<Agent>,
    args: String,
    deliver: impl FnOnce(Vec<String>) + Send + 'static,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let lines = agent.kb_command(&args).await;
        deliver(lines);
    })
}

fn report(to_screen: &UnboundedSender<Incoming>, title: &str, lines: Vec<String>) {
    let _ = to_screen.send(Incoming::Event(Event::Report {
        title: title.to_string(),
        lines,
    }));
}

pub fn backup_lines() -> Vec<String> {
    match crate::supervisor::Supervisor::open().and_then(|s| s.list()) {
        Ok(snapshots) if snapshots.is_empty() => vec!["no snapshots yet".to_string()],
        Ok(snapshots) => {
            let mut lines = vec![format!(
                "{} snapshot(s), newest first. /restore <id> goes back to one.",
                snapshots.len()
            )];
            for snapshot in snapshots {
                lines.push(format!(
                    "{}  {} file(s)  {}",
                    snapshot.id,
                    snapshot.files.len(),
                    snapshot.reason
                ));
            }
            lines
        }
        Err(e) => vec![format!("could not read the snapshots: {}", e)],
    }
}

fn to_request(wanted: &Wanted) -> Request {
    let who = match &wanted.role {
        Some(role) => format!(
            "{} the {}",
            wanted.asked_by.chars().take(8).collect::<String>(),
            role
        ),
        None => wanted.asked_by.chars().take(8).collect(),
    };
    let ask = match &wanted.ask {
        Ask::Permission {
            action,
            description,
            risk_level,
        } => Question::Permission {
            action: action.clone(),
            detail: description.clone(),
            risk: risk_level.clone(),
        },
        Ask::Question { message, options } => Question::Words {
            message: message.clone(),
            options: options.iter().map(|o| (o.clone(), o.clone())).collect(),
            free: true,
        },
        Ask::Secret { target, why } => Question::Secret {
            target: target.clone(),
            why: why.clone(),
        },
    };
    Request {
        id: wanted.id.clone(),
        who,
        ask,
        blocking: wanted.user_only,
        local: false,
    }
}

fn breakdown(part: crate::core::usage::Composition) -> juma_tui::app::Breakdown {
    juma_tui::app::Breakdown {
        prompt: part.prompt,
        skills: part.skills,
        context: part.context,
        other: part.other,
    }
}

fn usage_view(report: crate::memory::UsageReport) -> UsageView {
    UsageView {
        turns: report.turns,
        input: report.input,
        output: report.output,
        cache_pct: (report.cache_input > 0)
            .then(|| (u64::from(report.cache_read) * 100 / u64::from(report.cache_input)) as u32),
        cache_read: report.cache_read,
        estimated_turns: report.estimated_turns,
        roles: report
            .roles
            .into_iter()
            .map(|r| juma_tui::app::RoleTokens {
                role: if r.role.is_empty() {
                    "earlier".to_string()
                } else {
                    r.role
                },
                turns: r.turns,
                input: r.input,
                output: r.output,
                estimated_turns: r.estimated_turns,
            })
            .collect(),
        last: report.last.map(breakdown),
        average: report.average.map(breakdown),
    }
}

fn panels(
    glance: Glance,
    usage: Option<crate::memory::UsageReport>,
    snapshots: Option<usize>,
) -> Panels {
    Panels {
        skills: glance.skills,
        team: glance
            .team
            .into_iter()
            .map(|m| Member {
                id: m.id,
                role: m.role,
                state: m.state,
                doing: m.doing,
            })
            .collect(),
        schedules: glance.jobs,
        facts: glance.facts,
        snapshots,
        roles: glance
            .roles
            .into_iter()
            .map(|r| RoleLine {
                name: r.name,
                level: r.level,
                model: r.model,
            })
            .collect(),
        usage: usage.map(usage_view),
        work_mode: glance.work_mode.to_string(),
        backups: vec![],
        settings: vec![],
        secrets: vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wanted(user_only: bool, ask: Ask) -> Wanted {
        Wanted {
            id: "ab12".to_string(),
            asked_by: "0123456789abcdef".to_string(),
            role: Some("researcher".to_string()),
            ask,
            user_only,
        }
    }

    async fn memory_with_replies(count: usize) -> Memory {
        use crate::memory::{NewMessage, Role};
        let path = std::env::temp_dir().join(format!("jumabek-tui-{}.db", uuid::Uuid::new_v4()));
        let memory = Memory::open(&path, "tui").await.expect("memory");
        for n in 0..count {
            memory
                .log(
                    NewMessage::new(Role::Assistant, format!("reply {n}"))
                        .shown_as(Some(ChatKind::Reply)),
                )
                .await
                .unwrap();
            for call in 0..3 {
                memory
                    .log(NewMessage::new(Role::Skill, "out").call(format!("shell · {call}")))
                    .await
                    .unwrap();
            }
        }
        memory
    }

    #[tokio::test]
    async fn opening_the_cockpit_loads_the_last_page_of_replies_with_their_calls() {
        let memory = memory_with_replies(HISTORY_PAGE + 5).await;

        let page = past_page(&memory, None).await.unwrap();

        let replies: Vec<&PastRow> = page
            .rows
            .iter()
            .filter(|row| row.kind != PastKind::Call)
            .collect();
        assert_eq!(replies.len(), HISTORY_PAGE);
        assert_eq!(
            replies.last().unwrap().text,
            format!("reply {}", HISTORY_PAGE + 4)
        );
        assert_eq!(page.rows.len(), HISTORY_PAGE * 4);
        assert!(page.has_more);
    }

    #[tokio::test]
    async fn the_page_before_the_oldest_loaded_reply_holds_the_remaining_ones() {
        let memory = memory_with_replies(HISTORY_PAGE + 5).await;
        let first = past_page(&memory, None).await.unwrap();
        let oldest = first.rows.first().unwrap().id;

        let second = past_page(&memory, Some(oldest)).await.unwrap();

        let replies = second
            .rows
            .iter()
            .filter(|row| row.kind != PastKind::Call)
            .count();
        assert_eq!(replies, 5);
        assert!(!second.has_more);
    }

    #[test]
    fn only_a_request_for_the_user_alone_takes_over_the_screen() {
        let permission = Ask::Permission {
            action: "run npm install".to_string(),
            description: String::new(),
            risk_level: "medium".to_string(),
        };
        assert!(to_request(&wanted(true, permission.clone())).blocking);
        assert!(!to_request(&wanted(false, permission)).blocking);
    }

    #[test]
    fn a_request_says_which_agent_and_role_is_asking() {
        let asked = to_request(&wanted(
            true,
            Ask::Question {
                message: "which folder?".to_string(),
                options: vec!["a".to_string()],
            },
        ));
        assert_eq!(asked.who, "01234567 the researcher");
        assert!(matches!(asked.ask, Question::Words { free: true, .. }));
        assert!(
            !asked.local,
            "the core's request was marked as the screen's own"
        );
    }

    fn ui_with_a_speaking_queue() -> (TuiUi, Pending, UnboundedReceiver<Spoken>) {
        let (ui, pending) = channel();
        let (queue, spoken) = unbounded_channel();
        *pending.speaker.lock().unwrap() = Some(queue);
        (ui, pending, spoken)
    }

    #[tokio::test]
    async fn the_language_the_model_stated_travels_with_the_reply_into_the_speaking_queue() {
        let (mut ui, _pending, mut spoken) = ui_with_a_speaking_queue();

        ui.show_reply("Терезені жаптым.", Some(Lang::Kk))
            .await
            .unwrap();

        assert_eq!(
            spoken.try_recv().unwrap(),
            ("Терезені жаптым.".to_string(), Some(Lang::Kk))
        );
    }

    #[tokio::test]
    async fn a_streamed_reply_carries_the_stated_language_into_the_speaking_queue() {
        let (mut ui, _pending, mut spoken) = ui_with_a_speaking_queue();

        ui.stream_end_reply(Some("Терезені жаптым."), Some(Lang::Kk))
            .await
            .unwrap();

        assert_eq!(spoken.try_recv().unwrap().1, Some(Lang::Kk));
    }

    #[tokio::test]
    async fn a_reply_without_a_stated_language_is_queued_for_the_heuristic() {
        let (mut ui, _pending, mut spoken) = ui_with_a_speaking_queue();

        ui.show_response("Привет.").await.unwrap();
        ui.stream_end(Some("Пока.")).await.unwrap();

        assert_eq!(spoken.try_recv().unwrap().1, None);
        assert_eq!(spoken.try_recv().unwrap().1, None);
    }

    #[test]
    fn an_agents_step_keeps_its_kind_and_text_when_it_goes_to_the_stream() {
        use crate::core::events::{Event as Step, EventKind};
        let step = |kind| Step {
            id: 1,
            agent_id: "ab12".to_string(),
            kind,
            text: "thinking about it".to_string(),
            at: String::new(),
        };
        assert_eq!(feed_line(&step(EventKind::Llm)).kind, FeedKind::Llm);
        assert_eq!(feed_line(&step(EventKind::Inbound)).kind, FeedKind::Inbound);
        assert_eq!(
            feed_line(&step(EventKind::Result)).text,
            "thinking about it"
        );
    }

    #[test]
    fn the_doctor_report_for_the_screen_has_no_colour_codes() {
        let checks = vec![crate::doctor::Check {
            level: crate::doctor::Level::Warn,
            name: "docker".to_string(),
            detail: "not found".to_string(),
            hint: Some("install it".to_string()),
        }];
        let lines = crate::doctor::lines(&checks);
        assert!(lines[0].starts_with("WARN") && lines[0].contains("not found"));
        assert!(lines.iter().all(|l| !l.contains('\u{1b}')));
        assert!(lines.iter().any(|l| l.contains("1 warning(s)")));
    }

    #[test]
    fn what_background_work_says_reaches_the_screen_without_the_bell() {
        let (_ui, pending) = channel();
        let mut incoming = pending.incoming;
        let notifier = CockpitNotifier {
            screen: pending.screen,
            speaker: pending.speaker,
        };
        notifier.notify("\u{7}  ? abcd the doer wants to run it".to_string());
        notifier.notify("   ".to_string());

        match incoming.try_recv() {
            Ok(Incoming::Event(Event::Info(text))) => {
                assert!(!text.contains('\u{7}'));
                assert!(text.contains("wants to run it"));
            }
            _ => panic!("the line never reached the screen"),
        }
        assert!(incoming.try_recv().is_err(), "an empty line was shown");
    }

    #[test]
    fn the_agent_speaking_for_itself_reaches_the_cockpit_as_a_reply() {
        let (_ui, pending) = channel();
        let mut incoming = pending.incoming;
        let notifier = CockpitNotifier {
            screen: pending.screen,
            speaker: pending.speaker,
        };
        notifier.reply("The doer is done.".to_string());

        match incoming.try_recv() {
            Ok(Incoming::Event(Event::Say(text))) => assert_eq!(text, "The doer is done."),
            _ => panic!("the reply did not arrive as a reply"),
        }
    }

    #[tokio::test]
    async fn a_permission_asked_by_the_agent_waits_for_the_screen_and_a_closed_screen_is_a_no() {
        let (mut ui, pending) = channel();
        let mut incoming = pending.incoming;

        let asking = tokio::spawn(async move {
            let granted = ui
                .ask_permission("run it", "why", "low")
                .await
                .expect("answered");
            (granted, ui)
        });

        let Some(Incoming::Ask { request, reply }) = incoming.recv().await else {
            panic!("the question never reached the screen");
        };
        assert!(request.blocking && request.local);
        let _ = reply.send(Answer::Allow(true));
        let (granted, mut ui) = asking.await.unwrap();
        assert!(granted);

        let closed = tokio::spawn(async move { ui.ask_permission("run it", "", "low").await });
        let Some(Incoming::Ask { reply, .. }) = incoming.recv().await else {
            panic!("the second question never reached the screen");
        };
        drop(reply);
        assert!(
            !closed.await.unwrap().unwrap(),
            "silence was taken for consent"
        );
    }

    #[tokio::test]
    async fn reading_a_request_returns_what_the_screen_sends_and_ends_on_quit() {
        let (mut ui, pending) = channel();
        pending.lines.send("hello".to_string()).unwrap();
        assert_eq!(ui.read_request().await.unwrap().as_deref(), Some("hello"));

        pending.shared.quit_now();
        assert_eq!(ui.read_request().await.unwrap(), None);
    }

    #[tokio::test]
    async fn an_interrupt_wakes_a_turn_that_is_waiting_but_is_not_kept_for_the_next_one() {
        let (ui, _pending) = channel();
        let shared = ui.shared();

        shared.interrupt.notify_waiters();

        let waiting = shared.interrupt.notified();
        tokio::pin!(waiting);
        let early = tokio::time::timeout(Duration::from_millis(50), &mut waiting).await;
        assert!(
            early.is_err(),
            "an interrupt sent earlier stopped a later turn"
        );

        shared.interrupt.notify_waiters();
        tokio::time::timeout(Duration::from_millis(500), waiting)
            .await
            .expect("the interrupt never arrived");
    }

    #[tokio::test]
    async fn dropping_the_screen_without_shutting_it_down_still_gives_the_terminal_back() {
        let (ui, _pending) = channel();
        let shared = ui.shared();

        let (alive, gone) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            let _alive = alive;
            std::future::pending::<io::Result<()>>().await
        });
        let mut running = Running {
            task: Some(task),
            shared: Arc::clone(&shared),
        };

        let restored = std::sync::atomic::AtomicUsize::new(0);
        running.abandon(|| {
            restored.fetch_add(1, Ordering::SeqCst);
        });

        assert_eq!(
            restored.load(Ordering::SeqCst),
            1,
            "the terminal was left raw"
        );
        assert!(
            shared.quitting(),
            "the agent loop was not told to stop waiting"
        );
        assert!(
            tokio::time::timeout(Duration::from_secs(2), gone)
                .await
                .is_ok(),
            "the screen task kept running"
        );

        running.abandon(|| {
            restored.fetch_add(1, Ordering::SeqCst);
        });
        assert_eq!(restored.load(Ordering::SeqCst), 1);
    }
}
