use juma_tui::app::{
    AgentRow, App, Ask, Event, FeedKind, FeedLine, KbEntryRow, KbScopeRow, Request, SessionRow,
    View,
};
use juma_tui::{theme, view};
use ratatui::{Terminal, backend::TestBackend};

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

fn demo_after(ticks: u32) -> App {
    let mut app = App::demo("3.0.0");
    for _ in 0..ticks {
        app.tick();
    }
    app
}

fn permission(id: &str) -> Request {
    Request {
        id: id.into(),
        who: "a1b2c3d4 the researcher".into(),
        ask: Ask::Permission {
            action: "run npm install".into(),
            detail: "in the project folder".into(),
            risk: "medium".into(),
        },
        blocking: true,
        local: false,
    }
}

#[test]
fn tiers() {
    assert_eq!(view::plan(130, 36).tier(), "wide");
    assert_eq!(view::plan(100, 30).tier(), "medium");
    assert_eq!(view::plan(70, 28).tier(), "narrow");
    assert!(view::plan(20, 5).tiny);
    assert!(
        !view::plan(130, 14).activity,
        "short window drops the activity panel"
    );
}

#[test]
fn hidden_panel_changes_are_counted_until_opened() {
    let mut app = App::demo("3.0.0");
    let pl = view::plan(70, 28);
    for _ in 0..400 {
        app.tick();
        if app.modal().is_some() {
            app.answer(true);
        }
        app.sync(pl.tree, pl.activity);
    }
    assert!(app.unread_tree() && app.unread_log() > 0);
    app.open(View::Tree);
    app.sync(false, false);
    assert!(!app.unread_tree());
    app.open(View::Tree);
    assert_eq!(app.view, View::Main);
}

#[test]
fn every_size_draws_without_panic() {
    let th = theme::DARK;
    for w in (10..=140).step_by(7) {
        for h in (4..=40).step_by(5) {
            for v in [
                View::Main,
                View::Tree,
                View::Activity,
                View::Status,
                View::Help,
            ] {
                let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
                let mut app = demo_after(300);
                app.view = v;
                t.draw(|f| view::draw(f, &app, &th)).unwrap();
            }
        }
    }
}

fn busy_app() -> App {
    let mut app = App::new("3.0.0");
    let rows: Vec<AgentRow> = (0..14)
        .map(|i| AgentRow {
            id: format!("{i:02}abcdef1234567890"),
            depth: (i % 4) as u32,
            kind: if i == 0 { "main" } else { "sub" }.into(),
            role: "a-researcher-with-a-very-long-role-name".into(),
            state: ["running", "paused", "awaiting_permission", "finished"][i % 4].into(),
            doing: "reading the documentation of something with a long name ".repeat(3),
            secs: (i * 700) as i64,
            awaiting_user: i == 2,
        })
        .collect();
    let attach = rows[1].id.clone();
    app.apply(Event::Agents(rows));
    app.attached = Some(attach.clone());
    for kind in [
        FeedKind::Llm,
        FeedKind::Action,
        FeedKind::Result,
        FeedKind::Status,
        FeedKind::Inbound,
    ] {
        for n in 0..8 {
            app.apply(Event::AgentLine {
                agent: attach.clone(),
                line: FeedLine {
                    kind,
                    text: format!("step {n} ") + &"long words and more words ".repeat(40),
                },
            });
        }
    }
    app.apply(Event::Sessions(
        (0..30)
            .map(|i| SessionRow {
                id: i,
                title: "a title that is rather long for a narrow list ".repeat(2),
                started: "2026-12-01T10:00:00Z".into(),
                ended: i % 2 == 0,
                summary: "what is written down about it ".repeat(12),
            })
            .collect(),
    ));
    app.apply(Event::KbScopes(
        (0..30)
            .map(|i| KbScopeRow {
                id: format!("s_{i}"),
                name: "a scope with a rather long name ".repeat(3),
                path: "learning.rust".into(),
                description: "what it is about ".repeat(10),
                depth: i % 12,
                also: (i % 4 == 0).then(|| "somewhere.else".to_string()),
                attached: i % 3 == 0,
                ..KbScopeRow::default()
            })
            .collect(),
    ));
    app.apply(Event::KbEntries {
        scope: "s_0".into(),
        rows: (0..30)
            .map(|i| KbEntryRow {
                id: format!("e_{i}"),
                title: "an entry title that is long ".repeat(5),
                kind: "method".into(),
                provenance: "agent-web".into(),
                from: "some.parent.scope".into(),
                due: i % 2 == 0,
            })
            .collect(),
    });
    app.apply(Event::Report {
        title: "doctor".into(),
        lines: (0..80)
            .map(|i| format!("ok   check {i} {}", "detail ".repeat(30)))
            .collect(),
    });
    app
}

#[test]
fn every_new_view_draws_at_every_size_without_panic() {
    let th = theme::DARK;
    for w in (10..=140).step_by(7) {
        for h in (4..=40).step_by(5) {
            for v in [
                View::Agents,
                View::Sessions,
                View::Kb,
                View::Report,
                View::Help,
            ] {
                let mut app = busy_app();
                app.view = v;
                let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
                t.draw(|f| view::draw(f, &app, &th)).unwrap();
                app.attached = None;
                app.sessions.detail = Some((3, "line\n".repeat(80)));
                app.sessions.editing = Some(3);
                t.draw(|f| view::draw(f, &app, &th)).unwrap();
            }
        }
    }
}

#[test]
fn the_new_views_show_what_their_tier_promises() {
    let mut app = busy_app();
    app.view = View::Agents;

    let wide = text(&app, 130, 36);
    assert!(wide.contains("agents") && wide.contains("step 6"), "{wide}");
    assert!(wide.contains("awaiting user"), "{wide}");

    let narrow = text(&app, 70, 28);
    assert!(narrow.contains("step 7") && narrow.contains("esc detaches"));

    assert!(text(&app, 100, 16).contains("more words"));
    assert!(!text(&app, 30, 8).is_empty());

    app.attached = None;
    let list = text(&app, 70, 28);
    assert!(
        list.contains("14 on record") || list.contains("on record"),
        "{list}"
    );

    app.view = View::Sessions;
    let sessions = text(&app, 100, 30);
    assert!(sessions.contains("a title that is rather"), "{sessions}");
}

#[test]
fn a_confirmation_is_on_screen_at_every_tier_that_can_hold_it() {
    let mut app = App::new("3.0.0");
    app.apply(Event::Agents(vec![AgentRow {
        id: "ab12cd34".into(),
        role: "researcher".into(),
        state: "running".into(),
        kind: "sub".into(),
        ..AgentRow::default()
    }]));
    app.key(ratatui::crossterm::event::KeyEvent::new(
        ratatui::crossterm::event::KeyCode::F(5),
        ratatui::crossterm::event::KeyModifiers::NONE,
    ));
    app.key(ratatui::crossterm::event::KeyEvent::new(
        ratatui::crossterm::event::KeyCode::Char('x'),
        ratatui::crossterm::event::KeyModifiers::CONTROL,
    ));
    assert!(app.confirm.is_some());
    for (w, h) in [(130, 36), (100, 30), (70, 28), (50, 24), (100, 16), (30, 8)] {
        let shown = text(&app, w, h);
        assert!(shown.contains("are you sure?"), "no question at {w}x{h}");
    }
}

#[test]
fn every_size_draws_with_a_question_and_long_text() {
    let th = theme::DARK;
    for w in (10..=140).step_by(7) {
        for h in (4..=40).step_by(5) {
            let mut app = App::new("3.0.0");
            let mut ask = permission("ab12");
            ask.ask = Ask::Permission {
                action: "x ".repeat(300),
                detail: "line\n".repeat(60),
                risk: "high".into(),
            };
            app.apply(Event::Outstanding(vec![ask, permission("cd34")]));
            app.apply(Event::Say("word ".repeat(400)));
            let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
            t.draw(|f| view::draw(f, &app, &th)).unwrap();
        }
    }
}

#[test]
fn a_pending_question_always_renders_when_the_window_is_big_enough() {
    for (w, h) in [(130, 36), (100, 30), (70, 28), (50, 24), (100, 16), (30, 8)] {
        let mut app = App::new("3.0.0");
        app.apply(Event::Outstanding(vec![permission("ab12")]));
        let shown = text(&app, w, h);
        assert!(
            shown.contains("permission"),
            "no question at {w}x{h}:\n{shown}"
        );
    }
}

#[test]
fn a_question_pulls_you_back_from_another_view() {
    let mut app = App::new("3.0.0");
    app.open(View::Tree);
    app.apply(Event::Outstanding(vec![permission("ab12")]));
    assert_eq!(app.view, View::Main);
}

#[test]
fn each_size_shows_what_its_tier_promises() {
    let app = demo_after(300);

    let wide = text(&app, 130, 36);
    for want in [
        "conversation",
        "skill tree",
        "activity",
        "demo data",
        "v3.0.0",
    ] {
        assert!(wide.contains(want), "wide lacks {want}");
    }

    let medium = text(&app, 100, 30);
    assert!(medium.contains("conversation") && medium.contains("skill tree"));
    assert!(
        !medium.contains("activity  ") || medium.contains("F3 activity"),
        "medium shows activity panel"
    );

    let narrow = text(&app, 70, 28);
    assert!(narrow.contains("conversation") && !narrow.contains("skill tree"));

    let compact = text(&app, 100, 16);
    assert!(
        !compact.contains("ask Juma"),
        "compact keeps the boxed input"
    );

    assert!(text(&App::new("3.0.0"), 30, 8).contains("conversation"));
    assert!(text(&app, 30, 7).contains("terminal too small (need 30x8)"));
    assert!(view::plan(29, 20).tiny && view::plan(30, 7).tiny && !view::plan(30, 8).tiny);
}

#[test]
fn every_hidden_panel_has_its_key_in_the_footer() {
    let app = demo_after(300);
    let narrow = frame(&app, 70, 28);
    let footer = narrow.last().unwrap();
    for key in ["F2 tree", "F3 activity", "F4 status"] {
        assert!(footer.contains(key), "{key} missing from footer: {footer}");
    }
    let wide = frame(&app, 130, 36);
    let footer = wide.last().unwrap();
    assert!(
        !footer.contains("F2 tree")
            && !footer.contains("F3 activity")
            && !footer.contains("F4 status"),
        "{footer}"
    );
}
