//! The cockpit driven the way the program drives it, with no terminal and no
//! agent: events in, keys in, effects out, and a mock standing in for the agent.

use juma_tui::app::{Answer, App, Ask, Cockpit, Effect, Event, Msg, UsageView, View, VoicePhase};
use juma_tui::app::{Request, RoleLine};
use juma_tui::{theme, view};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{Terminal, backend::TestBackend};

/// What the agent would have been told.
#[derive(Default)]
struct MockAgent {
    decided: Vec<(String, Answer)>,
    lines: Vec<String>,
    modes: Vec<Option<String>>,
    interrupts: usize,
    quits: usize,
}

impl MockAgent {
    /// Carries out effects the way the real program does.
    fn run(&mut self, app: &mut App, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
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

    // The core lists a request only the user may settle.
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

    // The next poll still lists it for a moment: it must not come back.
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
    let names: Vec<&str> = app.filtered().iter().map(|c| c.0).collect();
    for need in [
        "mode", "voice", "allow", "deny", "answer", "waiting", "quit",
    ] {
        assert!(names.contains(&need), "{need} is missing from the palette");
    }
    for later in ["level", "doctor", "skills", "memory", "backups", "mic"] {
        assert!(
            !names.contains(&later),
            "{later} is listed but not implemented yet"
        );
    }
}

#[test]
fn a_palette_command_that_needs_an_argument_leaves_the_cursor_ready_for_it() {
    let mut app = App::new("3.0.0");
    let mut mock = MockAgent::default();
    app.key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL));
    type_text(&mut app, &mut mock, "mode");
    press(&mut app, &mut mock, KeyCode::Enter);
    assert_eq!(app.typing, "/mode ");
    assert!(app.palette.is_none());
}

#[test]
fn allow_with_an_id_settles_a_request_that_is_not_on_screen() {
    // A request others may settle stays off the screen, but /allow <id> still settles it.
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

    // /allow on a question in words, /answer on a permission: nothing is sent.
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

    // The core said no (for whatever reason) and the request is still open there.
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
