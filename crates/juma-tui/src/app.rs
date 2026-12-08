//! State of the cockpit and what keys and events do to it.
//!
//! Nothing here touches a terminal or the agent. The embedding program feeds
//! [`Event`]s in (what the agent did, what the user typed) and carries out the
//! [`Effect`]s that come back (send this line, settle that request). The same
//! state also drives a scripted demo, which says so wherever it shows.

use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEvent, MouseEventKind,
};
use std::cell::Cell;
use std::collections::HashSet;

use crate::commands::{self, Candidate, Completion, Hints, Stage, Surface};

/// Id of the one request the demo script asks.
pub const DEMO_ID: &str = "demo";

const LOG_KEEP: usize = 500;
const FEED_KEEP: usize = 1000;
const FRESH_TICKS: u32 = 14;

#[derive(Clone, PartialEq)]
pub enum St {
    Pending,
    Running,
    Done,
}

#[derive(Clone)]
pub struct Step {
    pub name: &'static str,
    pub st: St,
    pub note: String,
    pub secs: Option<f32>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    User(String),
    /// Something the microphone heard, after it was turned into text.
    Heard(String),
    Juma(String),
    Info(String),
    Error(String),
    Stamp(String),
}

/// Full-screen views. Panels that do not fit the terminal are reachable here.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum View {
    Main,
    Tree,
    Activity,
    Status,
    Help,
    /// Everybody working, and the live stream of the one attached to.
    Agents,
    /// Earlier topics: search, read, resume, correct the summary.
    Sessions,
    /// The text answer of a command such as /doctor or /backups.
    Report,
}

pub struct Palette {
    pub query: String,
    pub sel: usize,
}

/// How a line of the activity log reads: its colour says whether it went well.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tone {
    #[default]
    Plain,
    Ok,
    Failed,
    Waiting,
    Running,
}

/// One line of the activity log, in words a person reads.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ActivityLine {
    /// Local wall-clock time, `14:03:07`.
    pub time: String,
    /// Who did it: the agent's role, or empty for the program itself.
    pub who: String,
    /// The first letters of the agent's id, shown dim.
    pub id: String,
    /// What happened, in one line (a failure includes its reason).
    pub text: String,
    /// All of it, for when the line is selected. May be empty.
    pub detail: String,
    pub tone: Tone,
}

impl ActivityLine {
    /// A line the program itself wrote just now.
    pub fn note(text: &str) -> ActivityLine {
        ActivityLine {
            time: chrono::Local::now().format("%H:%M:%S").to_string(),
            text: text.to_string(),
            ..ActivityLine::default()
        }
    }

    /// `14:03:07 orchestrator: task failed (0.7 s) [5e25]`, for a plain terminal.
    pub fn plain(&self) -> String {
        let who = if self.who.is_empty() {
            String::new()
        } else {
            format!("{}: ", self.who)
        };
        let id = if self.id.is_empty() {
            String::new()
        } else {
            format!(" [{}]", self.id)
        };
        format!("{} {}{}{}", self.time, who, self.text, id)
    }

    /// The whole of it: what the line says, and what is behind it.
    pub fn full(&self) -> &str {
        if self.detail.is_empty() {
            &self.text
        } else {
            &self.detail
        }
    }
}

/// One agent, job or inbox run, as the agents view lists it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AgentRow {
    /// The whole id; what the core is told.
    pub id: String,
    /// How far below the root it hangs.
    pub depth: u32,
    /// main, sub, job or inbox.
    pub kind: String,
    pub role: String,
    /// The core's word for it: running, paused, waiting, awaiting_permission,
    /// finished, failed or stopped.
    pub state: String,
    pub doing: String,
    pub secs: i64,
    /// A question only the person at the keyboard may settle is open for it.
    pub awaiting_user: bool,
}

impl AgentRow {
    pub fn short(&self) -> String {
        self.id.chars().take(8).collect()
    }

    /// The state in words a person reads.
    pub fn status(&self) -> &str {
        match self.state.as_str() {
            "awaiting_permission" => "awaiting user",
            other => other,
        }
    }

    /// Whether it is still going, so that stopping it means something.
    pub fn is_over(&self) -> bool {
        matches!(self.state.as_str(), "finished" | "failed" | "stopped")
    }

    /// "abcd1234 the researcher", or just the id when it has no role.
    pub fn name(&self) -> String {
        if self.role.is_empty() {
            self.short()
        } else {
            format!("{} the {}", self.short(), self.role)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeedKind {
    /// What the model said (its reasoning included).
    Llm,
    Action,
    Result,
    Status,
    /// Something reached the agent from outside.
    Inbound,
}

/// One line of the attached agent's stream.
#[derive(Clone, Debug, PartialEq)]
pub struct FeedLine {
    pub kind: FeedKind,
    pub text: String,
}

/// A topic of conversation, as the sessions view lists it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SessionRow {
    pub id: i64,
    pub title: String,
    pub started: String,
    pub ended: bool,
    /// What is written down about it; for a search hit, the part that matched.
    pub summary: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sessions {
    pub rows: Vec<SessionRow>,
    pub sel: usize,
    /// What the list was last searched for; empty is the recent ones.
    pub query: String,
    /// The full record of one session, once it arrived.
    pub detail: Option<(i64, String)>,
    /// The session whose summary is being rewritten: what is typed replaces it.
    pub editing: Option<i64>,
}

/// The text a command answered with.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub title: String,
    pub lines: Vec<String>,
}

/// What waits for a yes. Both are things that are hard to take back.
#[derive(Clone, Debug, PartialEq)]
pub enum Sure {
    Stop(String),
    Restore(String),
    /// Install this version of JumaBek.
    Update(String),
}

#[derive(Clone, Copy)]
enum Steer {
    Pause,
    Resume,
    Stop,
}

/// A question the cockpit asks itself before it does something destructive.
/// It starts on "no".
#[derive(Clone, Debug, PartialEq)]
pub struct Confirm {
    pub what: Sure,
    pub text: String,
    pub yes: bool,
}

/// One agent working below the root.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Member {
    pub id: String,
    pub role: String,
    pub state: String,
    pub doing: String,
}

/// A role as the config leaves it: which level it answers at, and with what model.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RoleLine {
    pub name: String,
    pub level: String,
    pub model: String,
}

/// What the provider counted. `cache_pct` stays `None` unless somebody really
/// measured it; the real program never sets it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UsageView {
    pub turns: u32,
    pub input: u32,
    pub output: u32,
    pub cache_pct: Option<u32>,
}

/// Everything the side panels and the header show, read from the agent.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cockpit {
    pub skills: Vec<String>,
    pub team: Vec<Member>,
    pub schedules: Vec<String>,
    pub facts: Option<usize>,
    pub snapshots: Option<usize>,
    pub roles: Vec<RoleLine>,
    pub usage: Option<UsageView>,
    pub work_mode: String,
    /// What the arguments of commands can be, for completion.
    pub backups: Vec<Candidate>,
    pub settings: Vec<Candidate>,
    pub secrets: Vec<Candidate>,
}

/// What somebody is asking the person at the keyboard.
#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    Permission {
        action: String,
        detail: String,
        risk: String,
    },
    /// Needs words back. `options` are (label, value) shortcuts for the digit
    /// keys; `free` says whether typed text is accepted too.
    Words {
        message: String,
        options: Vec<(String, String)>,
        free: bool,
    },
    /// A secret to type: drawn as dots, never echoed, answered with
    /// `Answer::Secret`. `target` is its name (`llm`, `skills.bot.token`).
    Secret { target: String, why: String },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub id: String,
    /// Who is asking, e.g. "a1b2c3d4 the researcher".
    pub who: String,
    pub ask: Ask,
    /// Only the person at the keyboard may settle it, so it takes over the screen.
    pub blocking: bool,
    /// Asked through this interface, not found in the core's waiting list.
    pub local: bool,
}

impl Request {
    pub fn summary(&self) -> String {
        let text = match &self.ask {
            Ask::Permission { action, .. } => action.as_str(),
            Ask::Words { message, .. } => message.as_str(),
            Ask::Secret { target, .. } => target.as_str(),
        };
        let one: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
        match one.char_indices().nth(60) {
            Some((at, _)) => format!("{}...", &one[..at]),
            None => one,
        }
    }

    fn low_risk(&self) -> bool {
        matches!(&self.ask, Ask::Permission { risk, .. } if risk.trim().eq_ignore_ascii_case("low"))
    }
}

#[derive(Clone, PartialEq)]
pub enum Answer {
    Allow(bool),
    Said(String),
    /// What was typed into a masked field; empty means the person backed out.
    /// `Debug` never shows it.
    Secret(String),
}

impl std::fmt::Debug for Answer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Answer::Allow(yes) => write!(f, "Allow({})", yes),
            Answer::Said(text) => write!(f, "Said({:?})", text),
            Answer::Secret(_) => write!(f, "Secret(<hidden>)"),
        }
    }
}

/// What the embedding program has to do because of a key or an event.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// A task, or a slash command this crate does not handle itself.
    Line(String),
    Decide {
        id: String,
        answer: Answer,
    },
    /// `None` asks what the work mode is now.
    SetMode(Option<String>),
    ToggleVoice,
    /// Stop the root's turn. Jobs carry on.
    Interrupt,
    Quit,
    /// Start streaming this agent (the whole id) into the agents view.
    Attach(String),
    Detach,
    /// What the person typed while attached, for that agent.
    SendTo {
        agent: String,
        text: String,
    },
    Pause(String),
    Resume(String),
    /// Only ever after the person said yes.
    Stop(String),
    /// The recent sessions, or the ones a search finds.
    Sessions(Option<String>),
    ShowSession(i64),
    ResumeSession(i64),
    EditSummary {
        id: i64,
        text: String,
    },
    Doctor,
    Backups,
    /// Only ever after the person said yes.
    Restore(String),
    /// Look up the latest release and show what changed. With `ask`, offer to
    /// install it.
    UpdateCheck {
        ask: bool,
    },
    /// Only ever after the person said yes.
    Update,
    /// Look through what is remembered; reads, never writes.
    Memory(String),
    Mic,
    /// `/secret`, `/set` or `/config`, for the core to carry out. The screen
    /// has already refused a line with a secret typed on it, so this never
    /// holds one.
    Core(String),
}

/// What the agent side tells the screen.
#[derive(Clone, Debug)]
pub enum Event {
    /// A finished message from the assistant.
    Say(String),
    StreamBegin,
    /// The whole message so far, not just what is new.
    StreamUpdate(String),
    StreamEnd(Option<String>),
    Info(String),
    Error(String),
    /// One line for the activity log.
    Activity(ActivityLine),
    /// A newer release exists: ask whether to install it.
    UpdateAvailable {
        version: String,
        text: String,
    },
    Cockpit(Cockpit),
    /// Every request waiting on somebody, as the core has them right now.
    Outstanding(Vec<Request>),
    /// A request raised through this interface.
    Ask(Request),
    Withdraw(String),
    /// The core refused an answer that was sent for this request.
    Refused {
        id: String,
        why: String,
    },
    Busy(bool),
    WorkMode(String),
    Voice(VoicePhase),
    MicLevel(f32),
    /// Speech turned into text.
    Heard(String),
    /// Everybody there is a record of, each under the one that started it.
    Agents(Vec<AgentRow>),
    /// One step of an agent. Shown only while attached to exactly that agent,
    /// and never in the conversation.
    AgentLine {
        agent: String,
        line: FeedLine,
    },
    /// The sessions the list shows now.
    Sessions(Vec<SessionRow>),
    SessionDetail {
        id: i64,
        text: String,
    },
    /// Replaces the report and shows it.
    Report {
        title: String,
        lines: Vec<String>,
    },
    /// More of the report that is already open.
    ReportLine(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VoicePhase {
    #[default]
    Off,
    Listening,
    Transcribing,
    Speaking,
}

impl VoicePhase {
    pub fn label(self) -> &'static str {
        match self {
            VoicePhase::Off => "voice off",
            VoicePhase::Listening => "listening",
            VoicePhase::Transcribing => "transcribing",
            VoicePhase::Speaking => "speaking",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VoiceView {
    pub phase: VoicePhase,
    /// 0.0 to 1.0
    pub level: f32,
}

pub struct App {
    pub version: String,
    /// The screen is playing the scripted demo, not showing a real agent.
    pub demo: bool,
    pub t: u32,
    pub msgs: Vec<Msg>,
    pub typing: String,
    /// Cursor position in `typing`, counted in characters.
    pub cursor: usize,
    history: Vec<String>,
    hist_at: Option<usize>,
    draft: String,
    /// Lines scrolled up from the bottom of the conversation.
    pub scroll: usize,
    /// The view writes the largest useful scroll here every frame.
    pub scroll_max: Cell<usize>,
    pub stream: Option<(String, usize)>,
    typewriter: bool,
    pub requests: Vec<Request>,
    modal_pick: Option<bool>,
    pub answer_text: String,
    settled: HashSet<String>,
    pub steps: Option<Vec<Step>>,
    pub checks: Vec<(&'static str, bool)>,
    /// A skill being built right now.
    pub ghost: Option<String>,
    /// A skill that has just appeared, and the tick its highlight ends.
    pub fresh: Option<(String, u32)>,
    pub toast: Option<(String, u32)>,
    pub log: Vec<ActivityLine>,
    pub log_total: usize,
    /// The selected line of the activity view, counted back from the newest.
    pub log_sel: usize,
    /// Which suggestion is selected while a `/` command is typed.
    sugg_sel: usize,
    /// Esc closed the suggestions; typing anything brings them back.
    sugg_off: bool,
    /// Tab on a value: the line before it, the line it made, and which option
    /// that was, so that Tab again moves to the next value.
    tab_cycle: Option<(String, String, usize)>,
    pub palette: Option<Palette>,
    /// The root is working on a turn.
    pub busy: bool,
    interrupted: bool,
    pub quit: bool,
    pub view: View,
    pub tree_rev: u32,
    pub seen_tree: u32,
    pub seen_log: usize,
    pub data: Cockpit,
    seeded: bool,
    pub voice: VoiceView,
    auto: bool,
    grant_at: Option<u32>,
    /// Demo only: where in the conversation the build card sits.
    pub pipe_at: usize,
    pub agents: Vec<AgentRow>,
    pub agent_sel: usize,
    /// The agent whose stream is shown and who gets what is typed.
    pub attached: Option<String>,
    pub feed: Vec<FeedLine>,
    pub sessions: Sessions,
    pub report: Option<Report>,
    pub confirm: Option<Confirm>,
    /// How far the open pane is scrolled: from the top for a report, the help
    /// and a session; up from the bottom for the attached stream.
    pub pane_scroll: usize,
    /// The view writes the largest useful pane scroll here every frame.
    pub pane_max: Cell<usize>,
}

impl App {
    pub fn new(version: impl Into<String>) -> App {
        App {
            version: version.into(),
            demo: false,
            t: 0,
            msgs: vec![],
            typing: String::new(),
            cursor: 0,
            history: vec![],
            hist_at: None,
            draft: String::new(),
            scroll: 0,
            scroll_max: Cell::new(0),
            stream: None,
            typewriter: false,
            requests: vec![],
            modal_pick: None,
            answer_text: String::new(),
            settled: HashSet::new(),
            steps: None,
            checks: vec![],
            ghost: None,
            fresh: None,
            toast: None,
            log: vec![],
            log_total: 0,
            log_sel: 0,
            sugg_sel: 0,
            sugg_off: false,
            tab_cycle: None,
            palette: None,
            busy: false,
            interrupted: false,
            quit: false,
            view: View::Main,
            tree_rev: 0,
            seen_tree: 0,
            seen_log: 0,
            data: Cockpit::default(),
            seeded: false,
            voice: VoiceView::default(),
            auto: false,
            grant_at: None,
            pipe_at: 0,
            agents: vec![],
            agent_sel: 0,
            attached: None,
            feed: vec![],
            sessions: Sessions::default(),
            report: None,
            confirm: None,
            pane_scroll: 0,
            pane_max: Cell::new(0),
        }
    }

    /// The scripted demo. Everything it shows is made up and labelled as such.
    pub fn demo(version: impl Into<String>) -> App {
        let mut app = App::new(version);
        app.demo = true;
        app.auto = true;
        app.set_cockpit(Cockpit {
            skills: vec![
                "execute_command".into(),
                "read_file".into(),
                "remind".into(),
            ],
            team: vec![],
            schedules: vec![
                "remind · 17:00 standup".into(),
                "watch · ~/Downloads".into(),
            ],
            facts: None,
            snapshots: Some(3),
            roles: vec![],
            usage: Some(UsageView {
                turns: 2,
                input: 1000,
                output: 200,
                cache_pct: Some(62),
            }),
            work_mode: "manual".into(),
            backups: vec![],
            settings: vec![],
            secrets: vec![],
        });
        app
    }

    /// Call after layout is known. Marks panels that are on screen as seen,
    /// so the footer badge only counts changes in panels you cannot see.
    pub fn sync(&mut self, tree_visible: bool, activity_visible: bool) {
        if tree_visible || self.view == View::Tree {
            self.seen_tree = self.tree_rev;
        }
        if activity_visible || self.view == View::Activity {
            self.seen_log = self.log_total;
        }
    }

    pub fn unread_tree(&self) -> bool {
        self.tree_rev > self.seen_tree
    }

    /// How many agents below the root are still going.
    pub fn working(&self) -> usize {
        self.agents
            .iter()
            .filter(|r| r.kind != "main" && !r.is_over())
            .count()
    }

    pub fn unread_log(&self) -> usize {
        self.log_total.saturating_sub(self.seen_log)
    }

    pub fn open(&mut self, v: View) {
        let next = if self.view == v { View::Main } else { v };
        self.set_view(next);
    }

    /// Every change of view goes through here, so that nothing half-done in
    /// one view (a summary being rewritten) follows you into another.
    fn set_view(&mut self, v: View) {
        if v != View::Sessions {
            self.sessions.editing = None;
        }
        if v != self.view {
            self.pane_scroll = 0;
        }
        self.view = v;
        self.palette = None;
    }

    /// F-keys: the view, and what it needs loaded when it opens.
    fn enter(&mut self, v: View) -> Vec<Effect> {
        self.open(v);
        if self.view == View::Sessions {
            vec![Effect::Sessions(None)]
        } else {
            vec![]
        }
    }

    /// The request that holds the screen, if any.
    pub fn modal(&self) -> Option<&Request> {
        self.requests.iter().find(|r| r.blocking)
    }

    /// How many requests are holding the screen or queued behind it.
    pub fn pending(&self) -> usize {
        self.requests.iter().filter(|r| r.blocking).count()
    }

    pub fn waiting(&self) -> bool {
        self.modal().is_some()
    }

    /// Which button Enter presses. A risky request starts on "no".
    pub fn picked_yes(&self) -> bool {
        match (self.modal_pick, self.modal()) {
            (Some(pick), _) => pick,
            (None, Some(req)) => req.low_risk(),
            (None, None) => false,
        }
    }

    pub fn history(&self) -> &[String] {
        &self.history
    }

    // ---------------------------------------------------------------- events

    pub fn apply(&mut self, event: Event) -> Vec<Effect> {
        match event {
            Event::Say(text) => {
                self.stream = None;
                self.msgs.push(Msg::Juma(text));
            }
            Event::StreamBegin => {
                self.stream = Some((String::new(), 0));
                self.typewriter = false;
            }
            Event::StreamUpdate(whole) => {
                let n = whole.chars().count();
                self.stream = Some((whole, n));
            }
            Event::StreamEnd(keep) => {
                self.stream = None;
                if let Some(text) = keep {
                    self.msgs.push(Msg::Juma(text));
                }
            }
            Event::Info(text) => {
                self.aside(&text, false);
                self.msgs.push(Msg::Info(text));
            }
            Event::Error(text) => {
                self.aside(&text, true);
                self.msgs.push(Msg::Error(text));
            }
            Event::Activity(line) => self.push_log(line),
            Event::UpdateAvailable { version, text } => {
                self.ask(Sure::Update(version), text);
            }
            Event::Cockpit(data) => self.set_cockpit(data),
            Event::Outstanding(list) => self.set_outstanding(list),
            Event::Ask(mut request) => {
                request.local = true;
                request.blocking = true;
                let before = self.modal().map(|r| r.id.clone());
                self.requests.push(request);
                self.requests_changed(before);
            }
            Event::Withdraw(id) => {
                let before = self.modal().map(|r| r.id.clone());
                self.requests.retain(|r| r.id != id);
                self.requests_changed(before);
            }
            Event::Refused { id, why } => {
                // The core did not take the answer, so the request is still open
                // there: let the next poll bring it back to the screen.
                self.settled.remove(&id);
                self.msgs.push(Msg::Error(why));
            }
            Event::Busy(busy) => {
                self.busy = busy;
                if !busy {
                    self.interrupted = false;
                }
            }
            Event::WorkMode(mode) => self.data.work_mode = mode,
            Event::Voice(phase) => {
                self.voice.phase = phase;
                if phase == VoicePhase::Off {
                    self.voice.level = 0.0;
                }
            }
            Event::MicLevel(level) => self.voice.level = level.clamp(0.0, 1.0),
            Event::Heard(text) => {
                if self.waiting() {
                    self.msgs.push(Msg::Info(format!(
                        "heard \"{}\" but a question is open: answer it on screen",
                        text.trim()
                    )));
                } else {
                    self.msgs.push(Msg::Heard(text.clone()));
                    self.scroll = 0;
                    return vec![Effect::Line(text)];
                }
            }
            Event::Agents(rows) => {
                let keep = self.agents.get(self.agent_sel).map(|r| r.id.clone());
                self.agents = rows;
                self.agent_sel = keep
                    .and_then(|id| self.agents.iter().position(|r| r.id == id))
                    .unwrap_or(self.agent_sel)
                    .min(self.agents.len().saturating_sub(1));
            }
            Event::AgentLine { agent, line } => {
                // Whatever an agent thinks stays in its own stream: only the one
                // attached to is kept, and none of it reaches the conversation.
                if self.attached.as_deref() == Some(agent.as_str()) {
                    self.feed.push(line);
                    if self.feed.len() > FEED_KEEP {
                        self.feed.remove(0);
                    }
                }
            }
            Event::Sessions(rows) => {
                self.sessions.rows = rows;
                self.sessions.sel = 0;
            }
            Event::SessionDetail { id, text } => {
                if self
                    .sessions
                    .detail
                    .as_ref()
                    .is_some_and(|(at, _)| *at == id)
                {
                    self.sessions.detail = Some((id, text));
                }
            }
            Event::Report { title, lines } => {
                self.report = Some(Report { title, lines });
                self.set_view(View::Report);
            }
            Event::ReportLine(line) => {
                if let Some(report) = self.report.as_mut() {
                    report.lines.push(line);
                }
            }
        }
        vec![]
    }

    /// A line that would be lost on a screen that is not the conversation is
    /// also said as a toast.
    fn aside(&mut self, text: &str, bad: bool) {
        if self.view == View::Main {
            return;
        }
        let one: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let shown: String = one.chars().take(60).collect();
        let shown = if bad { format!("! {shown}") } else { shown };
        self.toast = Some((shown, self.t + 36));
    }

    fn set_cockpit(&mut self, data: Cockpit) {
        let old = std::mem::take(&mut self.data);
        if self.seeded {
            for name in data.skills.iter().filter(|n| !old.skills.contains(n)) {
                self.fresh = Some((name.clone(), self.t + FRESH_TICKS));
                self.toast = Some((format!("{name} installed"), self.t + 24));
                self.log_line(&format!("skill {name} is now installed"));
                if self.ghost.as_deref() == Some(name.as_str()) {
                    self.ghost = None;
                }
            }
            if data.skills != old.skills
                || data.team != old.team
                || data.schedules != old.schedules
                || data.facts != old.facts
                || data.snapshots != old.snapshots
            {
                self.tree_rev += 1;
            }
        }
        self.seeded = true;
        self.data = data;
    }

    fn set_outstanding(&mut self, list: Vec<Request>) {
        let before = self.modal().map(|r| r.id.clone());
        let mut next: Vec<Request> = self.requests.iter().filter(|r| r.local).cloned().collect();
        for old in self.requests.iter().filter(|r| !r.local) {
            if let Some(now) = list.iter().find(|n| n.id == old.id) {
                next.push(now.clone());
            }
        }
        for n in list {
            if !self.settled.contains(&n.id) && !next.iter().any(|r| r.id == n.id) {
                next.push(n);
            }
        }
        self.requests = next;
        self.requests_changed(before);
    }

    /// A question that was not there a moment ago pulls you back to the
    /// conversation: a question is never hidden behind another view.
    fn requests_changed(&mut self, before: Option<String>) {
        let now = self
            .modal()
            .map(|r| (r.id.clone(), r.who.clone(), r.summary()));
        if let Some((id, who, what)) = now
            && before.as_deref() != Some(id.as_str())
        {
            self.set_view(View::Main);
            self.confirm = None;
            self.modal_pick = None;
            self.answer_text.clear();
            self.push_log(ActivityLine {
                tone: Tone::Waiting,
                ..ActivityLine::note(&format!("{who} is waiting for you: {what}"))
            });
        }
    }

    fn log_line(&mut self, s: &str) {
        self.push_log(ActivityLine::note(s));
    }

    fn push_log(&mut self, line: ActivityLine) {
        self.log.push(line);
        self.log_total += 1;
        if self.log.len() > LOG_KEEP {
            self.log.remove(0);
        }
    }

    // ------------------------------------------------------------------ keys

    pub fn key(&mut self, k: KeyEvent) -> Vec<Effect> {
        if k.kind == KeyEventKind::Release {
            return vec![];
        }
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        if ctrl && k.code == KeyCode::Char('c') {
            return self.ctrl_c();
        }
        if self.confirm.is_some() {
            return self.confirm_key(k.code);
        }
        if self.palette.is_some() {
            return self.palette_key(k.code, ctrl);
        }
        if self.waiting()
            && let Some(done) = self.modal_key(k.code, ctrl)
        {
            return done;
        }
        if let Some(done) = self.suggestion_key(k.code) {
            return done;
        }
        match k.code {
            KeyCode::Char('k') if ctrl => {
                self.palette = Some(Palette {
                    query: String::new(),
                    sel: 0,
                })
            }
            KeyCode::F(1) => self.open(View::Help),
            KeyCode::F(2) => self.open(View::Tree),
            KeyCode::F(3) => self.open(View::Activity),
            KeyCode::F(4) => self.open(View::Status),
            KeyCode::F(5) => return self.enter(View::Agents),
            KeyCode::F(6) => return self.enter(View::Sessions),
            KeyCode::Esc => return self.escape(),
            KeyCode::PageUp => self.scroll_by(8, true),
            KeyCode::PageDown => self.scroll_by(8, false),
            // Steering what the view is about. Control keys, because every
            // printable key is text.
            KeyCode::Char('p') if ctrl && self.view == View::Agents => {
                return self.steer(Steer::Pause, None);
            }
            KeyCode::Char('r') if ctrl && self.view == View::Agents => {
                return self.steer(Steer::Resume, None);
            }
            KeyCode::Char('x') if ctrl && self.view == View::Agents => {
                return self.steer(Steer::Stop, None);
            }
            KeyCode::Char('r') if ctrl && self.view == View::Sessions => {
                return self.resume_session(None);
            }
            KeyCode::Char('t') if ctrl && self.view == View::Sessions => {
                self.edit_summary(None);
            }
            KeyCode::Enter if self.typing.trim().is_empty() && self.view == View::Agents => {
                return self.attach_selected();
            }
            KeyCode::Enter if self.typing.trim().is_empty() && self.view == View::Sessions => {
                return self.open_selected_session();
            }
            KeyCode::Enter => return self.submit(),
            KeyCode::Up | KeyCode::Down
                if self.typing.is_empty()
                    && matches!(self.view, View::Agents | View::Sessions | View::Activity) =>
            {
                self.move_selection(k.code == KeyCode::Down);
            }
            KeyCode::Up => self.history_step(true),
            KeyCode::Down => self.history_step(false),
            KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (self.cursor + 1).min(self.typing.chars().count()),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.typing.chars().count(),
            KeyCode::Char('a') if ctrl => self.cursor = 0,
            KeyCode::Char('e') if ctrl => self.cursor = self.typing.chars().count(),
            KeyCode::Char('u') if ctrl => {
                self.typing.clear();
                self.cursor = 0;
                self.touched();
            }
            KeyCode::Char('w') if ctrl => {
                self.delete_word();
                self.touched();
            }
            KeyCode::Backspace => {
                if self.cursor > 0 {
                    let at = self.byte_at(self.cursor - 1);
                    self.typing.remove(at);
                    self.cursor -= 1;
                }
                self.touched();
            }
            KeyCode::Delete => {
                if self.cursor < self.typing.chars().count() {
                    let at = self.byte_at(self.cursor);
                    self.typing.remove(at);
                }
                self.touched();
            }
            // Any printable key is text, whatever it would mean elsewhere:
            // `?` and `q` included.
            KeyCode::Char(c) if !ctrl && !alt => {
                let at = self.byte_at(self.cursor);
                self.typing.insert(at, c);
                self.cursor += 1;
                self.touched();
            }
            _ => {}
        }
        vec![]
    }

    pub fn mouse(&mut self, m: MouseEvent) {
        match m.kind {
            MouseEventKind::ScrollUp => self.scroll_by(3, true),
            MouseEventKind::ScrollDown => self.scroll_by(3, false),
            _ => {}
        }
    }

    pub fn paste(&mut self, text: &str) {
        // A key is pasted far more often than it is typed: into the masked
        // field, never into the line where it would be shown.
        if self.waiting()
            && self.palette.is_none()
            && self
                .modal()
                .is_some_and(|r| matches!(r.ask, Ask::Secret { .. }))
        {
            self.answer_text
                .extend(text.chars().filter(|c| !c.is_control()));
            return;
        }
        if self.waiting() || self.palette.is_some() {
            return;
        }
        for c in text.chars().filter(|c| !c.is_control()) {
            let at = self.byte_at(self.cursor);
            self.typing.insert(at, c);
            self.cursor += 1;
        }
        self.touched();
    }

    fn byte_at(&self, chars: usize) -> usize {
        self.typing
            .char_indices()
            .nth(chars)
            .map(|(i, _)| i)
            .unwrap_or(self.typing.len())
    }

    fn delete_word(&mut self) {
        let chars: Vec<char> = self.typing.chars().collect();
        let mut at = self.cursor.min(chars.len());
        while at > 0 && chars[at - 1] == ' ' {
            at -= 1;
        }
        while at > 0 && chars[at - 1] != ' ' {
            at -= 1;
        }
        let kept: String = chars[..at]
            .iter()
            .chain(chars[self.cursor.min(chars.len())..].iter())
            .collect();
        self.typing = kept;
        self.cursor = at;
    }

    fn scroll_by(&mut self, n: usize, up: bool) {
        match self.view {
            // Read from the top: further down is more.
            View::Report | View::Help | View::Sessions => {
                self.pane_scroll = if up {
                    self.pane_scroll.saturating_sub(n)
                } else {
                    (self.pane_scroll + n).min(self.pane_max.get())
                };
                return;
            }
            // A stream follows its end: further up is older.
            View::Agents => {
                self.pane_scroll = if up {
                    (self.pane_scroll + n).min(self.pane_max.get())
                } else {
                    self.pane_scroll.saturating_sub(n)
                };
                return;
            }
            _ => {}
        }
        if up {
            self.scroll = (self.scroll + n).min(self.scroll_max.get());
        } else {
            self.scroll = self.scroll.saturating_sub(n);
        }
    }

    fn history_step(&mut self, older: bool) {
        if self.history.is_empty() {
            return;
        }
        let next = match (self.hist_at, older) {
            (None, true) => {
                self.draft = self.typing.clone();
                Some(self.history.len() - 1)
            }
            (None, false) => return,
            (Some(0), true) => Some(0),
            (Some(i), true) => Some(i - 1),
            (Some(i), false) if i + 1 < self.history.len() => Some(i + 1),
            (Some(_), false) => None,
        };
        self.hist_at = next;
        self.typing = match next {
            Some(i) => self.history[i].clone(),
            None => std::mem::take(&mut self.draft),
        };
        self.cursor = self.typing.chars().count();
    }

    fn ctrl_c(&mut self) -> Vec<Effect> {
        if self.busy && !self.interrupted {
            self.interrupted = true;
            self.toast = Some(("interrupting. ctrl-c again quits".into(), self.t + 30));
            vec![Effect::Interrupt]
        } else {
            self.quit = true;
            vec![Effect::Quit]
        }
    }

    /// Esc: one step back from wherever you are.
    fn escape(&mut self) -> Vec<Effect> {
        match self.view {
            View::Main => {
                self.scroll = 0;
                vec![]
            }
            View::Sessions if self.sessions.editing.is_some() => {
                self.sessions.editing = None;
                self.typing.clear();
                self.cursor = 0;
                vec![]
            }
            View::Sessions if self.sessions.detail.is_some() => {
                self.sessions.detail = None;
                self.pane_scroll = 0;
                vec![]
            }
            // Leaving the stream of an agent you are attached to is detaching.
            View::Agents if self.attached.is_some() => self.detach(),
            _ => {
                self.set_view(View::Main);
                vec![]
            }
        }
    }

    // ---------------------------------------------------------------- agents

    /// An agent named by the start of its id, or by the whole of it.
    fn agent_named(&self, wanted: &str) -> Result<&AgentRow, String> {
        let wanted = wanted.trim();
        if let Some(row) = self.agents.iter().find(|r| r.id == wanted) {
            return Ok(row);
        }
        let mut found = self
            .agents
            .iter()
            .filter(|r| !wanted.is_empty() && r.id.starts_with(wanted));
        match (found.next(), found.next()) {
            (Some(row), None) => Ok(row),
            (Some(_), Some(_)) => Err(format!("more than one agent starts with '{wanted}'")),
            _ => Err(format!(
                "no agent starts with '{wanted}': /agents lists them"
            )),
        }
    }

    /// Who a command without an id means: the agent attached to, else the one
    /// selected in the agents view.
    fn default_agent(&self) -> Result<&AgentRow, String> {
        if let Some(id) = &self.attached
            && let Some(row) = self.agents.iter().find(|r| &r.id == id)
        {
            return Ok(row);
        }
        if self.view == View::Agents
            && let Some(row) = self.agents.get(self.agent_sel)
        {
            return Ok(row);
        }
        Err(
            "which agent? attach to one, pick it in /agents, or give its id (/agents lists them)"
                .into(),
        )
    }

    fn move_selection(&mut self, down: bool) {
        if self.view == View::Activity {
            // Up is further back in time: the selection counts from the newest.
            let last = self.log.len().saturating_sub(1);
            self.log_sel = if down {
                self.log_sel.saturating_sub(1)
            } else {
                (self.log_sel + 1).min(last)
            };
            return;
        }
        let (sel, len) = match self.view {
            View::Agents => (&mut self.agent_sel, self.agents.len()),
            _ => (&mut self.sessions.sel, self.sessions.rows.len()),
        };
        *sel = if down {
            (*sel + 1).min(len.saturating_sub(1))
        } else {
            sel.saturating_sub(1)
        };
        if self.view == View::Sessions {
            self.sessions.detail = None;
        }
    }

    fn attach_selected(&mut self) -> Vec<Effect> {
        match self.agents.get(self.agent_sel).map(|r| r.id.clone()) {
            Some(id) => self.attach(&id),
            None => {
                self.msgs
                    .push(Msg::Info("no agents on record yet".to_string()));
                vec![]
            }
        }
    }

    fn attach(&mut self, wanted: &str) -> Vec<Effect> {
        let id = match self.agent_named(wanted) {
            Ok(row) => row.id.clone(),
            Err(why) => return self.refuse(why),
        };
        if self.attached.as_deref() != Some(id.as_str()) {
            self.attached = Some(id.clone());
            self.feed.clear();
        }
        self.set_view(View::Agents);
        self.pane_scroll = 0;
        vec![Effect::Attach(id)]
    }

    fn detach(&mut self) -> Vec<Effect> {
        if self.attached.take().is_none() {
            self.msgs
                .push(Msg::Info("not attached to anything".to_string()));
            return vec![];
        }
        self.feed.clear();
        self.set_view(View::Main);
        self.toast = Some(("detached".into(), self.t + 24));
        vec![Effect::Detach]
    }

    fn refuse(&mut self, why: String) -> Vec<Effect> {
        self.aside(&why, true);
        self.msgs.push(Msg::Error(why));
        vec![]
    }

    fn steer(&mut self, how: Steer, wanted: Option<&str>) -> Vec<Effect> {
        let row = match wanted {
            Some(w) => self.agent_named(w),
            None => self.default_agent(),
        };
        let (id, name, over) = match row {
            Ok(r) => (r.id.clone(), r.name(), r.is_over()),
            Err(why) => return self.refuse(why),
        };
        if over {
            return self.refuse(format!("{name} has already ended"));
        }
        match how {
            Steer::Pause => {
                self.toast = Some((format!("pausing {name}"), self.t + 24));
                vec![Effect::Pause(id)]
            }
            Steer::Resume => {
                self.toast = Some((format!("resuming {name}"), self.t + 24));
                vec![Effect::Resume(id)]
            }
            Steer::Stop => {
                self.ask(
                    Sure::Stop(id),
                    format!("Stop {name} and everything it started? It cannot be undone."),
                );
                vec![]
            }
        }
    }

    // -------------------------------------------------------------- confirms

    /// Asks before something destructive. Never over a question that holds
    /// the screen: that one is answered first.
    fn ask(&mut self, what: Sure, text: String) {
        if self.waiting() {
            self.msgs
                .push(Msg::Info("answer the open question first".into()));
            return;
        }
        self.palette = None;
        self.confirm = Some(Confirm {
            what,
            text,
            yes: false,
        });
    }

    fn confirm_key(&mut self, code: KeyCode) -> Vec<Effect> {
        match code {
            KeyCode::Char('y') | KeyCode::Char('Y') => self.confirmed(true),
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => self.confirmed(false),
            KeyCode::Enter => {
                let yes = self.confirm.as_ref().is_some_and(|c| c.yes);
                self.confirmed(yes)
            }
            KeyCode::Left | KeyCode::Right | KeyCode::Tab => {
                if let Some(c) = self.confirm.as_mut() {
                    c.yes = !c.yes;
                }
                vec![]
            }
            _ => vec![],
        }
    }

    fn confirmed(&mut self, yes: bool) -> Vec<Effect> {
        let Some(asked) = self.confirm.take() else {
            return vec![];
        };
        if !yes {
            self.toast = Some(("left as it was".into(), self.t + 24));
            return vec![];
        }
        match asked.what {
            Sure::Stop(id) => {
                self.toast = Some(("stopping".into(), self.t + 24));
                vec![Effect::Stop(id)]
            }
            Sure::Restore(id) => {
                self.toast = Some((format!("restoring {id}"), self.t + 24));
                vec![Effect::Restore(id)]
            }
            Sure::Update(version) => {
                self.toast = Some((format!("updating to {version}"), self.t + 24));
                vec![Effect::Update]
            }
        }
    }

    // -------------------------------------------------------------- sessions

    fn selected_session(&self) -> Option<i64> {
        self.sessions
            .detail
            .as_ref()
            .map(|(id, _)| *id)
            .or_else(|| self.sessions.rows.get(self.sessions.sel).map(|r| r.id))
    }

    fn open_selected_session(&mut self) -> Vec<Effect> {
        match self.sessions.rows.get(self.sessions.sel).map(|r| r.id) {
            Some(id) => self.show_session(id),
            None => vec![],
        }
    }

    fn show_session(&mut self, id: i64) -> Vec<Effect> {
        self.set_view(View::Sessions);
        self.sessions.detail = Some((id, "reading it...".to_string()));
        self.pane_scroll = 0;
        vec![Effect::ShowSession(id)]
    }

    fn resume_session(&mut self, id: Option<i64>) -> Vec<Effect> {
        // Switching topics while a turn runs would move that turn's later
        // messages into the other session.
        if self.busy {
            return self.refuse("finish or interrupt the current turn first (ctrl-c)".into());
        }
        match id.or_else(|| self.selected_session()) {
            Some(id) => {
                self.toast = Some((format!("going back to #{id}"), self.t + 24));
                vec![Effect::ResumeSession(id)]
            }
            None => self.refuse("which session? pick one in /sessions".into()),
        }
    }

    fn edit_summary(&mut self, id: Option<i64>) {
        match id.or_else(|| self.selected_session()) {
            Some(id) => {
                self.set_view(View::Sessions);
                self.sessions.editing = Some(id);
                self.typing.clear();
                self.cursor = 0;
                self.toast = Some((
                    format!("type the new summary of #{id}; enter saves, esc cancels"),
                    self.t + 50,
                ));
            }
            None => {
                self.refuse("which session? pick one in /sessions".into());
            }
        }
    }

    fn palette_key(&mut self, code: KeyCode, ctrl: bool) -> Vec<Effect> {
        match code {
            KeyCode::Esc => self.palette = None,
            KeyCode::Char('k') if ctrl => self.palette = None,
            KeyCode::Enter => return self.run_palette(),
            KeyCode::Up => {
                if let Some(p) = self.palette.as_mut() {
                    p.sel = p.sel.saturating_sub(1)
                }
            }
            KeyCode::Down => {
                let n = self.filtered().len();
                if let Some(p) = self.palette.as_mut() {
                    p.sel = (p.sel + 1).min(n.saturating_sub(1))
                }
            }
            KeyCode::Backspace => {
                if let Some(p) = self.palette.as_mut() {
                    p.query.pop();
                    p.sel = 0;
                }
            }
            KeyCode::Char(c) if !ctrl => {
                if let Some(p) = self.palette.as_mut() {
                    p.query.push(c);
                    p.sel = 0;
                }
            }
            _ => {}
        }
        vec![]
    }

    /// Keys while a request holds the screen. `None` means the key is not for
    /// the request and carries on as usual (function keys and the like).
    fn modal_key(&mut self, code: KeyCode, ctrl: bool) -> Option<Vec<Effect>> {
        let req = self.modal()?.clone();
        match &req.ask {
            Ask::Permission { .. } => match code {
                KeyCode::Char('y') | KeyCode::Char('Y') => {
                    Some(self.resolve(&req.id, Answer::Allow(true)))
                }
                KeyCode::Char('n') | KeyCode::Char('N') => {
                    Some(self.resolve(&req.id, Answer::Allow(false)))
                }
                KeyCode::Enter => {
                    let yes = self.picked_yes();
                    Some(self.resolve(&req.id, Answer::Allow(yes)))
                }
                KeyCode::Left | KeyCode::Right | KeyCode::Tab => {
                    self.modal_pick = Some(!self.picked_yes());
                    Some(vec![])
                }
                KeyCode::F(_) | KeyCode::Esc | KeyCode::PageUp | KeyCode::PageDown => None,
                KeyCode::Char('k') if ctrl => None,
                // Nothing else gets into the input while a question is open.
                _ => Some(vec![]),
            },
            Ask::Words { options, free, .. } => match code {
                KeyCode::Enter => {
                    let text = self.answer_text.trim().to_string();
                    if text.is_empty() {
                        return Some(vec![]);
                    }
                    Some(self.resolve(&req.id, Answer::Said(text)))
                }
                KeyCode::Backspace => {
                    self.answer_text.pop();
                    Some(vec![])
                }
                KeyCode::Char(c) if !ctrl => {
                    if self.answer_text.is_empty()
                        && let Some(n) = c.to_digit(10)
                        && n >= 1
                        && let Some((_, value)) = options.get(n as usize - 1)
                    {
                        return Some(self.resolve(&req.id, Answer::Said(value.clone())));
                    }
                    if *free {
                        self.answer_text.push(c);
                    }
                    Some(vec![])
                }
                KeyCode::F(_) | KeyCode::Esc | KeyCode::PageUp | KeyCode::PageDown => None,
                KeyCode::Char('k') if ctrl => None,
                _ => Some(vec![]),
            },
            Ask::Secret { .. } => match code {
                KeyCode::Enter => {
                    let text = std::mem::take(&mut self.answer_text);
                    if text.trim().is_empty() {
                        return Some(vec![]);
                    }
                    Some(self.resolve(&req.id, Answer::Secret(text.trim().to_string())))
                }
                // Backing out is an answer too: nothing is stored, the asker is told.
                KeyCode::Esc => Some(self.resolve(&req.id, Answer::Secret(String::new()))),
                KeyCode::Backspace => {
                    self.answer_text.pop();
                    Some(vec![])
                }
                KeyCode::Char('u') if ctrl => {
                    self.answer_text.clear();
                    Some(vec![])
                }
                KeyCode::Char(c) if !ctrl => {
                    self.answer_text.push(c);
                    Some(vec![])
                }
                KeyCode::F(_) | KeyCode::PageUp | KeyCode::PageDown => None,
                KeyCode::Char('k') if ctrl => None,
                _ => Some(vec![]),
            },
        }
    }

    /// Say yes or no to the request on screen.
    pub fn answer(&mut self, yes: bool) -> Vec<Effect> {
        match self.modal().map(|r| r.id.clone()) {
            Some(id) => self.resolve(&id, Answer::Allow(yes)),
            None => vec![],
        }
    }

    fn resolve(&mut self, id: &str, answer: Answer) -> Vec<Effect> {
        let Some(at) = self.requests.iter().position(|r| r.id == id) else {
            return vec![Effect::Decide {
                id: id.to_string(),
                answer,
            }];
        };
        // A yes or no cannot settle a question in words, nor words a permission:
        // the core would refuse it and the request would be lost from the screen.
        let fits = matches!(
            (&self.requests[at].ask, &answer),
            (Ask::Permission { .. }, Answer::Allow(_))
                | (Ask::Words { .. }, Answer::Said(_))
                | (Ask::Secret { .. }, Answer::Secret(_))
        );
        if !fits {
            let hint = match self.requests[at].ask {
                Ask::Permission { .. } => "that one wants yes or no: /allow or /deny",
                Ask::Words { .. } => "that one wants words: /answer <what you want to say>",
                Ask::Secret { .. } => "that one is a secret: type it in the hidden field",
            };
            self.msgs.push(Msg::Info(hint.into()));
            return vec![];
        }
        let req = self.requests.remove(at);
        self.modal_pick = None;
        self.answer_text.clear();
        self.settled.insert(req.id.clone());
        let said = match &answer {
            Answer::Allow(true) => format!("you allowed: {}", req.summary()),
            Answer::Allow(false) => format!("you refused: {}", req.summary()),
            Answer::Said(text) => format!("you answered \"{}\" to: {}", text, req.summary()),
            // The value is never written anywhere that is drawn or kept.
            Answer::Secret(text) if text.is_empty() => {
                format!("you backed out of: {}", req.summary())
            }
            Answer::Secret(_) => format!("secret entered: {}", req.summary()),
        };
        self.msgs.push(Msg::Info(said));
        self.scroll = 0;
        if req.id == DEMO_ID {
            self.demo_answered(answer == Answer::Allow(true));
            return vec![];
        }
        vec![Effect::Decide { id: req.id, answer }]
    }

    // -------------------------------------------------------------- commands

    fn submit(&mut self) -> Vec<Effect> {
        let line = self.typing.trim().to_string();
        self.typing.clear();
        self.cursor = 0;
        self.hist_at = None;
        self.draft.clear();
        if line.is_empty() {
            return vec![];
        }
        let inline_secret = {
            let mut words = line.split_whitespace();
            words
                .next()
                .is_some_and(|w| w.eq_ignore_ascii_case("/secret"))
                && words.next() == Some("set")
                && words.nth(1).is_some()
        };
        if !inline_secret && self.history.last() != Some(&line) {
            self.history.push(line.clone());
        }
        self.scroll = 0;
        // What is typed while a summary is being rewritten is the summary,
        // whatever it starts with.
        if self.view == View::Sessions
            && let Some(id) = self.sessions.editing.take()
        {
            return vec![Effect::EditSummary { id, text: line }];
        }
        self.command(&line)
    }

    fn command(&mut self, line: &str) -> Vec<Effect> {
        let Some(rest) = line.strip_prefix('/') else {
            return self.plain(line);
        };
        let mut words = rest.split_whitespace();
        let typed = words.next().unwrap_or("").to_lowercase();
        let arg: Vec<&str> = words.collect();
        // Nothing that starts with a slash is ever taken for a task: a word that
        // is no command is answered here, with the nearest one that is.
        let Some(cmd) = commands::find(&typed) else {
            return self.refuse(commands::unknown(&typed, Surface::Cockpit));
        };
        if !cmd.scope.covers(Surface::Cockpit) {
            return self.refuse(commands::elsewhere(cmd, Surface::Cockpit));
        }
        match cmd.name {
            "tree" => self.show(View::Tree),
            "activity" => self.show(View::Activity),
            "status" => self.show(View::Status),
            "help" => match arg.first() {
                None => self.show(View::Help),
                Some(word) => {
                    self.report = Some(Report {
                        title: format!("help {word}"),
                        lines: commands::detail(word, Surface::Cockpit),
                    });
                    self.set_view(View::Report);
                }
            },
            "agents" => self.show(View::Agents),
            "attach" => {
                return match arg.first() {
                    Some(id) => self.attach(id),
                    None => self.refuse(commands::usage_error(cmd)),
                };
            }
            "detach" => return self.detach(),
            "pause" => return self.steer(Steer::Pause, arg.first().copied()),
            "resume" => return self.steer(Steer::Resume, arg.first().copied()),
            "stop" => return self.steer(Steer::Stop, arg.first().copied()),
            "sessions" => {
                self.show(View::Sessions);
                self.sessions.query.clear();
                self.sessions.detail = None;
                return vec![Effect::Sessions(None)];
            }
            "session" => return self.session_command(cmd, &arg),
            "skills" => self.skills_report(),
            "doctor" => {
                self.open_report("doctor", "running the checks, this takes a moment...");
                return vec![Effect::Doctor];
            }
            "backups" => match arg.as_slice() {
                [] => {
                    self.open_report("backups", "reading the snapshots...");
                    return vec![Effect::Backups];
                }
                ["restore", rest @ ..] => return self.restore_command(cmd, rest),
                _ => return self.refuse("/backups lists them; /restore <id> goes back".into()),
            },
            "restore" => return self.restore_command(cmd, &arg),
            "memory" => {
                let query = arg.join(" ");
                if query.is_empty() {
                    return self.refuse(commands::usage_error(cmd));
                }
                self.open_report("memory", "searching...");
                return vec![Effect::Memory(query)];
            }
            "update" => {
                let ask = match arg.as_slice() {
                    [] => true,
                    ["check"] => false,
                    _ => return self.refuse(commands::usage_error(cmd)),
                };
                self.open_report("update", "looking up the latest release...");
                return vec![Effect::UpdateCheck { ask }];
            }
            "mic" => {
                self.open_report(
                    "mic",
                    &format!(
                        "listening for {} seconds: say something",
                        commands::MIC_SECONDS
                    ),
                );
                return vec![Effect::Mic];
            }
            "mode" => return vec![Effect::SetMode(arg.first().map(|s| s.to_string()))],
            "voice" => return vec![Effect::ToggleVoice],
            // A value typed after the name would land in the conversation and
            // in the line history. It is refused before it is kept anywhere.
            "secret" if arg.first() == Some(&"set") && arg.len() > 2 => {
                return self.refuse(
                    "never type a secret on the command line: /secret set <name> opens a hidden \
                     field for it"
                        .into(),
                );
            }
            "secret" | "set" | "config" => {
                if cmd.name == "set" && arg.len() < 2 {
                    return self.refuse(commands::usage_error(cmd));
                }
                self.msgs.push(Msg::User(line.to_string()));
                return vec![Effect::Core(line.to_string())];
            }
            // Carried out by the program that owns the interfaces.
            "interface" | "cli" => return vec![Effect::Core(line.to_string())],
            "allow" => return self.decide_command(true, &arg),
            "deny" => return self.decide_command(false, &arg),
            "answer" => return self.answer_command(&arg),
            "waiting" => self.list_waiting(),
            "quit" => {
                self.quit = true;
                return vec![Effect::Quit];
            }
            _ => return self.refuse(commands::unknown(&typed, Surface::Cockpit)),
        }
        vec![]
    }

    /// A line that is not a command. In the sessions view it is what to search
    /// for; while attached it is said to that agent; otherwise it is a task.
    fn plain(&mut self, line: &str) -> Vec<Effect> {
        if self.view == View::Sessions {
            self.sessions.query = line.to_string();
            self.sessions.detail = None;
            return vec![Effect::Sessions(Some(line.to_string()))];
        }
        if let Some(agent) = self.attached.clone() {
            return vec![Effect::SendTo {
                agent,
                text: line.to_string(),
            }];
        }
        self.send(line)
    }

    fn session_command(&mut self, cmd: &commands::Command, arg: &[&str]) -> Vec<Effect> {
        let number = |text: &str| text.trim_start_matches('#').parse::<i64>().ok();
        match arg {
            ["edit", id, text @ ..] if number(id).is_some() && !text.is_empty() => {
                vec![Effect::EditSummary {
                    id: number(id).unwrap_or_default(),
                    text: text.join(" "),
                }]
            }
            ["edit", id] if number(id).is_some() => {
                self.edit_summary(number(id));
                vec![]
            }
            ["resume", id] if number(id).is_some() => self.resume_session(number(id)),
            [id] if number(id).is_some() => self.show_session(number(id).unwrap_or_default()),
            _ => self.refuse(commands::usage_error(cmd)),
        }
    }

    fn restore_command(&mut self, cmd: &commands::Command, arg: &[&str]) -> Vec<Effect> {
        match arg.first() {
            Some(id) => {
                self.ask(
                    Sure::Restore(id.to_string()),
                    format!(
                        "Go back to snapshot {id}? What is installed now is replaced; the \
                         present state is saved first."
                    ),
                );
                vec![]
            }
            None => self.refuse(commands::usage_error(cmd)),
        }
    }

    fn open_report(&mut self, title: &str, first: &str) {
        self.report = Some(Report {
            title: title.to_string(),
            lines: vec![first.to_string()],
        });
        self.set_view(View::Report);
    }

    fn skills_report(&mut self) {
        let mut lines: Vec<String> = self.data.skills.clone();
        if lines.is_empty() {
            lines.push("no skills installed".into());
        } else {
            lines.push(String::new());
            lines.push(format!("{} installed", self.data.skills.len()));
        }
        self.report = Some(Report {
            title: "skills".into(),
            lines,
        });
        self.set_view(View::Report);
    }

    fn send(&mut self, line: &str) -> Vec<Effect> {
        if self.demo {
            self.msgs.push(Msg::User(line.to_string()));
            self.msgs.push(Msg::Info(
                "demo data: nothing is connected, the script plays on its own".into(),
            ));
            return vec![];
        }
        self.msgs.push(Msg::User(line.to_string()));
        if self.busy && !line.starts_with('/') {
            self.msgs.push(Msg::Info(
                "queued: it runs when the current turn ends".into(),
            ));
        }
        vec![Effect::Line(line.to_string())]
    }

    fn show(&mut self, v: View) {
        self.set_view(v);
    }

    fn find(&self, id: &str) -> Option<String> {
        self.requests
            .iter()
            .find(|r| r.id == id || (id.len() >= 3 && r.id.starts_with(id)))
            .map(|r| r.id.clone())
    }

    fn decide_command(&mut self, yes: bool, arg: &[&str]) -> Vec<Effect> {
        if let Some(id) = arg.first() {
            let id = self.find(id).unwrap_or_else(|| id.to_string());
            return self.resolve(&id, Answer::Allow(yes));
        }
        match self
            .modal()
            .map(|r| (r.id.clone(), matches!(r.ask, Ask::Permission { .. })))
        {
            Some((id, true)) => self.resolve(&id, Answer::Allow(yes)),
            Some((_, false)) => {
                self.msgs.push(Msg::Info(
                    "that one wants words: /answer <what you want to say>".into(),
                ));
                vec![]
            }
            None => {
                self.msgs
                    .push(Msg::Info("nothing is waiting on you".into()));
                vec![]
            }
        }
    }

    fn answer_command(&mut self, arg: &[&str]) -> Vec<Effect> {
        let named = arg.first().and_then(|first| self.find(first));
        let wants_words = |app: &App| {
            app.modal()
                .filter(|r| matches!(r.ask, Ask::Words { .. }))
                .map(|r| r.id.clone())
        };
        let (id, text) = match named {
            Some(id) => (Some(id), arg[1..].join(" ")),
            None => (wants_words(self), arg.join(" ")),
        };
        match id {
            Some(id) if !text.trim().is_empty() => self.resolve(&id, Answer::Said(text)),
            Some(_) => {
                self.msgs
                    .push(Msg::Info("/answer needs the answer after it".into()));
                vec![]
            }
            None => {
                self.msgs
                    .push(Msg::Info("no question is waiting for words".into()));
                vec![]
            }
        }
    }

    fn list_waiting(&mut self) {
        if self.requests.is_empty() {
            self.msgs
                .push(Msg::Info("nothing is waiting on you".into()));
            return;
        }
        let lines: Vec<String> = self
            .requests
            .iter()
            .map(|r| {
                let how = match r.ask {
                    Ask::Permission { .. } => format!("/allow {} or /deny {}", r.id, r.id),
                    Ask::Words { .. } => format!("/answer {} <words>", r.id),
                    Ask::Secret { .. } => "type it in the hidden field".to_string(),
                };
                format!("#{} {} · {} · {}", r.id, r.who, r.summary(), how)
            })
            .collect();
        for l in lines {
            self.msgs.push(Msg::Info(l));
        }
    }

    pub fn run_palette(&mut self) -> Vec<Effect> {
        let items = self.filtered();
        let sel = self.palette.as_ref().map(|p| p.sel).unwrap_or(0);
        let picked = items
            .get(sel.min(items.len().saturating_sub(1)))
            .map(|c| (c.value.clone(), c.args.contains('<')));
        self.palette = None;
        match picked {
            // These need something typed after them: leave the cursor ready.
            Some((name, true)) => {
                self.typing = format!("/{name} ");
                self.cursor = self.typing.chars().count();
                self.touched();
                vec![]
            }
            Some((name, false)) => self.command(&format!("/{name}")),
            None => vec![],
        }
    }

    /// The commands the palette lists for what is typed in it.
    pub fn filtered(&self) -> Vec<Candidate> {
        let word: String = self
            .palette
            .as_ref()
            .map(|p| p.query.chars().filter(|c| !c.is_whitespace()).collect())
            .unwrap_or_default();
        commands::complete(&format!("/{word}"), &Hints::default(), Surface::Cockpit)
            .map(|c| c.options)
            .unwrap_or_default()
    }

    // ----------------------------------------------------------- suggestions

    /// What the arguments of commands can be, from what the cockpit knows.
    fn hints(&self) -> Hints {
        let agents = self
            .agents
            .iter()
            .map(|r| {
                let note = if r.role.is_empty() {
                    format!("{} · {}", r.kind, r.status())
                } else {
                    format!("{} · {}", r.role, r.status())
                };
                Candidate::new(r.short(), note)
            })
            .collect();
        let sessions = self
            .sessions
            .rows
            .iter()
            .map(|r| {
                let day: String = r.started.chars().take(10).collect();
                Candidate::new(r.id.to_string(), format!("{} · {day}", r.title))
            })
            .collect();
        let waiting = self
            .requests
            .iter()
            .map(|r| Candidate::new(r.id.clone(), r.summary()))
            .collect();
        Hints {
            agents,
            sessions,
            backups: self.data.backups.clone(),
            waiting,
            skills: self
                .data
                .skills
                .iter()
                .map(|s| Candidate::new(s.clone(), ""))
                .collect(),
            settings: self.data.settings.clone(),
            secrets: self.data.secrets.clone(),
        }
    }

    /// The commands (or values) that fit what is typed, while a `/` line is
    /// being typed and nothing else holds the keyboard.
    pub fn suggestions(&self) -> Option<Completion> {
        if self.sugg_off
            || self.waiting()
            || self.palette.is_some()
            || self.confirm.is_some()
            || self.hist_at.is_some()
            || self.sessions.editing.is_some()
            || !self.typing.starts_with('/')
            || self.cursor != self.typing.chars().count()
        {
            return None;
        }
        commands::complete(&self.typing, &self.hints(), Surface::Cockpit)
            .filter(|c| !c.options.is_empty())
    }

    /// The selected row of the suggestions, for a list of `len` rows.
    pub fn suggestion_at(&self, len: usize) -> usize {
        self.sugg_sel.min(len.saturating_sub(1))
    }

    /// The dim text after the cursor: what the command still wants.
    pub fn hint(&self) -> Option<String> {
        if self.waiting() || self.cursor != self.typing.chars().count() {
            return None;
        }
        commands::hint(&self.typing, Surface::Cockpit)
    }

    /// Anything typed brings the suggestions back at their first row.
    fn touched(&mut self) {
        self.sugg_sel = 0;
        self.sugg_off = false;
        self.tab_cycle = None;
        self.hist_at = None;
    }

    /// Keys while suggestions are shown. `None` leaves the key to the usual.
    fn suggestion_key(&mut self, code: KeyCode) -> Option<Vec<Effect>> {
        if code == KeyCode::Tab
            && let Some((base, made, at)) = self.tab_cycle.clone()
            && made == self.typing
            && let Some(again) = commands::complete(&base, &self.hints(), Surface::Cockpit)
        {
            let next = (at + 1) % again.options.len().max(1);
            if let Some(line) = again.apply(&base, next) {
                self.cursor = line.chars().count();
                self.tab_cycle = Some((base, line.clone(), next));
                self.typing = line;
                return Some(vec![]);
            }
        }
        let shown = self.suggestions()?;
        let at = self.suggestion_at(shown.options.len());
        let last = shown.options.len() - 1;
        match code {
            KeyCode::Down => self.sugg_sel = (at + 1).min(last),
            KeyCode::Up => self.sugg_sel = at.saturating_sub(1),
            KeyCode::BackTab => self.sugg_sel = at.saturating_sub(1),
            KeyCode::Tab => {
                let before = self.typing.clone();
                self.accept(&shown, at);
                if shown.stage == Stage::Argument && shown.options.len() > 1 {
                    self.tab_cycle = Some((before, self.typing.clone(), at));
                }
            }
            KeyCode::Enter
                if shown.stage == Stage::Command && shown.completes_on_enter(&self.typing, at) =>
            {
                self.accept(&shown, at)
            }
            KeyCode::Esc => self.sugg_off = true,
            _ => return None,
        }
        Some(vec![])
    }

    fn accept(&mut self, shown: &Completion, at: usize) {
        if let Some(line) = shown.apply(&self.typing, at) {
            self.typing = line;
            self.cursor = self.typing.chars().count();
            self.touched();
        }
    }

    // ------------------------------------------------------------------ demo

    fn demo_say(&mut self, s: &str) {
        self.stream = Some((s.to_string(), 0));
        self.typewriter = true;
    }

    fn step(&mut self, i: usize, st: St, note: &str, secs: Option<f32>) {
        if let Some(v) = self.steps.as_mut() {
            v[i].st = st;
            v[i].note = note.to_string();
            if secs.is_some() {
                v[i].secs = secs;
            }
        }
    }

    fn demo_answered(&mut self, yes: bool) {
        if !yes {
            self.log_line("permission refused");
            self.demo_say("Understood. I will not build it.");
            return;
        }
        self.log_line("permission granted");
        self.grant_at = Some(self.t);
        self.pipe_at = self.msgs.len();
        self.steps = Some(
            ["ask", "write", "build", "preflight", "validate", "install"]
                .iter()
                .map(|n| Step {
                    name: n,
                    st: St::Pending,
                    note: String::new(),
                    secs: None,
                })
                .collect(),
        );
        self.step(0, St::Done, "permission granted", Some(0.0));
        self.step(1, St::Running, "drafting", None);
        self.ghost = Some("rss_parser".into());
        self.tree_rev += 1;
        self.log_line("writing rss_parser");
    }

    /// One tick = 80 ms.
    pub fn tick(&mut self) {
        self.t += 1;
        let t = self.t;
        if self.typewriter
            && let Some((s, n)) = self.stream.as_mut()
        {
            *n += 3;
            if *n >= s.chars().count() {
                let full = s.clone();
                self.stream = None;
                self.typewriter = false;
                self.msgs.push(Msg::Juma(full));
            }
        }
        if let Some((_, until)) = self.toast
            && t > until
        {
            self.toast = None;
        }
        if let Some((_, until)) = &self.fresh
            && t > *until
        {
            self.fresh = None;
        }
        if !self.auto {
            return;
        }
        const Q: &str = "summarise the feed at example.org/rss";
        if (T_TYPE..T_TYPE + Q.len() as u32 * 2).contains(&t) {
            let n = ((t - T_TYPE) / 2 + 1) as usize;
            self.typing = Q.chars().take(n).collect();
            self.cursor = n.min(Q.len());
        }
        match t {
            T_SEND => {
                self.typing.clear();
                self.cursor = 0;
                self.msgs.push(Msg::User(Q.into()));
                self.log_line("task received");
            }
            T_SAY => {
                self.log_line("no skill matches");
                self.demo_say("I have no skill for this. I can write one, check it in a container and install it. I will ask first.");
            }
            T_MODAL => {
                self.view = View::Main; // a question always pulls you back to the chat
                self.requests.push(Request {
                    id: DEMO_ID.into(),
                    who: "juma".into(),
                    ask: Ask::Permission {
                        action: "build a new skill: rss_parser (python)".into(),
                        detail: "It will be tested with no network and a read-only filesystem before it is installed.".into(),
                        risk: "low".into(),
                    },
                    blocking: true,
                    local: true,
                });
                self.modal_pick = None;
                self.log_line("permission asked");
            }
            T_AUTO_YES => {
                self.answer(true);
            }
            _ => {}
        }
        if let Some(g) = self.grant_at {
            let r = t - g;
            match r {
                14 => {
                    self.step(1, St::Done, "python · 64 lines", Some(3.2));
                    self.step(2, St::Running, "resolving deps", None);
                    self.log_line("build started");
                }
                24 => self.step(2, St::Running, "compiling", None),
                32 => {
                    self.step(2, St::Done, "deps resolved", Some(1.8));
                    self.step(3, St::Running, "starting container", None);
                    self.log_line("preflight started");
                }
                38 => self.checks.push(("network off", true)),
                44 => self.checks.push(("filesystem read-only", true)),
                50 => self.checks.push(("capabilities dropped", true)),
                56 => self.checks.push(("limits applied", true)),
                62 => {
                    self.step(3, St::Done, "all checks passed", Some(4.0));
                    self.step(4, St::Running, "calling parse", None);
                }
                70 => self.step(4, St::Running, "calling summarise", None),
                78 => {
                    self.step(4, St::Done, "2 methods called", Some(0.9));
                    self.step(5, St::Running, "snapshotting", None);
                }
                86 => {
                    self.step(5, St::Done, "snapshot saved", Some(0.4));
                    let mut data = self.data.clone();
                    data.skills.push("rss_parser".into());
                    data.snapshots = data.snapshots.map(|n| n + 1);
                    self.set_cockpit(data);
                    self.msgs.push(Msg::Stamp(
                        "rss_parser is installed. A snapshot was saved, so you can undo it.".into(),
                    ));
                }
                92 => self.demo_say("Done. Here is the summary of the feed."),
                110 => {
                    self.palette = Some(Palette {
                        query: String::new(),
                        sel: 0,
                    })
                }
                115 | 120 => {
                    if let Some(p) = self.palette.as_mut() {
                        let n = p.query.len() + 1;
                        p.query = "ac".chars().take(n).collect();
                    }
                }
                _ => {}
            }
        }
    }
}

pub const T_TYPE: u32 = 8;
pub const T_SEND: u32 = 8 + 38 * 2 + 4;
pub const T_SAY: u32 = T_SEND + 6;
pub const T_MODAL: u32 = T_SAY + 38;
pub const T_AUTO_YES: u32 = T_MODAL + 26;
