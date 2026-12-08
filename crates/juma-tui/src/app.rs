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

/// Id of the one request the demo script asks.
pub const DEMO_ID: &str = "demo";

const LOG_KEEP: usize = 500;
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
}

pub struct Palette {
    pub query: String,
    pub sel: usize,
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

#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    Allow(bool),
    Said(String),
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
    Activity(String),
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
    pub log: Vec<(u32, String)>,
    pub log_total: usize,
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
}

/// Commands the palette lists. Only things that exist.
pub const COMMANDS: [(&str, &str); 12] = [
    ("tree", "skill tree, full screen (F2)"),
    ("activity", "activity log, full screen (F3)"),
    ("status", "mode, roles, tokens, layout (F4)"),
    ("help", "keys and what is hidden here (F1)"),
    ("mode", "work mode: plan, auto, manual or watch"),
    ("voice", "turn the microphone on or off"),
    ("allow", "say yes to a waiting request"),
    ("deny", "say no to a waiting request"),
    ("answer", "answer a question in words"),
    ("waiting", "list what is waiting on you"),
    ("interface", "leave the cockpit: cli or voice"),
    ("quit", "leave JumaBek"),
];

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

    pub fn unread_log(&self) -> usize {
        self.log_total.saturating_sub(self.seen_log)
    }

    pub fn open(&mut self, v: View) {
        self.view = if self.view == v { View::Main } else { v };
        self.palette = None;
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
            Event::Info(text) => self.msgs.push(Msg::Info(text)),
            Event::Error(text) => self.msgs.push(Msg::Error(text)),
            Event::Activity(line) => self.log_line(&line),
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
        }
        vec![]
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
            self.view = View::Main;
            self.palette = None;
            self.modal_pick = None;
            self.answer_text.clear();
            self.log_line(&format!("{who} is waiting for you: {what}"));
        }
    }

    fn log_line(&mut self, s: &str) {
        self.log.push((self.t, s.to_string()));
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
        if self.palette.is_some() {
            return self.palette_key(k.code, ctrl);
        }
        if self.waiting()
            && let Some(done) = self.modal_key(k.code, ctrl)
        {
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
            KeyCode::Esc => {
                if self.view != View::Main {
                    self.view = View::Main;
                } else {
                    self.scroll = 0;
                }
            }
            KeyCode::PageUp => self.scroll_by(8, true),
            KeyCode::PageDown => self.scroll_by(8, false),
            KeyCode::Enter => return self.submit(),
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
            }
            KeyCode::Char('w') if ctrl => self.delete_word(),
            KeyCode::Backspace => {
                if self.cursor > 0 {
                    let at = self.byte_at(self.cursor - 1);
                    self.typing.remove(at);
                    self.cursor -= 1;
                }
            }
            KeyCode::Delete => {
                if self.cursor < self.typing.chars().count() {
                    let at = self.byte_at(self.cursor);
                    self.typing.remove(at);
                }
            }
            // Any printable key is text, whatever it would mean elsewhere:
            // `?` and `q` included.
            KeyCode::Char(c) if !ctrl && !alt => {
                let at = self.byte_at(self.cursor);
                self.typing.insert(at, c);
                self.cursor += 1;
                self.hist_at = None;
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
        if self.waiting() || self.palette.is_some() {
            return;
        }
        for c in text.chars().filter(|c| !c.is_control()) {
            let at = self.byte_at(self.cursor);
            self.typing.insert(at, c);
            self.cursor += 1;
        }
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
            (Ask::Permission { .. }, Answer::Allow(_)) | (Ask::Words { .. }, Answer::Said(_))
        );
        if !fits {
            let hint = match self.requests[at].ask {
                Ask::Permission { .. } => "that one wants yes or no: /allow or /deny",
                Ask::Words { .. } => "that one wants words: /answer <what you want to say>",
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
        if self.history.last() != Some(&line) {
            self.history.push(line.clone());
        }
        self.scroll = 0;
        self.command(&line)
    }

    fn command(&mut self, line: &str) -> Vec<Effect> {
        let Some(rest) = line.strip_prefix('/') else {
            return self.send(line);
        };
        let mut words = rest.split_whitespace();
        let name = words.next().unwrap_or("").to_lowercase();
        let arg: Vec<&str> = words.collect();
        match name.as_str() {
            "tree" => self.show(View::Tree),
            "activity" => self.show(View::Activity),
            "status" => self.show(View::Status),
            "help" => self.show(View::Help),
            "mode" => return vec![Effect::SetMode(arg.first().map(|s| s.to_string()))],
            "voice" => return vec![Effect::ToggleVoice],
            "allow" => return self.decide_command(true, &arg),
            "deny" | "refuse" => return self.decide_command(false, &arg),
            "answer" => return self.answer_command(&arg),
            "waiting" | "asks" => self.list_waiting(),
            "quit" | "exit" | "q" => {
                self.quit = true;
                return vec![Effect::Quit];
            }
            _ => return self.send(line),
        }
        vec![]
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
        self.view = v;
        self.palette = None;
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
        let name = items
            .get(sel.min(items.len().saturating_sub(1)))
            .map(|x| x.0);
        self.palette = None;
        match name {
            // These need something typed after them: leave the cursor ready.
            Some(n @ ("mode" | "allow" | "deny" | "answer" | "interface")) => {
                self.typing = format!("/{n} ");
                self.cursor = self.typing.chars().count();
                vec![]
            }
            Some(n) => self.command(&format!("/{n}")),
            None => vec![],
        }
    }

    pub fn filtered(&self) -> Vec<(&'static str, &'static str)> {
        let q = self
            .palette
            .as_ref()
            .map(|p| p.query.to_lowercase())
            .unwrap_or_default();
        COMMANDS
            .iter()
            .copied()
            .filter(|(n, _)| n.contains(q.as_str()))
            .collect()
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
