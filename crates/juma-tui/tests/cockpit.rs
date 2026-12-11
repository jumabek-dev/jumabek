use juma_tui::app::{
    ActivityLine, AgentRow, FeedKind, FeedLine, KbEntryRow, KbScopeRow, Request, RoleLine,
    SessionRow, Tone,
};
use juma_tui::app::{
    Answer, App, Ask, Breakdown, Cockpit, Effect, Event, Msg, RoleTokens, UsageView, View,
    VoicePhase,
};
use juma_tui::commands::{self, Scope, Surface};
use juma_tui::{theme, view};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{Terminal, backend::TestBackend};

#[derive(Default)]
struct MockAgent {
    decided: Vec<(String, Answer)>,
    lines: Vec<String>,
    modes: Vec<Option<String>>,
    interrupts: usize,
    quits: usize,
    asked: Vec<Effect>,
}

impl MockAgent {
    fn run(&mut self, app: &mut App, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                other @ (Effect::Attach(_)
                | Effect::Detach
                | Effect::SendTo { .. }
                | Effect::Pause(_)
                | Effect::Resume(_)
                | Effect::Stop(_)
                | Effect::Sessions(_)
                | Effect::ShowSession(_)
                | Effect::ResumeSession(_)
                | Effect::EditSummary { .. }
                | Effect::Doctor
                | Effect::Backups
                | Effect::Restore(_)
                | Effect::Memory(_)
                | Effect::Project(_)
                | Effect::Kb(_)
                | Effect::KbAccept(_)
                | Effect::KbScopes
                | Effect::KbEntries(_)
                | Effect::Mic
                | Effect::MorePast(_)
                | Effect::UpdateCheck { .. }
                | Effect::Update
                | Effect::Core(_)) => self.asked.push(other),
                Effect::Line(line) => self.lines.push(line),
                Effect::Decide { id, answer } => self.decided.push((id, answer)),
                Effect::SetMode(mode) => {
                    if let Some(m) = &mode {
                        app.apply(Event::WorkMode(m.clone()));
                    }
                    self.modes.push(mode);
                }
                Effect::ToggleVoice => {}
                Effect::Interrupt => self.interrupts += 1,
                Effect::Quit => self.quits += 1,
            }
        }
    }
}

fn press(app: &mut App, mock: &mut MockAgent, code: KeyCode) {
    let effects = app.key(KeyEvent::new(code, KeyModifiers::NONE));
    mock.run(app, effects);
}

fn type_text(app: &mut App, mock: &mut MockAgent, s: &str) {
    for c in s.chars() {
        press(app, mock, KeyCode::Char(c));
    }
}

fn frame(app: &App, w: u16, h: u16) -> Vec<String> {
    let th = theme::DARK;
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    t.draw(|f| view::draw(f, app, &th)).unwrap();
    let buf = t.backend().buffer();
    (0..h)
        .map(|y| {
            (0..w)
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect::<String>()
        })
        .collect()
}

fn text(app: &App, w: u16, h: u16) -> String {
    frame(app, w, h).join("\n")
}

fn request(id: &str, risk: &str, blocking: bool) -> Request {
    Request {
        id: id.into(),
        who: "a1b2c3d4 the researcher".into(),
        ask: Ask::Permission {
            action: "run npm install".into(),
            detail: "in the project folder".into(),
            risk: risk.into(),
        },
        blocking,
        local: false,
    }
}

#[test]
fn a_user_only_request_appears_as_a_modal_and_answering_it_calls_decide() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    assert!(app.modal().is_none());

    app.apply(Event::Outstanding(vec![request("ab12", "medium", true)]));
    assert_eq!(app.modal().map(|r| r.id.as_str()), Some("ab12"));
    let shown = text(&app, 100, 30);
    for want in [
        "permission",
        "researcher",
        "run npm install",
        "medium",
        "Yes",
        "No",
    ] {
        assert!(
            shown.contains(want),
            "the question does not show {want}:\n{shown}"
        );
    }

    press(&mut app, &mut mock, KeyCode::Char('y'));
    assert_eq!(
        mock.decided,
        vec![("ab12".to_string(), Answer::Allow(true))]
    );
    assert!(
        app.modal().is_none(),
        "the question stayed after it was answered"
    );

    app.apply(Event::Outstanding(vec![request("ab12", "medium", true)]));
    assert!(app.modal().is_none());
}

#[test]
fn a_request_that_others_may_settle_does_not_take_over_the_screen() {
    let mut app = App::new("3.0.0");
    app.apply(Event::Outstanding(vec![request("ab12", "medium", false)]));
    assert!(app.modal().is_none());
    assert!(!text(&app, 100, 30).contains("permission"));
}

#[test]
fn a_request_that_went_away_leaves_the_screen() {
    let mut app = App::new("3.0.0");
    app.apply(Event::Outstanding(vec![request("ab12", "medium", true)]));
    app.apply(Event::Outstanding(vec![]));
    assert!(
        app.modal().is_none(),
        "answered elsewhere, but still on screen"
    );
}

#[test]
fn several_requests_queue_and_are_answered_one_after_another() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    app.apply(Event::Outstanding(vec![
        request("aaaa", "low", true),
        request("bbbb", "high", true),
    ]));
    assert!(text(&app, 100, 30).contains("1 of 2"));

    press(&mut app, &mut mock, KeyCode::Char('n'));
    assert_eq!(app.modal().map(|r| r.id.as_str()), Some("bbbb"));
    press(&mut app, &mut mock, KeyCode::Char('y'));
    assert_eq!(
        mock.decided,
        vec![
            ("aaaa".to_string(), Answer::Allow(false)),
            ("bbbb".to_string(), Answer::Allow(true))
        ]
    );
    assert!(app.modal().is_none());
}

#[test]
fn enter_on_a_risky_request_says_no_and_on_a_safe_one_says_yes() {
    let mut mock = MockAgent::default();
    let mut app = App::new("3.0.0");
    app.apply(Event::Outstanding(vec![request("risky", "high", true)]));
    press(&mut app, &mut mock, KeyCode::Enter);
    app.apply(Event::Outstanding(vec![request("safe", "low", true)]));
    press(&mut app, &mut mock, KeyCode::Enter);
    assert_eq!(
        mock.decided,
        vec![
            ("risky".to_string(), Answer::Allow(false)),
            ("safe".to_string(), Answer::Allow(true))
        ]
    );
}

#[test]
fn nothing_typed_while_a_question_is_open_reaches_the_input() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    app.apply(Event::Outstanding(vec![request("ab12", "high", true)]));
    type_text(&mut app, &mut mock, "hello");
    assert_eq!(app.typing, "");
    assert!(mock.lines.is_empty());
}

#[test]
fn a_question_in_words_takes_a_typed_answer_or_a_numbered_choice() {
    let words = |id: &str| Request {
        id: id.into(),
        who: "juma".into(),
        ask: Ask::Words {
            message: "which folder?".into(),
            options: vec![
                ("Documents".into(), "C:/docs".into()),
                ("Downloads".into(), "C:/dl".into()),
            ],
            free: true,
        },
        blocking: true,
        local: true,
    };
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();

    app.apply(Event::Ask(words("one")));
    press(&mut app, &mut mock, KeyCode::Char('2'));
    app.apply(Event::Ask(words("two")));
    type_text(&mut app, &mut mock, "the desktop");
    press(&mut app, &mut mock, KeyCode::Enter);

    assert_eq!(
        mock.decided,
        vec![
            ("one".to_string(), Answer::Said("C:/dl".into())),
            ("two".to_string(), Answer::Said("the desktop".into()))
        ]
    );
}

#[test]
fn typing_a_question_mark_or_a_q_writes_text_and_does_nothing_else() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    type_text(&mut app, &mut mock, "why? quit");
    assert_eq!(app.typing, "why? quit");
    assert!(!app.quit, "q left the program");
    assert_eq!(app.view, View::Main, "? opened help");
    assert!(mock.quits == 0 && mock.lines.is_empty());

    press(&mut app, &mut mock, KeyCode::Enter);
    assert_eq!(mock.lines, vec!["why? quit".to_string()]);
    assert_eq!(app.typing, "");
}

#[test]
fn the_input_can_be_edited_and_earlier_lines_come_back_with_up() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    type_text(&mut app, &mut mock, "helo");
    press(&mut app, &mut mock, KeyCode::Left);
    press(&mut app, &mut mock, KeyCode::Char('l'));
    assert_eq!(app.typing, "hello");
    press(&mut app, &mut mock, KeyCode::Enter);
    press(&mut app, &mut mock, KeyCode::Up);
    assert_eq!(app.typing, "hello");
    press(&mut app, &mut mock, KeyCode::Backspace);
    assert_eq!(app.typing, "hell");
}

#[test]
fn a_mode_change_updates_the_header() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    app.apply(Event::Cockpit(Cockpit {
        work_mode: "manual".into(),
        ..Cockpit::default()
    }));
    assert!(frame(&app, 130, 36)[0].contains("mode manual"));

    type_text(&mut app, &mut mock, "/mode auto");
    press(&mut app, &mut mock, KeyCode::Enter);

    assert_eq!(mock.modes, vec![Some("auto".to_string())]);
    let header = frame(&app, 130, 36)[0].clone();
    assert!(
        header.contains("mode auto") && !header.contains("manual"),
        "{header}"
    );
    assert!(
        mock.lines.is_empty(),
        "/mode was sent to the agent as a task"
    );
}

#[test]
fn the_real_header_shows_the_version_and_only_counted_numbers() {
    let mut app = App::new("3.0.0");
    app.apply(Event::Cockpit(Cockpit {
        work_mode: "auto".into(),
        usage: Some(UsageView {
            turns: 2,
            input: 1500,
            output: 320,
            cache_pct: None,
            ..UsageView::default()
        }),
        roles: vec![
            RoleLine {
                name: "orchestrator".into(),
                level: "high".into(),
                model: "big".into(),
            },
            RoleLine {
                name: "reader".into(),
                level: "low".into(),
                model: "small".into(),
            },
        ],
        ..Cockpit::default()
    }));
    let header = frame(&app, 130, 36)[0].clone();
    assert!(header.contains("v3.0.0"), "{header}");
    assert!(header.contains("tokens 1.5k in / 320 out"), "{header}");
    assert!(
        !header.contains("cache"),
        "a cache figure nobody measured: {header}"
    );
    assert!(!header.contains("demo"), "{header}");
    assert!(
        header.contains("roles low 1 · medium 0 · high 1"),
        "{header}"
    );
}

#[test]
fn status_shows_tokens_per_role_and_the_last_turn_breakdown() {
    let mut app = App::new("3.0.0");
    app.apply(Event::Cockpit(Cockpit {
        usage: Some(UsageView {
            turns: 5,
            input: 42_000,
            output: 900,
            cache_pct: Some(40),
            cache_read: 16_800,
            estimated_turns: 2,
            roles: vec![
                RoleTokens {
                    role: "orchestrator".into(),
                    turns: 3,
                    input: 36_000,
                    output: 700,
                    estimated_turns: 0,
                },
                RoleTokens {
                    role: "reader".into(),
                    turns: 2,
                    input: 6_000,
                    output: 200,
                    estimated_turns: 2,
                },
            ],
            last: Some(Breakdown {
                prompt: 9_000,
                skills: 400,
                context: 2_100,
                other: 500,
            }),
            average: Some(Breakdown {
                prompt: 8_000,
                skills: 300,
                context: 3_000,
                other: 400,
            }),
        }),
        ..Cockpit::default()
    }));
    app.open(View::Status);
    let shown = text(&app, 110, 40);

    let orchestrator = shown
        .lines()
        .find(|l| l.contains("orchestrator") && l.contains("turn(s)"))
        .unwrap_or_else(|| panic!("no row for the orchestrator:\n{shown}"));
    assert!(
        orchestrator.contains("36.0k in") && orchestrator.contains("700 out"),
        "{orchestrator}"
    );
    let reader = shown
        .lines()
        .find(|l| l.contains("reader") && l.contains("turn(s)"))
        .unwrap_or_else(|| panic!("no row for the reader:\n{shown}"));
    assert!(
        reader.contains("~6.0k in"),
        "an estimate was shown as a count: {reader}"
    );

    let last = shown
        .lines()
        .find(|l| l.contains("last turn"))
        .unwrap_or_else(|| panic!("no last turn:\n{shown}"));
    for part in [
        "12.0k in",
        "prompt 9.0k",
        "skills 400",
        "context 2.1k",
        "other 500",
    ] {
        assert!(last.contains(part), "{part} missing from {last}");
    }
    assert!(shown.contains("average"), "{shown}");
    assert!(shown.contains("40% of input"), "{shown}");
    assert!(shown.contains("2 estimated here"), "{shown}");
}

#[test]
fn demo_mode_says_it_is_demo_data() {
    let app = App::demo("3.0.0");
    assert!(frame(&app, 130, 36)[0].contains("demo data"));
    assert!(frame(&app, 70, 28)[0].contains("demo"));
    let mut app = app;
    app.open(View::Status);
    assert!(text(&app, 100, 30).contains("demo data"));
}

#[test]
fn a_real_session_never_calls_itself_demo() {
    let app = App::new("3.0.0");
    assert!(!text(&app, 130, 36).contains("demo"));
}

#[test]
fn ctrl_c_stops_the_turn_and_a_second_one_quits() {
    let mut app = App::new("3.0.0");
    let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);

    app.apply(Event::Busy(true));
    assert_eq!(app.key(ctrl_c), vec![Effect::Interrupt]);
    assert!(!app.quit);
    assert_eq!(app.key(ctrl_c), vec![Effect::Quit]);
    assert!(app.quit);

    let mut idle = App::new("3.0.0");
    assert_eq!(idle.key(ctrl_c), vec![Effect::Quit]);
}

#[test]
fn slash_quit_leaves_even_in_the_middle_of_a_turn() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    app.apply(Event::Busy(true));
    type_text(&mut app, &mut mock, "/quit");
    press(&mut app, &mut mock, KeyCode::Enter);
    assert!(app.quit);
    assert_eq!(mock.quits, 1);
}

#[test]
fn the_palette_lists_only_commands_that_exist() {
    let mut app = App::new("3.0.0");
    app.key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL));
    let names: Vec<String> = app.filtered().into_iter().map(|c| c.value).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    for need in [
        "mode", "voice", "allow", "deny", "answer", "waiting", "quit", "agents", "attach",
        "detach", "stop", "pause", "resume", "sessions", "session", "doctor", "skills", "memory",
        "backups", "restore", "mic",
    ] {
        assert!(names.contains(&need), "{need} is missing from the palette");
    }
    for later in ["level", "tokens", "reload"] {
        assert!(
            !names.contains(&later),
            "{later} is listed but not implemented yet"
        );
    }
}

#[test]
fn every_palette_command_is_handled_by_the_cockpit_itself() {
    for command in commands::COMMANDS
        .iter()
        .filter(|c| c.scope.covers(Surface::Cockpit))
    {
        let name = command.name;
        let mut app = App::new("3.0.0");
        app.apply(Event::Agents(vec![row("a1", "researcher", "running")]));
        let effects = app.key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL));
        assert!(effects.is_empty());
        for c in name.chars() {
            app.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        let selected = app
            .filtered()
            .iter()
            .position(|c| c.value == name)
            .expect("listed");
        for _ in 0..selected {
            app.key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        }
        let effects = app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(
            !effects.iter().any(|e| matches!(e, Effect::Line(_))),
            "/{name} was sent to the model as a task"
        );
    }
}

fn row(id: &str, role: &str, state: &str) -> AgentRow {
    AgentRow {
        id: id.into(),
        depth: 1,
        kind: "sub".into(),
        role: role.into(),
        state: state.into(),
        doing: "reading the docs".into(),
        secs: 75,
        awaiting_user: false,
    }
}

fn feed(kind: FeedKind, text: &str) -> FeedLine {
    FeedLine {
        kind,
        text: text.into(),
    }
}

fn ctrl(app: &mut App, mock: &mut MockAgent, c: char) {
    let effects = app.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL));
    mock.run(app, effects);
}

fn command(app: &mut App, mock: &mut MockAgent, line: &str) {
    type_text(app, mock, line);
    press(app, mock, KeyCode::Enter);
}

fn with_agents() -> App {
    let mut app = App::new("3.0.0");
    app.apply(Event::Agents(vec![
        AgentRow {
            kind: "main".into(),
            depth: 0,
            ..row("main0001", "", "waiting")
        },
        row("ab12cd34", "researcher", "running"),
        row("ef56ab78", "writer", "paused"),
    ]));
    app
}

#[test]
fn attaching_shows_only_that_agents_events_and_never_puts_its_reasoning_in_the_chat() {
    let mut app = with_agents();
    let mut mock = MockAgent::default();
    command(&mut app, &mut mock, "/attach ab12");
    assert_eq!(app.view, View::Agents);
    assert_eq!(app.attached.as_deref(), Some("ab12cd34"));
    assert_eq!(mock.asked, vec![Effect::Attach("ab12cd34".into())]);

    app.apply(Event::AgentLine {
        agent: "ab12cd34".into(),
        line: feed(FeedKind::Llm, "I think the answer is in the second table"),
    });
    app.apply(Event::AgentLine {
        agent: "ef56ab78".into(),
        line: feed(FeedKind::Llm, "somebody else's secret reasoning"),
    });
    assert_eq!(app.feed.len(), 1, "another agent's event was kept");
    assert!(
        app.msgs.is_empty(),
        "a child's reasoning reached the chat: {:?}",
        app.msgs
    );

    let shown = text(&app, 130, 36);
    assert!(shown.contains("second table"), "{shown}");
    assert!(!shown.contains("secret reasoning"), "{shown}");

    press(&mut app, &mut mock, KeyCode::Esc);
    assert_eq!(app.view, View::Main);
    assert!(
        !text(&app, 130, 36).contains("second table"),
        "the stream leaked into the conversation"
    );
}

#[test]
fn events_of_an_agent_nobody_is_attached_to_are_not_kept() {
    let mut app = with_agents();
    app.apply(Event::AgentLine {
        agent: "ab12cd34".into(),
        line: feed(FeedKind::Action, "run ls"),
    });
    assert!(app.feed.is_empty() && app.msgs.is_empty());
}

#[test]
fn text_typed_while_attached_goes_to_that_agent_and_not_to_the_main_one() {
    let mut app = with_agents();
    let mut mock = MockAgent::default();
    command(&mut app, &mut mock, "/attach ef56");
    mock.asked.clear();
    command(&mut app, &mut mock, "use the second source");
    assert_eq!(
        mock.asked,
        vec![Effect::SendTo {
            agent: "ef56ab78".into(),
            text: "use the second source".into()
        }]
    );
    assert!(mock.lines.is_empty(), "it was also sent as a task");

    press(&mut app, &mut mock, KeyCode::Esc);
    assert!(app.attached.is_none());
    assert_eq!(mock.asked.last(), Some(&Effect::Detach));
    command(&mut app, &mut mock, "and now for you");
    assert_eq!(mock.lines, vec!["and now for you".to_string()]);
}

#[test]
fn enter_on_the_selected_agent_attaches_to_it() {
    let mut app = with_agents();
    let mut mock = MockAgent::default();
    press(&mut app, &mut mock, KeyCode::F(5));
    assert_eq!(app.view, View::Agents);
    press(&mut app, &mut mock, KeyCode::Down);
    press(&mut app, &mut mock, KeyCode::Down);
    press(&mut app, &mut mock, KeyCode::Enter);
    assert_eq!(app.attached.as_deref(), Some("ef56ab78"));
    assert_eq!(mock.asked, vec![Effect::Attach("ef56ab78".into())]);
}

#[test]
fn an_agent_that_does_not_exist_is_refused_and_nothing_is_attached() {
    let mut app = with_agents();
    let mut mock = MockAgent::default();
    command(&mut app, &mut mock, "/attach zz");
    assert!(app.attached.is_none() && mock.asked.is_empty());
    assert!(matches!(app.msgs.last(), Some(Msg::Error(_))));
}

#[test]
fn stop_asks_first_and_only_a_yes_stops_the_agent() {
    let mut app = with_agents();
    let mut mock = MockAgent::default();
    command(&mut app, &mut mock, "/stop ab12");
    assert!(app.confirm.is_some(), "no question was asked");
    assert!(mock.asked.is_empty(), "stopped before anybody agreed");
    assert!(
        text(&app, 100, 30).contains("are you sure?"),
        "the question is not on screen"
    );

    press(&mut app, &mut mock, KeyCode::Enter);
    assert!(app.confirm.is_none() && mock.asked.is_empty());

    command(&mut app, &mut mock, "/stop ab12");
    press(&mut app, &mut mock, KeyCode::Char('n'));
    assert!(mock.asked.is_empty());

    command(&mut app, &mut mock, "/stop ab12");
    press(&mut app, &mut mock, KeyCode::Char('y'));
    assert_eq!(mock.asked, vec![Effect::Stop("ab12cd34".into())]);
}

#[test]
fn pause_and_resume_act_on_the_agent_selected_without_asking() {
    let mut app = with_agents();
    let mut mock = MockAgent::default();
    press(&mut app, &mut mock, KeyCode::F(5));
    press(&mut app, &mut mock, KeyCode::Down);
    ctrl(&mut app, &mut mock, 'p');
    ctrl(&mut app, &mut mock, 'r');
    assert_eq!(
        mock.asked,
        vec![
            Effect::Pause("ab12cd34".into()),
            Effect::Resume("ab12cd34".into())
        ]
    );
    ctrl(&mut app, &mut mock, 'x');
    assert!(app.confirm.is_some() && mock.asked.len() == 2);
}

#[test]
fn an_agent_that_already_ended_cannot_be_stopped_again() {
    let mut app = App::new("3.0.0");
    app.apply(Event::Agents(vec![row(
        "ab12cd34",
        "researcher",
        "finished",
    )]));
    let mut mock = MockAgent::default();
    command(&mut app, &mut mock, "/stop ab12");
    assert!(app.confirm.is_none() && mock.asked.is_empty());
}

#[test]
fn an_agent_waiting_for_the_user_is_marked_in_the_list() {
    let mut app = with_agents();
    let mut waiting = row("ab12cd34", "researcher", "awaiting_permission");
    waiting.awaiting_user = true;
    app.apply(Event::Agents(vec![waiting]));
    app.open(View::Agents);
    let shown = text(&app, 100, 30);
    assert!(shown.contains("awaiting user"), "{shown}");
    assert!(shown.contains("! "), "{shown}");
}

#[test]
fn a_question_for_the_user_pulls_you_out_of_the_stream_and_cancels_a_stop_question() {
    let mut app = with_agents();
    let mut mock = MockAgent::default();
    command(&mut app, &mut mock, "/stop ab12");
    assert!(app.confirm.is_some());
    app.apply(Event::Outstanding(vec![request("q1", "high", true)]));
    assert!(app.confirm.is_none(), "a stop question hid the real one");
    assert_eq!(app.view, View::Main);
}

fn some_sessions() -> Vec<SessionRow> {
    vec![
        SessionRow {
            id: 7,
            title: "printer setup".into(),
            started: "2026-12-01T10:00:00Z".into(),
            ended: true,
            summary: "The printer is at home now.".into(),
        },
        SessionRow {
            id: 9,
            title: "tax papers".into(),
            started: "2026-12-05T10:00:00Z".into(),
            ended: false,
            summary: "Forms for 2025.".into(),
        },
    ]
}

#[test]
fn the_sessions_view_loads_the_recent_ones_and_a_typed_line_is_a_search() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    press(&mut app, &mut mock, KeyCode::F(6));
    assert_eq!(app.view, View::Sessions);
    assert_eq!(mock.asked, vec![Effect::Sessions(None)]);
    app.apply(Event::Sessions(some_sessions()));
    let shown = text(&app, 100, 30);
    assert!(shown.contains("printer setup") && shown.contains("tax papers"));

    command(&mut app, &mut mock, "принтер");
    assert_eq!(
        mock.asked.last(),
        Some(&Effect::Sessions(Some("принтер".into())))
    );
    assert!(mock.lines.is_empty(), "the search was sent to the model");

    app.apply(Event::Sessions(some_sessions()[..1].to_vec()));
    let shown = text(&app, 100, 30);
    assert!(shown.contains("printer setup") && !shown.contains("tax papers"));
    assert!(shown.contains("принтер"), "the query is not shown");
}

#[test]
fn enter_on_a_session_opens_it_and_resume_goes_through_the_resume_path() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    press(&mut app, &mut mock, KeyCode::F(6));
    app.apply(Event::Sessions(some_sessions()));
    press(&mut app, &mut mock, KeyCode::Down);
    press(&mut app, &mut mock, KeyCode::Enter);
    assert_eq!(mock.asked.last(), Some(&Effect::ShowSession(9)));
    app.apply(Event::SessionDetail {
        id: 9,
        text: "#9 tax papers\nsummary: Forms for 2025.".into(),
    });
    assert!(text(&app, 100, 30).contains("Forms for 2025"));

    ctrl(&mut app, &mut mock, 'r');
    assert_eq!(mock.asked.last(), Some(&Effect::ResumeSession(9)));

    command(&mut app, &mut mock, "/session resume 7");
    assert_eq!(mock.asked.last(), Some(&Effect::ResumeSession(7)));
}

#[test]
fn resuming_while_busy_produces_no_resume_effect() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    press(&mut app, &mut mock, KeyCode::F(6));
    app.apply(Event::Sessions(some_sessions()));
    app.apply(Event::Busy(true));

    ctrl(&mut app, &mut mock, 'r');
    command(&mut app, &mut mock, "/session resume 7");
    assert!(
        !mock
            .asked
            .iter()
            .any(|e| matches!(e, Effect::ResumeSession(_))),
        "a topic was switched under a running turn: {:?}",
        mock.asked
    );
    assert!(matches!(app.msgs.last(), Some(Msg::Error(_))));

    app.apply(Event::Busy(false));
    ctrl(&mut app, &mut mock, 'r');
    assert_eq!(mock.asked.last(), Some(&Effect::ResumeSession(7)));
}

#[test]
fn a_summary_is_rewritten_with_what_is_typed_next_and_escape_cancels() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    press(&mut app, &mut mock, KeyCode::F(6));
    app.apply(Event::Sessions(some_sessions()));
    ctrl(&mut app, &mut mock, 't');
    assert_eq!(app.sessions.editing, Some(7));
    press(&mut app, &mut mock, KeyCode::Esc);
    assert!(app.sessions.editing.is_none());

    ctrl(&mut app, &mut mock, 't');
    command(&mut app, &mut mock, "/home printer, not the office");
    assert_eq!(
        mock.asked.last(),
        Some(&Effect::EditSummary {
            id: 7,
            text: "/home printer, not the office".into()
        })
    );
    assert!(mock.lines.is_empty());

    command(&mut app, &mut mock, "/session edit 9 final forms");
    assert_eq!(
        mock.asked.last(),
        Some(&Effect::EditSummary {
            id: 9,
            text: "final forms".into()
        })
    );
}

#[test]
fn restore_asks_first_and_the_default_answer_is_no() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    command(&mut app, &mut mock, "/restore snap-1");
    let asked = app.confirm.clone().expect("no question");
    assert!(!asked.yes, "the question starts on yes");
    assert!(mock.asked.is_empty());
    assert!(text(&app, 100, 30).contains("snap-1"));

    press(&mut app, &mut mock, KeyCode::Enter);
    assert!(mock.asked.is_empty(), "Enter restored on the default");

    command(&mut app, &mut mock, "/backups restore snap-1");
    press(&mut app, &mut mock, KeyCode::Esc);
    assert!(mock.asked.is_empty(), "Esc restored");

    command(&mut app, &mut mock, "/restore snap-1");
    press(&mut app, &mut mock, KeyCode::Tab);
    press(&mut app, &mut mock, KeyCode::Enter);
    assert_eq!(mock.asked, vec![Effect::Restore("snap-1".into())]);
}

#[test]
fn restore_without_an_id_is_refused() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    command(&mut app, &mut mock, "/restore");
    assert!(app.confirm.is_none() && mock.asked.is_empty());
}

#[test]
fn doctor_backups_memory_and_mic_open_a_report_and_ask_the_agent_side() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    command(&mut app, &mut mock, "/doctor");
    assert_eq!(app.view, View::Report);
    app.apply(Event::Report {
        title: "doctor".into(),
        lines: vec![
            "ok   llm   reachable".into(),
            "FAIL docker not found".into(),
        ],
    });
    let shown = text(&app, 100, 30);
    assert!(shown.contains("reachable") && shown.contains("docker not found"));

    command(&mut app, &mut mock, "/backups");
    command(&mut app, &mut mock, "/memory printer");
    command(&mut app, &mut mock, "/mic");
    assert_eq!(
        mock.asked,
        vec![
            Effect::Doctor,
            Effect::Backups,
            Effect::Memory("printer".into()),
            Effect::Mic
        ]
    );
    app.apply(Event::ReportLine("level 1200".into()));
    assert!(text(&app, 100, 30).contains("level 1200"));
}

#[test]
fn project_hands_its_words_to_the_agent_side_and_opens_a_report() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    command(&mut app, &mut mock, "/project");
    command(&mut app, &mut mock, "/project add Deploy: main only");
    assert_eq!(
        mock.asked,
        vec![
            Effect::Project(String::new()),
            Effect::Project("add Deploy: main only".into())
        ]
    );
}

#[test]
fn kb_hands_its_words_to_the_agent_side_and_opens_a_report() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    command(&mut app, &mut mock, "/kb");
    command(&mut app, &mut mock, "/kb tree learning.rust");
    assert_eq!(
        mock.asked,
        vec![
            Effect::Kb(String::new()),
            Effect::Kb("tree learning.rust".into())
        ]
    );
}

#[test]
fn kb_attach_and_detach_reach_the_agent_side_and_complete_with_tab() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    command(&mut app, &mut mock, "/kb attach learning.rust");
    command(&mut app, &mut mock, "/kb detach learning.rust");
    assert_eq!(
        mock.asked,
        vec![
            Effect::Kb("attach learning.rust".into()),
            Effect::Kb("detach learning.rust".into())
        ]
    );

    type_text(&mut app, &mut mock, "/kb att");
    assert_eq!(names(&app), vec!["attach", "attached"]);
    press(&mut app, &mut mock, KeyCode::Tab);
    assert_eq!(app.typing, "/kb attach ");
}

#[test]
fn ctrl_y_asks_the_agent_side_to_accept_the_suggested_scopes() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();

    ctrl(&mut app, &mut mock, 'y');

    assert_eq!(mock.asked, vec![Effect::KbAccept(String::new())]);
}

#[test]
fn accept_as_a_command_hands_the_chosen_scope_to_the_agent_side() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();

    command(&mut app, &mut mock, "/accept");
    command(&mut app, &mut mock, "/accept learning.rust");
    command(&mut app, &mut mock, "/kb accept learning.rust");

    assert_eq!(
        mock.asked,
        vec![
            Effect::KbAccept(String::new()),
            Effect::KbAccept("learning.rust".into()),
            Effect::KbAccept("learning.rust".into())
        ]
    );
}

#[test]
fn accept_is_completed_after_kb_and_listed_in_the_palette() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();

    type_text(&mut app, &mut mock, "/kb acc");
    assert_eq!(names(&app), vec!["accept"]);

    let mut app = App::new("3.0.0");
    app.key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL));
    for c in "accept".chars() {
        app.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
    assert!(app.filtered().iter().any(|c| c.value == "accept"));
}

#[test]
fn ctrl_y_does_not_answer_yes_to_a_permission_question() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    app.apply(Event::Outstanding(vec![request("ab12", "medium", true)]));

    ctrl(&mut app, &mut mock, 'y');

    assert!(mock.decided.is_empty());
    assert!(app.modal().is_some());
}

#[test]
fn memory_needs_something_to_look_for_and_skills_lists_what_is_installed() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    command(&mut app, &mut mock, "/memory");
    assert!(mock.asked.is_empty());
    assert!(matches!(app.msgs.last(), Some(Msg::Error(_))));

    app.apply(Event::Cockpit(Cockpit {
        skills: vec!["read_file".into(), "remind".into()],
        ..Cockpit::default()
    }));
    command(&mut app, &mut mock, "/skills");
    let shown = text(&app, 100, 30);
    assert!(shown.contains("read_file") && shown.contains("2 installed"));
}

#[test]
fn the_help_view_explains_every_command_the_palette_lists() {
    let mut app = App::new("3.0.0");
    app.open(View::Help);
    let shown = text(&app, 120, 120);
    for command in commands::COMMANDS
        .iter()
        .filter(|c| c.scope.covers(Surface::Cockpit))
    {
        assert!(
            shown.contains(&format!("/{}", command.name)),
            "/{} is not in /help",
            command.name
        );
    }
}

#[test]
fn a_palette_command_that_needs_an_argument_leaves_the_cursor_ready_for_it() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    app.key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL));
    type_text(&mut app, &mut mock, "restore");
    press(&mut app, &mut mock, KeyCode::Enter);
    assert_eq!(app.typing, "/restore ");
    assert!(app.palette.is_none());
}

#[test]
fn allow_with_an_id_settles_a_request_that_is_not_on_screen() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    app.apply(Event::Outstanding(vec![request("cd34", "high", false)]));
    type_text(&mut app, &mut mock, "/allow cd34");
    press(&mut app, &mut mock, KeyCode::Enter);
    assert_eq!(
        mock.decided,
        vec![("cd34".to_string(), Answer::Allow(true))]
    );
    assert!(
        mock.lines.is_empty(),
        "/allow was sent to the agent as a task"
    );
}

#[test]
fn what_the_microphone_heard_is_shown_and_sent_unless_a_question_is_open() {
    let mut app = App::new("3.0.0");
    let effects = app.apply(Event::Heard("open the logs".into()));
    assert_eq!(effects, vec![Effect::Line("open the logs".into())]);
    assert!(app.msgs.contains(&Msg::Heard("open the logs".into())));

    app.apply(Event::Outstanding(vec![request("ab12", "high", true)]));
    let effects = app.apply(Event::Heard("yes".into()));
    assert!(effects.is_empty(), "a stray sentence answered a question");
}

#[test]
fn voice_state_is_visible_in_the_footer_and_the_input_box() {
    let mut app = App::new("3.0.0");
    app.apply(Event::Voice(VoicePhase::Listening));
    app.apply(Event::MicLevel(0.6));
    let shown = frame(&app, 100, 30);
    assert!(
        shown.last().unwrap().contains("listening"),
        "{}",
        shown.last().unwrap()
    );
    assert!(shown.join("\n").contains("ask Juma  ·  listening"));

    app.apply(Event::Voice(VoicePhase::Speaking));
    assert!(frame(&app, 100, 30).last().unwrap().contains("speaking"));
    app.apply(Event::Voice(VoicePhase::Off));
    assert!(!frame(&app, 100, 30).last().unwrap().contains("speaking"));
}

#[test]
fn a_new_skill_in_the_list_is_marked_and_announced() {
    let mut app = App::new("3.0.0");
    app.apply(Event::Cockpit(Cockpit {
        skills: vec!["shell_executor".into()],
        ..Cockpit::default()
    }));
    assert!(app.fresh.is_none(), "the first look is only a baseline");
    app.apply(Event::Cockpit(Cockpit {
        skills: vec!["shell_executor".into(), "rss".into()],
        ..Cockpit::default()
    }));
    assert_eq!(app.fresh.as_ref().map(|f| f.0.as_str()), Some("rss"));
    assert!(text(&app, 130, 36).contains("rss"));
}

#[test]
fn an_answer_of_the_wrong_kind_leaves_the_request_open_and_on_screen() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    let words = Request {
        id: "w1".into(),
        who: "a1b2c3d4 the researcher".into(),
        ask: Ask::Words {
            message: "which folder?".into(),
            options: vec![],
            free: true,
        },
        blocking: false,
        local: false,
    };
    app.apply(Event::Outstanding(vec![
        words,
        request("p1", "high", false),
    ]));

    type_text(&mut app, &mut mock, "/allow w1");
    press(&mut app, &mut mock, KeyCode::Enter);
    type_text(&mut app, &mut mock, "/answer p1 sure");
    press(&mut app, &mut mock, KeyCode::Enter);

    assert!(
        mock.decided.is_empty(),
        "a reply the core would refuse was sent: {:?}",
        mock.decided
    );
    assert!(app.requests.iter().any(|r| r.id == "w1") && app.requests.iter().any(|r| r.id == "p1"));
}

#[test]
fn a_request_the_core_refused_to_settle_comes_back_instead_of_hanging_the_turn() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    app.apply(Event::Outstanding(vec![request("ab12", "medium", true)]));
    press(&mut app, &mut mock, KeyCode::Char('y'));
    assert!(app.modal().is_none());

    app.apply(Event::Refused {
        id: "ab12".into(),
        why: "'ab12' could not be settled".into(),
    });
    app.apply(Event::Outstanding(vec![request("ab12", "medium", true)]));

    assert_eq!(app.modal().map(|r| r.id.as_str()), Some("ab12"));
    assert!(
        app.msgs
            .iter()
            .any(|m| matches!(m, Msg::Error(e) if e.contains("could not be settled")))
    );
}

#[test]
fn a_long_reply_scrolls_with_page_up_and_follows_again_with_escape() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    let reply: Vec<String> = (0..80).map(|n| format!("line number {n}")).collect();
    app.apply(Event::Say(reply.join("\n")));
    assert!(text(&app, 70, 28).contains("line number 79"));
    assert!(!text(&app, 70, 28).contains("line number 0 "));

    press(&mut app, &mut mock, KeyCode::PageUp);
    assert!(app.scroll > 0);
    assert!(!text(&app, 70, 28).contains("line number 79"));
    press(&mut app, &mut mock, KeyCode::Esc);
    assert_eq!(app.scroll, 0);
}

fn secret_request(id: &str) -> Request {
    Request {
        id: id.into(),
        who: "juma".into(),
        ask: Ask::Secret {
            target: "skills.telegram_bot.bot_token".into(),
            why: "so the bot can log in".into(),
        },
        blocking: true,
        local: true,
    }
}

#[test]
fn secret_modal_masks_input_and_never_renders_the_value() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    app.apply(Event::Ask(secret_request("s1")));

    let shown = text(&app, 100, 30);
    assert!(shown.contains("skills.telegram_bot.bot_token"), "{shown}");

    type_text(&mut app, &mut mock, "sk-TOPSECRET");
    let shown = text(&app, 100, 30);
    assert!(
        !shown.contains("sk-TOPSECRET") && !shown.contains("TOPSECRET"),
        "the typed secret was drawn:\n{shown}"
    );
    assert!(
        shown.contains("••••••••••••"),
        "no dots were drawn:\n{shown}"
    );
    assert_eq!(
        app.typing, "",
        "the secret went into the visible input line"
    );

    press(&mut app, &mut mock, KeyCode::Enter);
    assert_eq!(
        mock.decided,
        vec![("s1".to_string(), Answer::Secret("sk-TOPSECRET".into()))]
    );

    let after = text(&app, 100, 30);
    assert!(!after.contains("TOPSECRET"), "{after}");
    assert!(!format!("{:?}", mock.decided).contains("TOPSECRET"));
    assert!(app.modal().is_none());
}

#[test]
fn a_pasted_secret_goes_into_the_hidden_field_and_backing_out_stores_nothing() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    app.apply(Event::Ask(secret_request("s2")));

    app.paste("sk-PASTED-KEY");
    assert_eq!(app.typing, "", "a pasted secret landed in the visible line");
    assert!(!text(&app, 100, 30).contains("PASTED"));

    press(&mut app, &mut mock, KeyCode::Esc);
    assert_eq!(
        mock.decided,
        vec![("s2".to_string(), Answer::Secret(String::new()))]
    );
}

#[test]
fn a_secret_cannot_be_put_on_the_command_line() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();

    type_text(&mut app, &mut mock, "/secret set llm sk-ONTHELINE");
    press(&mut app, &mut mock, KeyCode::Enter);

    assert!(
        mock.lines.is_empty(),
        "the line was sent on: {:?}",
        mock.lines
    );
    assert!(!text(&app, 100, 30).contains("ONTHELINE"));
    press(&mut app, &mut mock, KeyCode::Up);
    assert!(
        !app.typing.contains("ONTHELINE"),
        "the secret came back out of the line history"
    );
}

#[test]
fn the_secret_command_without_a_value_goes_on_to_the_core() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();

    type_text(&mut app, &mut mock, "/secret set llm");
    press(&mut app, &mut mock, KeyCode::Enter);

    assert_eq!(
        mock.asked,
        vec![Effect::Core("/secret set llm".to_string())],
        "the command did not reach the core"
    );
}

fn names(app: &App) -> Vec<String> {
    app.suggestions()
        .map(|c| c.options.into_iter().map(|o| o.value).collect())
        .unwrap_or_default()
}

#[test]
fn typing_a_slash_shows_matching_commands_with_arguments() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    type_text(&mut app, &mut mock, "/att");
    assert_eq!(names(&app).first().map(String::as_str), Some("attach"));
    let shown = text(&app, 100, 30);
    assert!(shown.contains("/attach <agent>"), "{shown}");
    assert!(shown.contains("watch one agent live"), "{shown}");

    let narrow = text(&app, 40, 20);
    assert!(narrow.contains("/attach"), "{narrow}");
}

#[test]
fn tab_completes_the_selected_command() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    type_text(&mut app, &mut mock, "/");
    press(&mut app, &mut mock, KeyCode::Down);
    let second = names(&app)[1].clone();
    press(&mut app, &mut mock, KeyCode::Tab);
    assert!(
        app.typing.starts_with(&format!("/{second}")),
        "{}",
        app.typing
    );
    assert!(mock.lines.is_empty() && mock.asked.is_empty());
}

#[test]
fn tab_completes_an_agent_id_argument() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    app.apply(Event::Agents(vec![
        row("a1b2c3d4e5", "researcher", "running"),
        row("ff00ee11dd", "doer", "paused"),
    ]));
    type_text(&mut app, &mut mock, "/attach ");
    assert_eq!(names(&app), vec!["a1b2c3d4", "ff00ee11"]);
    assert!(text(&app, 100, 30).contains("researcher"));
    type_text(&mut app, &mut mock, "ff");
    assert_eq!(names(&app), vec!["ff00ee11"]);
    press(&mut app, &mut mock, KeyCode::Tab);
    assert_eq!(app.typing, "/attach ff00ee11 ");
    press(&mut app, &mut mock, KeyCode::Enter);
    assert_eq!(mock.asked, vec![Effect::Attach("ff00ee11dd".into())]);
}

#[test]
fn enter_on_part_of_a_command_completes_it_instead_of_running_it() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    type_text(&mut app, &mut mock, "/atta");
    press(&mut app, &mut mock, KeyCode::Enter);
    assert_eq!(app.typing, "/attach ");
    assert!(mock.lines.is_empty() && app.msgs.is_empty());
}

#[test]
fn esc_closes_the_suggestions_without_leaving_the_view() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    app.open(View::Status);
    type_text(&mut app, &mut mock, "/st");
    assert!(app.suggestions().is_some());
    press(&mut app, &mut mock, KeyCode::Esc);
    assert!(app.suggestions().is_none());
    assert_eq!(app.view, View::Status, "esc left the view");
    assert_eq!(app.typing, "/st");

    type_text(&mut app, &mut mock, "a");
    assert!(app.suggestions().is_some());
    press(&mut app, &mut mock, KeyCode::Esc);
    press(&mut app, &mut mock, KeyCode::Esc);
    assert_eq!(app.view, View::Main);
}

#[test]
fn up_and_down_walk_the_history_when_no_suggestions_are_shown() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    type_text(&mut app, &mut mock, "open the logs");
    press(&mut app, &mut mock, KeyCode::Enter);
    press(&mut app, &mut mock, KeyCode::Up);
    assert_eq!(app.typing, "open the logs");
}

#[test]
fn an_unknown_command_is_not_sent_to_the_agent_and_suggests_the_closest() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    command(&mut app, &mut mock, "/atach a1");
    assert!(
        mock.lines.is_empty() && mock.asked.is_empty(),
        "it went to the agent"
    );
    match app.msgs.last() {
        Some(Msg::Error(said)) => {
            assert!(said.contains("unknown command /atach"), "{said}");
            assert!(said.contains("did you mean /attach"), "{said}");
            assert!(said.contains("/help lists all"), "{said}");
        }
        other => panic!("not refused: {other:?}"),
    }
}

#[test]
fn a_command_missing_its_argument_shows_its_usage() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    for (line, usage, lists) in [
        ("/attach", "/attach <agent>", "/agents lists them"),
        ("/restore", "/restore <backup>", "/backups lists them"),
        ("/set", "/set <path> <value>", "/config lists the paths"),
    ] {
        command(&mut app, &mut mock, line);
        match app.msgs.last() {
            Some(Msg::Error(said)) => {
                assert!(said.contains(usage), "{said}");
                assert!(said.contains(lists), "{said}");
            }
            other => panic!("{line} was not refused: {other:?}"),
        }
    }
    assert!(mock.lines.is_empty() && mock.asked.is_empty());
}

#[test]
fn a_command_that_belongs_to_the_plain_terminal_says_so() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    command(&mut app, &mut mock, "/watch");
    assert!(matches!(app.msgs.last(), Some(Msg::Error(said)) if said.contains("plain terminal")));
    assert!(mock.lines.is_empty());
}

#[test]
fn slash_help_with_a_command_explains_that_command() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    command(&mut app, &mut mock, "/help attach");
    assert_eq!(app.view, View::Report);
    let shown = text(&app, 100, 30);
    assert!(
        shown.contains("/attach <agent>") && shown.contains("/agents lists them"),
        "{shown}"
    );
}

#[test]
fn every_tui_command_is_also_handled_by_the_cli_or_marked_tui_only() {
    for command in commands::COMMANDS {
        let in_cockpit = command.scope.covers(Surface::Cockpit);
        let in_console = command.scope.covers(Surface::Console);
        assert!(in_cockpit || in_console, "/{} is nowhere", command.name);
        if in_cockpit && !in_console {
            assert_eq!(
                command.scope,
                Scope::CockpitOnly,
                "/{} is cockpit-only without saying so",
                command.name
            );
            assert!(
                commands::elsewhere(command, Surface::Console).contains("cockpit"),
                "the terminal does not explain /{}",
                command.name
            );
        }
    }
}

#[test]
fn secret_modal_and_palette_still_work_with_suggestions() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    type_text(&mut app, &mut mock, "/se");
    assert!(app.suggestions().is_some());

    app.key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL));
    assert!(app.suggestions().is_none());
    press(&mut app, &mut mock, KeyCode::Esc);
    assert!(app.suggestions().is_some());

    app.apply(Event::Ask(Request {
        id: "s1".into(),
        who: "juma".into(),
        ask: Ask::Secret {
            target: "llm".into(),
            why: String::new(),
        },
        blocking: true,
        local: true,
    }));
    assert!(app.suggestions().is_none());
    let before = app.typing.clone();
    type_text(&mut app, &mut mock, "/sk-abc");
    assert_eq!(app.typing, before, "a secret was typed into the line");
    let shown = text(&app, 100, 30);
    assert!(shown.contains("never shown in the chat"), "{shown}");
    assert!(!shown.contains("sk-abc"));
    press(&mut app, &mut mock, KeyCode::Enter);
    assert!(matches!(
        mock.decided.last(),
        Some((id, Answer::Secret(v))) if id == "s1" && v == "/sk-abc"
    ));
}

#[test]
fn activity_shows_wall_clock_time_and_the_failure_reason() {
    let mut app = App::new("3.0.0");
    app.apply(Event::Activity(ActivityLine {
        time: "14:03:07".into(),
        who: "orchestrator".into(),
        id: "5e25".into(),
        text: "task failed (0.7 s): the model did not answer: connection refused".into(),
        detail: "the model did not answer: connection refused (os error 111) while \
                 reaching http://localhost:1234/v1"
            .into(),
        tone: Tone::Failed,
    }));
    app.open(View::Activity);
    let shown = text(&app, 120, 30);
    assert!(shown.contains("14:03:07"), "{shown}");
    assert!(
        shown.contains("orchestrator: task failed (0.7 s)"),
        "{shown}"
    );
    assert!(shown.contains("connection refused"), "{shown}");
    assert!(shown.contains("5e25"), "{shown}");
    assert!(
        shown.contains("reaching http://localhost:1234/v1"),
        "{shown}"
    );
    assert!(
        !shown.contains("s 5e25 orchestrator"),
        "the old seconds column is back"
    );
}

#[test]
fn the_activity_view_selects_older_lines_with_the_arrow_keys() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    for n in 0..3 {
        app.apply(Event::Activity(ActivityLine {
            time: format!("10:00:0{n}"),
            text: format!("step {n}"),
            detail: format!("the whole of step {n}"),
            ..ActivityLine::default()
        }));
    }
    app.open(View::Activity);
    assert!(text(&app, 100, 30).contains("the whole of step 2"));
    press(&mut app, &mut mock, KeyCode::Up);
    assert!(text(&app, 100, 30).contains("the whole of step 1"));
    press(&mut app, &mut mock, KeyCode::Down);
    assert!(text(&app, 100, 30).contains("the whole of step 2"));
}

#[test]
fn a_newer_release_is_offered_and_installing_it_waits_for_a_yes() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    command(&mut app, &mut mock, "/update");
    assert_eq!(mock.asked, vec![Effect::UpdateCheck { ask: true }]);
    app.apply(Event::UpdateAvailable {
        version: "3.1.0".into(),
        text: "Update JumaBek 3.0.0 to 3.1.0 now?".into(),
    });
    assert!(app.confirm.is_some());
    press(&mut app, &mut mock, KeyCode::Char('n'));
    assert_eq!(mock.asked.len(), 1, "it updated without a yes");

    app.apply(Event::UpdateAvailable {
        version: "3.1.0".into(),
        text: "Update JumaBek 3.0.0 to 3.1.0 now?".into(),
    });
    press(&mut app, &mut mock, KeyCode::Char('y'));
    assert_eq!(mock.asked.last(), Some(&Effect::Update));
}

#[test]
fn tab_pressed_again_cycles_through_the_values() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    app.apply(Event::Agents(vec![
        row("a1b2c3d4e5", "researcher", "running"),
        row("ff00ee11dd", "doer", "paused"),
    ]));
    type_text(&mut app, &mut mock, "/attach ");
    press(&mut app, &mut mock, KeyCode::Tab);
    assert_eq!(app.typing, "/attach a1b2c3d4 ");
    press(&mut app, &mut mock, KeyCode::Tab);
    assert_eq!(app.typing, "/attach ff00ee11 ");
    press(&mut app, &mut mock, KeyCode::Tab);
    assert_eq!(app.typing, "/attach a1b2c3d4 ");
}

fn scope_row(id: &str, name: &str, depth: usize, also: Option<&str>) -> KbScopeRow {
    KbScopeRow {
        id: id.into(),
        name: name.into(),
        path: format!("learning.{name}"),
        description: format!("about {name}"),
        depth,
        own: 2,
        inherited: 1,
        also: also.map(str::to_string),
        attached: false,
    }
}

fn some_scopes() -> Vec<KbScopeRow> {
    vec![
        scope_row("s_a", "learning", 0, None),
        scope_row("s_b", "rust", 1, None),
        scope_row("s_c", "tools", 0, None),
        scope_row("s_b", "rust", 1, Some("learning.rust")),
    ]
}

fn some_entries() -> Vec<KbEntryRow> {
    vec![
        KbEntryRow {
            id: "e_1".into(),
            title: "ownership drills".into(),
            kind: "method".into(),
            provenance: "user".into(),
            from: String::new(),
            due: false,
        },
        KbEntryRow {
            id: "e_2".into(),
            title: "spaced repetition".into(),
            kind: "method".into(),
            provenance: "agent-web".into(),
            from: "learning".into(),
            due: true,
        },
    ]
}

#[test]
fn f7_opens_the_knowledge_view_and_asks_for_the_scopes() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    press(&mut app, &mut mock, KeyCode::F(7));
    assert_eq!(app.view, View::Kb);
    assert_eq!(mock.asked, vec![Effect::KbScopes]);
    press(&mut app, &mut mock, KeyCode::F(7));
    assert_eq!(app.view, View::Main);
}

#[test]
fn the_knowledge_view_draws_the_tree_and_the_entries_of_the_selected_scope() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    press(&mut app, &mut mock, KeyCode::F(7));
    app.apply(Event::KbScopes(some_scopes()));
    app.apply(Event::KbEntries {
        scope: "s_a".into(),
        rows: some_entries(),
    });
    for (w, h) in [(120, 30), (70, 30)] {
        let shown = text(&app, w, h);
        assert!(
            shown.contains("learning") && shown.contains("tools"),
            "{shown}"
        );
        assert!(shown.contains("ownership drills"), "{shown}");
        assert!(shown.contains("review due"), "{shown}");
    }
    assert!(text(&app, 120, 30).contains("also, see above"));
}

#[test]
fn arrow_keys_move_the_scope_and_ask_for_its_entries() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    press(&mut app, &mut mock, KeyCode::F(7));
    app.apply(Event::KbScopes(some_scopes()));
    press(&mut app, &mut mock, KeyCode::Down);
    assert_eq!(mock.asked.last(), Some(&Effect::KbEntries("s_b".into())));
    press(&mut app, &mut mock, KeyCode::Up);
    press(&mut app, &mut mock, KeyCode::Up);
    assert_eq!(app.kb.sel, 0);
    assert_eq!(mock.asked.last(), Some(&Effect::KbEntries("s_a".into())));
    press(&mut app, &mut mock, KeyCode::Enter);
    assert_eq!(mock.asked.last(), Some(&Effect::KbEntries("s_a".into())));
}

#[test]
fn entries_that_arrive_for_another_scope_are_dropped() {
    let mut app = App::new("3.0.0");
    app.apply(Event::KbScopes(some_scopes()));
    app.apply(Event::KbEntries {
        scope: "s_c".into(),
        rows: some_entries(),
    });
    assert!(app.kb.entries.is_empty());
}

#[test]
fn an_empty_knowledge_base_draws_a_hint_and_keys_do_nothing() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    press(&mut app, &mut mock, KeyCode::F(7));
    app.apply(Event::KbScopes(vec![]));
    let before = mock.asked.len();
    press(&mut app, &mut mock, KeyCode::Down);
    press(&mut app, &mut mock, KeyCode::Enter);
    assert_eq!(mock.asked.len(), before);
    assert!(text(&app, 100, 20).contains("no scopes yet"));
}

#[test]
fn opening_an_unknown_scope_says_so_and_selects_nothing() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    command(&mut app, &mut mock, "/kbview nowhere");
    assert_eq!(app.view, View::Kb);
    assert_eq!(mock.asked.last(), Some(&Effect::KbScopes));
    app.apply(Event::KbScopes(some_scopes()));
    assert!(app.kb.problem.as_deref().unwrap_or("").contains("nowhere"));
    assert!(text(&app, 120, 20).contains("no scope 'nowhere'"));
}

#[test]
fn kb_open_with_a_known_scope_selects_it() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    command(&mut app, &mut mock, "/kb open learning.rust");
    app.apply(Event::KbScopes(some_scopes()));
    assert_eq!(app.kb.current().map(|r| r.id.as_str()), Some("s_b"));
    assert!(app.kb.problem.is_none());
}

#[test]
fn a_problem_from_the_agent_is_shown_and_clears_the_entries() {
    let mut app = App::new("3.0.0");
    app.apply(Event::KbScopes(some_scopes()));
    app.apply(Event::KbEntries {
        scope: "s_a".into(),
        rows: some_entries(),
    });
    app.apply(Event::KbProblem("the files could not be read".into()));
    assert!(app.kb.entries.is_empty());
    assert!(app.kb.problem.is_some());
}

#[test]
fn the_terminal_says_kbview_belongs_to_the_cockpit() {
    let said = commands::elsewhere(commands::find("kbview").unwrap(), Surface::Console);
    assert!(said.contains("cockpit"), "{said}");
}

#[test]
fn kb_match_and_open_complete_after_kb() {
    let found = commands::complete("/kb ma", &commands::Hints::default(), Surface::Cockpit);
    assert!(found.is_some());
    let found = commands::complete("/kb op", &commands::Hints::default(), Surface::Cockpit);
    assert!(found.is_some());
}

fn press_with(app: &mut App, mock: &mut MockAgent, code: KeyCode, mods: KeyModifiers) {
    let effects = app.key(KeyEvent::new(code, mods));
    mock.run(app, effects);
}

#[test]
fn a_pasted_multiline_text_becomes_one_draft() {
    let mut app = App::new("3.0.0");
    let mock = MockAgent::default();
    app.paste("a\nb\r\nc");
    assert_eq!(app.typing, "a\nb\nc");
    assert!(mock.lines.is_empty() && mock.asked.is_empty());
}

#[test]
fn a_pasted_text_with_old_mac_line_breaks_is_split_into_lines() {
    let mut app = App::new("3.0.0");
    app.paste("a\rb");
    assert_eq!(app.typing, "a\nb");
}

#[test]
fn shift_enter_inserts_a_newline_and_sends_nothing() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    type_text(&mut app, &mut mock, "ab");
    press_with(&mut app, &mut mock, KeyCode::Enter, KeyModifiers::SHIFT);
    assert_eq!(app.typing, "ab\n");
    assert!(mock.lines.is_empty());
}

#[test]
fn alt_enter_inserts_a_newline() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    type_text(&mut app, &mut mock, "ab");
    press_with(&mut app, &mut mock, KeyCode::Enter, KeyModifiers::ALT);
    assert_eq!(app.typing, "ab\n");
}

#[test]
fn ctrl_j_inserts_a_newline() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    type_text(&mut app, &mut mock, "ab");
    press_with(
        &mut app,
        &mut mock,
        KeyCode::Char('j'),
        KeyModifiers::CONTROL,
    );
    assert_eq!(app.typing, "ab\n");
}

#[test]
fn enter_sends_the_whole_multiline_draft_with_its_newlines() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    app.paste("first\nsecond");
    press(&mut app, &mut mock, KeyCode::Enter);
    assert_eq!(mock.lines, vec!["first\nsecond".to_string()]);
    assert!(app.typing.is_empty());
}

#[test]
fn a_multiline_draft_shows_on_several_rows() {
    let mut app = App::new("3.0.0");
    app.paste("zebra\nyak\nxerus");
    let rows = frame(&app, 100, 30);
    let at = |word: &str| rows.iter().position(|r| r.contains(word));
    let (one, two, three) = (at("zebra"), at("yak"), at("xerus"));
    assert!(one.is_some() && two == one.map(|i| i + 1) && three == two.map(|i| i + 1));
}

#[test]
fn up_in_a_multiline_draft_moves_the_cursor_to_the_line_above() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    app.paste("abc\nde");
    assert_eq!(app.cursor_line_col(), (1, 2));
    press(&mut app, &mut mock, KeyCode::Up);
    assert_eq!(app.cursor_line_col(), (0, 2));
}
