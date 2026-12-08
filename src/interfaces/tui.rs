//! The full-screen cockpit as an interface.
//!
//! Two halves share a pair of channels. `TuiUi` is what the agent loop holds:
//! it speaks `UserInterface`, so a streamed answer, a status line or a
//! permission question becomes an event for the screen, and what the person
//! types comes back from `read_request`. The runtime is a task of its own that
//! owns the terminal. It reads keys while a turn is running, so a question can
//! be answered, the turn interrupted and a command typed at any moment, and it
//! watches the agent (events of every agent, requests waiting on the user,
//! counts) to keep the panels true.

use std::collections::HashMap;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use juma_tui::app::{
    Answer, App, Ask as Question, Cockpit as Panels, Effect, Event, Member, Request, RoleLine,
    UsageView, VoicePhase,
};
use juma_tui::term::{self, Term};
use juma_tui::theme::{self, Theme};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::{Notify, oneshot};
use tokio::task::JoinHandle;

use crate::core::agent::{Agent, Glance, Overview, Seen};
use crate::core::asking::{Ask, Reply, Wanted};
use crate::core::scheduler::Notifier;
use crate::core::task::Choice;
use crate::core::work_mode::WorkMode;
use crate::error::{JumabekError, JumabekResult};
use crate::interfaces::UserInterface;
use crate::voice::{Echo, Note, Voice};

/// How often the agent is asked what is waiting on the user. A question shows
/// up on screen within about this long.
const WAITING_POLL: Duration = Duration::from_millis(250);
/// Every this many polls the panels are read again.
const PANELS_EVERY: u32 = 12;

/// Made by a voice that is not running yet; given the sink for what it does.
pub type VoiceFactory = Arc<dyn Fn(Echo) -> JumabekResult<Voice> + Send + Sync>;

/// What the agent loop and the screen both need to see.
pub struct Shared {
    /// Wakes whatever turn is running; ctrl-c in the cockpit lands here.
    pub interrupt: Notify,
    quit: AtomicBool,
    /// Tells the thread reading the keyboard to stop.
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

/// Puts everything the screen took over back: the terminal, the place side
/// remarks went to, the panic routing.
fn give_back_the_terminal() {
    crate::diag::clear();
    term::clear_background_panic();
    term::restore();
}

/// Held by the screen task, so that however it ends (an error, a panic, being
/// aborted) the terminal is restored and the agent loop is told.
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

type Speaker = Arc<Mutex<Option<UnboundedSender<String>>>>;

/// The agent loop's end of the cockpit.
pub struct TuiUi {
    screen: UnboundedSender<Incoming>,
    lines: UnboundedReceiver<String>,
    shared: Arc<Shared>,
    speaker: Speaker,
    asked: u32,
}

/// The screen's end, kept until the agent exists.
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

    fn speak(&self, text: &str) {
        if let Ok(guard) = self.speaker.lock()
            && let Some(speaker) = guard.as_ref()
        {
            let _ = speaker.send(crate::interfaces::markdown::to_speech(text));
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
        self.show(Event::Say(text.to_string()));
        self.speak(text);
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
        self.show(Event::StreamEnd(keep.map(str::to_string)));
        if let Some(text) = keep {
            self.speak(text);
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
        // Closed without an answer is a no: silence is never consent.
        Ok(matches!(answer.await, Ok(Answer::Allow(true))))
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

/// Lines from jobs, agents and the inbox, which have no turn to speak in.
struct CockpitNotifier {
    screen: UnboundedSender<Incoming>,
}

impl Notifier for CockpitNotifier {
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
    /// When this run began, as the usage rows are stamped.
    pub since: String,
}

/// The screen while it is up. Dropping it without `shutdown` (an early error
/// return from the agent loop, a panic unwinding it) still gives the terminal back.
pub struct Running {
    task: Option<JoinHandle<io::Result<()>>>,
    shared: Arc<Shared>,
}

impl Pending {
    pub fn notifier(&self) -> Arc<dyn Notifier> {
        Arc::new(CockpitNotifier {
            screen: self.screen.clone(),
        })
    }

    /// Takes over the terminal and starts watching the agent.
    pub fn start(self, agent: Arc<Agent>, options: Options) -> Running {
        let shared = Arc::clone(&self.shared);

        // Side remarks and panics of background work are shown in the activity
        // log, not written over the screen.
        let remarks = self.screen.clone();
        crate::diag::install(Arc::new(move |line| {
            let _ = remarks.send(Incoming::Event(Event::Activity(line)));
        }));
        let panics = self.screen.clone();
        term::install_panic_hook();
        term::on_background_panic(Arc::new(move |message| {
            let _ = panics.send(Incoming::Event(Event::Activity(message)));
        }));

        let task = tokio::spawn(run(self, agent, options));
        Running {
            task: Some(task),
            shared,
        }
    }
}

impl Running {
    /// Gives the terminal back. Reports why the screen stopped, if it broke.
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

    /// Stops the screen at once and calls `restore`, if it is still up.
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
}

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
    };
    if let Some(feed) = &feed {
        for seen in &feed.history {
            screen.note(Event::Activity(activity_line(seen)));
        }
    }
    screen.refresh().await;
    screen.poll_waiting().await;
    if options.voice_on_start {
        screen.toggle_voice().await;
    }

    let result = screen
        .event_loop(&mut term, &theme, &mut incoming, &mut raw, &mut feed)
        .await;

    // Whatever ended the screen, the agent loop must not wait on it any more.
    shared.quit_now();
    screen.stop_voice();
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
                    Some(seen) => self.note(Event::Activity(activity_line(&seen))),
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
                }
            }
        }
        Ok(())
    }

    /// For events that never ask for anything back.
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
                    self.note(Event::Info(format!(
                        "work mode {} (one of {})",
                        now,
                        WorkMode::names()
                    )));
                }
                Effect::SetMode(Some(asked)) => match WorkMode::parse(&asked) {
                    Some(mode) => {
                        self.agent.set_work_mode(mode).await;
                        self.note(Event::WorkMode(mode.to_string()));
                        self.note(Event::Info(format!("work mode {}", mode)));
                    }
                    None => self.note(Event::Error(format!(
                        "mode {} (the modes are {})",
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
            }
        }
    }

    async fn decide(&mut self, id: &str, answer: Answer) {
        if let Some(reply) = self.local.remove(id) {
            let _ = reply.send(answer);
            return;
        }
        let reply = match answer {
            Answer::Allow(yes) => Reply::Allowed(yes),
            Answer::Said(text) => Reply::Said(text),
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

        // A question asked through this screen whose asker went away (the turn
        // was interrupted) must not stay on it.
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
        let usage = self.agent.memory().usage_since(&self.since).await.ok();
        let snapshots = tokio::task::spawn_blocking(|| {
            crate::supervisor::Supervisor::open()
                .and_then(|s| s.list())
                .ok()
                .map(|all| all.len())
        })
        .await
        .ok()
        .flatten();
        self.note(Event::Cockpit(panels(glance, usage, snapshots)));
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

        let (say, mut to_say) = unbounded_channel::<String>();
        let talker = Arc::clone(&voice);
        let speaker = tokio::spawn(async move {
            while let Some(text) = to_say.recv().await {
                let _ = talker.say(&text).await;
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

fn activity_line(seen: &Seen) -> String {
    let who = match &seen.role {
        Some(role) => format!("{} {}", short(&seen.event.agent_id), role),
        None => short(&seen.event.agent_id),
    };
    let first = seen.event.text.lines().next().unwrap_or("").trim();
    format!("{} · {} · {}", who, seen.event.kind.id(), first)
}

/// A request from the core's waiting list, as the screen shows it. Only one the
/// user alone may settle takes over the screen.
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
    };
    Request {
        id: wanted.id.clone(),
        who,
        ask,
        blocking: wanted.user_only,
        local: false,
    }
}

fn panels(glance: Glance, usage: Option<(u32, u32, u32)>, snapshots: Option<usize>) -> Panels {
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
        // Only what the provider counted. There is no cache figure to show.
        usage: usage.map(|(turns, input, output)| UsageView {
            turns,
            input,
            output,
            cache_pct: None,
        }),
        work_mode: glance.work_mode.to_string(),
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

    #[test]
    fn what_background_work_says_reaches_the_screen_without_the_bell() {
        let (_ui, pending) = channel();
        let mut incoming = pending.incoming;
        let notifier = CockpitNotifier {
            screen: pending.screen,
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

        // Nobody waiting: nothing is stored.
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

        // Stands in for the screen task: it holds a sender, which closes when
        // the task is stopped.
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

        // Nothing left to do the second time (the real drop follows this).
        running.abandon(|| {
            restored.fetch_add(1, Ordering::SeqCst);
        });
        assert_eq!(restored.load(Ordering::SeqCst), 1);
    }
}
