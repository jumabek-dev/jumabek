use juma_tui::app::{App, Effect, Event, HISTORY_PAGE, Msg, PastKind, PastPage, PastRow};
use juma_tui::{theme, view};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{Terminal, backend::TestBackend};

const W: u16 = 120;
const H: u16 = 14;

fn replies(from: i64, count: usize) -> Vec<PastRow> {
    (from..from + count as i64)
        .map(|id| PastRow {
            id,
            kind: PastKind::Reply,
            text: format!("reply number {id}"),
        })
        .collect()
}

fn page(from: i64, count: usize, has_more: bool) -> Event {
    Event::Past(PastPage {
        rows: replies(from, count),
        has_more,
    })
}

fn frame(app: &App) -> Vec<String> {
    let th = theme::DARK;
    let mut t = Terminal::new(TestBackend::new(W, H)).unwrap();
    t.draw(|f| view::draw(f, app, &th)).unwrap();
    let buf = t.backend().buffer();
    (0..H)
        .map(|y| {
            (0..W)
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect::<String>()
        })
        .collect()
}

fn page_up(app: &mut App) -> Vec<Effect> {
    app.key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE))
}

fn scroll_to_the_top(app: &mut App) -> Vec<Effect> {
    for _ in 0..60 {
        frame(app);
        let effects = page_up(app);
        if !effects.is_empty() {
            return effects;
        }
    }
    vec![]
}

fn opened_with(first: i64, count: usize, has_more: bool) -> App {
    let mut app = App::new("test");
    app.apply(page(first, count, has_more));
    frame(&app);
    app
}

fn row_of(app: &App, needle: &str) -> Option<(usize, String)> {
    frame(app)
        .into_iter()
        .enumerate()
        .find(|(_, line)| line.contains(needle))
}

#[test]
fn scrolling_to_the_top_asks_for_replies_older_than_the_oldest_loaded() {
    let mut app = opened_with(100, HISTORY_PAGE, true);

    let effects = scroll_to_the_top(&mut app);

    assert_eq!(effects, vec![Effect::MorePast(100)]);
}

#[test]
fn scrolling_again_while_a_request_is_pending_asks_for_nothing() {
    let mut app = opened_with(100, HISTORY_PAGE, true);
    scroll_to_the_top(&mut app);

    let again = scroll_to_the_top(&mut app);

    assert!(again.is_empty());
}

#[test]
fn the_answer_to_a_request_lets_the_next_scroll_to_the_top_ask_again() {
    let mut app = opened_with(100, HISTORY_PAGE, true);
    scroll_to_the_top(&mut app);
    app.apply(page(80, HISTORY_PAGE, true));

    let effects = scroll_to_the_top(&mut app);

    assert_eq!(effects, vec![Effect::MorePast(80)]);
}

#[test]
fn applying_a_page_and_drawing_never_starts_a_request() {
    let mut app = App::new("test");

    let effects = app.apply(page(100, HISTORY_PAGE, true));
    frame(&app);
    app.tick();

    assert!(effects.is_empty());
}

#[test]
fn a_short_page_stops_further_requests() {
    let mut app = opened_with(100, HISTORY_PAGE, true);
    scroll_to_the_top(&mut app);
    app.apply(page(90, 5, true));

    let effects = scroll_to_the_top(&mut app);

    assert!(effects.is_empty());
}

#[test]
fn a_short_page_shows_the_start_of_history_marker() {
    let mut app = opened_with(100, HISTORY_PAGE, true);
    scroll_to_the_top(&mut app);
    app.apply(page(90, 5, false));
    scroll_to_the_top(&mut app);

    assert!(row_of(&app, "start of history").is_some());
}

#[test]
fn an_empty_page_stops_further_requests_and_shows_the_marker() {
    let mut app = opened_with(100, HISTORY_PAGE, true);
    scroll_to_the_top(&mut app);
    app.apply(Event::Past(PastPage {
        rows: vec![],
        has_more: true,
    }));

    let effects = scroll_to_the_top(&mut app);

    assert!(effects.is_empty());
    assert_eq!(app.msgs.first(), Some(&Msg::Edge));
}

#[test]
fn after_a_failed_request_the_next_scroll_to_the_top_asks_again() {
    let mut app = opened_with(100, HISTORY_PAGE, true);
    scroll_to_the_top(&mut app);
    app.apply(Event::PastFailed);

    let effects = scroll_to_the_top(&mut app);

    assert_eq!(effects, vec![Effect::MorePast(100)]);
}

#[test]
fn a_failed_request_does_not_show_the_start_of_history_marker() {
    let mut app = opened_with(100, HISTORY_PAGE, true);
    scroll_to_the_top(&mut app);
    app.apply(Event::PastFailed);

    assert_ne!(app.msgs.first(), Some(&Msg::Edge));
}

#[test]
fn a_history_that_fits_the_first_page_never_asks_for_more() {
    let mut app = opened_with(100, 3, false);

    let effects = scroll_to_the_top(&mut app);

    assert!(effects.is_empty());
}

#[test]
fn a_full_page_flagged_as_last_does_not_ask_for_more() {
    let mut app = opened_with(100, HISTORY_PAGE, false);

    let effects = scroll_to_the_top(&mut app);

    assert!(effects.is_empty());
}

#[test]
fn the_line_being_read_stays_in_place_when_older_replies_are_added_above() {
    let mut app = opened_with(100, HISTORY_PAGE, true);
    scroll_to_the_top(&mut app);
    let (row, text) = row_of(&app, "reply number").expect("a reply is visible");
    let label: String = text
        .split("reply number")
        .nth(1)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .to_string();
    let needle = format!("reply number {label}");

    app.apply(page(80, HISTORY_PAGE, true));
    let after = frame(&app);

    assert!(after[row].contains(&needle), "{after:#?}");
}

#[test]
fn after_older_replies_arrive_the_view_is_no_longer_at_the_top() {
    let mut app = opened_with(100, HISTORY_PAGE, true);
    scroll_to_the_top(&mut app);

    app.apply(page(80, HISTORY_PAGE, true));
    frame(&app);

    assert!(app.scroll < app.scroll_max.get());
}

#[test]
fn a_live_message_between_pages_is_neither_repeated_nor_lost() {
    let mut app = opened_with(100, HISTORY_PAGE, true);
    app.apply(Event::Say("live words".to_string()));
    let effects = scroll_to_the_top(&mut app);
    app.apply(page(80, HISTORY_PAGE, true));

    let live = app
        .msgs
        .iter()
        .filter(|m| **m == Msg::Juma("live words".to_string()))
        .count();
    let numbered = app
        .msgs
        .iter()
        .filter(|m| matches!(m, Msg::Juma(t) if t.starts_with("reply number")))
        .count();
    assert_eq!(effects, vec![Effect::MorePast(100)]);
    assert_eq!(live, 1);
    assert_eq!(numbered, 2 * HISTORY_PAGE);
}

#[test]
fn skill_calls_in_a_page_are_shown_without_counting_toward_the_page() {
    let mut app = App::new("test");
    let mut rows = replies(100, HISTORY_PAGE - 1);
    rows.push(PastRow {
        id: 200,
        kind: PastKind::Call,
        text: "shell · run".to_string(),
    });
    app.apply(Event::Past(PastPage {
        rows,
        has_more: true,
    }));
    frame(&app);

    let effects = scroll_to_the_top(&mut app);

    assert!(effects.is_empty());
    assert!(app.msgs.contains(&Msg::Info("shell · run".to_string())));
}
