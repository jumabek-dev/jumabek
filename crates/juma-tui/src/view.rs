use crate::app::{App, Ask, Cockpit, Msg, St, View, VoicePhase};
use crate::theme::Theme;
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Padding, Paragraph};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

const SPIN: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const BARS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

/// Wraps text to `width` columns. Line breaks in the text stay, long words are
/// cut rather than lost, and the indent of a line is kept.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines: Vec<String> = vec![];
    for para in text.lines() {
        if para.trim().is_empty() {
            lines.push(String::new());
            continue;
        }
        let indent: String = para
            .chars()
            .take_while(|c| *c == ' ')
            .take(width / 2)
            .collect();
        let mut cur = indent.clone();
        let mut fresh = true;
        for word in para.split_whitespace() {
            let mut word = word.to_string();
            loop {
                let have = UnicodeWidthStr::width(cur.as_str());
                let need = UnicodeWidthStr::width(word.as_str()) + usize::from(!fresh);
                if have + need <= width {
                    if !fresh {
                        cur.push(' ');
                    }
                    cur.push_str(&word);
                    fresh = false;
                    break;
                }
                if !fresh {
                    lines.push(std::mem::replace(&mut cur, indent.clone()));
                    fresh = true;
                    continue;
                }
                // A word wider than the line: cut it where the line ends.
                let room = width.saturating_sub(have).max(1);
                let mut head = String::new();
                let mut used = 0;
                let mut rest = String::new();
                for c in word.chars() {
                    let w = UnicodeWidthChar::width(c).unwrap_or(0);
                    if rest.is_empty() && used + w <= room {
                        head.push(c);
                        used += w;
                    } else {
                        rest.push(c);
                    }
                }
                if head.is_empty() {
                    head = rest.chars().take(1).collect();
                    rest = rest.chars().skip(1).collect();
                }
                cur.push_str(&head);
                lines.push(std::mem::replace(&mut cur, indent.clone()));
                if rest.is_empty() {
                    break;
                }
                word = rest;
            }
        }
        if !cur.trim().is_empty() {
            lines.push(cur);
        }
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    lines
}

fn count(n: u32) -> String {
    if n >= 1000 {
        format!("{:.1}k", n as f32 / 1000.0)
    } else {
        n.to_string()
    }
}

fn clip(text: &str, max: usize) -> String {
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max {
        flat
    } else {
        let mut cut: String = flat.chars().take(max.saturating_sub(1)).collect();
        cut.push('…');
        cut
    }
}

/// A short bar that rises with the level, 0.0 to 1.0.
pub fn meter(level: f32, cells: usize) -> String {
    (0..cells)
        .map(|k| {
            let v = (level * cells as f32 - k as f32).clamp(0.0, 1.0);
            BARS[(v * 7.0).round() as usize]
        })
        .collect()
}

fn panel<'a>(th: &Theme, title: &str, accent: bool) -> Block<'a> {
    Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(th.c(if accent { th.brand } else { th.border }))
        .title(Span::styled(format!(" {title} "), th.bold(th.fg)))
        .padding(Padding::horizontal(1))
        .style(th.base())
}

fn centered(area: Rect, w: u16, h: u16) -> Rect {
    let w = w.min(area.width);
    let h = h.min(area.height);
    Rect {
        x: area.x + (area.width - w) / 2,
        y: area.y + (area.height - h) / 3,
        width: w,
        height: h,
    }
}

/// What fits at this size. Everything that does not fit stays reachable
/// through a view (F1..F4, the palette, or the matching slash command).
#[derive(Clone, Copy, Debug)]
pub struct Plan {
    pub w: u16,
    pub h: u16,
    pub input_h: u16,
    pub side: bool,
    pub tree: bool,
    pub activity: bool,
    pub header_full: bool,  // roles, tokens, "demo data"
    pub header_level: bool, // work mode in full
    pub tiny: bool,
}

pub fn plan(w: u16, h: u16) -> Plan {
    let input_h = if h < 20 { 1 } else { 3 };
    let body_h = h.saturating_sub(2 + input_h);
    let side = w >= 84 && body_h >= 8;
    Plan {
        w,
        h,
        input_h,
        side,
        tree: side,
        activity: side && w >= 110 && body_h >= 18,
        header_full: w >= 110,
        header_level: w >= 46,
        tiny: w < 30 || h < 8,
    }
}

impl Plan {
    pub fn tier(&self) -> &'static str {
        if self.activity {
            "wide"
        } else if self.tree {
            "medium"
        } else {
            "narrow"
        }
    }
}

pub fn draw(f: &mut Frame, app: &App, th: &Theme) {
    let area = f.area();
    f.render_widget(Block::default().style(th.base()), area);
    let pl = plan(area.width, area.height);
    if pl.tiny {
        let msg = "terminal too small (need 30x8)";
        f.render_widget(
            Paragraph::new(msg)
                .alignment(Alignment::Center)
                .style(th.c(th.dim)),
            centered(area, area.width, 1),
        );
        return;
    }
    let rows = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(pl.input_h),
        Constraint::Length(1),
    ])
    .split(area);
    header(f, rows[0], app, th, &pl);
    let body = rows[1];
    let main_col;
    if app.view != View::Main {
        main_col = body;
        match app.view {
            View::Tree => tree(f, body, app, th, "skill tree  ·  esc back"),
            View::Activity => activity(f, body, app, th, "activity  ·  esc back"),
            View::Status => status(f, body, app, th, &pl),
            View::Help => help(f, body, th, &pl),
            View::Main => {}
        }
    } else if pl.side {
        let cols = Layout::horizontal([Constraint::Percentage(60), Constraint::Percentage(40)])
            .split(body);
        main_col = cols[0];
        chat(f, cols[0], app, th);
        if pl.activity {
            let side =
                Layout::vertical([Constraint::Min(10), Constraint::Length(8)]).split(cols[1]);
            tree(f, side[0], app, th, "skill tree");
            activity(f, side[1], app, th, "activity");
        } else {
            tree(f, cols[1], app, th, "skill tree");
        }
    } else {
        main_col = body;
        chat(f, body, app, th);
    }
    input(f, rows[2], app, th, &pl);
    footer(f, rows[3], app, th, &pl);
    if app.modal().is_some() {
        modal(f, main_col, app, th);
    }
    if app.palette.is_some() {
        palette(f, area, app, th);
    }
    if let Some((msg, _)) = &app.toast {
        let w = (msg.chars().count() as u16 + 6).max(20).min(main_col.width);
        let r = Rect {
            x: main_col.x + main_col.width.saturating_sub(w + 1),
            y: main_col.y + 1,
            width: w,
            height: 3,
        };
        f.render_widget(Clear, r);
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("✓ ", th.bold(th.ok)),
                Span::styled(clip(msg, w.saturating_sub(6) as usize), th.base()),
            ]))
            .alignment(Alignment::Center)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(th.c(th.ok))
                    .style(th.base()),
            ),
            r,
        );
    }
}

/// "model x" when every role answers with one model, else how many roles sit at each level.
fn roles_summary(c: &Cockpit) -> Option<String> {
    let first = c.roles.first()?;
    if c.roles.iter().all(|r| r.model == first.model) && !first.model.is_empty() {
        return Some(format!("model {}", clip(&first.model, 24)));
    }
    let n = |level: &str| c.roles.iter().filter(|r| r.level == level).count();
    Some(format!(
        "roles low {} · medium {} · high {}",
        n("low"),
        n("medium"),
        n("high")
    ))
}

fn tokens_summary(c: &Cockpit) -> Option<String> {
    let u = c.usage.as_ref().filter(|u| u.turns > 0)?;
    let mut s = format!("tokens {} in / {} out", count(u.input), count(u.output));
    if let Some(p) = u.cache_pct {
        s.push_str(&format!("  ·  cache {p}%"));
    }
    Some(s)
}

fn header(f: &mut Frame, r: Rect, app: &App, th: &Theme, pl: &Plan) {
    let mut left = vec![
        Span::raw(" "),
        Span::styled("╲", th.c(th.teal)),
        Span::styled("│", th.c(th.warn)),
        Span::styled("╱", th.c(th.info)),
        Span::raw(" "),
        Span::styled("JumaBek", th.bold(th.fg)),
    ];
    if pl.w >= 60 {
        left.push(Span::styled(format!(" v{}", app.version), th.c(th.dim)));
    }
    if app.demo {
        let label = if pl.header_full {
            "  demo data"
        } else if pl.w >= 60 {
            "  demo"
        } else {
            ""
        };
        left.push(Span::styled(
            label,
            th.c(th.warn).add_modifier(Modifier::ITALIC),
        ));
    }
    let mut parts: Vec<Vec<Span>> = vec![];
    let mode = app.data.work_mode.as_str();
    if !mode.is_empty() {
        let shown: String = if pl.header_level {
            mode.to_string()
        } else {
            mode.chars().take(3).collect()
        };
        let mut p = vec![];
        if pl.header_level {
            p.push(Span::styled("mode ", th.c(th.dim)));
        }
        p.push(Span::styled(shown, th.c(th.warn)));
        parts.push(p);
    }
    if pl.header_full {
        if let Some(s) = roles_summary(&app.data) {
            parts.push(vec![Span::styled(s, th.base())]);
        }
        if let Some(s) = tokens_summary(&app.data) {
            parts.push(vec![Span::styled(s, th.base())]);
        }
    }
    let mut rs: Vec<Span> = vec![];
    for (i, p) in parts.into_iter().enumerate() {
        if i > 0 {
            rs.push(Span::styled("  ·  ", th.c(th.dim)));
        }
        rs.extend(p);
    }
    rs.push(Span::raw(" "));
    let lw: usize = left.iter().map(|s| s.width()).sum();
    let rw: usize = rs.iter().map(|s| s.width()).sum();
    let pad = (r.width as usize).saturating_sub(lw + rw);
    let mut spans = left;
    spans.push(Span::raw(" ".repeat(pad)));
    spans.extend(rs);
    f.render_widget(Paragraph::new(Line::from(spans)).style(th.base()), r);
}

fn msg_lines(m: &Msg, w: usize, th: &Theme, out: &mut Vec<Line<'static>>) {
    match m {
        Msg::User(t) => {
            for (i, l) in wrap(t, w.saturating_sub(2)).into_iter().enumerate() {
                let head = if i == 0 {
                    Span::styled("❯ ", th.bold(th.brand))
                } else {
                    Span::raw("  ")
                };
                out.push(Line::from(vec![head, Span::styled(l, th.base())]));
            }
        }
        Msg::Heard(t) => {
            let lines = wrap(t, w.saturating_sub(2));
            let n = lines.len();
            for (i, l) in lines.into_iter().enumerate() {
                let head = if i == 0 {
                    Span::styled("❯ ", th.bold(th.brand))
                } else {
                    Span::raw("  ")
                };
                let mut sp = vec![head, Span::styled(l, th.base())];
                if i + 1 == n {
                    sp.push(Span::styled(
                        "  (voice)",
                        th.c(th.dim).add_modifier(Modifier::ITALIC),
                    ));
                }
                out.push(Line::from(sp));
            }
        }
        Msg::Juma(t) => juma_lines(t, false, w, th, out),
        Msg::Info(t) => {
            for l in wrap(t, w) {
                out.push(Line::from(Span::styled(l, th.c(th.dim))));
            }
        }
        Msg::Error(t) => {
            for (i, l) in wrap(t, w.saturating_sub(2)).into_iter().enumerate() {
                let head = if i == 0 {
                    Span::styled("! ", th.bold(th.brand))
                } else {
                    Span::raw("  ")
                };
                out.push(Line::from(vec![head, Span::styled(l, th.c(th.brand))]));
            }
        }
        Msg::Stamp(t) => {
            let mut sp = vec![
                Span::styled(
                    " PASSED ",
                    Style::default()
                        .fg(th.bg)
                        .bg(th.ok)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw("  "),
            ];
            let lines = wrap(t, w.saturating_sub(10));
            sp.push(Span::styled(
                lines.first().cloned().unwrap_or_default(),
                th.c(th.dim),
            ));
            out.push(Line::from(sp));
            for l in lines.into_iter().skip(1) {
                out.push(Line::from(vec![
                    Span::raw("          "),
                    Span::styled(l, th.c(th.dim)),
                ]));
            }
        }
    }
    out.push(Line::from(""));
}

fn juma_lines(t: &str, cursor: bool, w: usize, th: &Theme, out: &mut Vec<Line<'static>>) {
    let mut lines = wrap(t, w.saturating_sub(7));
    if lines.is_empty() {
        lines.push(String::new());
    }
    let n = lines.len();
    for (i, l) in lines.into_iter().enumerate() {
        let head = if i == 0 {
            vec![
                Span::styled("juma ", th.bold(th.brand)),
                Span::styled("▸ ", th.c(th.dim)),
            ]
        } else {
            vec![Span::raw("       ")]
        };
        let mut sp = head;
        sp.push(Span::styled(l, th.base()));
        if cursor && i + 1 == n {
            sp.push(Span::styled("▌", th.c(th.brand)));
        }
        out.push(Line::from(sp));
    }
}

fn pipeline_card(app: &App, w: usize, th: &Theme, out: &mut Vec<Line<'static>>) {
    let steps = match &app.steps {
        Some(s) => s,
        None => return,
    };
    let running = steps.iter().any(|s| s.st == St::Running);
    let bc = if running { th.brand } else { th.border };
    let cw = w.saturating_sub(4); // content width between "│ " and " │"
    let done = steps.iter().filter(|s| s.st == St::Done).count();
    let title = " building rss_parser (demo data) ";
    let count = format!(" {}/{} ", done, steps.len());
    let fill = w.saturating_sub(4 + title.chars().count() + count.chars().count());
    out.push(Line::from(vec![
        Span::styled("╭─", th.c(bc)),
        Span::styled(title.to_string(), th.bold(th.fg)),
        Span::styled("─".repeat(fill), th.c(bc)),
        Span::styled(count, th.c(th.dim)),
        Span::styled("─╮", th.c(bc)),
    ]));
    let row = |spans: Vec<Span<'static>>, out: &mut Vec<Line<'static>>| {
        let used: usize = spans.iter().map(|s| s.width()).sum();
        let mut sp = vec![Span::styled("│ ", th.c(bc))];
        sp.extend(spans);
        sp.push(Span::raw(" ".repeat(cw.saturating_sub(used))));
        sp.push(Span::styled(" │", th.c(bc)));
        out.push(Line::from(sp));
    };
    let filled = done * cw / steps.len();
    let mut bar = vec![Span::styled("━".repeat(filled), th.c(th.brand))];
    if filled < cw {
        bar.push(Span::styled("╸", th.c(th.brand)));
        bar.push(Span::styled("─".repeat(cw - filled - 1), th.c(th.border)));
    }
    row(bar, out);
    for (i, s) in steps.iter().enumerate() {
        let (g, gc) = match s.st {
            St::Pending => ("○".to_string(), th.dim),
            St::Running => (SPIN[(app.t as usize) % 10].to_string(), th.brand),
            St::Done => ("✓".to_string(), th.ok),
        };
        let name_c = if s.st == St::Pending { th.dim } else { th.fg };
        let secs = s.secs.map(|v| format!("{v:.1}s")).unwrap_or_default();
        let left_w = 2 + 11 + UnicodeWidthStr::width(s.note.as_str());
        let gap = cw.saturating_sub(left_w + secs.len());
        row(
            vec![
                Span::styled(g, th.bold(gc)),
                Span::raw(" "),
                Span::styled(format!("{:<10}", s.name), th.c(name_c)),
                Span::styled(s.note.clone(), th.c(th.dim)),
                Span::raw(" ".repeat(gap)),
                Span::styled(secs, th.c(th.dim)),
            ],
            out,
        );
        if i == 3 && s.st != St::Pending {
            for (label, ok) in &app.checks {
                row(
                    vec![
                        Span::raw("    "),
                        Span::styled(if *ok { "✓ " } else { "✗ " }, th.c(th.ok)),
                        Span::styled(*label, th.c(th.dim)),
                    ],
                    out,
                );
            }
        }
    }
    out.push(Line::from(Span::styled(
        format!("╰{}╯", "─".repeat(w.saturating_sub(2))),
        th.c(bc),
    )));
    out.push(Line::from(""));
}

fn chat(f: &mut Frame, r: Rect, app: &App, th: &Theme) {
    let title = if app.scroll > 0 {
        "conversation  ·  scrolled, PgDn or esc to follow"
    } else {
        "conversation"
    };
    let block = panel(th, title, false);
    let inner = block.inner(r);
    let w = inner.width as usize;
    let mut lines: Vec<Line<'static>> = vec![];
    let at = if app.steps.is_some() {
        app.pipe_at.min(app.msgs.len())
    } else {
        app.msgs.len()
    };
    for m in &app.msgs[..at] {
        msg_lines(m, w, th, &mut lines);
    }
    if app.steps.is_some() {
        pipeline_card(app, w, th, &mut lines);
        for m in &app.msgs[at..] {
            msg_lines(m, w, th, &mut lines);
        }
    }
    if let Some((s, n)) = &app.stream {
        let shown: String = s.chars().take(*n).collect();
        juma_lines(&shown, true, w, th, &mut lines);
    }
    let h = inner.height as usize;
    let max = lines.len().saturating_sub(h);
    app.scroll_max.set(max);
    let scroll = app.scroll.min(max);
    let end = lines.len() - scroll;
    let start = end.saturating_sub(h);
    let shown: Vec<Line<'static>> = lines.drain(start..end).collect();
    f.render_widget(Paragraph::new(shown).block(block).style(th.base()), r);
}

fn tree(f: &mut Frame, r: Rect, app: &App, th: &Theme, title: &str) {
    let block = panel(th, title, false);
    let inner = block.inner(r);
    let w = inner.width as usize;
    let mut lines: Vec<Line<'static>> = vec![];
    let head = |name: &str, col, n: &str| {
        Line::from(vec![
            Span::styled(" ● ", th.bold(col)),
            Span::styled(name.to_string(), th.bold(col)),
            Span::styled(format!("  {n}"), th.c(th.dim)),
        ])
    };
    let leaf = |last: bool, name: String, tag: String, tag_c| {
        let c = if last { "└─" } else { "├─" };
        let used = 4 + name.chars().count() + tag.chars().count();
        Line::from(vec![
            Span::styled(format!(" {c} "), th.c(th.border)),
            Span::styled(name, th.base()),
            Span::raw(" ".repeat(w.saturating_sub(used + 2))),
            Span::styled(tag, th.c(tag_c)),
        ])
    };
    let d = &app.data;
    let name_room = w.saturating_sub(14).max(8);

    // Skills: what is installed now, and what is being built.
    let cap = 8usize;
    let shown: Vec<&String> = d.skills.iter().take(cap).collect();
    let more = d.skills.len().saturating_sub(shown.len());
    let total = d.skills.len() + usize::from(app.ghost.is_some());
    lines.push(head("SKILLS", th.teal, &total.to_string()));
    if d.skills.is_empty() && app.ghost.is_none() {
        lines.push(leaf(true, "none installed".into(), String::new(), th.dim));
    }
    let tail_rows = usize::from(more > 0) + usize::from(app.ghost.is_some());
    for (i, name) in shown.iter().enumerate() {
        let last = i + 1 == shown.len() && tail_rows == 0;
        if app.fresh.as_ref().is_some_and(|(n, _)| n == *name) {
            let c = if last { "└─" } else { "├─" };
            lines.push(Line::from(vec![
                Span::styled(format!(" {c} "), th.c(th.ok)),
                Span::styled(
                    format!(" {} ", clip(name, name_room)),
                    Style::default()
                        .fg(th.bg)
                        .bg(th.ok)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(
                    " ".repeat(
                        w.saturating_sub(4 + name.chars().count().min(name_room) + 2 + 5 + 2),
                    ),
                ),
                Span::styled("✓ new", th.bold(th.ok)),
            ]));
        } else {
            lines.push(leaf(last, clip(name, name_room), "✓".into(), th.ok));
        }
    }
    if more > 0 {
        lines.push(leaf(
            app.ghost.is_none(),
            format!("+{more} more"),
            String::new(),
            th.dim,
        ));
    }
    if let Some(g) = &app.ghost {
        lines.push(Line::from(vec![
            Span::styled(" └┄ ", th.c(th.brand)),
            Span::styled(clip(g, name_room), th.bold(th.brand)),
            Span::raw(" ".repeat(w.saturating_sub(4 + g.chars().count().min(name_room) + 10 + 2))),
            Span::styled(
                format!("{} building", SPIN[(app.t as usize) % 10]),
                th.c(th.brand),
            ),
        ]));
    }

    // Team: agents working below the root.
    lines.push(head("TEAM", th.plum, &d.team.len().to_string()));
    if d.team.is_empty() {
        lines.push(leaf(
            true,
            "no sub-agents running".into(),
            String::new(),
            th.dim,
        ));
    }
    let team: Vec<_> = d.team.iter().take(4).collect();
    for (i, m) in team.iter().enumerate() {
        let last = i + 1 == team.len() && d.team.len() <= 4;
        lines.push(leaf(
            last,
            clip(&format!("{} {}", m.id, m.role), name_room),
            clip(&m.state, 10),
            th.dim,
        ));
    }
    if d.team.len() > 4 {
        lines.push(leaf(
            true,
            format!("+{} more", d.team.len() - 4),
            String::new(),
            th.dim,
        ));
    }

    // Always on: jobs the scheduler keeps.
    lines.push(head("ALWAYS ON", th.info, &d.schedules.len().to_string()));
    if d.schedules.is_empty() {
        lines.push(leaf(
            true,
            "no background jobs".into(),
            String::new(),
            th.dim,
        ));
    }
    let jobs: Vec<_> = d.schedules.iter().take(3).collect();
    for (i, s) in jobs.iter().enumerate() {
        let last = i + 1 == jobs.len() && d.schedules.len() <= 3;
        lines.push(leaf(
            last,
            clip(s, w.saturating_sub(6).max(8)),
            String::new(),
            th.dim,
        ));
    }
    if d.schedules.len() > 3 {
        lines.push(leaf(
            true,
            format!("+{} more", d.schedules.len() - 3),
            String::new(),
            th.dim,
        ));
    }

    if let Some(n) = d.facts {
        lines.push(head("MEMORY", th.warn, ""));
        lines.push(leaf(true, format!("facts · {n}"), String::new(), th.dim));
    }
    if let Some(n) = d.snapshots {
        lines.push(head("GUARD", th.brand, ""));
        lines.push(leaf(
            true,
            format!("snapshots · {n}"),
            String::new(),
            th.dim,
        ));
    }
    f.render_widget(Paragraph::new(lines).block(block).style(th.base()), r);
}

fn activity(f: &mut Frame, r: Rect, app: &App, th: &Theme, title: &str) {
    let block = panel(th, title, false);
    let inner = block.inner(r);
    let h = inner.height as usize;
    let room = (inner.width as usize).saturating_sub(9);
    let n = app.log.len();
    let skip = n.saturating_sub(h);
    let lines: Vec<Line<'static>> = app
        .log
        .iter()
        .enumerate()
        .skip(skip)
        .map(|(i, (t, s))| {
            let last = i + 1 == n;
            Line::from(vec![
                Span::styled(format!("{:>6.1}s ", *t as f32 * 0.08), th.c(th.dim)),
                Span::styled(
                    clip(s, room.max(4)),
                    if last { th.base() } else { th.c(th.dim) },
                ),
            ])
        })
        .collect();
    if lines.is_empty() {
        let quiet = vec![Line::from(Span::styled(" nothing yet", th.c(th.dim)))];
        f.render_widget(Paragraph::new(quiet).block(block).style(th.base()), r);
        return;
    }
    f.render_widget(Paragraph::new(lines).block(block).style(th.base()), r);
}

/// The text the cursor sits in, cut to `room` columns around the cursor.
fn input_window(text: &str, cursor: usize, room: usize) -> (String, String, String) {
    let chars: Vec<char> = text.chars().collect();
    let cursor = cursor.min(chars.len());
    let room = room.max(2);
    let start = (cursor + 1).saturating_sub(room);
    let end = (start + room).min(chars.len());
    let before: String = chars[start..cursor].iter().collect();
    let under: String = chars.get(cursor).map(|c| c.to_string()).unwrap_or_default();
    let after: String = if cursor < end {
        chars[cursor + 1..end].iter().collect()
    } else {
        String::new()
    };
    (before, under, after)
}

fn input(f: &mut Frame, r: Rect, app: &App, th: &Theme, pl: &Plan) {
    let blink = (app.t / 6).is_multiple_of(2);
    let cursor = if blink { "▌" } else { " " };
    let boxed = pl.input_h > 1;
    let avail = (r.width as usize)
        .saturating_sub(if boxed { 4 } else { 0 })
        .saturating_sub(3);
    let line = if app.waiting() {
        Line::from(vec![
            Span::styled(" ❯ ", th.c(th.dim)),
            Span::styled(
                "answer the question first",
                th.c(th.dim).add_modifier(Modifier::ITALIC),
            ),
        ])
    } else if app.typing.is_empty() && app.msgs.is_empty() {
        let hint = if pl.w >= 70 {
            " Ask for anything. Missing a skill? Juma builds it."
        } else {
            " Ask for anything"
        };
        Line::from(vec![
            Span::styled(" ❯ ", th.bold(th.brand)),
            Span::styled(cursor, th.c(th.brand)),
            Span::styled(hint, th.c(th.dim)),
        ])
    } else {
        let (before, under, after) = input_window(&app.typing, app.cursor, avail);
        let mut sp = vec![
            Span::styled(" ❯ ", th.bold(th.brand)),
            Span::styled(before, th.base()),
        ];
        if under.is_empty() {
            sp.push(Span::styled(cursor, th.c(th.brand)));
        } else {
            sp.push(Span::styled(
                under,
                th.base().add_modifier(Modifier::REVERSED),
            ));
        }
        sp.push(Span::styled(after, th.base()));
        Line::from(sp)
    };
    if !boxed {
        f.render_widget(Paragraph::new(line).style(th.base()), r);
    } else {
        let title = match app.voice.phase {
            VoicePhase::Off => "ask Juma".to_string(),
            p => format!("ask Juma  ·  {} {}", p.label(), meter(app.voice.level, 5)),
        };
        let block = panel(th, &title, app.waiting());
        f.render_widget(Paragraph::new(line).block(block).style(th.base()), r);
    }
}

/// Footer: keys on the left, hints for panels that are hidden at this size,
/// state on the right. Items are added by priority until the row is full.
fn footer(f: &mut Frame, r: Rect, app: &App, th: &Theme, pl: &Plan) {
    let narrow = (pl.w as usize) < 50;
    let (txt, col) = if app.waiting() {
        (
            if (app.t / 5).is_multiple_of(2) {
                "● waiting for you"
            } else {
                "○ waiting for you"
            },
            th.warn,
        )
    } else if app.busy {
        ("● working", th.brand)
    } else {
        ("● ready", th.ok)
    };
    let txt = if narrow {
        &txt[..txt.char_indices().nth(1).map(|x| x.0).unwrap_or(0)]
    } else {
        txt
    };
    let mut right: Vec<Span> = vec![];
    if app.voice.phase != VoicePhase::Off {
        let vc = match app.voice.phase {
            VoicePhase::Listening => th.ok,
            VoicePhase::Transcribing => th.info,
            _ => th.brand,
        };
        let m = meter(app.voice.level, if narrow { 3 } else { 5 });
        if narrow {
            right.push(Span::styled(format!("{m} "), th.c(vc)));
        } else {
            right.push(Span::styled(
                format!("● {} {}  ", app.voice.phase.label(), m),
                th.c(vc),
            ));
        }
    }
    right.push(Span::styled(txt.to_string(), th.bold(col)));
    right.push(Span::raw(" "));
    let right_w: usize = right.iter().map(|s| s.width()).sum();
    let budget = (r.width as usize).saturating_sub(right_w + 1);

    // (key, label, badge)
    type Badge = Option<(String, ratatui::style::Color)>;
    let mut items: Vec<(String, String, Badge)> = vec![];
    if app.view != View::Main {
        items.push(("esc".into(), "back".into(), None));
    }
    if let Some(req) = app.modal() {
        match req.ask {
            Ask::Permission { .. } => {
                items.push(("y/n".into(), "answer".into(), Some(("!".into(), th.warn))))
            }
            Ask::Words { .. } => items.push((
                "enter".into(),
                "send answer".into(),
                Some(("!".into(), th.warn)),
            )),
        }
    }
    items.push(("ctrl-k".into(), "commands".into(), None));
    if app.view == View::Main {
        if !pl.tree {
            let b = if app.unread_tree() {
                Some(("new".to_string(), th.ok))
            } else {
                None
            };
            items.push(("F2".into(), "tree".into(), b));
        }
        if !pl.activity {
            let n = app.unread_log();
            let b = if n > 0 {
                Some((n.to_string(), th.info))
            } else {
                None
            };
            items.push(("F3".into(), "activity".into(), b));
        }
        if !pl.header_full {
            items.push(("F4".into(), "status".into(), None));
        }
    }
    items.push(("F1".into(), "help".into(), None));
    items.push((
        "ctrl-c".into(),
        if app.busy {
            "stop".into()
        } else {
            "quit".into()
        },
        None,
    ));

    let mut sp: Vec<Span> = vec![];
    let mut used = 0usize;
    for (k, d, badge) in items {
        let bw = badge.as_ref().map(|b| b.0.chars().count() + 1).unwrap_or(0);
        let w = k.chars().count() + d.chars().count() + 4 + bw;
        if used + w > budget {
            continue;
        }
        used += w;
        sp.push(Span::styled(format!(" {k} "), th.bold(th.fg)));
        sp.push(Span::styled(d, th.c(th.dim)));
        if let Some((b, c)) = badge {
            sp.push(Span::styled(format!(" {b}"), th.bold(c)));
        }
        sp.push(Span::raw(" "));
    }
    let pad = (r.width as usize).saturating_sub(used + right_w);
    sp.push(Span::raw(" ".repeat(pad)));
    sp.extend(right);
    f.render_widget(Paragraph::new(Line::from(sp)).style(th.base()), r);
}

fn status(f: &mut Frame, r: Rect, app: &App, th: &Theme, pl: &Plan) {
    let block = panel(th, "status  ·  esc back", false);
    let d = &app.data;
    let kv = |k: &str, v: String, c| {
        Line::from(vec![
            Span::styled(format!(" {k:<12}"), th.c(th.dim)),
            Span::styled(v, th.c(c)),
        ])
    };
    let mut lines = vec![kv("version", app.version.clone(), th.fg)];
    if app.demo {
        lines.push(kv("data", "demo data, not a real session".into(), th.warn));
    }
    lines.push(kv(
        "work mode",
        if d.work_mode.is_empty() {
            "unknown".into()
        } else {
            d.work_mode.clone()
        },
        th.fg,
    ));
    for (i, role) in d.roles.iter().enumerate() {
        let model = if role.model.is_empty() {
            "default model".to_string()
        } else {
            role.model.clone()
        };
        lines.push(kv(
            if i == 0 { "roles" } else { "" },
            format!("{:<13}{:<7}{}", role.name, role.level, model),
            th.fg,
        ));
    }
    match d.usage.as_ref().filter(|u| u.turns > 0) {
        Some(u) => {
            lines.push(kv(
                "tokens",
                format!(
                    "{} in, {} out over {} turn(s), counted by the provider",
                    count(u.input),
                    count(u.output),
                    u.turns
                ),
                th.fg,
            ));
            if let Some(p) = u.cache_pct {
                lines.push(kv("cache", format!("{p}% (demo)"), th.fg));
            }
        }
        None => lines.push(kv("tokens", "none counted yet".into(), th.dim)),
    }
    lines.push(kv("skills", format!("{} installed", d.skills.len()), th.fg));
    if let Some(n) = d.snapshots {
        lines.push(kv("snapshots", n.to_string(), th.fg));
    }
    if app.voice.phase != VoicePhase::Off {
        lines.push(kv(
            "voice",
            format!("{} {}", app.voice.phase.label(), meter(app.voice.level, 6)),
            th.fg,
        ));
    }
    lines.push(Line::from(""));
    lines.push(kv("terminal", format!("{} x {}", pl.w, pl.h), th.fg));
    lines.push(kv("layout", pl.tier().into(), th.fg));
    lines.push(kv(
        "hidden",
        hidden_list(pl),
        if hidden_list(pl) == "nothing" {
            th.ok
        } else {
            th.warn
        },
    ));
    f.render_widget(Paragraph::new(lines).block(block).style(th.base()), r);
}

fn hidden_list(pl: &Plan) -> String {
    let mut v = vec![];
    if !pl.tree {
        v.push("tree (F2)");
    }
    if !pl.activity {
        v.push("activity (F3)");
    }
    if !pl.header_full {
        v.push("roles, tokens (F4)");
    }
    if v.is_empty() {
        "nothing".into()
    } else {
        v.join(", ")
    }
}

fn help(f: &mut Frame, r: Rect, th: &Theme, pl: &Plan) {
    let block = panel(th, "help  ·  esc back", false);
    let k = |key: &str, d: &str| {
        Line::from(vec![
            Span::styled(format!(" {key:<10}"), th.bold(th.fg)),
            Span::styled(d.to_string(), th.c(th.dim)),
        ])
    };
    let lines = vec![
        k("ctrl-k", "command palette; type to filter, up/down, enter"),
        k("F1", "this help"),
        k("F2", "skill tree, full screen"),
        k("F3", "activity log, full screen"),
        k("F4", "status: mode, roles, tokens, layout"),
        k("esc", "back to the conversation"),
        k("up down", "earlier lines you sent"),
        k("pgup pgdn", "scroll the conversation (mouse wheel too)"),
        k("y n enter", "answer a permission question"),
        k("ctrl-c", "stop the current turn; again, or /quit, leaves"),
        Line::from(""),
        Line::from(Span::styled(
            format!(
                " At {}x{} ({}) hidden: {}",
                pl.w,
                pl.h,
                pl.tier(),
                hidden_list(pl)
            ),
            th.c(th.warn),
        )),
        Line::from(Span::styled(
            " Slash commands: /mode /voice /allow /deny /answer /waiting /interface /quit",
            th.c(th.dim),
        )),
        Line::from(Span::styled(
            " Views: /tree /activity /status /help",
            th.c(th.dim),
        )),
    ];
    f.render_widget(Paragraph::new(lines).block(block).style(th.base()), r);
}

fn risk_color(th: &Theme, risk: &str) -> ratatui::style::Color {
    match risk.trim().to_lowercase().as_str() {
        "low" => th.ok,
        "high" => th.brand,
        _ => th.warn,
    }
}

/// The question that holds the screen: who is asking, what, how risky, and how to answer.
fn modal(f: &mut Frame, area: Rect, app: &App, th: &Theme) {
    let Some(req) = app.modal() else { return };
    let w = 60u16
        .min(area.width.saturating_sub(2))
        .max(24)
        .min(area.width);
    let tw = (w as usize).saturating_sub(4).max(8);
    let dim = |s: String| Line::from(Span::styled(format!(" {s}"), th.c(th.dim)));
    let mut body: Vec<Line<'static>> = vec![Line::from("")];
    let mut tail: Vec<Line<'static>> = vec![];
    let title;
    for l in wrap(&format!("{} asks", req.who), tw) {
        body.push(Line::from(Span::styled(format!(" {l}"), th.c(th.dim))));
    }
    match &req.ask {
        Ask::Permission {
            action,
            detail,
            risk,
        } => {
            title = "permission".to_string();
            for l in wrap(action, tw).into_iter().take(4) {
                body.push(Line::from(Span::styled(format!(" {l}"), th.bold(th.fg))));
            }
            body.push(Line::from(vec![
                Span::styled(" risk  ", th.c(th.dim)),
                Span::styled(risk.trim().to_string(), th.bold(risk_color(th, risk))),
            ]));
            if !detail.trim().is_empty() {
                body.push(Line::from(""));
                for l in wrap(detail, tw) {
                    body.push(dim(l));
                }
            }
            tail.push(Line::from(""));
            let yes = app.picked_yes();
            let btn = |label: &str, on: bool, c| {
                if on {
                    Span::styled(
                        format!(" {label} "),
                        Style::default()
                            .fg(th.bg)
                            .bg(c)
                            .add_modifier(Modifier::BOLD),
                    )
                } else {
                    Span::styled(format!(" {label} "), th.c(c))
                }
            };
            let mut btns = vec![
                Span::raw(" "),
                btn("Yes  y", yes, th.ok),
                Span::raw("   "),
                btn("No  n", !yes, th.brand),
            ];
            if w >= 50 {
                btns.push(Span::styled(
                    format!("    enter = {}", if yes { "yes" } else { "no" }),
                    th.c(th.dim),
                ));
            }
            tail.push(Line::from(btns));
        }
        Ask::Words {
            message,
            options,
            free,
        } => {
            title = "question".to_string();
            for l in wrap(message, tw) {
                body.push(Line::from(Span::styled(format!(" {l}"), th.bold(th.fg))));
            }
            if !options.is_empty() {
                body.push(Line::from(""));
                for (i, (label, _)) in options.iter().enumerate().take(9) {
                    body.push(Line::from(vec![
                        Span::styled(format!(" {} ", i + 1), th.bold(th.brand)),
                        Span::styled(clip(label, tw.saturating_sub(3)), th.base()),
                    ]));
                }
            }
            tail.push(Line::from(""));
            if *free {
                let shown: String = {
                    let chars: Vec<char> = app.answer_text.chars().collect();
                    let room = tw.saturating_sub(4);
                    chars[chars.len().saturating_sub(room)..].iter().collect()
                };
                tail.push(Line::from(vec![
                    Span::styled(" › ", th.bold(th.brand)),
                    Span::styled(shown, th.base()),
                    Span::styled("▌", th.c(th.brand)),
                ]));
                tail.push(dim(if options.is_empty() {
                    "enter sends".into()
                } else {
                    "enter sends, or press a number".into()
                }));
            } else {
                tail.push(dim("press a number".into()));
            }
        }
    }
    let content = (area.height as usize).saturating_sub(4).max(1);
    let room = content.saturating_sub(tail.len());
    if body.len() > room {
        body.truncate(room.saturating_sub(1));
        body.push(dim("...".into()));
    }
    let h = (body.len() + tail.len() + 2) as u16;
    let r = centered(area, w, h);
    f.render_widget(Clear, r);
    let n = app.pending();
    let heading = if n > 1 {
        format!(" {title} · 1 of {n} ")
    } else {
        format!(" {title} ")
    };
    let mut lines = body;
    lines.extend(tail);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(th.bold(th.warn))
        .title(Span::styled(heading, th.bold(th.warn)))
        .style(th.base());
    f.render_widget(Paragraph::new(lines).block(block).style(th.base()), r);
}

fn palette(f: &mut Frame, area: Rect, app: &App, th: &Theme) {
    let items = app.filtered();
    let sel = app
        .palette
        .as_ref()
        .map(|p| p.sel)
        .unwrap_or(0)
        .min(items.len().saturating_sub(1));
    let w = 60u16.min(area.width.saturating_sub(2)).max(24);
    let max_rows = (area.height.saturating_sub(6)).max(1) as usize;
    let start = if sel >= max_rows {
        sel + 1 - max_rows
    } else {
        0
    };
    let shown: Vec<_> = items
        .iter()
        .enumerate()
        .skip(start)
        .take(max_rows)
        .collect();
    let h = (4 + shown.len().max(1)) as u16;
    let r = centered(area, w, h);
    f.render_widget(Clear, r);
    let q = app
        .palette
        .as_ref()
        .map(|p| p.query.clone())
        .unwrap_or_default();
    let inner = w as usize - 2;
    let mut lines = vec![
        Line::from(vec![
            Span::styled(" › ", th.bold(th.brand)),
            Span::styled(q, th.base()),
            Span::styled("▌", th.c(th.brand)),
        ]),
        Line::from(Span::styled(
            " ".to_string() + &"─".repeat(inner.saturating_sub(2)),
            th.c(th.border),
        )),
    ];
    for (i, (n, d)) in shown {
        let on = i == sel;
        let st = if on {
            Style::default()
                .fg(th.bg)
                .bg(th.brand)
                .add_modifier(Modifier::BOLD)
        } else {
            th.base()
        };
        let sd = if on {
            Style::default().fg(th.bg).bg(th.brand)
        } else {
            th.c(th.dim)
        };
        let dw = inner.saturating_sub(3 + 10);
        let d: String = d.chars().take(dw).collect();
        lines.push(Line::from(vec![
            Span::styled(if on { " ▸ " } else { "   " }, st),
            Span::styled(format!("{n:<10}"), st),
            Span::styled(format!("{d:<dw$}"), sd),
        ]));
    }
    if items.is_empty() {
        lines.push(Line::from(Span::styled("   no match", th.c(th.dim))));
    }
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(th.c(th.brand))
        .title(Span::styled(" commands ", th.bold(th.fg)))
        .style(th.base());
    f.render_widget(Paragraph::new(lines).block(block).style(th.base()), r);
}
