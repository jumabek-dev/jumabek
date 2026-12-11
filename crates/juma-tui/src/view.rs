use crate::app::{
    ActivityLine, AgentRow, App, Ask, Cockpit, FeedKind, Msg, St, Tone, View, VoicePhase,
};
use crate::commands::{self, Stage, Surface};
use crate::theme::Theme;
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Padding, Paragraph};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

const SPIN: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const BARS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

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

#[derive(Clone, Copy, Debug)]
pub struct Plan {
    pub w: u16,
    pub h: u16,
    pub input_h: u16,
    pub side: bool,
    pub tree: bool,
    pub activity: bool,
    pub header_full: bool,
    pub header_level: bool,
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
    pub fn with_draft(mut self, lines: usize) -> Plan {
        if self.input_h > 1 {
            let cap = (self.h as usize / 4).clamp(1, 6);
            self.input_h = 2 + lines.clamp(1, cap) as u16;
        }
        self
    }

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
    let pl = plan(area.width, area.height).with_draft(app.typing.split('\n').count());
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
            View::Help => help(f, body, app, th, &pl),
            View::Agents => agents(f, body, app, th),
            View::Sessions => sessions(f, body, app, th),
            View::Kb => knowledge(f, body, app, th),
            View::Report => report(f, body, app, th),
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
    if app.confirm.is_some() {
        confirm(f, main_col, app, th);
    }
    suggestions(f, area, rows[2], app, th);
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
    let approx = if u.estimated_turns > 0 { "~" } else { "" };
    let mut s = format!(
        "tokens {approx}{} in / {approx}{} out",
        count(u.input),
        count(u.output)
    );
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
        Msg::Edge => {
            let label = " start of history ";
            let side = w.saturating_sub(label.chars().count()) / 2;
            out.push(Line::from(Span::styled(
                format!("{}{}{}", "─".repeat(side), label, "─".repeat(side)),
                th.c(th.dim),
            )));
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
    let cw = w.saturating_sub(4);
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

fn tone_color(th: &Theme, tone: Tone) -> ratatui::style::Color {
    match tone {
        Tone::Plain => th.fg,
        Tone::Ok => th.ok,
        Tone::Failed => th.brand,
        Tone::Waiting => th.warn,
        Tone::Running => th.info,
    }
}

fn activity_row(line: &ActivityLine, room: usize, th: &Theme, picked: bool) -> Line<'static> {
    let mut spans = vec![Span::styled(format!("{} ", line.time), th.c(th.dim))];
    let id = if line.id.is_empty() {
        String::new()
    } else {
        format!(" {}", line.id)
    };
    let who = if line.who.is_empty() {
        String::new()
    } else {
        format!("{}: ", line.who)
    };
    let used = line.time.chars().count() + 1 + id.chars().count();
    let text_room = room.saturating_sub(used).max(4);
    let shown = clip(&format!("{who}{}", line.text), text_room);
    let tone = tone_color(th, line.tone);
    let style = if picked {
        th.bold(tone).add_modifier(Modifier::REVERSED)
    } else {
        th.c(tone)
    };
    spans.push(Span::styled(shown, style));
    if !id.is_empty() {
        spans.push(Span::styled(id, th.c(th.dim)));
    }
    Line::from(spans)
}

fn activity(f: &mut Frame, r: Rect, app: &App, th: &Theme, title: &str) {
    let block = panel(th, title, false);
    let inner = block.inner(r);
    let full = app.view == View::Activity;
    let room = inner.width as usize;
    let n = app.log.len();
    if n == 0 {
        let quiet = vec![Line::from(Span::styled(" nothing yet", th.c(th.dim)))];
        f.render_widget(Paragraph::new(quiet).block(block).style(th.base()), r);
        return;
    }
    let sel = app.log_sel.min(n - 1);
    let detail_h = if full && inner.height >= 9 { 5 } else { 0 };
    let list_h = (inner.height as usize).saturating_sub(detail_h).max(1);
    let end = if sel < list_h {
        n
    } else {
        n - (sel + 1 - list_h)
    };
    let from = end.saturating_sub(list_h);
    let mut lines: Vec<Line<'static>> = app.log[from..end]
        .iter()
        .enumerate()
        .map(|(i, line)| activity_row(line, room, th, full && from + i == n - 1 - sel))
        .collect();
    if detail_h > 0 {
        while lines.len() < list_h {
            lines.push(Line::from(""));
        }
        lines.push(Line::from(Span::styled("─".repeat(room), th.c(th.border))));
        let picked = &app.log[n - 1 - sel];
        let mut body = wrap(picked.full(), room.saturating_sub(1));
        body.truncate(detail_h - 1);
        for l in body {
            lines.push(Line::from(Span::styled(
                format!(" {l}"),
                th.c(tone_color(th, picked.tone)),
            )));
        }
    }
    f.render_widget(Paragraph::new(lines).block(block).style(th.base()), r);
}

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

fn attached_name(app: &App) -> Option<String> {
    let id = app.attached.as_ref()?;
    Some(match app.agents.iter().find(|r| &r.id == id) {
        Some(row) => row.name(),
        None => id.chars().take(8).collect(),
    })
}

fn placeholder(app: &App) -> Option<String> {
    if app.view == View::Sessions {
        return Some(if app.sessions.editing.is_some() {
            "the new summary, enter saves, esc cancels".to_string()
        } else {
            "type to search the sessions, enter on an empty line opens one".to_string()
        });
    }
    attached_name(app).map(|name| format!("say something to {name}, esc detaches"))
}

fn input(f: &mut Frame, r: Rect, app: &App, th: &Theme, pl: &Plan) {
    let blink = (app.t / 6).is_multiple_of(2);
    let cursor = if blink { "▌" } else { " " };
    let boxed = pl.input_h > 1;
    let avail = (r.width as usize)
        .saturating_sub(if boxed { 4 } else { 0 })
        .saturating_sub(3);
    let rows = if boxed { (pl.input_h - 2) as usize } else { 1 };
    let lines: Vec<Line> = if app.waiting() {
        vec![Line::from(vec![
            Span::styled(" ❯ ", th.c(th.dim)),
            Span::styled(
                "answer the question first",
                th.c(th.dim).add_modifier(Modifier::ITALIC),
            ),
        ])]
    } else if app.typing.is_empty()
        && let Some(hint) = placeholder(app)
    {
        vec![Line::from(vec![
            Span::styled(" ❯ ", th.bold(th.brand)),
            Span::styled(cursor, th.c(th.brand)),
            Span::styled(clip(&hint, avail.saturating_sub(1)), th.c(th.dim)),
        ])]
    } else if app.typing.is_empty() && app.msgs.is_empty() {
        let hint = if pl.w >= 96 {
            " Ask for anything. Missing a skill? Juma builds it. Type / for commands (Tab completes), /help explains."
        } else if pl.w >= 70 {
            " Ask for anything · / commands, Tab completes · /help"
        } else {
            " Ask · / commands"
        };
        vec![Line::from(vec![
            Span::styled(" ❯ ", th.bold(th.brand)),
            Span::styled(cursor, th.c(th.brand)),
            Span::styled(hint, th.c(th.dim)),
        ])]
    } else {
        let draft: Vec<&str> = app.typing.split('\n').collect();
        let (row, col) = app.cursor_line_col();
        let first = (row + 1).saturating_sub(rows);
        let mut out = vec![];
        for (i, text) in draft.iter().enumerate().skip(first).take(rows) {
            let lead = if i == 0 { " ❯ " } else { "   " };
            let lead = Span::styled(lead, th.bold(th.brand));
            if i != row {
                out.push(Line::from(vec![
                    lead,
                    Span::styled(clip(text, avail), th.base()),
                ]));
                continue;
            }
            let (before, under, after) = input_window(text, col, avail);
            let before_w = before.chars().count();
            let mut sp = vec![lead, Span::styled(before, th.base())];
            if under.is_empty() {
                sp.push(Span::styled(cursor, th.c(th.brand)));
            } else {
                sp.push(Span::styled(
                    under,
                    th.base().add_modifier(Modifier::REVERSED),
                ));
            }
            let room = avail.saturating_sub(before_w + 1 + after.chars().count());
            sp.push(Span::styled(after, th.base()));
            if let Some(hint) = app.hint()
                && room > 3
            {
                sp.push(Span::styled(clip(&hint, room), th.c(th.dim)));
            }
            out.push(Line::from(sp));
        }
        out
    };
    if !boxed {
        f.render_widget(Paragraph::new(lines).style(th.base()), r);
    } else {
        let base = match attached_name(app) {
            Some(name) => format!("to {name}"),
            None => "ask Juma".to_string(),
        };
        let title = match app.voice.phase {
            VoicePhase::Off => base,
            p => format!("{base}  ·  {} {}", p.label(), meter(app.voice.level, 5)),
        };
        let block = panel(th, &title, app.waiting());
        f.render_widget(Paragraph::new(lines).block(block).style(th.base()), r);
    }
}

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
            Ask::Secret { .. } => items.push((
                "enter".into(),
                "save secret".into(),
                Some(("!".into(), th.warn)),
            )),
        }
    }
    match app.view {
        View::Agents => {
            items.push(("enter".into(), "attach".into(), None));
            items.push(("^p".into(), "pause".into(), None));
            items.push(("^r".into(), "resume".into(), None));
            items.push(("^x".into(), "stop".into(), None));
        }
        View::Sessions => {
            items.push(("enter".into(), "open".into(), None));
            items.push(("^r".into(), "resume".into(), None));
            items.push(("^t".into(), "edit".into(), None));
        }
        View::Kb => {
            items.push(("up/down".into(), "scope".into(), None));
            items.push(("enter".into(), "reload".into(), None));
        }
        _ => {}
    }
    if app.suggestions().is_some() {
        items.insert(0, ("tab".into(), "complete".into(), None));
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
    if app.view == View::Main {
        let working = app.working();
        items.push((
            "F5".into(),
            "agents".into(),
            (working > 0).then(|| (working.to_string(), th.info)),
        ));
        items.push(("F6".into(), "sessions".into(), None));
        items.push(("F7".into(), "knowledge".into(), None));
    }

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
            let source = match u.estimated_turns {
                0 => "counted by the provider".to_string(),
                n if n >= u.turns => "estimated here, the provider counted none".to_string(),
                n => format!("{n} estimated here, the rest counted by the provider"),
            };
            let approx = if u.estimated_turns > 0 { "~" } else { "" };
            lines.push(kv(
                "tokens",
                format!(
                    "{approx}{} in, {approx}{} out over {} turn(s), {source}",
                    count(u.input),
                    count(u.output),
                    u.turns
                ),
                th.fg,
            ));
            match u.cache_pct {
                Some(p) => lines.push(kv(
                    "cached",
                    format!(
                        "{p}% of input ({} tokens) read from the cache",
                        count(u.cache_read)
                    ),
                    th.fg,
                )),
                None => lines.push(kv(
                    "cached",
                    "the provider reports no cache figures".into(),
                    th.dim,
                )),
            }
            for (i, r) in u.roles.iter().enumerate() {
                let approx = if r.estimated_turns > 0 { "~" } else { "" };
                lines.push(kv(
                    if i == 0 { "by role" } else { "" },
                    format!(
                        "{:<13}{:>4} turn(s) {:>8} in {:>8} out",
                        r.role,
                        r.turns,
                        format!("{approx}{}", count(r.input)),
                        format!("{approx}{}", count(r.output)),
                    ),
                    th.fg,
                ));
            }
            for (name, part) in [("last turn", &u.last), ("average", &u.average)] {
                if let Some(b) = part {
                    lines.push(kv(
                        name,
                        format!(
                            "{} in: prompt {} · skills {} · context {} · other {} (estimate)",
                            count(b.total()),
                            count(b.prompt),
                            count(b.skills),
                            count(b.context),
                            count(b.other)
                        ),
                        th.fg,
                    ));
                }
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

fn top_window(lines: Vec<Line<'static>>, h: usize, app: &App) -> Vec<Line<'static>> {
    let max = lines.len().saturating_sub(h);
    app.pane_max.set(max);
    let from = app.pane_scroll.min(max);
    lines.into_iter().skip(from).take(h).collect()
}

fn help(f: &mut Frame, r: Rect, app: &App, th: &Theme, pl: &Plan) {
    let more = if app.pane_max.get() > 0 {
        "help  ·  pgup pgdn scroll  ·  esc back"
    } else {
        "help  ·  esc back"
    };
    let block = panel(th, more, false);
    let inner = block.inner(r);
    let k = |key: &str, d: &str| {
        Line::from(vec![
            Span::styled(format!(" {key:<10}"), th.bold(th.fg)),
            Span::styled(d.to_string(), th.c(th.dim)),
        ])
    };
    let mut lines = vec![
        k(
            "/",
            "type a slash to see the commands; tab completes, up/down pick, esc closes",
        ),
        k("ctrl-k", "command palette; type to filter, up/down, enter"),
        k("F1", "this help"),
        k("F2", "skill tree, full screen"),
        k("F3", "activity log, full screen"),
        k("F4", "status: mode, roles, tokens, layout"),
        k("F5", "agents: select, enter attaches"),
        k("F6", "sessions: search, read, resume"),
        k("F7", "knowledge: scope tree, entries of the selected scope"),
        k(
            "enter",
            "send; shift-enter (or alt-enter, ctrl-j) adds a new line",
        ),
        k(
            "paste",
            "multi-line text lands in the input, nothing is sent",
        ),
        k("esc", "back; in an attached agent it detaches"),
        k("up down", "earlier lines you sent; selects in a list"),
        k("pgup pgdn", "scroll the conversation, a stream or a report"),
        k("y n enter", "answer a permission question"),
        k(
            "ctrl-p r x",
            "agents view: pause, resume, stop the selected one",
        ),
        k("ctrl-r t", "sessions view: resume, rewrite the summary"),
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
        Line::from(""),
        Line::from(Span::styled(" Commands", th.bold(th.fg))),
    ];
    for text in commands::overview(Surface::Cockpit).into_iter().skip(1) {
        let heading = !text.is_empty() && !text.starts_with(' ');
        lines.push(if heading {
            Line::from(Span::styled(format!(" {text}"), th.bold(th.brand)))
        } else {
            Line::from(Span::styled(format!(" {text}"), th.c(th.dim)))
        });
    }
    let shown = top_window(lines, inner.height as usize, app);
    f.render_widget(Paragraph::new(shown).block(block).style(th.base()), r);
}

fn age(secs: i64) -> String {
    match secs {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m", s / 60),
        s => format!("{}h", s / 3600),
    }
}

fn state_color(th: &Theme, row: &AgentRow) -> ratatui::style::Color {
    if row.awaiting_user {
        return th.warn;
    }
    match row.state.as_str() {
        "running" => th.ok,
        "paused" | "awaiting_permission" => th.warn,
        "failed" => th.brand,
        "stopped" | "finished" => th.dim,
        _ => th.info,
    }
}

fn agent_list(f: &mut Frame, r: Rect, app: &App, th: &Theme, title: &str) {
    let block = panel(th, title, app.attached.is_none());
    let inner = block.inner(r);
    let w = inner.width as usize;
    let h = inner.height as usize;
    if app.agents.is_empty() {
        let quiet = vec![Line::from(Span::styled(
            " no agents on record",
            th.c(th.dim),
        ))];
        f.render_widget(Paragraph::new(quiet).block(block).style(th.base()), r);
        return;
    }
    let sel = app.agent_sel.min(app.agents.len() - 1);
    let start = (sel + 1).saturating_sub(h.max(1));
    let mut lines: Vec<Line<'static>> = vec![];
    for (i, row) in app.agents.iter().enumerate().skip(start).take(h) {
        let on = i == sel;
        let mark = if row.awaiting_user {
            "! "
        } else if on {
            "▸ "
        } else {
            "  "
        };
        let indent = "  ".repeat((row.depth as usize).min(4));
        let name = if row.role.is_empty() {
            format!("{} {}", row.short(), row.kind)
        } else {
            format!("{} {}", row.short(), row.role)
        };
        let status = row.status().to_string();
        let when = age(row.secs);
        let fixed = 2 + indent.chars().count() + status.chars().count() + when.chars().count() + 4;
        let name_room = w.saturating_sub(fixed).clamp(6, 26);
        let name = clip(&name, name_room);
        let used = fixed + name.chars().count();
        let doing_room = w.saturating_sub(used + 2);
        let base = if on {
            th.base().add_modifier(Modifier::REVERSED)
        } else {
            th.base()
        };
        let mut sp = vec![
            Span::styled(
                mark,
                if row.awaiting_user {
                    th.bold(th.warn)
                } else {
                    base
                },
            ),
            Span::styled(indent, base),
            Span::styled(name, if on { base } else { th.bold(th.fg) }),
            Span::styled(" ", base),
            Span::styled(status, {
                let s = th.c(state_color(th, row));
                if on {
                    s.add_modifier(Modifier::REVERSED)
                } else {
                    s
                }
            }),
            Span::styled(format!(" {when}"), if on { base } else { th.c(th.dim) }),
        ];
        if doing_room >= 8 {
            sp.push(Span::styled(
                format!("  {}", clip(&row.doing, doing_room)),
                if on { base } else { th.c(th.dim) },
            ));
        }
        lines.push(Line::from(sp));
    }
    f.render_widget(Paragraph::new(lines).block(block).style(th.base()), r);
}

fn agent_stream(f: &mut Frame, r: Rect, app: &App, th: &Theme) {
    let name = clip(&attached_name(app).unwrap_or_default(), 28);
    let state = app
        .attached
        .as_ref()
        .and_then(|id| app.agents.iter().find(|r| &r.id == id))
        .map(|row| row.status().to_string());
    let title = match &state {
        Some(s) => format!("{name}  ·  {s}  ·  esc detaches"),
        None => format!("{name}  ·  esc detaches"),
    };
    let block = panel(th, &title, true);
    let inner = block.inner(r);
    let w = inner.width as usize;
    let h = inner.height as usize;
    let mut lines: Vec<Line<'static>> = vec![];
    if app.feed.is_empty() {
        lines.push(Line::from(Span::styled(
            " nothing from it yet",
            th.c(th.dim),
        )));
    }
    for entry in &app.feed {
        let (tag, color) = match entry.kind {
            FeedKind::Llm => ("says", th.info),
            FeedKind::Action => ("does", th.brand),
            FeedKind::Result => ("got ", th.ok),
            FeedKind::Status => ("... ", th.dim),
            FeedKind::Inbound => ("told", th.warn),
        };
        let body = wrap(&entry.text, w.saturating_sub(6));
        let cap = 12usize;
        let total = body.len();
        for (i, l) in body.into_iter().take(cap).enumerate() {
            let head = if i == 0 {
                Span::styled(format!("{tag} "), th.bold(color))
            } else {
                Span::raw("     ")
            };
            lines.push(Line::from(vec![
                head,
                Span::styled(
                    l,
                    if entry.kind == FeedKind::Llm {
                        th.base()
                    } else {
                        th.c(th.dim)
                    },
                ),
            ]));
        }
        if total > cap {
            lines.push(Line::from(Span::styled(
                format!("     ... {} more lines", total - cap),
                th.c(th.dim),
            )));
        }
    }
    let max = lines.len().saturating_sub(h);
    app.pane_max.set(max);
    let up = app.pane_scroll.min(max);
    let end = lines.len() - up;
    let start = end.saturating_sub(h);
    let shown: Vec<Line<'static>> = lines.drain(start..end).collect();
    f.render_widget(Paragraph::new(shown).block(block).style(th.base()), r);
}

fn agents(f: &mut Frame, r: Rect, app: &App, th: &Theme) {
    let title = format!(
        "agents  ·  {} on record  ·  enter attaches  ·  esc back",
        app.agents.len()
    );
    match (&app.attached, r.width >= 84) {
        (None, _) => agent_list(f, r, app, th, &title),
        (Some(_), true) => {
            let cols = Layout::horizontal([Constraint::Percentage(38), Constraint::Percentage(62)])
                .split(r);
            agent_list(f, cols[0], app, th, "agents");
            agent_stream(f, cols[1], app, th);
        }
        (Some(_), false) => agent_stream(f, r, app, th),
    }
}

fn sessions(f: &mut Frame, r: Rect, app: &App, th: &Theme) {
    let s = &app.sessions;
    if let Some((id, text)) = &s.detail {
        let block = panel(
            th,
            &format!("session #{id}  ·  ^r resume  ·  ^t edit summary  ·  esc back"),
            true,
        );
        let inner = block.inner(r);
        let mut lines: Vec<Line<'static>> = vec![];
        if s.editing == Some(*id) {
            lines.push(Line::from(Span::styled(
                " rewriting the summary: type it below, enter saves, esc cancels",
                th.bold(th.warn),
            )));
            lines.push(Line::from(""));
        }
        for l in wrap(text, (inner.width as usize).saturating_sub(1)) {
            lines.push(Line::from(Span::styled(format!(" {l}"), th.base())));
        }
        let shown = top_window(lines, inner.height as usize, app);
        f.render_widget(Paragraph::new(shown).block(block).style(th.base()), r);
        return;
    }

    let title = if s.query.is_empty() {
        "sessions  ·  recent  ·  esc back".to_string()
    } else {
        format!(
            "sessions  ·  matching \"{}\"  ·  esc back",
            clip(&s.query, 24)
        )
    };
    let block = panel(th, &title, true);
    let inner = block.inner(r);
    let w = inner.width as usize;
    let h = inner.height as usize;
    let mut lines: Vec<Line<'static>> = vec![];
    if let Some(id) = s.editing {
        lines.push(Line::from(Span::styled(
            clip(
                &format!(
                    " rewriting the summary of #{id}: type it below, enter saves, esc cancels"
                ),
                w,
            ),
            th.bold(th.warn),
        )));
    }
    if s.rows.is_empty() {
        lines.push(Line::from(Span::styled(
            if s.query.is_empty() {
                " no sessions on record"
            } else {
                " nothing matches: search again, or /sessions for the recent ones"
            },
            th.c(th.dim),
        )));
    }
    let room = h.saturating_sub(lines.len()).max(1);
    let sel = s.sel.min(s.rows.len().saturating_sub(1));
    let start = (sel + 1).saturating_sub(room);
    for (i, row) in s.rows.iter().enumerate().skip(start).take(room) {
        let on = i == sel;
        let base = if on {
            th.base().add_modifier(Modifier::REVERSED)
        } else {
            th.base()
        };
        let dim = if on { base } else { th.c(th.dim) };
        let date: String = row.started.chars().take(10).collect();
        let head = format!("{} #{} ", if on { "▸" } else { " " }, row.id);
        let mut sp = vec![Span::styled(head.clone(), base)];
        let mut used = head.chars().count();
        let title_room = w.saturating_sub(used).clamp(4, 34);
        let t = clip(
            if row.title.is_empty() {
                "(untitled)"
            } else {
                &row.title
            },
            title_room,
        );
        used += t.chars().count();
        sp.push(Span::styled(t, if on { base } else { th.bold(th.fg) }));
        if w >= 50 {
            let tail = format!("  {}{}", date, if row.ended { "" } else { " active" });
            used += tail.chars().count();
            sp.push(Span::styled(tail, dim));
        }
        let room_left = w.saturating_sub(used + 3);
        if room_left >= 10 && !row.summary.trim().is_empty() {
            sp.push(Span::styled(
                format!("  {}", clip(&row.summary, room_left)),
                dim,
            ));
        }
        lines.push(Line::from(sp));
    }
    f.render_widget(Paragraph::new(lines).block(block).style(th.base()), r);
}

fn knowledge(f: &mut Frame, r: Rect, app: &App, th: &Theme) {
    if r.width >= 84 {
        let cols =
            Layout::horizontal([Constraint::Percentage(45), Constraint::Percentage(55)]).split(r);
        kb_scopes(f, cols[0], app, th);
        kb_entries(f, cols[1], app, th);
    } else {
        let rows =
            Layout::vertical([Constraint::Percentage(50), Constraint::Percentage(50)]).split(r);
        kb_scopes(f, rows[0], app, th);
        kb_entries(f, rows[1], app, th);
    }
}

fn kb_scopes(f: &mut Frame, r: Rect, app: &App, th: &Theme) {
    let kb = &app.kb;
    let block = panel(
        th,
        &format!("knowledge  ·  {} scopes  ·  esc back", kb.scopes.len()),
        true,
    );
    let inner = block.inner(r);
    let w = inner.width as usize;
    let h = inner.height as usize;
    let mut lines: Vec<Line<'static>> = vec![];
    if kb.scopes.is_empty() {
        let said = kb
            .problem
            .clone()
            .unwrap_or_else(|| " no scopes yet: /kb scope new <name>: <description>".to_string());
        lines.push(Line::from(Span::styled(clip(&said, w), th.c(th.dim))));
    } else if let Some(why) = &kb.problem {
        lines.push(Line::from(Span::styled(
            clip(&format!(" {why}"), w),
            th.bold(th.warn),
        )));
    }
    let room = h.saturating_sub(lines.len()).max(1);
    let sel = kb.sel.min(kb.scopes.len().saturating_sub(1));
    let start = (sel + 1).saturating_sub(room);
    for (i, row) in kb.scopes.iter().enumerate().skip(start).take(room) {
        let on = i == sel;
        let base = if on {
            th.base().add_modifier(Modifier::REVERSED)
        } else {
            th.base()
        };
        let dim = if on { base } else { th.c(th.dim) };
        let indent = "  ".repeat(row.depth.min(8));
        let head = format!("{} {}{}", if on { "▸" } else { " " }, indent, row.name);
        let mut tail = match &row.also {
            Some(_) => "  also, see above".to_string(),
            None => format!("  {} own, {} inherited", row.own, row.inherited),
        };
        if row.attached {
            tail.push_str("  attached");
        }
        let head = clip(&head, w.saturating_sub(4).max(4));
        let left = w.saturating_sub(head.chars().count());
        lines.push(Line::from(vec![
            Span::styled(head, if on { base } else { th.bold(th.fg) }),
            Span::styled(clip(&tail, left), dim),
        ]));
    }
    f.render_widget(Paragraph::new(lines).block(block).style(th.base()), r);
}

fn kb_entries(f: &mut Frame, r: Rect, app: &App, th: &Theme) {
    let kb = &app.kb;
    let title = match kb.current() {
        Some(row) => format!("{}  ·  {} entries", clip(&row.path, 30), kb.entries.len()),
        None => "entries".to_string(),
    };
    let block = panel(th, &title, false);
    let inner = block.inner(r);
    let w = inner.width as usize;
    let mut lines: Vec<Line<'static>> = vec![];
    if let Some(row) = kb.current() {
        if !row.description.trim().is_empty() {
            lines.push(Line::from(Span::styled(
                clip(&format!(" {}", row.description), w),
                th.c(th.dim),
            )));
        }
        if let Some(path) = &row.also {
            lines.push(Line::from(Span::styled(
                clip(&format!(" also at {path}"), w),
                th.c(th.dim),
            )));
        }
    }
    if kb.shown.is_some() && kb.entries.is_empty() {
        lines.push(Line::from(Span::styled(
            " nothing is filed here or above it",
            th.c(th.dim),
        )));
    }
    for entry in &kb.entries {
        let mut text = format!(" {}  [{}]", entry.title, entry.kind);
        if entry.provenance != "user" {
            text.push_str(&format!(" {}", entry.provenance));
        }
        if !entry.from.is_empty() {
            text.push_str(&format!("  from {}", entry.from));
        }
        if entry.due {
            text.push_str("  review due");
        }
        lines.push(Line::from(Span::styled(
            clip(&text, w),
            if entry.due { th.c(th.warn) } else { th.base() },
        )));
    }
    let shown = lines
        .into_iter()
        .take(inner.height as usize)
        .collect::<Vec<_>>();
    f.render_widget(Paragraph::new(shown).block(block).style(th.base()), r);
}

fn report(f: &mut Frame, r: Rect, app: &App, th: &Theme) {
    let empty = crate::app::Report::default();
    let rep = app.report.as_ref().unwrap_or(&empty);
    let block = panel(th, &format!("{}  ·  esc back", rep.title), false);
    let inner = block.inner(r);
    let w = (inner.width as usize).saturating_sub(1);
    let mut lines: Vec<Line<'static>> = vec![];
    for raw in &rep.lines {
        let color = match raw.split_whitespace().next() {
            Some("ok") => th.ok,
            Some("WARN") => th.warn,
            Some("FAIL") => th.brand,
            _ => th.fg,
        };
        let wrapped = wrap(raw, w);
        if wrapped.is_empty() {
            lines.push(Line::from(""));
        }
        for l in wrapped {
            lines.push(Line::from(Span::styled(format!(" {l}"), th.c(color))));
        }
    }
    let shown = top_window(lines, inner.height as usize, app);
    f.render_widget(Paragraph::new(shown).block(block).style(th.base()), r);
}

fn confirm(f: &mut Frame, area: Rect, app: &App, th: &Theme) {
    let Some(c) = &app.confirm else { return };
    let w = 56u16
        .min(area.width.saturating_sub(2))
        .max(24)
        .min(area.width);
    let tw = (w as usize).saturating_sub(4).max(8);
    let mut lines: Vec<Line<'static>> = vec![Line::from("")];
    let room = (area.height as usize).saturating_sub(7).max(1);
    for l in wrap(&c.text, tw).into_iter().take(room) {
        lines.push(Line::from(Span::styled(format!(" {l}"), th.bold(th.fg))));
    }
    lines.push(Line::from(""));
    let btn = |label: &str, on: bool, col| {
        if on {
            Span::styled(
                format!(" {label} "),
                Style::default()
                    .fg(th.bg)
                    .bg(col)
                    .add_modifier(Modifier::BOLD),
            )
        } else {
            Span::styled(format!(" {label} "), th.c(col))
        }
    };
    lines.push(Line::from(vec![
        Span::raw(" "),
        btn("Yes  y", c.yes, th.brand),
        Span::raw("   "),
        btn("No  n", !c.yes, th.ok),
    ]));
    let h = (lines.len() + 2) as u16;
    let r = centered(area, w, h);
    f.render_widget(Clear, r);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(th.bold(th.brand))
        .title(Span::styled(" are you sure? ", th.bold(th.brand)))
        .style(th.base());
    f.render_widget(Paragraph::new(lines).block(block).style(th.base()), r);
}

fn risk_color(th: &Theme, risk: &str) -> ratatui::style::Color {
    match risk.trim().to_lowercase().as_str() {
        "low" => th.ok,
        "high" => th.brand,
        _ => th.warn,
    }
}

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
        Ask::Secret { target, why } => {
            title = "secret".to_string();
            for l in wrap(&format!("enter {target}"), tw) {
                body.push(Line::from(Span::styled(format!(" {l}"), th.bold(th.fg))));
            }
            if !why.trim().is_empty() {
                body.push(Line::from(""));
                for l in wrap(why, tw) {
                    body.push(dim(l));
                }
            }
            body.push(Line::from(""));
            body.push(dim(
                "it stays on this machine and is never shown in the chat".into(),
            ));
            tail.push(Line::from(""));
            let dots = app.answer_text.chars().count().min(tw.saturating_sub(4));
            tail.push(Line::from(vec![
                Span::styled(" › ", th.bold(th.brand)),
                Span::styled("•".repeat(dots), th.base()),
                Span::styled("▌", th.c(th.brand)),
            ]));
            tail.push(dim("enter saves, esc backs out, paste works".into()));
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
    for (i, item) in shown {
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
        let d: String = item.note.chars().take(dw).collect();
        lines.push(Line::from(vec![
            Span::styled(if on { " ▸ " } else { "   " }, st),
            Span::styled(format!("{:<10}", item.value), st),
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

fn suggestions(f: &mut Frame, area: Rect, input: Rect, app: &App, th: &Theme) {
    let Some(shown) = app.suggestions() else {
        return;
    };
    let sel = app.suggestion_at(shown.options.len());
    let w = area.width.saturating_sub(2).min(78);
    if w < 24 {
        return;
    }
    let max_rows = (input.y.saturating_sub(area.y + 3) as usize).clamp(1, 8);
    let start = if sel >= max_rows {
        sel + 1 - max_rows
    } else {
        0
    };
    let rows: Vec<_> = shown
        .options
        .iter()
        .enumerate()
        .skip(start)
        .take(max_rows)
        .collect();
    let h = rows.len() as u16 + 2;
    let r = Rect {
        x: input.x + 1,
        y: input.y.saturating_sub(h),
        width: w.min(input.width.saturating_sub(2)),
        height: h,
    };
    let inner = (r.width as usize).saturating_sub(2);
    let name_w = shown
        .options
        .iter()
        .map(|o| {
            let lead = if shown.stage == Stage::Command { 1 } else { 0 };
            lead + o.value.chars().count()
                + usize::from(!o.args.is_empty())
                + o.args.chars().count()
        })
        .max()
        .unwrap_or(0)
        .min(inner / 2);
    f.render_widget(Clear, r);
    let lines: Vec<Line<'static>> = rows
        .into_iter()
        .map(|(i, o)| {
            let on = i == sel;
            let name = match shown.stage {
                Stage::Command if o.args.is_empty() => format!("/{}", o.value),
                Stage::Command => format!("/{} {}", o.value, o.args),
                Stage::Argument => o.value.clone(),
            };
            let name = clip(&name, name_w.max(4));
            let pad = name_w.saturating_sub(name.chars().count());
            let note_room = inner.saturating_sub(name_w + 3);
            let note = clip(&o.note, note_room);
            let (st, sd) = if on {
                (
                    Style::default()
                        .fg(th.bg)
                        .bg(th.brand)
                        .add_modifier(Modifier::BOLD),
                    Style::default().fg(th.bg).bg(th.brand),
                )
            } else {
                (th.base(), th.c(th.dim))
            };
            Line::from(vec![
                Span::styled(if on { "▸ " } else { "  " }, st),
                Span::styled(format!("{name}{}", " ".repeat(pad)), st),
                Span::styled(format!("  {note}"), sd),
            ])
        })
        .collect();
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(th.c(th.brand))
        .title(Span::styled(
            match shown.stage {
                Stage::Command => " commands · tab completes ",
                Stage::Argument => " values · tab completes ",
            },
            th.c(th.dim),
        ))
        .style(th.base());
    f.render_widget(Paragraph::new(lines).block(block).style(th.base()), r);
}
