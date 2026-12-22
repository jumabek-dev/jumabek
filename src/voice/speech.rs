const CODE_PLACEHOLDER: &str = "фрагмент кода";

pub const BACKSLASH_MARK: char = '\u{E000}';
const SHIELD: char = '\u{E001}';

fn is_pictograph(c: char) -> bool {
    matches!(
        c as u32,
        0x1F000..=0x1FAFF
            | 0xE0020..=0xE007F
            | 0x2600..=0x27BF
            | 0x231A..=0x231B
            | 0x2328
            | 0x23CF
            | 0x23E9..=0x23F3
            | 0x23F8..=0x23FA
            | 0x24C2
            | 0x25AA..=0x25AB
            | 0x25B6
            | 0x25C0
            | 0x25FB..=0x25FE
            | 0x2934..=0x2935
            | 0x2B05..=0x2B07
            | 0x2B1B..=0x2B1C
            | 0x2B50
            | 0x2B55
            | 0x3030
            | 0x303D
            | 0x3297
            | 0x3299
    )
}

fn is_selector(c: char) -> bool {
    matches!(c, '\u{FE0E}' | '\u{FE0F}' | '\u{20E3}')
}

fn strip_emoji(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let mut removed = false;

    while i < chars.len() {
        let c = chars[i];
        let mut keycap_end = i + 1;
        while chars.get(keycap_end).is_some_and(|n| is_selector(*n))
            && chars[keycap_end] != '\u{20E3}'
        {
            keycap_end += 1;
        }
        if matches!(c, '0'..='9' | '#' | '*') && chars.get(keycap_end) == Some(&'\u{20E3}') {
            i = keycap_end + 1;
            removed = true;
        } else if is_pictograph(c) || is_selector(c) || (c == '\u{200D}' && removed) {
            i += 1;
            removed = true;
        } else {
            if removed && matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | '…' | ')' | ']' | '}') {
                let trimmed = out.trim_end_matches([' ', '\t']).len();
                out.truncate(trimmed);
            }
            removed = false;
            out.push(c);
            i += 1;
        }
    }

    out
}

pub fn to_speakable(text: &str) -> String {
    let text = strip_emoji(text);
    let without_code = strip_code_blocks(&text);
    let without_links = strip_links(&without_code);
    let without_marks = strip_inline_marks(&without_links);
    let shortened = shorten_paths(&without_marks);
    collapse_whitespace(&shortened)
}

pub fn to_speakable_lines(text: &str) -> String {
    let restored = strip_emoji(text).replace(BACKSLASH_MARK, "\\");
    let without_code = strip_code_blocks(&restored);
    let without_links = strip_links(&without_code);
    let located = without_links
        .lines()
        .map(speak_locations)
        .collect::<Vec<_>>()
        .join("\n");
    let without_marks = strip_inline_marks(&located);

    without_marks
        .lines()
        .map(|line| collapse_whitespace(line).replace(SHIELD, "_"))
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

const OPENERS: &[char] = &['(', '[', '{', '<', '"', '\'', '«', '“'];
const CLOSERS: &[char] = &[
    ')', ']', '}', '>', '"', '\'', '»', '”', '.', ',', ';', ':', '!', '?', '…',
];

fn speak_locations(line: &str) -> String {
    let quoted = replace_quoted_paths(line);
    let mut out = String::with_capacity(quoted.len());
    let mut token = String::new();

    for c in quoted.chars() {
        if c.is_whitespace() {
            out.push_str(&speak_token(&token));
            token.clear();
            out.push(c);
        } else {
            token.push(c);
        }
    }
    out.push_str(&speak_token(&token));

    out
}

fn speak_token(token: &str) -> String {
    let body = token.trim_start_matches(OPENERS);
    let lead = &token[..token.len() - body.len()];
    let core = body.trim_end_matches(CLOSERS);
    let tail = &body[core.len()..];

    let replaced = if let Some(host) = url_host(core) {
        host
    } else if is_path(core) {
        match location_name(core) {
            Some(name) => shield(name),
            None => return token.to_string(),
        }
    } else {
        return token.to_string();
    };

    format!("{lead}{replaced}{tail}")
}

fn shield(name: &str) -> String {
    name.replace('_', &SHIELD.to_string())
}

pub fn shield_marks(text: &str) -> String {
    shield(text)
}

fn starts_a_root(word: &str) -> bool {
    let mut chars = word.chars();
    let first = chars.next();
    let second = chars.next();
    let third = chars.next();
    word.starts_with(['/', '\\'])
        || (first.is_some_and(|c| c.is_ascii_alphabetic())
            && second == Some(':')
            && matches!(third, Some('/' | '\\')))
        || (first == Some('~') && matches!(second, Some('/' | '\\')))
}

pub fn code_path_name(span: &str) -> Option<String> {
    let operators = ['|', '&', ';', '<', '>', '$', '`'];
    if span.contains(operators) || span.contains(" -") || !rooted_path(span) {
        return None;
    }
    let mut words = span.split_whitespace();
    if !words.next().is_some_and(rooted_path) || words.any(starts_a_root) {
        return None;
    }
    location_name(span.trim()).map(shield)
}

fn replace_quoted_paths(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;

    while i < chars.len() {
        let closing = match chars[i] {
            '"' => Some('"'),
            '«' => Some('»'),
            '“' => Some('”'),
            '\'' if i == 0 || !chars[i - 1].is_alphanumeric() => Some('\''),
            _ => None,
        };
        if let Some(closing) = closing
            && let Some(offset) = chars[i + 1..].iter().position(|c| *c == closing)
        {
            let inner: String = chars[i + 1..i + 1 + offset].iter().collect();
            if rooted_path(&inner)
                && let Some(name) = location_name(&inner)
            {
                out.push_str(&shield(name));
                i += offset + 2;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }

    out
}

fn components(path: &str) -> Vec<&str> {
    path.split(['/', '\\']).filter(|c| !c.is_empty()).collect()
}

fn location_name(path: &str) -> Option<&str> {
    components(path)
        .last()
        .copied()
        .filter(|name| !name.ends_with(':') && *name != "~")
}

fn has_extension(name: &str) -> bool {
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    let starts_with_letter = ext.chars().next().is_some_and(|c| c.is_ascii_alphabetic());
    !stem.is_empty()
        && (1..=5).contains(&ext.len())
        && ext.chars().all(|c| c.is_ascii_alphanumeric())
        && ext.chars().any(|c| c.is_ascii_alphabetic())
        && (starts_with_letter || stem.chars().any(char::is_alphabetic))
}

fn rooted_path(path: &str) -> bool {
    let path = path.trim();
    if path.contains('@') {
        return false;
    }
    let parts = components(path);
    let separators = path.matches(['/', '\\']).count();
    let mut chars = path.chars();
    let first = chars.next();
    let second = chars.next();
    let third = chars.next();

    if first.is_some_and(|c| c.is_ascii_alphabetic())
        && second == Some(':')
        && matches!(third, Some('/' | '\\'))
    {
        return parts.len() >= 2;
    }
    if path.starts_with("\\\\") {
        return !parts.is_empty();
    }
    if first == Some('~') && matches!(second, Some('/' | '\\')) {
        return parts.len() >= 2;
    }
    if first == Some('/') {
        return separators >= 2
            || (separators >= 1 && parts.last().is_some_and(|n| has_extension(n)));
    }
    false
}

fn is_path(token: &str) -> bool {
    if token.contains('@') || token.contains("://") {
        return false;
    }
    if rooted_path(token) {
        return true;
    }
    let separators = token.matches(['/', '\\']).count();
    let parts = components(token);
    if separators == 0 || parts.len() < 2 {
        return false;
    }
    let starts_plainly = token
        .chars()
        .next()
        .is_some_and(|c| c.is_alphanumeric() || matches!(c, '.' | '_'));
    if token.contains('\\') && separators >= 2 {
        return parts.iter().any(|p| p.chars().any(char::is_alphabetic));
    }
    starts_plainly && parts.last().is_some_and(|n| has_extension(n))
}

fn url_host(token: &str) -> Option<String> {
    let lowered = token.to_lowercase();
    let after_scheme = ["https://", "http://", "ftp://", "ftps://"]
        .iter()
        .find_map(|scheme| lowered.strip_prefix(scheme))
        .or_else(|| {
            (lowered.starts_with("www.") && !lowered.contains('@')).then_some(lowered.as_str())
        })?;

    let authority = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.rsplit('@').next().unwrap_or("");
    let host = match host.rsplit_once(':') {
        Some((name, port)) if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => name,
        _ => host,
    };
    let host = host.strip_prefix("www.").unwrap_or(host);

    (!host.is_empty()).then(|| host.to_string())
}

fn strip_code_blocks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut inside = false;

    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            if !inside {
                out.push_str(CODE_PLACEHOLDER);
                out.push('\n');
            }
            inside = !inside;
            continue;
        }

        if !inside {
            out.push_str(line);
            out.push('\n');
        }
    }

    out
}

fn strip_links(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;

    while i < chars.len() {
        if chars[i] == '['
            && let Some(close) = find_from(&chars, i + 1, ']')
            && chars.get(close + 1) == Some(&'(')
            && let Some(paren) = find_from(&chars, close + 2, ')')
        {
            out.extend(&chars[i + 1..close]);
            i = paren + 1;
            continue;
        }

        out.push(chars[i]);
        i += 1;
    }

    out
}

fn find_from(chars: &[char], start: usize, needle: char) -> Option<usize> {
    chars[start..]
        .iter()
        .position(|&c| c == needle)
        .map(|p| p + start)
}

fn strip_inline_marks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());

    for line in text.lines() {
        let trimmed = line.trim_start();

        let body = trimmed
            .trim_start_matches('#')
            .trim_start_matches(['>', '|'])
            .trim_start();

        let body = match body.strip_prefix("- ").or_else(|| body.strip_prefix("* ")) {
            Some(rest) => rest,
            None => body,
        };

        if body
            .chars()
            .all(|c| c == '-' || c == '=' || c == '|' || c.is_whitespace())
            && !body.trim().is_empty()
        {
            continue;
        }

        for ch in body.chars() {
            match ch {
                '*' | '_' | '`' | '#' | '~' => {}
                other => out.push(other),
            }
        }
        out.push('\n');
    }

    out
}

fn shorten_paths(text: &str) -> String {
    text.split_whitespace()
        .map(|token| {
            let cleaned = token.trim_matches(|c: char| c == '"' || c == '\'' || c == ',');
            if looks_like_path(cleaned) {
                basename(cleaned).to_string()
            } else {
                token.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn looks_like_path(token: &str) -> bool {
    let separators = token.matches(['/', '\\']).count();
    if separators < 2 {
        return false;
    }
    !token.starts_with("http://") && !token.starts_with("https://")
}

fn basename(token: &str) -> &str {
    token
        .rsplit(['/', '\\'])
        .find(|part| !part.is_empty())
        .unwrap_or(token)
}

fn collapse_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last_was_space = false;

    for ch in text.chars() {
        if ch.is_whitespace() {
            if !last_was_space && !out.is_empty() {
                out.push(' ');
            }
            last_was_space = true;
        } else {
            out.push(ch);
            last_was_space = false;
        }
    }

    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const EMOJI: &[&str] = &[
        "😊",
        "🙂",
        "👨\u{200D}👩\u{200D}👧\u{200D}👦",
        "🇰🇿",
        "👍🏽",
        "1\u{FE0F}\u{20E3}",
        "#\u{FE0F}\u{20E3}",
        "✅",
        "⚠\u{FE0F}",
        "➡\u{FE0F}",
        "❌",
        "★",
    ];

    fn has_pictograph(text: &str) -> bool {
        text.chars()
            .any(|c| is_pictograph(c) || is_selector(c) || c == '\u{200D}')
    }

    #[test]
    fn an_emoji_is_never_spoken() {
        for emoji in EMOJI {
            let text = format!("Готово {emoji} дұрыс {emoji}!");
            for out in [to_speakable(&text), to_speakable_lines(&text)] {
                assert!(!has_pictograph(&out), "got: {out:?}");
                assert_eq!(out, "Готово дұрыс!", "got: {out:?}");
            }
        }
    }

    #[test]
    fn a_keycap_loses_its_digit_but_a_plain_digit_stays() {
        assert_eq!(to_speakable("1\u{FE0F}\u{20E3} и 1"), "и 1");
    }

    #[test]
    fn a_reply_of_only_emoji_is_silent() {
        let text = EMOJI.join(" ");
        assert_eq!(to_speakable(&text), "");
        assert_eq!(to_speakable_lines(&text), "");
    }

    #[test]
    fn a_line_of_only_emoji_leaves_no_empty_line() {
        assert_eq!(to_speakable_lines("Сәлем\n😊😊\nСау бол"), "Сәлем\nСау бол");
    }

    #[test]
    fn a_degree_sign_survives_emoji_removal() {
        assert_eq!(to_speakable("Сейчас 21° ☀️"), "Сейчас 21°");
    }

    #[test]
    fn text_without_emoji_is_spoken_unchanged() {
        let text = "Қазір 21° жылы, 45% ылғал, № 5, 10 € → дұрыс + 2 = 3";
        assert_eq!(to_speakable(text), text);
        assert_eq!(to_speakable_lines(text), text);
    }

    #[test]
    fn the_backslash_mark_survives_emoji_removal() {
        let text = format!("a{BACKSLASH_MARK}b 😊");
        assert_eq!(strip_emoji(&text), format!("a{BACKSLASH_MARK}b "));
    }

    #[test]
    fn drops_code_blocks() {
        let text = "Вот решение:\n```rust\nfn main() {}\n```\nГотово.";
        let out = to_speakable(text);
        assert!(!out.contains("fn main"), "got: {out}");
        assert!(out.contains(CODE_PLACEHOLDER), "got: {out}");
        assert!(out.contains("Готово"));
    }

    #[test]
    fn drops_inline_markup() {
        let out = to_speakable("## Заголовок\n**жирный** и `код` и _курсив_");
        assert_eq!(out, "Заголовок жирный и код и курсив");
    }

    #[test]
    fn keeps_link_text_drops_url() {
        let out = to_speakable("смотри [документацию](https://example.com/docs)");
        assert_eq!(out, "смотри документацию");
    }

    #[test]
    fn shortens_long_paths() {
        let out = to_speakable("файл лежит в C:/Users/sosa/Documents/doc.txt");
        assert!(out.ends_with("doc.txt"), "got: {out}");
        assert!(!out.contains("Users"), "got: {out}");
    }

    #[test]
    fn leaves_urls_alone() {
        let out = to_speakable("открой https://example.com/a/b/c");
        assert!(out.contains("https://example.com/a/b/c"), "got: {out}");
    }

    #[test]
    fn drops_table_rulers() {
        let out = to_speakable("| имя | тип |\n|---|---|\n| файл | текст |");
        assert!(!out.contains("---"), "got: {out}");
        assert!(out.contains("файл"));
    }

    #[test]
    fn flattens_bullets_and_whitespace() {
        let out = to_speakable("- первый\n- второй\n\n\n  третий");
        assert_eq!(out, "первый второй третий");
    }

    #[test]
    fn the_line_keeping_form_has_the_same_words_on_separate_lines() {
        let out = to_speakable_lines("## Заголовок\n- первый\n- второй\n\n\n  третий  пункт");
        assert_eq!(out, "Заголовок\nпервый\nвторой\nтретий пункт");
    }

    #[test]
    fn the_line_keeping_form_still_drops_code_and_shortens_paths() {
        let out = to_speakable_lines(
            "Файл C:/Users/sosa/Documents/doc.txt\n```\nlet x = 1;\n```\nГотово.",
        );
        assert!(out.starts_with("Файл doc.txt\n"), "{out}");
        assert!(!out.contains("let x"), "{out}");
        assert!(out.ends_with("Готово."), "{out}");
    }

    fn lines(text: &str) -> String {
        to_speakable_lines(text)
    }

    #[test]
    fn a_path_is_spoken_as_its_file_name_in_every_style() {
        for (said, expected) in [
            (
                r"Файл C:\Users\docs\report.txt готов",
                "Файл report.txt готов",
            ),
            (
                "Файл C:/Users/docs/report.txt готов",
                "Файл report.txt готов",
            ),
            (
                r"Файл \\server\share\report.txt готов",
                "Файл report.txt готов",
            ),
            ("Файл /home/sosa/report.txt готов", "Файл report.txt готов"),
            ("Файл ~/Documents/report.txt готов", "Файл report.txt готов"),
            ("Файл (src/voice/mod.rs) готов", "Файл (mod.rs) готов"),
            (
                r#"Файл "C:\Program Files\App\run me.exe" готов"#,
                "Файл run me.exe готов",
            ),
            ("Файл «/home/my docs/a b.txt» готов", "Файл a b.txt готов"),
        ] {
            assert_eq!(lines(said), expected, "{said}");
        }
    }

    #[test]
    fn a_bare_folder_is_spoken_as_its_last_component() {
        assert_eq!(lines(r"Папка C:\Users\docs, готово"), "Папка docs, готово");
        assert_eq!(lines("Папка /var/log/."), "Папка log.");
        assert_eq!(lines("Папка ~/Downloads/ пуста"), "Папка Downloads пуста");
    }

    #[test]
    fn a_link_is_spoken_as_its_host_only() {
        for (said, expected) in [
            ("ссылка https://example.com/a.", "ссылка example.com."),
            (
                "ссылка (https://www.Example.com:8080/a/b?x=1#top)",
                "ссылка (example.com)",
            ),
            (
                "ссылка <http://user@host.org/x>, дальше",
                "ссылка <host.org>, дальше",
            ),
            ("ссылка www.example.com/page!", "ссылка example.com!"),
        ] {
            assert_eq!(lines(said), expected, "{said}");
        }
    }

    #[test]
    fn slashes_that_are_not_paths_are_left_alone() {
        for text in [
            "Пиши а.иванов@mail.ru или b@x.org",
            "Скорость 60 км/ч, ветер 5 м/с",
            "Температура 3°/-5°, и/или дождь",
            "Осталось 1/2 часа",
            "Дата 12/05/2024 и 05/12",
            "Пиши и/или звони",
        ] {
            assert_eq!(lines(text), text, "{text}");
        }
    }

    #[test]
    fn a_file_name_keeps_its_underscores() {
        assert_eq!(
            lines("Файл C:\\docs\\my_report_final.txt готов"),
            "Файл my_report_final.txt готов"
        );
    }

    #[test]
    fn the_system_form_leaves_a_private_use_character_in_the_text_alone() {
        let text = format!("a{}b", BACKSLASH_MARK);
        assert_eq!(to_speakable(&text), text);
    }

    #[test]
    fn a_code_span_that_is_one_path_with_spaces_is_reduced_to_its_last_component() {
        for (path, name) in [
            (r"C:\Program Files\x.exe", "x.exe"),
            (
                r"C:\Users\Иван Петров\Мои документы\отчёт за май.txt",
                "отчёт за май.txt",
            ),
            ("/home/my docs/a b.txt", "a b.txt"),
        ] {
            assert_eq!(code_path_name(path).as_deref(), Some(name), "{path}");
        }
    }

    #[test]
    fn a_code_span_with_a_command_is_not_one_path() {
        for command in [
            r"cd C:\a\b && dir",
            "ls /usr/bin | grep x",
            "/usr/bin/ls -la /tmp/x",
            "/usr/bin/ls /home/x",
            r"C:\a\tool.exe C:\b\c.txt",
            "/project add a/b",
        ] {
            assert_eq!(code_path_name(command), None, "{command}");
        }
    }

    #[test]
    fn plain_sentence_survives_untouched() {
        let text = "В текущей папке 6 файлов.";
        assert_eq!(to_speakable(text), text);
    }
}
