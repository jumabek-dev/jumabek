// Renders the demo session into frames for the HTML preview. Demo data only.
use juma_tui::{
    app::{App, View},
    theme, view,
};
use ratatui::{
    Terminal,
    backend::TestBackend,
    style::{Color, Modifier},
};

fn col(c: Color) -> String {
    match c {
        Color::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
        _ => "-".into(),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let geta = |k: &str, d: u16| {
        args.iter()
            .position(|a| a == k)
            .map(|i| args[i + 1].parse().unwrap())
            .unwrap_or(d)
    };
    let light = args.iter().any(|a| a == "--light");
    let last = args.iter().any(|a| a == "--last");
    let th = if light { theme::LIGHT } else { theme::DARK };
    let (w, h) = (geta("--w", 100), geta("--h", 30));
    let end = geta("--end", 420) as u32;
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    let mut app = App::demo(env!("CARGO_PKG_VERSION"));
    let want = args
        .iter()
        .position(|a| a == "--view")
        .map(|i| args[i + 1].as_str())
        .unwrap_or("main");
    let pl = view::plan(w, h);
    for t in 0..end {
        app.tick();
        app.view = match want {
            "tree" => View::Tree,
            "activity" => View::Activity,
            "status" => View::Status,
            "help" => View::Help,
            _ => View::Main,
        };
        if app.modal().is_some() {
            app.view = View::Main;
        }
        app.sync(
            pl.tree && app.view == View::Main,
            pl.activity && app.view == View::Main,
        );
        let emit = if last {
            t == end - 1
        } else {
            t % 2 == 0 || t == end - 1
        };
        if !emit {
            continue;
        }
        term.draw(|f| view::draw(f, &app, &th)).unwrap();
        let buf = term.backend().buffer();
        println!("=====FRAME=====");
        for y in 0..h {
            let mut runs: Vec<(String, String, String, u8)> = vec![];
            for x in 0..w {
                let c = &buf[(x, y)];
                let flags = (c.modifier.contains(Modifier::BOLD) as u8)
                    | ((c.modifier.contains(Modifier::ITALIC) as u8) << 1);
                let (fg, bg) = (col(c.fg), col(c.bg));
                match runs.last_mut() {
                    Some(r) if r.1 == fg && r.2 == bg && r.3 == flags => r.0.push_str(c.symbol()),
                    _ => runs.push((c.symbol().to_string(), fg, bg, flags)),
                }
            }
            let line: Vec<String> = runs
                .iter()
                .map(|r| format!("{}\x1e{}\x1e{}\x1e{}", r.0, r.1, r.2, r.3))
                .collect();
            println!("{}", line.join("\x1f"));
        }
    }
}
