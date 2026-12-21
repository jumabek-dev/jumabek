use crate::voice::sentences::Lang;

const VERSION_WORDS: &[&str] = &[
    "версия",
    "версии",
    "версию",
    "версией",
    "version",
    "ver",
    "build",
    "сборка",
    "сборки",
    "релиз",
    "release",
    "v",
];

const SCORE_WORDS: &[&str] = &[
    "счёт",
    "счет",
    "счётом",
    "счетом",
    "score",
    "scored",
    "есеп",
    "есебі",
];

const RU_PREPOSITIONS: &[&str] = &[
    "до",
    "около",
    "в",
    "на",
    "к",
    "примерно",
    "порядка",
    "при",
    "по",
    "за",
    "свыше",
    "более",
    "менее",
    "выше",
    "ниже",
    "с",
    "со",
    "из",
    "через",
    "после",
    "перед",
];

const EN_JOINING_WORDS: &[&str] = &[
    "to", "until", "till", "than", "under", "over", "above", "below", "by",
];

const KK_NOW_FILLERS: &[&str] = &["сағат", "уақыт", "тура", "дәл", "таңғы", "түнгі", "кешкі"];

const KK_ABLATIVE_HOURS: [&str; 13] = [
    "",
    "бірден",
    "екіден",
    "үштен",
    "төрттен",
    "бестен",
    "алтыдан",
    "жетіден",
    "сегізден",
    "тоғыздан",
    "оннан",
    "он бірден",
    "он екіден",
];

#[derive(Clone, Copy, PartialEq)]
enum Sign {
    Minus,
    Plus,
}

#[derive(Clone, Copy, PartialEq)]
enum Scale {
    Celsius,
    Fahrenheit,
}

#[derive(Clone, Copy, PartialEq)]
enum Unit {
    Degree(Option<Scale>),
    Percent,
}

#[derive(Clone, Copy, PartialEq)]
enum Context {
    Yes,
    WithUnit,
    No,
}

#[derive(Clone, Copy)]
struct Lead {
    sign: Sign,
    digits: usize,
    spaced: bool,
}

struct Num {
    int: String,
    frac: Option<String>,
}

enum Parsed {
    Number(Num, usize),
    Opaque(usize),
}

struct Time {
    hours: u64,
    minutes: u64,
    end: usize,
}

enum TimeRead {
    At(Time),
    Opaque(usize),
}

pub fn spoken(text: &str, lang: Lang) -> String {
    let chars: Vec<char> = text.chars().collect();
    let guarded = guard(&chars);
    let mut out = String::with_capacity(text.len() + 16);
    let mut i = 0;

    while i < chars.len() {
        if !guarded[i]
            && let Some((said, next)) = phrase(&chars, i, lang)
        {
            out.push_str(&said);
            i = next;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }

    out
}

fn guard(chars: &[char]) -> Vec<bool> {
    let mut guarded = vec![false; chars.len()];
    let mut i = 0;

    while i < chars.len() {
        if chars[i].is_whitespace() {
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && !chars[i].is_whitespace() {
            i += 1;
        }
        let token: String = chars[start..i].iter().collect();
        if is_technical(&token) {
            guarded[start..i].fill(true);
        }
    }

    guarded
}

fn is_technical(token: &str) -> bool {
    let inner = token.trim_matches(|c: char| {
        matches!(
            c,
            '(' | ')'
                | '['
                | ']'
                | '{'
                | '}'
                | '"'
                | '\''
                | '«'
                | '»'
                | '“'
                | '”'
                | ','
                | ';'
                | ':'
                | '!'
                | '?'
                | '.'
        )
    });
    if inner.contains(['/', '\\', '@']) {
        return inner.contains(['\\', '@', ':'])
            || (!inner.contains(['\u{b0}', '%'])
                && inner
                    .chars()
                    .any(|c| c.is_ascii_alphabetic() && !matches!(c, 'C' | 'F')));
    }

    let parts: Vec<&str> = inner.split('.').collect();
    if parts.len() < 2 || parts.iter().any(|p| p.is_empty()) {
        return false;
    }
    if parts.len() >= 3 {
        return parts.iter().all(|p| {
            p.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
        });
    }
    parts
        .iter()
        .any(|p| p.chars().any(|c| c.is_ascii_alphabetic()))
        && parts.iter().all(|p| {
            p.chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-'))
        })
}

fn is_wordish(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\u{a0}' | '\u{2009}' | '\u{202f}')
}

fn is_digit_at(chars: &[char], at: usize) -> bool {
    chars.get(at).is_some_and(char::is_ascii_digit)
}

fn skip_spaces(chars: &[char], at: &mut usize) -> usize {
    let from = *at;
    while chars.get(*at).is_some_and(|c| is_space(*c)) {
        *at += 1;
    }
    *at - from
}

fn sign_char(c: char) -> Option<Sign> {
    match c {
        '-' | '\u{2212}' | '\u{2013}' | '\u{2011}' => Some(Sign::Minus),
        '+' => Some(Sign::Plus),
        _ => None,
    }
}

fn lead_at(chars: &[char], i: usize) -> Option<Lead> {
    let sign = sign_char(chars[i])?;
    if is_digit_at(chars, i + 1) {
        return Some(Lead {
            sign,
            digits: i + 1,
            spaced: false,
        });
    }
    if chars[i] == '\u{2212}' && chars.get(i + 1) == Some(&' ') && is_digit_at(chars, i + 2) {
        return Some(Lead {
            sign,
            digits: i + 2,
            spaced: true,
        });
    }
    None
}

fn sign_context(chars: &[char], i: usize) -> Context {
    if i == 0 {
        return Context::Yes;
    }

    let prev = chars[i - 1];
    if prev.is_whitespace() {
        let strict = !matches!(chars[i], '\u{2212}' | '+');
        let digit_before = chars[..i]
            .iter()
            .rev()
            .find(|c| !c.is_whitespace())
            .is_some_and(char::is_ascii_digit);
        return if strict && digit_before {
            Context::WithUnit
        } else {
            Context::Yes
        };
    }

    if matches!(
        prev,
        '(' | '['
            | '{'
            | '«'
            | '"'
            | '“'
            | '„'
            | ':'
            | ';'
            | ','
            | '='
            | '~'
            | '\u{2248}'
            | '\u{2014}'
            | '*'
            | '/'
            | '\u{2026}'
    ) {
        Context::Yes
    } else {
        Context::No
    }
}

fn attached(chars: &[char], at: usize) -> bool {
    if at == 0 {
        return false;
    }
    let prev = chars[at - 1];
    let before = at.checked_sub(2).map(|p| chars[p]);
    if is_wordish(prev) {
        return true;
    }
    match prev {
        '.' | ',' | ':' => before.is_some_and(|c| c.is_ascii_digit()),
        '-' | '\u{2212}' | '\u{2013}' | '\u{2011}' | '+' => before.is_some_and(is_wordish),
        _ => false,
    }
}

fn previous_word(chars: &[char], at: usize) -> String {
    let mut end = at;
    while end > 0 && chars[end - 1].is_whitespace() {
        end -= 1;
    }
    let mut start = end;
    while start > 0 && chars[start - 1].is_alphabetic() {
        start -= 1;
    }
    chars[start..end].iter().collect::<String>().to_lowercase()
}

fn follows_word(chars: &[char], at: usize, words: &[&str]) -> bool {
    let word = previous_word(chars, at);
    !word.is_empty() && words.contains(&word.as_str())
}

fn says_it_is_now(chars: &[char], at: usize, end: usize) -> bool {
    let mut stop = end;
    while chars.get(stop).is_some_and(|c| is_space(*c)) {
        stop += 1;
    }
    let closes = chars
        .get(stop)
        .is_none_or(|c| matches!(c, '.' | ',' | '!' | '?' | ';'));
    if !closes {
        return false;
    }

    let mut cursor = at;
    loop {
        let word = previous_word(chars, cursor);
        if word == "қазір" {
            return true;
        }
        if !KK_NOW_FILLERS.contains(&word.as_str()) {
            return false;
        }
        while cursor > 0 && chars[cursor - 1].is_whitespace() {
            cursor -= 1;
        }
        cursor -= word.chars().count();
    }
}

fn run_end(chars: &[char], from: usize) -> usize {
    let mut end = from;
    loop {
        let digit = is_digit_at(chars, end);
        let separator = matches!(chars.get(end), Some('.' | ',')) && is_digit_at(chars, end + 1);
        if !digit && !separator {
            return end;
        }
        end += 1;
    }
}

fn parse_number(chars: &[char], at: usize, allow_date: bool) -> Parsed {
    let mut end = at;
    while is_digit_at(chars, end) {
        end += 1;
    }
    let mut int: String = chars[at..end].iter().collect();

    if int.len() <= 3 {
        while chars.get(end).is_some_and(|c| is_space(*c))
            && (1..=3).all(|k| is_digit_at(chars, end + k))
            && !is_digit_at(chars, end + 4)
        {
            int.extend(&chars[end + 1..end + 4]);
            end += 4;
        }
    }

    let mut frac = None;

    if matches!(chars.get(end), Some('.' | ',')) && is_digit_at(chars, end + 1) {
        let first = end + 1;
        let mut last = first;
        while is_digit_at(chars, last) {
            last += 1;
        }
        let digits = last - first;

        let continues = matches!(chars.get(last), Some('.' | ',')) && is_digit_at(chars, last + 1);
        if continues {
            return Parsed::Opaque(run_end(chars, last));
        }
        if chars[end] == ',' && digits == 3 && int.len() <= 3 {
            return Parsed::Opaque(last);
        }
        if allow_date
            && chars[end] == '.'
            && chars.get(last) == Some(&'.')
            && is_day_and_month(&int, digits, chars, first, last)
        {
            return Parsed::Opaque(last);
        }

        frac = Some(chars[first..last].iter().collect());
        end = last;
    }

    if chars
        .get(end)
        .is_some_and(|c| c.is_alphabetic() && *c != '\u{ba}')
    {
        return Parsed::Opaque(end);
    }
    Parsed::Number(Num { int, frac }, end)
}

fn is_day_and_month(day: &str, digits: usize, chars: &[char], first: usize, last: usize) -> bool {
    if day.len() > 2 || digits != 2 {
        return false;
    }
    let month: String = chars[first..last].iter().collect();
    day.parse::<u32>().is_ok_and(|d| (1..=31).contains(&d))
        && month.parse::<u32>().is_ok_and(|m| (1..=12).contains(&m))
}

fn unit_at(chars: &[char], end: usize) -> Option<(Unit, usize)> {
    let mut at = end;
    skip_spaces(chars, &mut at);

    match chars.get(at) {
        Some('%') => Some((Unit::Percent, at + 1)),
        Some('\u{2103}') => Some((Unit::Degree(Some(Scale::Celsius)), at + 1)),
        Some('\u{2109}') => Some((Unit::Degree(Some(Scale::Fahrenheit)), at + 1)),
        Some('\u{b0}' | '\u{ba}' | '\u{2da}') => {
            let next = at + 1;
            let scale = match chars.get(next) {
                Some('C' | '\u{421}') => Some(Scale::Celsius),
                Some('F' | '\u{424}') => Some(Scale::Fahrenheit),
                _ => None,
            };
            let spelled =
                scale.is_some() && !chars.get(next + 1).is_some_and(|c| c.is_alphabetic());
            if spelled {
                Some((Unit::Degree(scale), next + 1))
            } else {
                Some((Unit::Degree(None), next))
            }
        }
        _ => None,
    }
}

fn suffix_after(chars: &[char], at: usize) -> Option<(String, usize)> {
    if !matches!(chars.get(at), Some('-' | '\u{2011}')) {
        return None;
    }
    let mut stop = at + 1;
    while chars.get(stop).is_some_and(|c| c.is_alphabetic()) {
        stop += 1;
    }
    (stop > at + 1).then(|| (chars[at + 1..stop].iter().collect(), stop))
}

fn phrase(chars: &[char], i: usize, lang: Lang) -> Option<(String, usize)> {
    let lead = lead_at(chars, i);
    let start = lead.map_or(i, |l| l.digits);
    if !is_digit_at(chars, start) {
        return None;
    }
    let sign = lead.map(|l| l.sign);
    let context = if lead.is_some() {
        sign_context(chars, i)
    } else {
        Context::Yes
    };
    if context == Context::No {
        return None;
    }
    if lead.is_none() && attached(chars, start) {
        return None;
    }

    let (num, end) = match parse_number(chars, start, lead.is_none()) {
        Parsed::Number(num, end) => (num, end),
        Parsed::Opaque(end) => return Some((chars[i..end].iter().collect(), end)),
    };

    if let Some(found) = range(chars, i, sign, &num, end, lang) {
        return Some(found);
    }
    if sign.is_none()
        && let Some(found) = clock(chars, i, &num, end, lang)
    {
        return Some(found);
    }

    let unit = unit_at(chars, end);
    if let Some(lead) = lead {
        let bare = !lead.spaced && context == Context::Yes && lead.sign == Sign::Minus;
        if unit.is_none() && !bare {
            return None;
        }
    }

    if let Some((unit, after)) = unit {
        return Some(with_unit(chars, sign, &num, unit, after, lang));
    }

    match sign {
        Some(_) => Some((
            format!("{}{}", sign_word(sign, lang), render(&num, lang)),
            end,
        )),
        None if num.frac.is_some() && !follows_word(chars, i, VERSION_WORDS) => {
            Some((render(&num, lang), end))
        }
        None => Some((chars[i..end].iter().collect(), end)),
    }
}

fn with_unit(
    chars: &[char],
    sign: Option<Sign>,
    num: &Num,
    unit: Unit,
    after: usize,
    lang: Lang,
) -> (String, usize) {
    let lead = sign_word(sign, lang);
    let suffix = suffix_after(chars, after);

    match (lang, unit, suffix) {
        (Lang::Ru, Unit::Percent, Some((tail, stop)))
            if num.frac.is_none() && tail.starts_with('н') =>
        {
            (format!("{lead}{}-процент{tail}", num.int), stop)
        }
        (Lang::Kk, _, Some((tail, stop))) => (
            format!(
                "{lead}{} {}{tail}",
                render(num, lang),
                counted(num, unit, lang, false)
            ),
            stop,
        ),
        _ => (
            format!(
                "{lead}{} {}",
                render(num, lang),
                counted(num, unit, lang, false)
            ),
            after,
        ),
    }
}

fn separator_at(chars: &[char], at: usize) -> Option<usize> {
    match chars.get(at)? {
        '-' | '\u{2013}' | '\u{2014}' | '\u{2011}' | '\u{2026}' => Some(1),
        '.' if chars.get(at + 1) == Some(&'.') => Some(if chars.get(at + 2) == Some(&'.') {
            3
        } else {
            2
        }),
        _ => None,
    }
}

fn magnitude(num: &Num) -> f64 {
    let text = match &num.frac {
        Some(frac) => format!("{}.{}", num.int, frac),
        None => num.int.clone(),
    };
    text.parse().unwrap_or(0.0)
}

fn range(
    chars: &[char],
    from: usize,
    first_sign: Option<Sign>,
    first: &Num,
    end: usize,
    lang: Lang,
) -> Option<(String, usize)> {
    let opening = unit_at(chars, end);
    let mut at = opening.map_or(end, |(_, after)| after);
    let before = skip_spaces(chars, &mut at);
    let dash = chars.get(at).copied();
    at += separator_at(chars, at)?;
    let after = skip_spaces(chars, &mut at);
    if (before == 0) != (after == 0) {
        return None;
    }

    let mut second_sign = chars.get(at).and_then(|c| sign_char(*c));
    if second_sign.is_some() {
        at += 1;
    }
    if !is_digit_at(chars, at) {
        return None;
    }
    let Parsed::Number(second, after_second) = parse_number(chars, at, false) else {
        return None;
    };
    let (closing, finish) = unit_at(chars, after_second)?;
    let unit = match (opening, closing) {
        (Some((Unit::Percent, _)), Unit::Percent) => Unit::Percent,
        (Some((Unit::Degree(a), _)), Unit::Degree(b)) => Unit::Degree(b.or(a)),
        (None, unit) => unit,
        _ => return None,
    };

    let forecast = first_sign == Some(Sign::Minus)
        && second_sign.is_none()
        && before == 0
        && matches!(dash, Some('-' | '\u{2013}' | '\u{2011}'))
        && matches!(unit, Unit::Degree(_))
        && magnitude(&second) > magnitude(first);
    if forecast {
        second_sign = Some(Sign::Minus);
    }

    let noun = counted(&second, unit, lang, true);
    let a = format!("{}{}", sign_word(first_sign, lang), render(first, lang));
    let b = format!("{}{}", sign_word(second_sign, lang), render(&second, lang));
    let preceding = previous_word(chars, from);
    let said = match lang {
        Lang::Ru if preceding == "от" => format!("{a} до {b} {noun}"),
        Lang::Ru if RU_PREPOSITIONS.contains(&preceding.as_str()) => {
            format!("{a}, {b} {noun}")
        }
        Lang::Ru => format!("от {a} до {b} {noun}"),
        Lang::Kk => format!("{a} бен {b} {noun} аралығында"),
        Lang::En if preceding == "between" => format!("{a} and {b} {noun}"),
        Lang::En if EN_JOINING_WORDS.contains(&preceding.as_str()) => {
            format!("{a}, {b} {noun}")
        }
        Lang::En => format!("{a} to {b} {noun}"),
    };
    Some((said, finish))
}

fn read_time(chars: &[char], num: &Num, end: usize) -> Option<TimeRead> {
    if num.frac.is_some() || num.int.len() > 2 || chars.get(end) != Some(&':') {
        return None;
    }
    if !is_digit_at(chars, end + 1) || !is_digit_at(chars, end + 2) || is_digit_at(chars, end + 3) {
        return None;
    }

    if chars.get(end + 3) == Some(&':') && is_digit_at(chars, end + 4) {
        let mut stop = end + 4;
        while is_digit_at(chars, stop)
            || (chars.get(stop) == Some(&':') && is_digit_at(chars, stop + 1))
        {
            stop += 1;
        }
        return Some(TimeRead::Opaque(stop));
    }

    let hours: u64 = num.int.parse().ok()?;
    let minutes: u64 = chars[end + 1..end + 3]
        .iter()
        .collect::<String>()
        .parse()
        .ok()?;
    if hours > 23 || minutes > 59 {
        return None;
    }
    Some(TimeRead::At(Time {
        hours,
        minutes,
        end: end + 3,
    }))
}

fn clock(
    chars: &[char],
    from: usize,
    num: &Num,
    end: usize,
    lang: Lang,
) -> Option<(String, usize)> {
    let first = match read_time(chars, num, end)? {
        TimeRead::Opaque(stop) => return Some((chars[from..stop].iter().collect(), stop)),
        TimeRead::At(time) => time,
    };
    if follows_word(chars, from, SCORE_WORDS) {
        return Some((chars[from..first.end].iter().collect(), first.end));
    }

    if let Some(found) = clock_range(chars, from, &first, lang) {
        return Some(found);
    }

    let suffix = if lang == Lang::Kk {
        suffix_after(chars, first.end)
    } else {
        None
    };
    let (tail, stop) = suffix.unwrap_or((String::new(), first.end));

    let said = match lang {
        Lang::Ru => ru_time(&first),
        Lang::Kk => kk_time(
            &first,
            previous_word(chars, from) == "сағат",
            tail.is_empty() && says_it_is_now(chars, from, first.end),
            &tail,
        ),
        Lang::En => english_time(chars, &first),
    };
    Some((said, stop))
}

fn clock_range(chars: &[char], from: usize, first: &Time, lang: Lang) -> Option<(String, usize)> {
    let mut at = first.end;
    let before = skip_spaces(chars, &mut at);
    if !matches!(
        chars.get(at),
        Some('-' | '\u{2013}' | '\u{2014}' | '\u{2011}')
    ) {
        return None;
    }
    at += 1;
    let after = skip_spaces(chars, &mut at);
    if (before == 0) != (after == 0) || !is_digit_at(chars, at) {
        return None;
    }
    let Parsed::Number(num, end) = parse_number(chars, at, false) else {
        return None;
    };
    let TimeRead::At(second) = read_time(chars, &num, end)? else {
        return None;
    };

    let preceding = previous_word(chars, from);
    let said = match lang {
        Lang::Ru => {
            let (a, b) = (ru_time(first), ru_time(&second));
            match preceding.as_str() {
                "с" | "от" => format!("{a} до {b}"),
                "до" => format!("{a}, {b}"),
                word if RU_PREPOSITIONS.contains(&word) => format!("{a} до {b}"),
                _ => format!("с {a} до {b}"),
            }
        }
        Lang::Kk => format!(
            "{} мен {} аралығында",
            kk_time(first, preceding == "сағат", false, ""),
            kk_time(&second, false, false, "")
        ),
        Lang::En => {
            let (a, b) = (english_time(chars, first), english_time(chars, &second));
            match preceding.as_str() {
                "from" => format!("{a} to {b}"),
                "between" => format!("{a} and {b}"),
                word if EN_JOINING_WORDS.contains(&word) => format!("{a}, {b}"),
                "at" | "in" | "on" | "around" | "about" => format!("{a} to {b}"),
                _ => format!("from {a} to {b}"),
            }
        }
    };
    Some((said, second.end))
}

fn ru_time(time: &Time) -> String {
    let hour = format!(
        "{} {}",
        time.hours,
        ["час", "часа", "часов"][ru_plural(time.hours).min(2)]
    );
    if time.minutes == 0 {
        hour
    } else {
        format!(
            "{} {} {}",
            hour,
            ru_words(time.minutes, true),
            ["минута", "минуты", "минут"][ru_plural(time.minutes).min(2)]
        )
    }
}

fn kk_time(time: &Time, after_hour_word: bool, now: bool, tail: &str) -> String {
    let (hours, minutes) = (time.hours, time.minutes);
    let hour = kk_words(hours);
    let body = if minutes == 0 {
        if after_hour_word {
            hour
        } else {
            format!("сағат {hour}")
        }
    } else if minutes == 30 && (1..=12).contains(&hours) {
        format!("{hour} жарым")
    } else if now && (1..=12).contains(&hours) && (1..30).contains(&minutes) {
        return format!(
            "{} {} минут өтті",
            KK_ABLATIVE_HOURS[hours as usize],
            kk_words(minutes)
        );
    } else if minutes < 10 {
        format!("{hour} нөл {}", kk_words(minutes))
    } else {
        format!("{hour} {}", kk_words(minutes))
    };
    format!("{body}{tail}")
}

fn english_time(chars: &[char], time: &Time) -> String {
    let (hours, minutes) = (time.hours, time.minutes);
    let mut at = time.end;
    skip_spaces(chars, &mut at);
    let mut meridiem = false;
    if matches!(chars.get(at), Some('a' | 'p' | 'A' | 'P')) {
        let mut next = at + 1;
        if chars.get(next) == Some(&'.') {
            next += 1;
        }
        if matches!(chars.get(next), Some('m' | 'M')) {
            next += 1;
            if chars.get(next) == Some(&'.') {
                next += 1;
            }
            meridiem = !chars.get(next).is_some_and(|c| c.is_alphanumeric());
        }
    }

    match minutes {
        0 if meridiem => format!("{hours}"),
        0 if hours == 0 => "midnight".to_string(),
        0 => format!("{hours} o'clock"),
        1..=9 => format!("{hours} oh {minutes}"),
        _ => format!("{hours} {minutes}"),
    }
}

fn sign_word(sign: Option<Sign>, lang: Lang) -> &'static str {
    match (sign, lang) {
        (None, _) => "",
        (Some(Sign::Minus), Lang::En) => "minus ",
        (Some(Sign::Minus), _) => "минус ",
        (Some(Sign::Plus), Lang::En) => "plus ",
        (Some(Sign::Plus), _) => "плюс ",
    }
}

fn counted(num: &Num, unit: Unit, lang: Lang, many: bool) -> String {
    let scale = match unit {
        Unit::Degree(Some(scale)) => Some(scale),
        _ => None,
    };

    match lang {
        Lang::Ru => {
            let form = if many { 2 } else { ru_form(num) };
            let noun = match unit {
                Unit::Degree(_) => ["градус", "градуса", "градусов", "градуса"][form],
                Unit::Percent => ["процент", "процента", "процентов", "процента"][form],
            };
            let scale = match scale {
                Some(Scale::Celsius) => " Цельсия",
                Some(Scale::Fahrenheit) => " Фаренгейта",
                None => "",
            };
            format!("{noun}{scale}")
        }
        Lang::Kk => {
            let noun = match unit {
                Unit::Degree(_) => "градус",
                Unit::Percent => "пайыз",
            };
            let scale = match scale {
                Some(Scale::Fahrenheit) => " Фаренгейт",
                _ => "",
            };
            format!("{noun}{scale}")
        }
        Lang::En => {
            let noun = match unit {
                Unit::Degree(_) if !many && is_one(num) => "degree",
                Unit::Degree(_) => "degrees",
                Unit::Percent => "percent",
            };
            let scale = match scale {
                Some(Scale::Celsius) => " Celsius",
                Some(Scale::Fahrenheit) => " Fahrenheit",
                None => "",
            };
            format!("{noun}{scale}")
        }
    }
}

fn is_one(num: &Num) -> bool {
    num.frac.is_none() && num.int.trim_start_matches('0') == "1"
}

fn ru_form(num: &Num) -> usize {
    if num.frac.is_some() {
        return 3;
    }
    let tail = &num.int[num.int.len().saturating_sub(2)..];
    ru_plural(tail.parse().unwrap_or(0))
}

fn ru_plural(n: u64) -> usize {
    if (11..=19).contains(&(n % 100)) {
        return 2;
    }
    match n % 10 {
        1 => 0,
        2..=4 => 1,
        _ => 2,
    }
}

fn render(num: &Num, lang: Lang) -> String {
    let whole: Option<u64> = num.int.parse().ok().filter(|n| *n <= 999_999);

    match (&num.frac, lang) {
        (None, Lang::Kk) => whole.map_or_else(|| num.int.clone(), kk_words),
        (None, _) => num.int.clone(),
        (Some(frac), Lang::En) => {
            let digits: Vec<String> = frac.chars().map(String::from).collect();
            format!("{} point {}", num.int, digits.join(" "))
        }
        (Some(frac), Lang::Ru) => {
            ru_decimal(whole, frac).unwrap_or_else(|| format!("{},{}", num.int, frac))
        }
        (Some(frac), Lang::Kk) => {
            kk_decimal(whole, frac).unwrap_or_else(|| format!("{},{}", num.int, frac))
        }
    }
}

fn ru_decimal(whole: Option<u64>, frac: &str) -> Option<String> {
    let whole = whole?;
    if frac.len() > 3 {
        return None;
    }
    let part: u64 = frac.parse().ok()?;
    let singular = part % 10 == 1 && part % 100 != 11;
    let whole_word = if whole % 10 == 1 && whole % 100 != 11 {
        "целая"
    } else {
        "целых"
    };
    let part_word = match (frac.len(), singular) {
        (1, true) => "десятая",
        (1, false) => "десятых",
        (2, true) => "сотая",
        (2, false) => "сотых",
        (_, true) => "тысячная",
        (_, false) => "тысячных",
    };
    Some(format!(
        "{} {} {} {}",
        ru_words(whole, true),
        whole_word,
        ru_words(part, true),
        part_word
    ))
}

fn kk_decimal(whole: Option<u64>, frac: &str) -> Option<String> {
    let whole = whole?;
    if frac.len() > 3 {
        return None;
    }
    let part: u64 = frac.parse().ok()?;
    let denominator = ["оннан", "жүзден", "мыңнан"][frac.len() - 1];
    Some(format!(
        "{} бүтін {} {}",
        kk_words(whole),
        denominator,
        kk_words(part)
    ))
}

const RU_ONES: [&str; 10] = [
    "ноль",
    "один",
    "два",
    "три",
    "четыре",
    "пять",
    "шесть",
    "семь",
    "восемь",
    "девять",
];
const RU_ONES_FEMININE: [&str; 3] = ["ноль", "одна", "две"];
const RU_TEENS: [&str; 10] = [
    "десять",
    "одиннадцать",
    "двенадцать",
    "тринадцать",
    "четырнадцать",
    "пятнадцать",
    "шестнадцать",
    "семнадцать",
    "восемнадцать",
    "девятнадцать",
];
const RU_TENS: [&str; 10] = [
    "",
    "",
    "двадцать",
    "тридцать",
    "сорок",
    "пятьдесят",
    "шестьдесят",
    "семьдесят",
    "восемьдесят",
    "девяносто",
];
const RU_HUNDREDS: [&str; 10] = [
    "",
    "сто",
    "двести",
    "триста",
    "четыреста",
    "пятьсот",
    "шестьсот",
    "семьсот",
    "восемьсот",
    "девятьсот",
];

pub(crate) fn ru_words(n: u64, feminine: bool) -> String {
    if n == 0 {
        return RU_ONES[0].to_string();
    }

    let mut parts: Vec<&str> = Vec::new();
    let thousands = n / 1000;
    if thousands > 0 {
        ru_below_thousand(thousands, true, &mut parts);
        parts.push(["тысяча", "тысячи", "тысяч"][ru_plural(thousands).min(2)]);
    }
    ru_below_thousand(n % 1000, feminine, &mut parts);
    parts.join(" ")
}

fn ru_below_thousand(n: u64, feminine: bool, parts: &mut Vec<&'static str>) {
    if n == 0 {
        return;
    }
    let hundreds = (n / 100) as usize;
    if hundreds > 0 {
        parts.push(RU_HUNDREDS[hundreds]);
    }
    let rest = (n % 100) as usize;
    if (10..20).contains(&rest) {
        parts.push(RU_TEENS[rest - 10]);
        return;
    }
    if rest >= 20 {
        parts.push(RU_TENS[rest / 10]);
    }
    let unit = rest % 10;
    if unit > 0 {
        parts.push(if feminine && unit <= 2 {
            RU_ONES_FEMININE[unit]
        } else {
            RU_ONES[unit]
        });
    }
}

const KK_ONES: [&str; 10] = [
    "нөл",
    "бір",
    "екі",
    "үш",
    "төрт",
    "бес",
    "алты",
    "жеті",
    "сегіз",
    "тоғыз",
];
const KK_TENS: [&str; 10] = [
    "",
    "он",
    "жиырма",
    "отыз",
    "қырық",
    "елу",
    "алпыс",
    "жетпіс",
    "сексен",
    "тоқсан",
];

pub(crate) fn kk_words(n: u64) -> String {
    if n == 0 {
        return KK_ONES[0].to_string();
    }

    let mut parts: Vec<&str> = Vec::new();
    let thousands = n / 1000;
    if thousands == 1 {
        parts.push("мың");
    } else if thousands > 1 {
        kk_below_thousand(thousands, &mut parts);
        parts.push("мың");
    }
    kk_below_thousand(n % 1000, &mut parts);
    parts.join(" ")
}

fn kk_below_thousand(n: u64, parts: &mut Vec<&'static str>) {
    let hundreds = (n / 100) as usize;
    if hundreds > 1 {
        parts.push(KK_ONES[hundreds]);
    }
    if hundreds > 0 {
        parts.push("жүз");
    }
    let tens = ((n % 100) / 10) as usize;
    if tens > 0 {
        parts.push(KK_TENS[tens]);
    }
    let unit = (n % 10) as usize;
    if unit > 0 {
        parts.push(KK_ONES[unit]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ru(text: &str) -> String {
        spoken(text, Lang::Ru)
    }

    fn kk(text: &str) -> String {
        spoken(text, Lang::Kk)
    }

    fn en(text: &str) -> String {
        spoken(text, Lang::En)
    }

    #[test]
    fn russian_degrees_agree_with_the_number() {
        for (text, said) in [
            ("1°", "1 градус"),
            ("2°", "2 градуса"),
            ("5°", "5 градусов"),
            ("11°", "11 градусов"),
            ("12°", "12 градусов"),
            ("21°", "21 градус"),
            ("22°", "22 градуса"),
            ("0°", "0 градусов"),
            ("100°", "100 градусов"),
            ("101°", "101 градус"),
        ] {
            assert_eq!(ru(text), said, "{text}");
        }
    }

    #[test]
    fn russian_percent_agrees_with_the_number() {
        for (text, said) in [
            ("1%", "1 процент"),
            ("2%", "2 процента"),
            ("5%", "5 процентов"),
            ("11%", "11 процентов"),
            ("21%", "21 процент"),
            ("22%", "22 процента"),
            ("45 %", "45 процентов"),
        ] {
            assert_eq!(ru(text), said, "{text}");
        }
    }

    #[test]
    fn a_minus_in_front_of_a_temperature_is_spoken_in_russian() {
        assert_eq!(ru("Сейчас -5°."), "Сейчас минус 5 градусов.");
        assert_eq!(
            ru("Сейчас \u{2212}5 \u{b0}C."),
            "Сейчас минус 5 градусов Цельсия."
        );
        assert_eq!(
            ru("Утром \u{2013}1°, днём +20°C"),
            "Утром минус 1 градус, днём плюс 20 градусов Цельсия"
        );
        assert_eq!(ru("(-2°)"), "(минус 2 градуса)");
        assert_eq!(ru("-5"), "минус 5");
    }

    #[test]
    fn a_degree_sign_is_never_dropped_and_fahrenheit_is_named() {
        assert_eq!(ru("98°F"), "98 градусов Фаренгейта");
        assert_eq!(en("98°F"), "98 degrees Fahrenheit");
        assert_eq!(kk("98°F"), "тоқсан сегіз градус Фаренгейт");
        assert!(!ru("22 \u{b0}").contains('\u{b0}'));
        assert!(!kk("22 \u{b0}C").contains('\u{b0}'));
    }

    #[test]
    fn russian_decimals_are_spoken_with_feminine_fractions() {
        for (text, said) in [
            ("2,5%", "две целых пять десятых процента"),
            ("2,5°", "две целых пять десятых градуса"),
            ("1,5", "одна целая пять десятых"),
            ("0,25", "ноль целых двадцать пять сотых"),
            ("21,01", "двадцать одна целая одна сотая"),
            ("3.14", "три целых четырнадцать сотых"),
            ("Цена 4,5 доллара", "Цена четыре целых пять десятых доллара"),
            ("-2,5", "минус две целых пять десятых"),
            ("1.125", "одна целая сто двадцать пять тысячных"),
            ("1000,5", "одна тысяча целых пять десятых"),
        ] {
            assert_eq!(ru(text), said, "{text}");
        }
    }

    #[test]
    fn russian_clock_times_are_spoken_with_hours_and_minutes() {
        for (text, said) in [
            ("в 7:30", "в 7 часов тридцать минут"),
            ("в 07:05", "в 7 часов пять минут"),
            ("0:00", "0 часов"),
            ("1:00", "1 час"),
            ("2:01", "2 часа одна минута"),
            ("21:22", "21 час двадцать две минуты"),
            ("23:59", "23 часа пятьдесят девять минут"),
        ] {
            assert_eq!(ru(text), said, "{text}");
        }
    }

    #[test]
    fn russian_ranges_with_a_unit_are_spoken_from_to() {
        for (text, said) in [
            ("18–22°", "от 18 до 22 градусов"),
            ("18-22 °C", "от 18 до 22 градусов Цельсия"),
            ("18°–22°C", "от 18 до 22 градусов Цельсия"),
            ("5-7%", "от 5 до 7 процентов"),
            ("1 \u{2014} 2%", "от 1 до 2 процентов"),
            ("10-15°", "от 10 до 15 градусов"),
            ("10 - 15 °C", "от 10 до 15 градусов Цельсия"),
            ("около 5°-7°", "около 5, 7 градусов"),
        ] {
            assert_eq!(ru(text), said, "{text}");
        }
    }

    #[test]
    fn kazakh_numbers_are_spoken_in_words_and_nouns_stay_singular() {
        for (text, said) in [
            ("-5°", "минус бес градус"),
            ("\u{2212}1°", "минус бір градус"),
            ("0°", "нөл градус"),
            ("22°C", "жиырма екі градус"),
            ("+20°C", "плюс жиырма градус"),
            ("45%", "қырық бес пайыз"),
            ("2,5%", "екі бүтін оннан бес пайыз"),
            ("0,05%", "нөл бүтін жүзден бес пайыз"),
            ("18–22°", "он сегіз бен жиырма екі градус аралығында"),
            ("-3", "минус үш"),
            ("1250,5", "мың екі жүз елу бүтін оннан бес"),
        ] {
            assert_eq!(kk(text), said, "{text}");
        }
    }

    #[test]
    fn kazakh_half_hours_use_zharym_for_hours_one_to_twelve_and_a_pair_otherwise() {
        for (text, said) in [
            ("7:30", "жеті жарым"),
            ("12:30", "он екі жарым"),
            ("19:30", "он тоғыз отыз"),
            ("0:30", "нөл отыз"),
        ] {
            assert_eq!(kk(text), said, "{text}");
        }
    }

    #[test]
    fn kazakh_full_hours_say_saghat_once() {
        assert_eq!(kk("7:00"), "сағат жеті");
        assert_eq!(kk("Сағат 7:00"), "Сағат жеті");
        assert_eq!(kk("0:00"), "сағат нөл");
        assert_eq!(kk("Қазір сағат 7:00"), "Қазір сағат жеті");
    }

    #[test]
    fn kazakh_current_time_after_the_hour_says_how_many_minutes_have_passed() {
        for (text, said) in [
            ("Қазір 7:05", "Қазір жетіден бес минут өтті"),
            ("Қазір сағат 7:05", "Қазір сағат жетіден бес минут өтті"),
            ("Қазір 1:10", "Қазір бірден он минут өтті"),
            ("Қазір 10:29", "Қазір оннан жиырма тоғыз минут өтті"),
            ("Қазір 12:15", "Қазір он екіден он бес минут өтті"),
        ] {
            assert_eq!(kk(text), said, "{text}");
        }
    }

    #[test]
    fn kazakh_times_that_are_not_the_current_one_are_said_as_a_pair() {
        for (text, said) in [
            ("7:45", "жеті қырық бес"),
            ("7:05", "жеті нөл бес"),
            ("Кездесу 7:05", "Кездесу жеті нөл бес"),
            ("Қазір 7:45", "Қазір жеті қырық бес"),
            ("Қазір 19:05", "Қазір он тоғыз нөл бес"),
        ] {
            assert_eq!(kk(text), said, "{text}");
        }
    }

    #[test]
    fn a_case_suffix_after_a_kazakh_time_is_attached_without_the_hyphen() {
        assert_eq!(kk("7:30-да"), "жеті жарымда");
        assert_eq!(kk("7:05-те"), "жеті нөл бесте");
        assert_eq!(kk("Қазір 7:05-те"), "Қазір жеті нөл бесте");
    }

    #[test]
    fn time_ranges_are_spoken_from_to() {
        assert_eq!(ru("7:00-9:30"), "с 7 часов до 9 часов тридцать минут");
        assert_eq!(en("7:00-9:30"), "from 7 o'clock to 9 30");
        assert_eq!(
            kk("7:00\u{2013}9:30"),
            "сағат жеті мен тоғыз жарым аралығында"
        );
    }

    #[test]
    fn a_kazakh_time_is_the_current_one_only_when_now_leads_straight_to_it_and_the_clause_ends() {
        for (text, said) in [
            (
                "Қазір музыка қосамын, оятқыш 7:05",
                "Қазір музыка қосамын, оятқыш жеті нөл бес",
            ),
            (
                "Қазір есік жабылады, пойыз 8:15",
                "Қазір есік жабылады, пойыз сегіз он бес",
            ),
            (
                "Қазір оятқышты 7:05 қоямын",
                "Қазір оятқышты жеті нөл бес қоямын",
            ),
            ("Қазір кездесу 7:05", "Қазір кездесу жеті нөл бес"),
            ("Қазір 7:10 поезы кетті", "Қазір жеті он поезы кетті"),
            ("Қазір Алматыда 7:05.", "Қазір Алматыда жеті нөл бес."),
            ("Қазір 7:05", "Қазір жетіден бес минут өтті"),
            ("Қазір сағат 7:05.", "Қазір сағат жетіден бес минут өтті."),
            ("Сағат қазір 7:05.", "Сағат қазір жетіден бес минут өтті."),
            (
                "Қазір дәл таңғы 7:05!",
                "Қазір дәл таңғы жетіден бес минут өтті!",
            ),
            (
                "Қазір 7:05, кездесу 7:20-да.",
                "Қазір жетіден бес минут өтті, кездесу жеті жиырмада.",
            ),
        ] {
            assert_eq!(kk(text), said, "{text}");
        }
    }

    #[test]
    fn a_range_does_not_repeat_the_preposition_that_is_already_in_front_of_it() {
        for (text, said) in [
            (
                "Ночью до -10…-12°.",
                "Ночью до минус 10, минус 12 градусов.",
            ),
            (
                "Температура от -5…-10°C",
                "Температура от минус 5 до минус 10 градусов Цельсия",
            ),
            ("Скидка до 10-15%", "Скидка до 10, 15 процентов"),
            ("Приём с 9:00–18:00.", "Приём с 9 часов до 18 часов."),
            (
                "В 7:00–9:30 встреча.",
                "В 7 часов до 9 часов тридцать минут встреча.",
            ),
            ("Приём 9:00–18:00.", "Приём с 9 часов до 18 часов."),
        ] {
            assert_eq!(ru(text), said, "{text}");
        }
    }

    #[test]
    fn english_and_kazakh_ranges_do_not_double_their_preposition_either() {
        assert_eq!(en("from 5-7°"), "from 5 to 7 degrees");
        assert_eq!(
            en("between -5…-10°"),
            "between minus 5 and minus 10 degrees"
        );
        assert_eq!(en("up to 10-15%"), "up to 10, 15 percent");
        assert_eq!(en("from 9:00-18:00"), "from 9 o'clock to 18 o'clock");
        assert_eq!(en("between 9:00-18:00"), "between 9 o'clock and 18 o'clock");
        assert_eq!(en("Open 9:00-18:00"), "Open from 9 o'clock to 18 o'clock");
        assert_eq!(
            kk("Түнде -10…-12°"),
            "Түнде минус он бен минус он екі градус аралығында"
        );
    }

    #[test]
    fn a_unit_after_any_kind_of_spacing_and_a_slash_list_with_words_keep_the_text() {
        assert_eq!(ru("-5\u{2009}°C"), "минус 5 градусов Цельсия");
        assert_eq!(ru("-5\t°C"), "минус 5 градусов Цельсия");
        assert_eq!(ru("-5  °C"), "минус 5 градусов Цельсия");
        assert_eq!(
            ru("Днём 3°/ночью -5°"),
            "Днём 3 градуса/ночью минус 5 градусов"
        );
        assert_eq!(en("High 3°/low -5°"), "High 3 degrees/low minus 5 degrees");
        assert_eq!(
            kk("-5-тен -10°C-қа дейін"),
            "минус бес-тен минус он градусқа дейін"
        );
    }

    #[test]
    fn a_score_is_not_a_clock_time() {
        assert_eq!(ru("счёт 2:10"), "счёт 2:10");
        assert_eq!(ru("Счёт 2:10"), "Счёт 2:10");
        assert_eq!(en("The score 2:10"), "The score 2:10");
    }

    #[test]
    fn english_numbers_keep_digits_and_name_the_unit() {
        for (text, said) in [
            ("-5°C", "minus 5 degrees Celsius"),
            ("-1°", "minus 1 degree"),
            ("1°", "1 degree"),
            ("0°", "0 degrees"),
            ("22°", "22 degrees"),
            ("+20°C", "plus 20 degrees Celsius"),
            ("45%", "45 percent"),
            ("2.5%", "2 point 5 percent"),
            ("3.14", "3 point 1 4"),
            ("18–22°", "18 to 22 degrees"),
            ("-3", "minus 3"),
        ] {
            assert_eq!(en(text), said, "{text}");
        }
    }

    #[test]
    fn english_clock_times_are_spoken_as_numbers() {
        for (text, said) in [
            ("at 7:30.", "at 7 30."),
            ("at 7:05", "at 7 oh 5"),
            ("at 7:00", "at 7 o'clock"),
            ("at 0:00", "at midnight"),
            ("at 7:00 pm", "at 7 pm"),
            ("at 7:30 p.m.", "at 7 30 p.m."),
        ] {
            assert_eq!(en(text), said, "{text}");
        }
    }

    #[test]
    fn a_minus_after_a_time_or_a_number_with_a_unit_is_kept() {
        assert_eq!(
            ru("В 18:00 -5°, в 21:00 -8°."),
            "В 18 часов минус 5 градусов, в 21 час минус 8 градусов."
        );
        assert_eq!(kk("Сағат 7:00 -5°"), "Сағат жеті минус бес градус");
        assert_eq!(en("At 7:00 -5°."), "At 7 o'clock minus 5 degrees.");
        assert_eq!(ru("Сегодня 5 -3°"), "Сегодня 5 минус 3 градуса");
    }

    #[test]
    fn a_dash_between_plain_numbers_is_not_a_sign_without_a_unit() {
        for text in ["комната 5 -3 этаж", "10 - 5", "5 -3"] {
            assert_eq!(ru(text), text, "{text}");
        }
    }

    #[test]
    fn unevenly_spaced_dashes_are_not_ranges() {
        assert_eq!(
            ru("Днём 5° -3° ночью"),
            "Днём 5 градусов минус 3 градуса ночью"
        );
        assert_eq!(ru("в 18 -5°"), "в 18 минус 5 градусов");
        assert!(ru("Сегодня 21.12 -5°").ends_with("минус 5 градусов"));
        assert!(!ru("Сегодня 21.12 -5°").contains("от "));
    }

    #[test]
    fn ranges_may_have_a_sign_on_either_end_and_several_separators() {
        for (text, said) in [
            ("-3...-5°", "от минус 3 до минус 5 градусов"),
            ("-5…-10°C", "от минус 5 до минус 10 градусов Цельсия"),
            (
                "\u{2212}10…\u{2212}5 °C",
                "от минус 10 до минус 5 градусов Цельсия",
            ),
            (
                "\u{2212}5..\u{2212}7 °C",
                "от минус 5 до минус 7 градусов Цельсия",
            ),
            ("-10\u{2013}-5°C", "от минус 10 до минус 5 градусов Цельсия"),
            ("-5°…-7°", "от минус 5 до минус 7 градусов"),
            ("-3…+5°C", "от минус 3 до плюс 5 градусов Цельсия"),
            ("-10-15°", "от минус 10 до минус 15 градусов"),
            (
                "\u{2212}10\u{2013}15 °C",
                "от минус 10 до минус 15 градусов Цельсия",
            ),
            ("-5\u{2013}5°", "от минус 5 до 5 градусов"),
        ] {
            assert_eq!(ru(text), said, "{text}");
        }
        assert_eq!(kk("-3...-5°"), "минус үш бен минус бес градус аралығында");
        assert_eq!(en("-3...-5°"), "minus 3 to minus 5 degrees");
        assert_eq!(en("-10-15°C"), "minus 10 to minus 15 degrees Celsius");
        assert_eq!(ru("-5…5°C"), "от минус 5 до 5 градусов Цельсия");
        assert_eq!(ru("-5\u{2013}5°"), "от минус 5 до 5 градусов");
        assert_eq!(ru("от -5 до 5°C"), "от минус 5 до 5 градусов Цельсия");
        assert_eq!(
            kk("\u{2212}10…\u{2212}5 °C"),
            "минус он бен минус бес градус аралығында"
        );
    }

    #[test]
    fn a_list_of_temperatures_separated_by_slashes_keeps_every_minus() {
        assert_eq!(ru("-5°/-10°"), "минус 5 градусов/минус 10 градусов");
        assert_eq!(ru("3°/-5°"), "3 градуса/минус 5 градусов");
        assert_eq!(en("3°/-5°"), "3 degrees/minus 5 degrees");
        assert_eq!(kk("-5°/-10°"), "минус бес градус/минус он градус");
    }

    #[test]
    fn a_signed_decimal_before_a_full_stop_is_still_a_decimal() {
        assert_eq!(ru("Сейчас -5.5."), "Сейчас минус пять целых пять десятых.");
        assert_eq!(
            ru("Температура \u{2212}7.2."),
            "Температура минус семь целых две десятых."
        );
        assert_eq!(en("It is -2.5."), "It is minus 2 point 5.");
        assert_eq!(en("It is 2.5."), "It is 2 point 5.");
        assert_eq!(ru("Дата 21.12. утром"), "Дата 21.12. утром");
    }

    #[test]
    fn numbers_grouped_by_spaces_are_one_number() {
        assert_eq!(
            ru("1 250,5 тенге"),
            "одна тысяча двести пятьдесят целых пять десятых тенге"
        );
        assert_eq!(ru("12 000%"), "12000 процентов");
        assert_eq!(ru("1 000°"), "1000 градусов");
        assert_eq!(ru("1\u{a0}000°"), "1000 градусов");
        assert_eq!(ru("1\u{202f}000°"), "1000 градусов");
        assert_eq!(kk("12 000%"), "он екі мың пайыз");
        assert_eq!(en("12 000%"), "12000 percent");
    }

    #[test]
    fn grouped_digits_without_a_unit_and_phone_numbers_stay_as_written() {
        for text in [
            "Нужно 12 000 штук",
            "Звоните 8 800 555-35-35",
            "Звоните +7 999 123 45 67",
        ] {
            assert_eq!(ru(text), text, "{text}");
            assert_eq!(en(text), text, "{text}");
        }
    }

    #[test]
    fn other_degree_signs_and_a_spaced_minus_are_understood() {
        assert_eq!(ru("-5\u{ba}"), "минус 5 градусов");
        assert_eq!(ru("-5\u{2103}"), "минус 5 градусов Цельсия");
        assert_eq!(ru("98\u{2109}"), "98 градусов Фаренгейта");
        assert_eq!(ru("\u{2212} 5 \u{b0}C"), "минус 5 градусов Цельсия");
    }

    #[test]
    fn a_minus_after_a_marker_or_a_non_breaking_hyphen_is_a_sign() {
        for text in [
            "~-5°",
            "\u{2248}-5°",
            "\u{2014}-5°",
            "*-5°",
            "около \u{2011}5°",
            "t=-5°",
            "Утро \u{2014} -5°",
            "от -5 до +3°",
        ] {
            assert!(ru(text).contains("минус"), "{text}: {}", ru(text));
            assert!(ru(text).contains("градус"), "{text}: {}", ru(text));
        }
        assert_eq!(ru("от -5 до +3°"), "от минус 5 до плюс 3 градуса");
    }

    #[test]
    fn a_suffix_after_a_unit_does_not_break_the_text() {
        assert_eq!(ru("50%-ный"), "50-процентный");
        assert_eq!(ru("20%-ной скидки"), "20-процентной скидки");
        assert_eq!(kk("5°С-ден"), "бес градусден");
        assert_eq!(kk("-5°С-ден"), "минус бес градусден");
    }

    #[test]
    fn a_signed_degree_in_ordinary_phrases_always_keeps_its_minus_and_its_degree_word() {
        let signs = ["-", "\u{2212}", "\u{2013}", "\u{2011}"];
        let units = ["°", "°C", " °C", "\u{ba}", "\u{2103}", "°F"];
        let numbers = ["1", "2", "5", "11", "21", "7,5", "0"];
        let cases = [
            (
                Lang::Ru,
                "минус",
                "градус",
                [
                    "Сейчас {}.",
                    "Температура: {}.",
                    "В 18:00 {}.",
                    "Утро \u{2014} {}.",
                    "t={}",
                    "Около {}, ветер",
                    "({})",
                    "{}",
                ],
            ),
            (
                Lang::En,
                "minus",
                "degree",
                [
                    "It is {}.",
                    "Temperature: {}.",
                    "At 7:00 {}.",
                    "Morning \u{2014} {}.",
                    "t={}",
                    "About {}, windy",
                    "({})",
                    "{}",
                ],
            ),
            (
                Lang::Kk,
                "минус",
                "градус",
                [
                    "Қазір {}.",
                    "Температура: {}.",
                    "Сағат 7:00 {}.",
                    "Таң \u{2014} {}.",
                    "t={}",
                    "Шамамен {}, жел",
                    "({})",
                    "{}",
                ],
            ),
        ];

        for (lang, minus, degree, phrases) in cases {
            for phrase in phrases {
                for sign in signs {
                    for number in numbers {
                        for unit in units {
                            let weather = format!("{sign}{number}{unit}");
                            let text = phrase.replace("{}", &weather);
                            let said = spoken(&text, lang);
                            assert!(said.contains(minus), "{text} -> {said}");
                            assert!(said.contains(degree), "{text} -> {said}");
                            assert!(
                                !said.contains(['\u{b0}', '\u{ba}', '\u{2103}', '\u{2109}']),
                                "{text} -> {said}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn plain_integers_stay_digits_in_every_language() {
        for text in ["Нужно 12 штук", "В 2026 году", "Номер 5"] {
            assert_eq!(ru(text), text);
            assert_eq!(kk(text), text);
            assert_eq!(en(text), text);
        }
    }

    #[test]
    fn dates_phones_names_versions_addresses_and_ranges_are_left_alone() {
        for text in [
            "Дата 2026-12-21.",
            "Дата 21.12.2026.",
            "Дата 21.12. утром",
            "Звоните +7 (999) 123-45-67",
            "Звоните 8-800-555-35-35",
            "Модель GPT-4 готова",
            "Сборка v3.2.0",
            "Версия 3.2 вышла",
            "Адрес 192.168.1.1 открыт",
            "Открой https://example.com/a/5-7?x=1.5 сейчас",
            "Файл report-5.final.docx",
            "Файл main.rs",
            "Пять-семь: 5-7 штук",
            "Диапазон 5\u{2013}7 штук",
            "Время 12:30:45 по логу",
            "Список 1,2,3 и 4,5,6",
            "Счёт 1,000 рублей",
            "Минус 5 - это 10 - 5",
            "Путь C:/Users/sosa/5-7/file.txt",
            "Дробь 1/2 и 3/4",
        ] {
            assert_eq!(ru(text), text, "{text}");
            assert_eq!(kk(text), text, "{text}");
            assert_eq!(en(text), text, "{text}");
        }
    }

    #[test]
    fn a_number_glued_to_letters_is_not_read_as_a_decimal() {
        assert_eq!(ru("Весит 2,5кг"), "Весит 2,5кг");
        assert_eq!(en("It is 2.5GB"), "It is 2.5GB");
    }

    #[test]
    fn text_without_numbers_is_returned_unchanged() {
        let text = "Привет, мир. Hello — world! Сәлем.";
        assert_eq!(ru(text), text);
    }

    #[test]
    fn a_sentence_with_several_numbers_rewrites_each_in_place() {
        assert_eq!(
            ru("В 7:30 было -5°, к 18:00 будет +3°C, влажность 45%."),
            "В 7 часов тридцать минут было минус 5 градусов, к 18 часов будет плюс 3 градуса Цельсия, влажность 45 процентов."
        );
    }
}
