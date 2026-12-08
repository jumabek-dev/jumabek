use juma_tui::app::{App, Ask, Event, Request, View};
use juma_tui::{theme, view};
use ratatui::{Terminal, backend::TestBackend};

/// The whole frame as text, one line per row.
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
    app.open(View::Tree); // toggles back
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
