use crate::app::{App, Effect};
use crate::theme::Theme;
use crate::view;
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    Event as Raw, KeyCode, KeyEventKind, KeyModifiers, KeyboardEnhancementFlags,
    PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
    supports_keyboard_enhancement,
};
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Once, RwLock};
use std::time::{Duration, Instant};

pub type Term = Terminal<CrosstermBackend<io::Stdout>>;

pub use ratatui::crossterm::event::Event as RawEvent;

pub const TICK: Duration = Duration::from_millis(80);

fn mouse_wanted() -> bool {
    std::env::var_os("JUMA_NO_MOUSE").is_none()
}

pub fn enter() -> io::Result<Term> {
    install_panic_hook();
    let started = (|| {
        enable_raw_mode()?;
        let mut out = io::stdout();
        execute!(out, EnterAlternateScreen, EnableBracketedPaste)?;
        if mouse_wanted() {
            execute!(out, EnableMouseCapture)?;
        }
        if supports_keyboard_enhancement().unwrap_or(false)
            && execute!(
                out,
                PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
            )
            .is_ok()
        {
            ENHANCED.store(true, Ordering::SeqCst);
        }
        Terminal::new(CrosstermBackend::new(out))
    })();
    if started.is_err() {
        restore();
    }
    started
}

static ENHANCED: AtomicBool = AtomicBool::new(false);

pub fn restore() {
    let _ = disable_raw_mode();
    let mut out = io::stdout();
    if ENHANCED.swap(false, Ordering::SeqCst) {
        let _ = execute!(out, PopKeyboardEnhancementFlags);
    }
    let _ = execute!(
        out,
        DisableMouseCapture,
        DisableBracketedPaste,
        LeaveAlternateScreen
    );
}

pub fn burst_newline(ev: Raw, more_pending: bool) -> Raw {
    match ev {
        Raw::Key(mut k)
            if more_pending
                && k.code == KeyCode::Enter
                && k.kind != KeyEventKind::Release
                && k.modifiers.is_empty() =>
        {
            k.modifiers = KeyModifiers::SHIFT;
            Raw::Key(k)
        }
        other => other,
    }
}

pub type PanicSink = Arc<dyn Fn(String) + Send + Sync>;

static BACKGROUND: RwLock<Option<PanicSink>> = RwLock::new(None);

pub fn on_background_panic(sink: PanicSink) {
    if let Ok(mut slot) = BACKGROUND.write() {
        *slot = Some(sink);
    }
}

pub fn clear_background_panic() {
    if let Ok(mut slot) = BACKGROUND.write() {
        *slot = None;
    }
}

fn route_panic(
    is_main: bool,
    sink: Option<PanicSink>,
    message: &str,
    restore: impl FnOnce(),
) -> bool {
    if is_main {
        restore();
        return true;
    }
    match sink {
        Some(sink) => {
            sink(message.to_string());
            false
        }
        None => true,
    }
}

pub fn install_panic_hook() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let thread = std::thread::current();
            let message = format!(
                "panic in {}: {}",
                thread.name().unwrap_or("a background thread"),
                info
            );
            let sink = BACKGROUND.read().ok().and_then(|slot| slot.clone());
            if route_panic(thread.name() == Some("main"), sink, &message, restore) {
                previous(info);
            }
        }));
    });
}

pub fn spawn_reader(
    stop: Arc<AtomicBool>,
    mut send: impl FnMut(Raw) -> bool + Send + 'static,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            match event::poll(Duration::from_millis(50)) {
                Ok(true) => match event::read() {
                    Ok(ev) => {
                        let more = event::poll(Duration::ZERO).unwrap_or(false);
                        if !send(burst_newline(ev, more)) {
                            return;
                        }
                    }
                    Err(_) => return,
                },
                Ok(false) => {}
                Err(_) => return,
            }
        }
    })
}

pub fn handle(app: &mut App, ev: Raw) -> Vec<Effect> {
    match ev {
        Raw::Key(k) => app.key(k),
        Raw::Mouse(m) => {
            app.mouse(m);
            vec![]
        }
        Raw::Paste(text) => {
            app.paste(&text);
            vec![]
        }
        _ => vec![],
    }
}

pub fn draw(term: &mut Term, app: &mut App, th: &Theme) -> io::Result<()> {
    let size = term.size()?;
    let pl = view::plan(size.width, size.height);
    let main = app.view == crate::app::View::Main;
    app.sync(pl.tree && main, pl.activity && main);
    term.draw(|f| view::draw(f, app, th))?;
    Ok(())
}

pub fn run_demo(version: &str, th: Theme) -> io::Result<()> {
    let mut term = enter()?;
    let mut app = App::demo(version);
    let result = (|| {
        let mut last = Instant::now();
        while !app.quit {
            draw(&mut term, &mut app, &th)?;
            let wait = TICK.saturating_sub(last.elapsed());
            if event::poll(wait)? {
                let ev = event::read()?;
                let more = event::poll(Duration::ZERO).unwrap_or(false);
                handle(&mut app, burst_newline(ev, more));
            }
            if last.elapsed() >= TICK {
                last = Instant::now();
                app.tick();
            }
        }
        Ok(())
    })();
    restore();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn a_panic_on_the_main_thread_puts_the_terminal_back_first() {
        let restored = AtomicUsize::new(0);
        let print = route_panic(true, None, "boom", || {
            restored.fetch_add(1, Ordering::SeqCst);
        });
        assert!(print && restored.load(Ordering::SeqCst) == 1);
    }

    #[test]
    fn a_panic_in_a_background_thread_goes_to_the_sink_and_leaves_the_terminal_alone() {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&heard);
        let sink: PanicSink = Arc::new(move |m| kept.lock().unwrap().push(m));
        let restored = AtomicUsize::new(0);

        let print = route_panic(false, Some(sink), "boom", || {
            restored.fetch_add(1, Ordering::SeqCst);
        });

        assert!(!print, "the message was also printed over the screen");
        assert_eq!(
            restored.load(Ordering::SeqCst),
            0,
            "a sub-agent's panic ended the screen"
        );
        assert_eq!(heard.lock().unwrap().as_slice(), ["boom".to_string()]);
    }

    fn enter(modifiers: KeyModifiers) -> Raw {
        Raw::Key(event::KeyEvent::new(KeyCode::Enter, modifiers))
    }

    fn modifiers_of(ev: Raw) -> KeyModifiers {
        match ev {
            Raw::Key(k) => k.modifiers,
            _ => KeyModifiers::NONE,
        }
    }

    #[test]
    fn an_enter_with_more_input_waiting_becomes_a_newline() {
        let ev = burst_newline(enter(KeyModifiers::NONE), true);
        assert_eq!(modifiers_of(ev), KeyModifiers::SHIFT);
    }

    #[test]
    fn an_enter_with_nothing_waiting_stays_a_submit() {
        let ev = burst_newline(enter(KeyModifiers::NONE), false);
        assert_eq!(modifiers_of(ev), KeyModifiers::NONE);
    }

    #[test]
    fn a_letter_with_more_input_waiting_is_left_alone() {
        let ev = Raw::Key(event::KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));
        assert_eq!(modifiers_of(burst_newline(ev, true)), KeyModifiers::NONE);
    }

    #[test]
    fn without_a_sink_a_background_panic_is_printed_as_usual() {
        assert!(route_panic(false, None, "boom", || {}));
    }
}
