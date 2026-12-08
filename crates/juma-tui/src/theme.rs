use ratatui::style::{Color, Modifier, Style};

/// Palette from the JumaBek skill tree, inverted for a dark terminal.
#[derive(Clone, Copy)]
pub struct Theme {
    pub bg: Color,
    pub fg: Color,
    pub dim: Color,
    pub border: Color,
    pub brand: Color,
    pub ok: Color,
    pub warn: Color,
    pub info: Color,
    pub plum: Color,
    pub teal: Color,
}

pub const DARK: Theme = Theme {
    bg: Color::Rgb(27, 26, 24),
    fg: Color::Rgb(233, 226, 207),
    dim: Color::Rgb(138, 133, 120),
    border: Color::Rgb(82, 77, 67),
    brand: Color::Rgb(226, 85, 63),
    ok: Color::Rgb(47, 169, 140),
    warn: Color::Rgb(217, 153, 43),
    info: Color::Rgb(91, 141, 239),
    plum: Color::Rgb(184, 106, 166),
    teal: Color::Rgb(47, 165, 155),
};

pub const LIGHT: Theme = Theme {
    bg: Color::Rgb(246, 240, 222),
    fg: Color::Rgb(43, 42, 38),
    dim: Color::Rgb(110, 104, 90),
    border: Color::Rgb(180, 168, 140),
    brand: Color::Rgb(176, 48, 42),
    ok: Color::Rgb(31, 111, 107),
    warn: Color::Rgb(168, 102, 26),
    info: Color::Rgb(47, 95, 163),
    plum: Color::Rgb(122, 59, 105),
    teal: Color::Rgb(31, 111, 107),
};

/// Dark unless `JUMA_THEME=light`.
pub fn from_env() -> Theme {
    match std::env::var("JUMA_THEME") {
        Ok(v) if v.eq_ignore_ascii_case("light") => LIGHT,
        _ => DARK,
    }
}

impl Theme {
    pub fn base(&self) -> Style {
        Style::default().fg(self.fg).bg(self.bg)
    }
    pub fn c(&self, c: Color) -> Style {
        Style::default().fg(c).bg(self.bg)
    }
    pub fn bold(&self, c: Color) -> Style {
        self.c(c).add_modifier(Modifier::BOLD)
    }
}
