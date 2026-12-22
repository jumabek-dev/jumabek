use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEvent, MouseEventKind,
};
use std::cell::Cell;
use std::collections::HashSet;

use crate::commands::{self, Candidate, Completion, Hints, Stage, Surface};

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
    Heard(String),
    Juma(String),
    Info(String),
    Error(String),
    Stamp(String),
    Edge,
}

pub const HISTORY_PAGE: usize = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PastKind {
    Said,
    Reply,
    Call,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PastRow {
    pub id: i64,
    pub kind: PastKind,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PastPage {
    pub rows: Vec<PastRow>,
    pub has_more: bool,
}

#[derive(Default)]
struct Past {
    oldest: Option<i64>,
    more: bool,
    loading: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum View {
    Main,
    Tree,
    Activity,
    Status,
    Help,
    Agents,
    Sessions,
    Kb,
    Report,
}

pub struct Palette {
    pub query: String,
    pub sel: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tone {
    #[default]
    Plain,
    Ok,
    Failed,
    Waiting,
    Running,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ActivityLine {
    pub time: String,
    pub who: String,
    pub id: String,
    pub text: String,
    pub detail: String,
    pub tone: Tone,
}

impl ActivityLine {
    pub fn note(text: &str) -> ActivityLine {
        ActivityLine {
            time: chrono::Local::now().format("%H:%M:%S").to_string(),
            text: text.to_string(),
            ..ActivityLine::default()
        }
    }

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

    pub fn full(&self) -> &str {
        if self.detail.is_empty() {
            &self.text
        } else {
            &self.detail
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AgentRow {
    pub id: String,
    pub depth: u32,
    pub kind: String,
    pub role: String,
    pub state: String,
    pub doing: String,
    pub secs: i64,
    pub awaiting_user: bool,
}

impl AgentRow {
    pub fn short(&self) -> String {
        self.id.chars().take(8).collect()
    }

    pub fn status(&self) -> &str {
        match self.state.as_str() {
            "awaiting_permission" => "awaiting user",
            other => other,
        }
    }

    pub fn is_over(&self) -> bool {
        matches!(self.state.as_str(), "finished" | "failed" | "stopped")
    }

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
    Llm,
    Action,
    Result,
    Status,
    Inbound,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FeedLine {
    pub kind: FeedKind,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SessionRow {
    pub id: i64,
    pub title: String,
    pub started: String,
    pub ended: bool,
    pub summary: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sessions {
    pub rows: Vec<SessionRow>,
    pub sel: usize,
    pub query: String,
    pub detail: Option<(i64, String)>,
    pub editing: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct KbScopeRow {
    pub id: String,
    pub name: String,
    pub path: String,
    pub description: String,
    pub depth: usize,
    pub own: usize,
    pub inherited: usize,
    pub also: Option<String>,
    pub attached: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct KbEntryRow {
    pub id: String,
    pub title: String,
    pub kind: String,
    pub provenance: String,
    pub from: String,
    pub due: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct KbBrowser {
    pub scopes: Vec<KbScopeRow>,
    pub sel: usize,
    pub entries: Vec<KbEntryRow>,
    pub shown: Option<String>,
    pub problem: Option<String>,
    pub want: Option<String>,
}

impl KbBrowser {
    pub fn current(&self) -> Option<&KbScopeRow> {
        self.scopes.get(self.sel)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub title: String,
    pub lines: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Sure {
    Stop(String),
    Restore(String),
    Update(String),
}

#[derive(Clone, Copy)]
enum Steer {
    Pause,
    Resume,
    Stop,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Confirm {
    pub what: Sure,
    pub text: String,
    pub yes: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Member {
    pub id: String,
    pub role: String,
    pub state: String,
    pub doing: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RoleLine {
    pub name: String,
    pub level: String,
    pub model: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct UsageView {
    pub turns: u32,
    pub input: u32,
    pub output: u32,
    pub cache_pct: Option<u32>,
    pub cache_read: u32,
    pub estimated_turns: u32,
    pub roles: Vec<RoleTokens>,
    pub last: Option<Breakdown>,
    pub average: Option<Breakdown>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RoleTokens {
    pub role: String,
    pub turns: u32,
    pub input: u32,
    pub output: u32,
    pub estimated_turns: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Breakdown {
    pub prompt: u32,
    pub skills: u32,
    pub context: u32,
    pub other: u32,
}

impl Breakdown {
    pub fn total(&self) -> u32 {
        self.prompt + self.skills + self.context + self.other
    }
}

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
    pub backups: Vec<Candidate>,
    pub settings: Vec<Candidate>,
    pub secrets: Vec<Candidate>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    Permission {
        action: String,
        detail: String,
        risk: String,
    },
    Words {
        message: String,
        options: Vec<(String, String)>,
        free: bool,
    },
    Secret {
        target: String,
        why: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub id: String,
    pub who: String,
    pub ask: Ask,
    pub blocking: bool,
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

#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    Line(String),
    Decide { id: String, answer: Answer },
    SetMode(Option<String>),
    ToggleVoice,
    Interrupt,
    Quit,
    Attach(String),
    Detach,
    SendTo { agent: String, text: String },
    Pause(String),
    Resume(String),
    Stop(String),
    Sessions(Option<String>),
    ShowSession(i64),
    ResumeSession(i64),
    EditSummary { id: i64, text: String },
    Doctor,
    Backups,
    Restore(String),
    UpdateCheck { ask: bool },
    Update,
    Memory(String),
    Project(String),
    Kb(String),
    KbAccept(String),
    KbScopes,
    KbEntries(String),
    Mic,
    Core(String),
    MorePast(i64),
}

#[derive(Clone, Debug)]
pub enum Event {
    Say(String),
    StreamBegin,
    StreamUpdate(String),
    StreamEnd(Option<String>),
    Info(String),
    Error(String),
    Activity(ActivityLine),
    UpdateAvailable {
        version: String,
        text: String,
    },
    Cockpit(Cockpit),
    Outstanding(Vec<Request>),
    Speakers(Vec<Candidate>),
    Ask(Request),
    Withdraw(String),
    Refused {
        id: String,
        why: String,
    },
    Busy(bool),
    WorkMode(String),
    Voice(VoicePhase),
    MicLevel(f32),
    Heard(String),
    Agents(Vec<AgentRow>),
    AgentLine {
        agent: String,
        line: FeedLine,
    },
    Sessions(Vec<SessionRow>),
    SessionDetail {
        id: i64,
        text: String,
    },
    KbScopes(Vec<KbScopeRow>),
    KbEntries {
        scope: String,
        rows: Vec<KbEntryRow>,
    },
    KbProblem(String),
    Report {
        title: String,
        lines: Vec<String>,
    },
    ReportLine(String),
    Past(PastPage),
    PastFailed,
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
    pub level: f32,
}

pub struct App {
    pub version: String,
    pub demo: bool,
    pub t: u32,
    pub msgs: Vec<Msg>,
    pub typing: String,
    pub cursor: usize,
    history: Vec<String>,
    hist_at: Option<usize>,
    draft: String,
    pub scroll: usize,
    pub scroll_max: Cell<usize>,
    pub stream: Option<(String, usize)>,
    typewriter: bool,
    pub requests: Vec<Request>,
    modal_pick: Option<bool>,
    pub answer_text: String,
    settled: HashSet<String>,
    pub steps: Option<Vec<Step>>,
    pub checks: Vec<(&'static str, bool)>,
    pub ghost: Option<String>,
    pub fresh: Option<(String, u32)>,
    pub toast: Option<(String, u32)>,
    pub log: Vec<ActivityLine>,
    pub log_total: usize,
    pub log_sel: usize,
    sugg_sel: usize,
    sugg_off: bool,
    tab_cycle: Option<(String, String, usize)>,
    pub palette: Option<Palette>,
    pub busy: bool,
    interrupted: bool,
    pub quit: bool,
    pub view: View,
    pub tree_rev: u32,
    pub seen_tree: u32,
    pub seen_log: usize,
    pub data: Cockpit,
    speakers: Vec<Candidate>,
    seeded: bool,
    pub voice: VoiceView,
    auto: bool,
    grant_at: Option<u32>,
    pub pipe_at: usize,
    pub agents: Vec<AgentRow>,
    pub agent_sel: usize,
    pub attached: Option<String>,
    pub feed: Vec<FeedLine>,
    pub sessions: Sessions,
    pub kb: KbBrowser,
    pub report: Option<Report>,
    pub confirm: Option<Confirm>,
    pub pane_scroll: usize,
    pub pane_max: Cell<usize>,
    past: Past,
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
            speakers: vec![],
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
            kb: KbBrowser::default(),
            report: None,
            confirm: None,
            pane_scroll: 0,
            pane_max: Cell::new(0),
            past: Past::default(),
        }
    }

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
                cache_read: 620,
                ..UsageView::default()
            }),
            work_mode: "manual".into(),
            backups: vec![],
            settings: vec![],
            secrets: vec![],
        });
        app
    }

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

    fn enter(&mut self, v: View) -> Vec<Effect> {
        self.open(v);
        match self.view {
            View::Sessions => vec![Effect::Sessions(None)],
            View::Kb => {
                self.kb.want = None;
                vec![Effect::KbScopes]
            }
            _ => vec![],
        }
    }

    pub fn modal(&self) -> Option<&Request> {
        self.requests.iter().find(|r| r.blocking)
    }

    pub fn pending(&self) -> usize {
        self.requests.iter().filter(|r| r.blocking).count()
    }

    pub fn waiting(&self) -> bool {
        self.modal().is_some()
    }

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
            Event::Speakers(list) => self.speakers = list,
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
            Event::KbScopes(rows) => self.set_kb_scopes(rows),
            Event::KbEntries { scope, rows } => {
                if self.kb.current().is_some_and(|row| row.id == scope) {
                    self.kb.entries = rows;
                    self.kb.shown = Some(scope);
                    self.kb.problem = None;
                }
            }
            Event::KbProblem(why) => {
                self.kb.entries.clear();
                self.kb.shown = None;
                self.kb.problem = Some(why);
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
            Event::Past(page) => self.take_past(page),
            Event::PastFailed => self.past.loading = false,
        }
        vec![]
    }

    fn take_past(&mut self, page: PastPage) {
        self.past.loading = false;

        let counted = page
            .rows
            .iter()
            .filter(|row| row.kind != PastKind::Call)
            .count();
        self.past.more = page.has_more && counted >= HISTORY_PAGE;

        let oldest = page
            .rows
            .iter()
            .filter(|row| row.kind != PastKind::Call)
            .map(|row| row.id)
            .min();
        self.past.oldest = match (self.past.oldest, oldest) {
            (Some(had), Some(now)) => Some(had.min(now)),
            (had, now) => had.or(now),
        };

        let mut older: Vec<Msg> = page
            .rows
            .into_iter()
            .map(|row| match row.kind {
                PastKind::Said => Msg::User(row.text),
                PastKind::Reply => Msg::Juma(row.text),
                PastKind::Call => Msg::Info(row.text),
            })
            .collect();
        if !self.past.more && self.msgs.first() != Some(&Msg::Edge) {
            older.insert(0, Msg::Edge);
        }

        self.pipe_at += older.len();
        self.msgs.splice(0..0, older);
    }

    fn set_kb_scopes(&mut self, rows: Vec<KbScopeRow>) {
        let keep = self.kb.current().map(|row| row.id.clone());
        let wanted = self.kb.want.take();
        self.kb.scopes = rows;
        self.kb.entries.clear();
        self.kb.shown = None;
        self.kb.problem = None;
        self.kb.sel = 0;
        if let Some(word) = wanted {
            match self
                .kb
                .scopes
                .iter()
                .position(|r| r.id == word || r.path == word || r.name == word)
            {
                Some(at) => self.kb.sel = at,
                None => {
                    self.kb.problem = Some(format!(
                        "no scope '{}' in the knowledge base: the tree lists them",
                        word
                    ))
                }
            }
        } else if let Some(at) = keep.and_then(|id| self.kb.scopes.iter().position(|r| r.id == id))
        {
            self.kb.sel = at;
        }
    }

    fn move_scope(&mut self, down: bool) -> Vec<Effect> {
        let last = self.kb.scopes.len().saturating_sub(1);
        self.kb.sel = if down {
            (self.kb.sel + 1).min(last)
        } else {
            self.kb.sel.saturating_sub(1)
        };
        self.kb.entries.clear();
        self.kb.shown = None;
        self.kb.problem = None;
        self.load_scope()
    }

    fn load_scope(&self) -> Vec<Effect> {
        match self.kb.current() {
            Some(row) => vec![Effect::KbEntries(row.id.clone())],
            None => vec![],
        }
    }

    fn open_kb(&mut self, scope: Option<&str>) -> Vec<Effect> {
        self.set_view(View::Kb);
        self.kb.want = scope.map(str::to_string);
        vec![Effect::KbScopes]
    }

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

    pub fn key(&mut self, k: KeyEvent) -> Vec<Effect> {
        if k.kind == KeyEventKind::Release {
            return vec![];
        }
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        let shift = k.modifiers.contains(KeyModifiers::SHIFT);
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
            KeyCode::F(7) => return self.enter(View::Kb),
            KeyCode::Esc => return self.escape(),
            KeyCode::PageUp => return self.scroll_by(8, true),
            KeyCode::PageDown => return self.scroll_by(8, false),
            KeyCode::Char('p') if ctrl && self.view == View::Agents => {
                return self.steer(Steer::Pause, None);
            }
            KeyCode::Char('r') if ctrl && self.view == View::Agents => {
                return self.steer(Steer::Resume, None);
            }
            KeyCode::Char('x') if ctrl && self.view == View::Agents => {
                return self.steer(Steer::Stop, None);
            }
            KeyCode::Char('y') if ctrl => return vec![Effect::KbAccept(String::new())],
            KeyCode::Char('r') if ctrl && self.view == View::Sessions => {
                return self.resume_session(None);
            }
            KeyCode::Char('t') if ctrl && self.view == View::Sessions => {
                self.edit_summary(None);
            }
            KeyCode::Enter if shift || alt || ctrl => self.insert_newline(),
            KeyCode::Char('j') if ctrl => self.insert_newline(),
            KeyCode::Enter if self.typing.trim().is_empty() && self.view == View::Agents => {
                return self.attach_selected();
            }
            KeyCode::Enter if self.typing.trim().is_empty() && self.view == View::Sessions => {
                return self.open_selected_session();
            }
            KeyCode::Enter if self.typing.trim().is_empty() && self.view == View::Kb => {
                return self.load_scope();
            }
            KeyCode::Enter => return self.submit(),
            KeyCode::Up | KeyCode::Down if self.typing.is_empty() && self.view == View::Kb => {
                return self.move_scope(k.code == KeyCode::Down);
            }
            KeyCode::Up | KeyCode::Down
                if self.typing.is_empty()
                    && matches!(self.view, View::Agents | View::Sessions | View::Activity) =>
            {
                self.move_selection(k.code == KeyCode::Down);
            }
            KeyCode::Up | KeyCode::Down
                if self.typing.contains('\n') && self.move_line(k.code == KeyCode::Up) => {}
            KeyCode::Up => self.history_step(true),
            KeyCode::Down => self.history_step(false),
            KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (self.cursor + 1).min(self.typing.chars().count()),
            KeyCode::Home => self.cursor = self.line_start(),
            KeyCode::End => self.cursor = self.line_end(),
            KeyCode::Char('a') if ctrl => self.cursor = self.line_start(),
            KeyCode::Char('e') if ctrl => self.cursor = self.line_end(),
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

    pub fn mouse(&mut self, m: MouseEvent) -> Vec<Effect> {
        match m.kind {
            MouseEventKind::ScrollUp => self.scroll_by(3, true),
            MouseEventKind::ScrollDown => self.scroll_by(3, false),
            _ => vec![],
        }
    }

    pub fn paste(&mut self, text: &str) {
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
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        for c in text.chars().filter(|c| *c == '\n' || !c.is_control()) {
            let at = self.byte_at(self.cursor);
            self.typing.insert(at, c);
            self.cursor += 1;
        }
        self.touched();
    }

    fn insert_newline(&mut self) {
        let at = self.byte_at(self.cursor);
        self.typing.insert(at, '\n');
        self.cursor += 1;
        self.touched();
    }

    pub fn cursor_line_col(&self) -> (usize, usize) {
        let mut row = 0;
        let mut col = 0;
        for c in self.typing.chars().take(self.cursor) {
            if c == '\n' {
                row += 1;
                col = 0;
            } else {
                col += 1;
            }
        }
        (row, col)
    }

    fn line_starts(&self) -> Vec<usize> {
        let mut starts = vec![0];
        for (i, c) in self.typing.chars().enumerate() {
            if c == '\n' {
                starts.push(i + 1);
            }
        }
        starts
    }

    fn line_start(&self) -> usize {
        let (row, _) = self.cursor_line_col();
        self.line_starts()[row]
    }

    fn line_end(&self) -> usize {
        let (row, _) = self.cursor_line_col();
        let starts = self.line_starts();
        match starts.get(row + 1) {
            Some(next) => next - 1,
            None => self.typing.chars().count(),
        }
    }

    fn move_line(&mut self, up: bool) -> bool {
        let (row, col) = self.cursor_line_col();
        let starts = self.line_starts();
        let target = if up {
            match row.checked_sub(1) {
                Some(t) => t,
                None => return false,
            }
        } else if row + 1 < starts.len() {
            row + 1
        } else {
            return false;
        };
        let end = match starts.get(target + 1) {
            Some(next) => next - 1,
            None => self.typing.chars().count(),
        };
        self.cursor = (starts[target] + col).min(end);
        true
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

    fn scroll_by(&mut self, n: usize, up: bool) -> Vec<Effect> {
        match self.view {
            View::Report | View::Help | View::Sessions => {
                self.pane_scroll = if up {
                    self.pane_scroll.saturating_sub(n)
                } else {
                    (self.pane_scroll + n).min(self.pane_max.get())
                };
                return vec![];
            }
            View::Agents => {
                self.pane_scroll = if up {
                    (self.pane_scroll + n).min(self.pane_max.get())
                } else {
                    self.pane_scroll.saturating_sub(n)
                };
                return vec![];
            }
            _ => {}
        }
        if up {
            self.scroll = (self.scroll + n).min(self.scroll_max.get());
            return self.ask_for_older();
        }
        self.scroll = self.scroll.saturating_sub(n);
        vec![]
    }

    fn ask_for_older(&mut self) -> Vec<Effect> {
        let at_top = self.view == View::Main && self.scroll >= self.scroll_max.get();
        match self.past.oldest {
            Some(before) if at_top && self.past.more && !self.past.loading => {
                self.past.loading = true;
                vec![Effect::MorePast(before)]
            }
            _ => vec![],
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
            View::Agents if self.attached.is_some() => self.detach(),
            _ => {
                self.set_view(View::Main);
                vec![]
            }
        }
    }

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

    fn modal_key(&mut self, code: KeyCode, ctrl: bool) -> Option<Vec<Effect>> {
        let req = self.modal()?.clone();
        match &req.ask {
            Ask::Permission { .. } => match code {
                KeyCode::Char('y') | KeyCode::Char('Y') if !ctrl => {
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
            "project" => {
                self.open_report("project", "reading the project...");
                return vec![Effect::Project(arg.join(" "))];
            }
            "accept" => return vec![Effect::KbAccept(arg.join(" "))],
            "kb" if arg.first() == Some(&"accept") => {
                return vec![Effect::KbAccept(arg[1..].join(" "))];
            }
            "kbview" => return self.open_kb(arg.first().copied()),
            "kb" if arg.first() == Some(&"open") => return self.open_kb(arg.get(1).copied()),
            "kb" => {
                self.open_report("kb", "reading the knowledge base...");
                return vec![Effect::Kb(arg.join(" "))];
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
            "voice" if arg.is_empty() => return vec![Effect::ToggleVoice],
            "voice" => {
                let complete =
                    matches!(arg.as_slice(), ["speakers"] | ["enroll" | "forget", _, ..]);
                if !complete {
                    return self.refuse(commands::usage_error(cmd));
                }
                self.msgs.push(Msg::User(line.to_string()));
                return vec![Effect::Core(line.to_string())];
            }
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
            speakers: self.speakers.clone(),
        }
    }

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

    pub fn suggestion_at(&self, len: usize) -> usize {
        self.sugg_sel.min(len.saturating_sub(1))
    }

    pub fn hint(&self) -> Option<String> {
        if self.waiting() || self.cursor != self.typing.chars().count() {
            return None;
        }
        commands::hint(&self.typing, Surface::Cockpit)
    }

    fn touched(&mut self) {
        self.sugg_sel = 0;
        self.sugg_off = false;
        self.tab_cycle = None;
        self.hist_at = None;
    }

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
                self.view = View::Main;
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
