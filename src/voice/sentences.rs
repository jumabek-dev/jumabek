pub const MAX_SENTENCE_CHARS: usize = 240;

const ABBREVIATIONS: &[&str] = &[
    "т.е.",
    "т.к.",
    "т.н.",
    "см.",
    "рис.",
    "напр.",
    "руб.",
    "тыс.",
    "млн.",
    "млрд.",
    "ул.",
    "г.",
    "гг.",
    "им.",
    "проф.",
    "mr.",
    "mrs.",
    "ms.",
    "dr.",
    "prof.",
    "vs.",
    "e.g.",
    "i.e.",
    "fig.",
    "no.",
    "st.",
    "jr.",
    "sr.",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Kk,
    Ru,
    En,
}

impl Lang {
    pub fn code(self) -> &'static str {
        match self {
            Lang::Kk => "kk",
            Lang::Ru => "ru",
            Lang::En => "en",
        }
    }

    pub fn parse(code: &str) -> Option<Lang> {
        match code.trim().to_lowercase().as_str() {
            "kk" => Some(Lang::Kk),
            "ru" => Some(Lang::Ru),
            "en" => Some(Lang::En),
            _ => None,
        }
    }

    pub fn from_model(code: &str) -> Option<Lang> {
        let lowered = code.trim().to_lowercase();
        let primary = lowered.split(['-', '_']).next().unwrap_or("");
        match primary {
            "kk" | "kz" | "kaz" => Some(Lang::Kk),
            "ru" | "rus" => Some(Lang::Ru),
            "en" | "eng" => Some(Lang::En),
            _ => None,
        }
    }
}

impl serde::Serialize for Lang {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.code())
    }
}

#[derive(Default, Clone, Copy)]
struct Letters {
    cyrillic: usize,
    latin: usize,
}

#[derive(Default, Clone, Copy)]
struct Evidence {
    kazakh_word: bool,
    kazakh_name: bool,
    ordinary_word: bool,
    kazakh_grammar: bool,
}

impl Evidence {
    fn kazakh(self) -> bool {
        self.kazakh_word || self.kazakh_grammar || (self.kazakh_name && !self.ordinary_word)
    }
}

const KAZAKH_OPENINGS: &[(&str, usize)] = &[
    ("сәлем", 6),
    ("қайырлы", 2),
    ("қазір", 2),
    ("бүгін", 3),
    ("ертең", 3),
    ("әрине", 1),
    ("жақсы", 4),
    ("қалай", 6),
    ("қандай", 3),
    ("қанша", 3),
    ("қайда", 3),
    ("қашан", 2),
    ("сіз", 4),
    ("біз", 4),
    ("мүмкін", 3),
    ("рақмет", 3),
    ("рахмет", 3),
    ("кешір", 6),
    ("түсін", 6),
    ("өкініш", 3),
    ("есік", 4),
    ("жүйе", 4),
    ("тағы", 0),
    ("көмек", 6),
    ("міне", 0),
    ("іске", 0),
    ("жарайды", 2),
    ("дайын", 6),
    ("ескерту", 3),
];

const KAZAKH_QUESTION_PARTICLES: &[&str] = &["ба", "бе", "ма", "ме", "па", "пе"];

fn opens_like_kazakh(word: &str) -> bool {
    if word == "үй" || word == "үйде" {
        return true;
    }
    KAZAKH_OPENINGS.iter().any(|(stem, longest)| {
        word.starts_with(stem) && word.chars().count() - stem.chars().count() <= *longest
    })
}

fn kazakh_grammar(text: &str, words: &[String]) -> bool {
    let Some(first) = words.first() else {
        return false;
    };
    if opens_like_kazakh(first) {
        return true;
    }

    let particle = words.len() > 1
        && words
            .last()
            .is_some_and(|last| KAZAKH_QUESTION_PARTICLES.contains(&last.as_str()));
    if !particle {
        return false;
    }
    let asks = text
        .trim_end_matches(|c: char| c.is_whitespace() || matches!(c, '"' | '»' | ')' | '”'))
        .ends_with('?');
    asks || words.iter().any(|w| w.chars().any(is_kazakh_letter))
}

fn is_cyrillic(c: char) -> bool {
    matches!(c as u32, 0x0400..=0x052F) && c.is_alphabetic()
}

fn evidence(text: &str) -> Evidence {
    let mut found = Evidence::default();
    let mut first = true;
    let mut words = Vec::new();

    for token in text.split_whitespace().filter(|t| !is_technical(t)) {
        let word = token.trim_matches(|c: char| !c.is_alphabetic());
        if !word.chars().any(is_cyrillic) {
            continue;
        }
        words.push(word.to_lowercase());

        let starts_lower = word.chars().next().is_some_and(char::is_lowercase);
        if word.chars().any(is_kazakh_letter) {
            if starts_lower {
                found.kazakh_word = true;
            } else {
                found.kazakh_name = true;
            }
        } else if starts_lower || first {
            found.ordinary_word = true;
        }
        first = false;
    }

    found.kazakh_grammar = kazakh_grammar(text, &words);
    found
}

fn count(text: &str) -> Letters {
    let mut letters = Letters::default();
    for token in text.split_whitespace().filter(|t| !is_technical(t)) {
        for c in token.chars() {
            if is_cyrillic(c) {
                letters.cyrillic += 1;
            } else if c.is_ascii_alphabetic()
                || (matches!(c as u32, 0x00C0..=0x024F) && c.is_alphabetic())
            {
                letters.latin += 1;
            }
        }
    }
    letters
}

fn is_technical(token: &str) -> bool {
    let token = token.trim_matches(|c: char| {
        matches!(
            c,
            '(' | ')' | '[' | ']' | ',' | ';' | ':' | '!' | '?' | '"' | '\'' | '«' | '»'
        )
    });
    if token.contains(['/', '\\', '@']) {
        return true;
    }
    let inner = token.trim_end_matches('.');
    if !token.is_ascii() {
        return is_file_name(inner);
    }
    inner.split('.').filter(|part| !part.is_empty()).count() >= 2 && inner.contains('.')
}

fn is_file_name(token: &str) -> bool {
    let Some((stem, ext)) = token.rsplit_once('.') else {
        return false;
    };
    !stem.is_empty()
        && (1..=5).contains(&ext.len())
        && ext
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && ext.starts_with(|c: char| c.is_ascii_lowercase())
        && stem
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

const RUSSIAN_WORDS: &[&str] = &[
    "мы",
    "вы",
    "она",
    "оно",
    "они",
    "его",
    "ее",
    "их",
    "меня",
    "мне",
    "тебя",
    "тебе",
    "себя",
    "нас",
    "вас",
    "нам",
    "вам",
    "ему",
    "кто",
    "что",
    "чтобы",
    "чтоб",
    "как",
    "где",
    "когда",
    "куда",
    "откуда",
    "почему",
    "зачем",
    "сколько",
    "какой",
    "какая",
    "какое",
    "какие",
    "который",
    "которая",
    "которое",
    "если",
    "или",
    "либо",
    "потому",
    "поэтому",
    "также",
    "тоже",
    "даже",
    "лишь",
    "ведь",
    "вот",
    "это",
    "этот",
    "эта",
    "эти",
    "этого",
    "этой",
    "ваш",
    "ваша",
    "ваше",
    "ваши",
    "мой",
    "моя",
    "мои",
    "твой",
    "твоя",
    "свой",
    "своя",
    "наш",
    "наша",
    "наше",
    "наши",
    "во",
    "на",
    "по",
    "за",
    "из",
    "при",
    "для",
    "под",
    "над",
    "нет",
    "еще",
    "уже",
    "только",
    "очень",
    "можно",
    "нужно",
    "надо",
    "нельзя",
    "могу",
    "можешь",
    "можете",
    "хотите",
    "хочешь",
    "хочу",
    "будет",
    "буду",
    "будут",
    "был",
    "была",
    "было",
    "были",
    "здесь",
    "потом",
    "тогда",
    "снова",
    "опять",
    "сразу",
    "иногда",
    "всегда",
    "никогда",
    "обычно",
    "сегодня",
    "завтра",
    "вчера",
    "сейчас",
    "утром",
    "вечером",
    "ночью",
    "доброе",
    "добрый",
    "добрая",
    "спасибо",
    "пожалуйста",
    "привет",
    "здравствуйте",
    "здравствуй",
    "хорошо",
    "ладно",
    "готово",
    "понял",
    "поняла",
    "конечно",
    "отлично",
    "извините",
    "простите",
    "подождите",
    "секунду",
    "минуту",
    "всё",
    "градуса",
    "градусов",
    "процентов",
    "процента",
    "ещё",
    "доброй",
    "слушаю",
    "горит",
    "горят",
    "открыто",
    "открыта",
    "открыты",
    "закрыто",
    "закрыта",
    "закрыты",
    "теперь",
    "закипел",
    "закипела",
    "закипело",
    "поставила",
    "поставил",
    "поставлен",
    "поставлена",
    "поставлено",
    "сделано",
    "сделана",
    "сделан",
    "сделал",
    "сделала",
    "выполнена",
    "выполнено",
    "выполнен",
    "остановлена",
    "остановлено",
    "остановлен",
    "установлена",
    "установлено",
    "установлен",
    "отправлена",
    "отправлено",
    "отправлен",
    "добавлена",
    "добавлено",
    "добавлен",
    "удалена",
    "удалено",
    "удалён",
    "сохранена",
    "сохранено",
    "сохранён",
    "создана",
    "создано",
    "создан",
    "запущена",
    "запущено",
    "запущен",
    "найдена",
    "найдено",
    "найден",
    "есть",
    "сесть",
];

const RUSSIAN_ENDINGS: &[(&str, usize)] = &[
    ("ть", 4),
    ("ого", 5),
    ("его", 5),
    ("ому", 5),
    ("ется", 6),
    ("ются", 6),
    ("ишь", 5),
    ("ешь", 5),
    ("ает", 6),
    ("яет", 6),
    ("ует", 6),
    ("ают", 6),
    ("яют", 6),
    ("уют", 6),
    ("ные", 6),
    ("ных", 6),
    ("ной", 6),
    ("ное", 6),
    ("ная", 6),
    ("лся", 5),
    ("лась", 6),
    ("лось", 6),
    ("лись", 6),
    ("ться", 6),
    ("шь", 4),
    ("ения", 8),
    ("чь", 5),
];

const RUSSIAN_LOWERCASE_ENDINGS: &[(&str, usize)] = &[("ила", 6), ("или", 6), ("ило", 6)];

const RUSSIAN_PREFIXES: &[(&str, usize)] = &[
    ("выключ", 7),
    ("включ", 6),
    ("отключ", 7),
    ("подключ", 8),
    ("приглуш", 8),
    ("откр", 6),
    ("закр", 6),
];

fn is_russian_word(word: &str) -> bool {
    let lowered = word.to_lowercase();
    let length = lowered.chars().count();
    let lowercase_start = word.chars().next().is_some_and(char::is_lowercase);
    let long_enough = |(_, shortest): &(&str, usize)| length >= *shortest;
    let noun_in_ть =
        ["сеть", "плеть", "клеть", "треть"].contains(&lowered.as_str()) || lowered.ends_with("сть");

    RUSSIAN_WORDS.contains(&lowered.as_str())
        || (lowercase_start && lowered.contains('ё'))
        || RUSSIAN_ENDINGS
            .iter()
            .any(|e| long_enough(e) && lowered.ends_with(e.0) && !(e.0 == "ть" && noun_in_ть))
        || (lowercase_start
            && RUSSIAN_LOWERCASE_ENDINGS
                .iter()
                .any(|e| long_enough(e) && lowered.ends_with(e.0)))
        || RUSSIAN_PREFIXES
            .iter()
            .any(|p| long_enough(p) && lowered.starts_with(p.0))
}

fn is_attached_suffix(token: &str) -> bool {
    token.contains('-') && token.chars().any(|c| c.is_ascii_alphanumeric())
}

fn clearly_russian(sentence: &str) -> bool {
    sentence
        .split_whitespace()
        .filter(|token| !is_technical(token) && !is_attached_suffix(token))
        .flat_map(|token| token.split(|c: char| !c.is_alphabetic()))
        .filter(|word| {
            word.chars().count() > 1
                && word.chars().any(is_cyrillic)
                && !word.chars().any(is_kazakh_letter)
        })
        .any(is_russian_word)
}

fn is_kazakh_letter(c: char) -> bool {
    "әғқңөұүһіӘҒҚҢӨҰҮҺІ".contains(c)
}

pub fn reply_language(sentences: &[String], configured: Lang) -> Lang {
    let each: Vec<(Letters, Evidence)> =
        sentences.iter().map(|s| (count(s), evidence(s))).collect();
    let total = each.iter().fold(Letters::default(), |a, (b, _)| Letters {
        cyrillic: a.cyrillic + b.cyrillic,
        latin: a.latin + b.latin,
    });

    if total.cyrillic > 0 && total.cyrillic >= total.latin {
        let cyrillic_sentences = each.iter().filter(|(l, _)| l.cyrillic > 0).count();
        let kazakh_sentences = each.iter().filter(|(_, e)| e.kazakh()).count();
        let with_a_word = each.iter().any(|(_, e)| e.kazakh_word || e.kazakh_grammar);
        let any_ordinary = each.iter().any(|(_, e)| e.ordinary_word);
        if kazakh_sentences > 0
            && kazakh_sentences * 2 >= cyrillic_sentences
            && (with_a_word || !any_ordinary)
        {
            Lang::Kk
        } else {
            Lang::Ru
        }
    } else if total.latin > 0 {
        Lang::En
    } else {
        configured
    }
}

pub fn sentence_language(sentence: &str, reply: Lang) -> Lang {
    let letters = count(sentence);
    if letters.cyrillic == 0 && letters.latin == 0 {
        return reply;
    }
    if letters.cyrillic == 0 {
        return Lang::En;
    }
    if evidence(sentence).kazakh() || (reply == Lang::Kk && !clearly_russian(sentence)) {
        Lang::Kk
    } else {
        Lang::Ru
    }
}

fn stated_language_fits(stated: Lang, sentences: &[String]) -> bool {
    let total = sentences
        .iter()
        .map(|s| count(s))
        .fold(Letters::default(), |a, b| Letters {
            cyrillic: a.cyrillic + b.cyrillic,
            latin: a.latin + b.latin,
        });
    match stated {
        Lang::Kk | Lang::Ru => total.cyrillic > 0 || total.latin == 0,
        Lang::En => total.latin > 0 || total.cyrillic == 0,
    }
}

fn stated_sentence_language(sentence: &str, stated: Lang, cyrillic_reply: Lang) -> Lang {
    let letters = count(sentence);
    if letters.cyrillic == 0 {
        return if letters.latin > 0 { Lang::En } else { stated };
    }
    match stated {
        Lang::Kk if evidence(sentence).kazakh() || !clearly_russian(sentence) => Lang::Kk,
        Lang::Kk => Lang::Ru,
        Lang::Ru if evidence(sentence).kazakh_word => Lang::Kk,
        Lang::Ru => Lang::Ru,
        Lang::En => sentence_language(sentence, cyrillic_reply),
    }
}

pub fn plan(text: &str, configured: Lang, stated: Option<Lang>) -> Vec<(String, Lang)> {
    let sentences = split(text);
    let stated = stated.filter(|lang| stated_language_fits(*lang, &sentences));

    if let Some(stated) = stated {
        let cyrillic: Vec<String> = sentences
            .iter()
            .filter(|s| count(s).cyrillic > 0)
            .cloned()
            .collect();
        let cyrillic_reply = reply_language(&cyrillic, Lang::Ru);
        return sentences
            .into_iter()
            .map(|sentence| {
                let lang = stated_sentence_language(&sentence, stated, cyrillic_reply);
                (sentence, lang)
            })
            .collect();
    }

    let reply = reply_language(&sentences, configured);
    sentences
        .into_iter()
        .map(|sentence| {
            let lang = sentence_language(&sentence, reply);
            (sentence, lang)
        })
        .collect()
}

fn is_terminator(c: char) -> bool {
    matches!(c, '.' | '!' | '?' | '…')
}

fn is_closer(c: char) -> bool {
    matches!(c, '"' | '\'' | '»' | '”' | '’' | ')' | ']')
}

pub fn split(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut current = String::new();
    let mut i = 0;

    while i < chars.len() {
        let c = chars[i];
        if c == '\n' || c == '\r' {
            flush(&mut current, &mut out);
            i += 1;
            continue;
        }

        current.push(c);
        i += 1;

        if !is_terminator(c) {
            continue;
        }

        let mut single_dot = c == '.';
        while i < chars.len() && (is_terminator(chars[i]) || is_closer(chars[i])) {
            single_dot = false;
            current.push(chars[i]);
            i += 1;
        }

        let at_boundary = i >= chars.len() || chars[i].is_whitespace();
        if at_boundary && !(single_dot && ends_with_abbreviation(&current)) {
            flush(&mut current, &mut out);
        }
    }
    flush(&mut current, &mut out);

    out
}

fn ends_with_abbreviation(text: &str) -> bool {
    let token = text
        .rsplit(char::is_whitespace)
        .next()
        .unwrap_or("")
        .trim_start_matches(['(', '"', '«', '“', '[']);
    let lowered = token.to_lowercase();

    if ABBREVIATIONS.contains(&lowered.as_str()) {
        return true;
    }

    let number = token.trim_end_matches('.');
    if (1..=3).contains(&number.len()) && number.chars().all(|c| c.is_ascii_digit()) {
        return true;
    }

    let mut letters = token.chars();
    matches!(
        (letters.next(), letters.next(), letters.next()),
        (Some(first), Some('.'), None) if first.is_uppercase()
    )
}

fn flush(current: &mut String, out: &mut Vec<String>) {
    let sentence = current.trim().to_string();
    current.clear();
    if sentence.chars().any(|c| c.is_alphanumeric()) {
        cap(&sentence, out);
    }
}

fn cap(sentence: &str, out: &mut Vec<String>) {
    let mut rest: Vec<char> = sentence.chars().collect();

    while rest.len() > MAX_SENTENCE_CHARS {
        let window = &rest[..MAX_SENTENCE_CHARS];
        let floor = MAX_SENTENCE_CHARS / 3;
        let cut = window
            .iter()
            .rposition(|c| matches!(c, ',' | ';' | ':' | '—'))
            .filter(|p| *p >= floor)
            .map(|p| p + 1)
            .or_else(|| {
                window
                    .iter()
                    .rposition(|c| c.is_whitespace())
                    .filter(|p| *p >= floor)
            })
            .unwrap_or(MAX_SENTENCE_CHARS);

        let head: String = rest[..cut].iter().collect();
        let head = head.trim();
        if head.chars().any(|c| c.is_alphanumeric()) {
            out.push(head.to_string());
        }
        rest = rest[cut..]
            .iter()
            .copied()
            .skip_while(|c| c.is_whitespace())
            .collect();
    }

    let tail: String = rest.iter().collect();
    if tail.chars().any(|c| c.is_alphanumeric()) {
        out.push(tail);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lang_of(text: &str, configured: Lang) -> Vec<Lang> {
        plan(text, configured, None)
            .into_iter()
            .map(|(_, l)| l)
            .collect()
    }

    fn stated(text: &str, stated: Lang) -> Vec<Lang> {
        plan(text, Lang::Ru, Some(stated))
            .into_iter()
            .map(|(_, l)| l)
            .collect()
    }

    fn one(sentence: &str) -> Lang {
        lang_of(sentence, Lang::Ru)[0]
    }

    #[test]
    fn kazakh_sentences_that_open_with_a_capitalised_kazakh_word_are_kazakh() {
        for sentence in [
            "Сәлеметсіз бе!",
            "Қайырлы кеш, Айбар!",
            "Қазір жасаймын.",
            "Жақсы, жасадым.",
            "Есікті жаптым.",
            "Бүгін жылы, жиырма градус.",
            "Сізге шай керек пе?",
            "Дайын.",
            "Рахмет!",
            "Жарайды.",
        ] {
            assert_eq!(one(sentence), Lang::Kk, "{sentence}");
        }
    }

    #[test]
    fn russian_sentences_with_kazakh_names_or_lookalike_particles_stay_russian() {
        for sentence in [
            "Әлия звонила. Қанат ответил.",
            "Ни бе ни ме.",
            "Он сделал два па.",
            "Можно мне?",
            "Нұрлан дома?",
            "Үміт позвонила.",
            "Мөлдір спрашивает, где ключи.",
            "Ұлжан и Қанат уже приехали.",
            "Привет, Әлия",
            "Іскендір позвонил.",
            "Қайрат пришёл.",
            "Қашаған открыт.",
            "Қазбек ушёл.",
        ] {
            assert!(
                lang_of(sentence, Lang::Ru).iter().all(|l| *l == Lang::Ru),
                "{sentence}"
            );
        }
    }

    #[test]
    fn a_question_particle_ending_a_sentence_with_a_kazakh_letter_is_kazakh() {
        assert_eq!(one("Ол келді ме?"), Lang::Kk);
        assert_eq!(one("Ұнады ма."), Lang::Kk);
    }

    #[test]
    fn stated_kazakh_makes_every_cyrillic_sentence_without_clear_russian_and_every_letterless_one_kazakh()
     {
        assert_eq!(
            stated(
                "Терезені жаптым. Шам жанып тур. 2024. Open the file.",
                Lang::Kk
            ),
            vec![Lang::Kk, Lang::Kk, Lang::Kk, Lang::En]
        );
    }

    #[test]
    fn stated_russian_keeps_names_russian_but_follows_clear_lowercase_kazakh() {
        assert_eq!(
            stated("Әлия звонила. Шам жанып тұр. Hello. 5.", Lang::Ru),
            vec![Lang::Ru, Lang::Kk, Lang::En, Lang::Ru]
        );
    }

    #[test]
    fn stated_english_speaks_latin_as_english_and_cyrillic_by_the_heuristic() {
        assert_eq!(
            stated("Hello there. Шам жанып тұр. Привет. Пока. 7.", Lang::En),
            vec![Lang::En, Lang::Kk, Lang::Ru, Lang::Ru, Lang::En]
        );
    }

    #[test]
    fn a_stated_language_that_contradicts_the_script_is_not_trusted() {
        assert_eq!(
            stated("Open the file. 5.", Lang::Kk),
            vec![Lang::En, Lang::En]
        );
        assert_eq!(
            stated("Терезені жаптым. Бүгін жылы.", Lang::En),
            vec![Lang::Kk, Lang::Kk]
        );
        assert_eq!(stated("Привет. Пока.", Lang::En), vec![Lang::Ru, Lang::Ru]);
    }

    #[test]
    fn a_model_language_code_is_read_loosely() {
        assert_eq!(Lang::from_model(" KK-KZ "), Some(Lang::Kk));
        assert_eq!(Lang::from_model("ru_RU"), Some(Lang::Ru));
        assert_eq!(Lang::from_model("kz"), Some(Lang::Kk));
        assert_eq!(Lang::from_model("de"), None);
        assert_eq!(Lang::from_model(""), None);
    }

    #[test]
    fn a_reply_is_split_into_sentences_in_order() {
        assert_eq!(
            split("Первое. Второе! Третье? Четвёртое… Пятое"),
            vec!["Первое.", "Второе!", "Третье?", "Четвёртое…", "Пятое"]
        );
    }

    #[test]
    fn a_decimal_number_is_not_a_sentence_end() {
        assert_eq!(
            split("Версия 3.2.1 вышла. Цена 4,5 или 4.5 доллара."),
            vec!["Версия 3.2.1 вышла.", "Цена 4,5 или 4.5 доллара."]
        );
    }

    #[test]
    fn an_address_with_dots_stays_in_one_sentence() {
        assert_eq!(
            split("Открой https://example.com/a.b?x=1 и файл main.rs сейчас. Готово."),
            vec![
                "Открой https://example.com/a.b?x=1 и файл main.rs сейчас.",
                "Готово."
            ]
        );
    }

    #[test]
    fn an_abbreviation_or_an_initial_does_not_end_a_sentence() {
        assert_eq!(
            split("Смотри рис. 3 и т.к. оно так. Пишет А. С. Пушкин. Mr. Smith agrees."),
            vec![
                "Смотри рис. 3 и т.к. оно так.",
                "Пишет А. С. Пушкин.",
                "Mr. Smith agrees."
            ]
        );
    }

    #[test]
    fn a_closing_quote_stays_with_its_sentence() {
        assert_eq!(
            split("Он сказал «да». Потом ушёл."),
            vec!["Он сказал «да».", "Потом ушёл."]
        );
    }

    #[test]
    fn line_breaks_end_a_sentence_and_empty_fragments_are_dropped() {
        assert_eq!(
            split("Один\n\nДва\n...\n— \nТри"),
            vec!["Один", "Два", "Три"]
        );
        assert!(split("   \n ").is_empty());
    }

    #[test]
    fn a_very_long_sentence_is_cut_at_a_comma_or_a_space() {
        let long = format!(
            "{}, {}",
            "слово ".repeat(30).trim(),
            "слово ".repeat(30).trim()
        );
        let parts = split(&long);

        assert!(parts.len() >= 2, "{parts:?}");
        assert!(
            parts
                .iter()
                .all(|p| p.chars().count() <= MAX_SENTENCE_CHARS),
            "{parts:?}"
        );
        assert!(parts[0].ends_with(','), "{parts:?}");
        assert_eq!(
            parts.join(" ").split_whitespace().count(),
            long.split_whitespace().count()
        );
    }

    #[test]
    fn a_long_text_without_any_space_is_still_cut() {
        let long = "а".repeat(MAX_SENTENCE_CHARS * 2 + 10);
        let parts = split(&long);

        assert_eq!(parts.len(), 3);
        assert!(
            parts
                .iter()
                .all(|p| p.chars().count() <= MAX_SENTENCE_CHARS)
        );
    }

    #[test]
    fn kazakh_letters_make_a_sentence_kazakh() {
        assert_eq!(
            lang_of("Сәлеметсіз бе! Қалай, ұнады ма?", Lang::Ru),
            vec![Lang::Kk, Lang::Kk]
        );
        for letter in "әғқңөұүһі".chars() {
            let sentence = format!("слово {letter}");
            assert_eq!(sentence_language(&sentence, Lang::Ru), Lang::Kk, "{letter}");
        }
    }

    #[test]
    fn a_capital_kazakh_letter_alone_is_taken_for_a_name_next_to_russian_words() {
        for letter in "ӘҒҚҢӨҰҮҺІ".chars() {
            let sentence = format!("слово {letter}ли");
            assert_eq!(sentence_language(&sentence, Lang::Ru), Lang::Ru, "{letter}");
        }
    }

    #[test]
    fn short_kazakh_sentences_are_kazakh() {
        for sentence in [
            "Жарайды, шамды жақтым.",
            "Музыканы тоқтаттым.",
            "Терезе жабылды, дабыл қосылды.",
            "Ертең ауа райы жылы болады, жаңбыр жаумайды.",
            "Есік жабық.",
            "Шам жанып тұр.",
            "Барлық шамдар сөндірулі.",
            "Кешіріңіз, интернет жоқ.",
            "Свет қостым",
            "Сәлем!",
        ] {
            assert_eq!(lang_of(sentence, Lang::Ru), vec![Lang::Kk], "{sentence}");
        }
    }

    #[test]
    fn russian_sentences_with_kazakh_names_are_russian() {
        for text in [
            "Әлия звонила. Қанат ответил.",
            "Әлия уже дома. Қанат приедет в семь вечера. Включить свет?",
            "Напомнил Әлие и Қанату о встрече.",
            "Привет, Әлия",
            "Позвони Әлие",
            "Встреча с Қонаевым назначена на пять.",
        ] {
            assert!(
                lang_of(text, Lang::Ru).iter().all(|l| *l == Lang::Ru),
                "{text}"
            );
        }
    }

    #[test]
    fn plain_cyrillic_is_russian() {
        assert_eq!(
            lang_of("Привет! Это проверка речи.", Lang::Kk),
            vec![Lang::Ru, Lang::Ru]
        );
    }

    #[test]
    fn latin_is_english() {
        assert_eq!(
            lang_of("Hello! This is a test.", Lang::Ru),
            vec![Lang::En, Lang::En]
        );
    }

    #[test]
    fn a_russian_reply_with_one_kazakh_name_stays_russian() {
        assert_eq!(
            lang_of(
                "Позвони Әлие сегодня вечером. Она ждёт ответа по проекту. Не забудь взять документы. Спасибо.",
                Lang::Ru
            ),
            vec![Lang::Ru, Lang::Ru, Lang::Ru, Lang::Ru]
        );
        assert_eq!(
            lang_of(
                "Встреча с Қонаевым назначена на пять. Подготовь отчёт заранее.",
                Lang::Ru
            ),
            vec![Lang::Ru, Lang::Ru]
        );
    }

    #[test]
    fn a_reply_that_is_mostly_kazakh_sentences_is_spoken_as_kazakh() {
        assert_eq!(
            lang_of("Сәлем! Қалай жағдайың? Привет, как дела?", Lang::Ru),
            vec![Lang::Kk, Lang::Kk, Lang::Ru]
        );
    }

    const RUSSIAN_IN_A_KAZAKH_REPLY: &[&str] = &[
        "Приглушить свет, как обычно вечером?",
        "Включить свет?",
        "Хорошо.",
        "Готово.",
        "Сейчас в гостиной двадцать два градуса.",
        "Закрыть шторы на ночь?",
        "Я могу включить кондиционер, если хотите.",
        "Сегодня вечером будет дождь, возьмите зонт.",
        "Музыка выключена.",
        "Температура на улице минус пять.",
        "Хотите, чтобы я напомнил вам о встрече?",
        "Спасибо, всё сделано.",
        "Нет, это не нужно.",
        "Дверь заперта, окна закрыты.",
        "Пожалуйста, подождите минуту.",
        "Свет включено на тридцать процентов.",
        "Добрый вечер, Айбар!",
        "Привет, как дела?",
        "Что-нибудь ещё?",
        "Отлично, свет приглушён.",
        "Дверь открыта.",
        "Поставила таймер.",
        "Задача выполнена.",
        "Сделано.",
        "Музыка остановлена.",
        "Доброй ночи!",
        "Слушаю.",
        "Свет горит.",
        "Окно открыто.",
        "Шторы закрыты.",
        "Двери закрыты.",
        "Чайник закипел.",
        "Ошибка соединения.",
    ];

    const LOOKALIKES_IN_A_KAZAKH_REPLY: &[&str] = &[
        "Температура 24 градус.",
        "Далада 21 градус.",
        "Температура жиырма градус.",
        "Пароль орнатылды.",
        "Модуль орнатылды.",
        "Панель ашылды.",
        "Вентиль жабылды.",
        "Автомобиль дайын тур.",
        "Роль ойнады.",
        "Камила, шам жанып тур.",
        "Рамиль дайын.",
        "Балаларды тербете ме",
        "Чайник дайын.",
        "Чайник кайнады.",
        "Окно ашылды.",
        "Шторы жабылды.",
        "Дверь жабылды.",
        "Шторы жаптым.",
        "Окно аштым.",
        "Сеть косылды.",
        "Область орталыгы.",
        "скорость жаксы",
        "Жамила келді.",
        "Борщ дайын.",
        "Тот басқан.",
        "WhatsApp-на жазды.",
        "Я, түсіндім.",
        "И. Сәтбаев келді.",
        "Мен үйдемін.",
    ];

    const KAZAKH_IN_A_KAZAKH_REPLY: &[&str] = &[
        "Шам жанып тур.",
        "Барлыгы дайын.",
        "Терезе жабылды.",
        "Бугин жаксы кун.",
        "Музыка токтады.",
        "Ауа райы жаксы.",
        "Свет қостым, температурасын да көтердім.",
        "Маған завтрағы встречаны еске салшы",
        "Бүгін ауа райы жақсы, жаңбыр жаумайды.",
        "Шамды сөндірдім.",
        "Музыканы қостым.",
        "Есікті жаптым.",
        "Температура жиырма екі градус.",
        "Қонақ бөлмеде жарық жанып тұр.",
        "Сағат жеті жарым.",
        "Ертең таңертең сағат жетіде оятамын.",
    ];

    #[test]
    fn russian_assistant_sentences_inside_a_kazakh_reply_are_russian() {
        for sentence in RUSSIAN_IN_A_KAZAKH_REPLY {
            let text = format!("Қайырлы кеш, Айбар! Қалай жағдайың? {sentence}");
            assert_eq!(lang_of(&text, Lang::Ru)[2], Lang::Ru, "{sentence}");
        }
    }

    #[test]
    fn russian_assistant_sentences_are_russian_even_when_the_reply_states_kazakh() {
        for sentence in RUSSIAN_IN_A_KAZAKH_REPLY {
            let text = format!("Қайырлы кеш, Айбар! Қалай жағдайың? {sentence}");
            assert_eq!(stated(&text, Lang::Kk)[2], Lang::Ru, "{sentence}");
        }
    }

    #[test]
    fn kazakh_sentences_with_loanwords_and_names_that_look_russian_stay_kazakh() {
        for sentence in LOOKALIKES_IN_A_KAZAKH_REPLY {
            let text = format!("Қайырлы кеш, Айбар! Қалай жағдайың? {sentence}");
            assert_eq!(lang_of(&text, Lang::Ru)[2], Lang::Kk, "{sentence}");
            assert_eq!(stated(&text, Lang::Kk)[2], Lang::Kk, "{sentence}");
        }
    }

    #[test]
    fn the_greeting_with_a_russian_question_sends_only_the_question_to_the_russian_voice() {
        let text = "Қайырлы кеш, Айбар! Приглушить свет, как обычно вечером?";
        assert_eq!(lang_of(text, Lang::Ru), vec![Lang::Kk, Lang::Ru]);
        assert_eq!(stated(text, Lang::Kk), vec![Lang::Kk, Lang::Ru]);
    }

    #[test]
    fn kazakh_sentences_stay_kazakh_inside_a_kazakh_reply_with_or_without_special_letters() {
        for sentence in KAZAKH_IN_A_KAZAKH_REPLY {
            let text = format!("Қайырлы кеш, Айбар! Қалай жағдайың? {sentence}");
            assert_eq!(lang_of(&text, Lang::Ru)[2], Lang::Kk, "{sentence}");
            assert_eq!(stated(&text, Lang::Kk)[2], Lang::Kk, "{sentence}");
        }
    }

    #[test]
    fn a_short_russian_sentence_alone_is_russian_and_a_loanword_alone_is_not_evidence() {
        assert_eq!(one("Включить свет?"), Lang::Ru);
        assert_eq!(
            lang_of(
                "Қалай жағдайың? Сіз қайдасыз? Мен жақсымын. Свет. Температура. Музыка.",
                Lang::Ru
            ),
            vec![Lang::Kk; 6]
        );
    }

    #[test]
    fn a_file_name_with_cyrillic_letters_does_not_change_the_language() {
        assert_eq!(
            lang_of("Қалай жағдайың? Ашыңыз есеп_қорытынды.docx қазір", Lang::Ru),
            vec![Lang::Kk, Lang::Kk]
        );
        assert_eq!(
            lang_of("Қалай жағдайың? Шам жанып тур отчёт.docx", Lang::Ru),
            vec![Lang::Kk, Lang::Kk]
        );
    }

    #[test]
    fn the_whole_kazakh_sample_text_is_kazakh_even_for_a_plain_sentence() {
        let text = "Сәлеметсіз бе! Бұл сөйлеу синтезін тексеруге арналған шағын мәтін. Бүгін жаңа бір нәрсе бастауға тамаша күн. Ыстық шай құйып, жайғасып отырыңыз да, менің дауысымды тыңдаңыз. Қалай, ұнады ма?";
        assert!(lang_of(text, Lang::Ru).iter().all(|l| *l == Lang::Kk));
        assert_eq!(
            lang_of(&format!("{text} Бугин жаксы кун."), Lang::Ru).last(),
            Some(&Lang::Kk)
        );
    }

    #[test]
    fn a_link_or_a_file_name_does_not_make_a_russian_sentence_english() {
        assert_eq!(
            lang_of("Открой https://example.com/a.b?x=1", Lang::Ru),
            vec![Lang::Ru]
        );
        assert_eq!(
            lang_of("Файл лежит в C:/Users/sosa/report.final.docx", Lang::Ru),
            vec![Lang::Ru]
        );
        assert_eq!(
            lang_of("Открой main.rs и README.md сейчас.", Lang::En),
            vec![Lang::Ru]
        );
        assert_eq!(
            lang_of("Ашыңыз https://example.com/a.b?x=1 қазір", Lang::Ru),
            vec![Lang::Kk]
        );
        assert_eq!(lang_of("Open src/main.rs now", Lang::Ru), vec![Lang::En]);
    }

    #[test]
    fn a_list_number_stays_with_its_text() {
        assert_eq!(
            split("Варианты: 1. в Документах. 2. в Загрузках."),
            vec!["Варианты: 1. в Документах.", "2. в Загрузках."]
        );
    }

    #[test]
    fn a_sentence_mixing_kazakh_and_russian_is_spoken_as_kazakh() {
        assert_eq!(sentence_language("Привет қалайсың", Lang::Ru), Lang::Kk);
    }

    #[test]
    fn a_kazakh_reply_keeps_a_sentence_without_special_letters_kazakh() {
        assert_eq!(
            lang_of(
                "Қалай жағдайың? Сіз қайдасыз? Мен жақсымын. Бугин жаксы кун. Рахмет.",
                Lang::Ru
            ),
            vec![Lang::Kk; 5]
        );
    }

    #[test]
    fn one_kazakh_sentence_in_a_long_russian_reply_does_not_turn_the_rest_kazakh() {
        assert_eq!(
            lang_of(
                "Привет. Сегодня ясно. Завтра будет дождь. Шам жанып тұр. Возьми зонт.",
                Lang::Ru
            ),
            vec![Lang::Ru, Lang::Ru, Lang::Ru, Lang::Kk, Lang::Ru]
        );
    }

    #[test]
    fn an_english_sentence_inside_a_kazakh_reply_stays_english() {
        assert_eq!(
            lang_of("Қалай жағдайың? Open the file. Сіз қайдасыз?", Lang::Ru),
            vec![Lang::Kk, Lang::En, Lang::Kk]
        );
    }

    #[test]
    fn a_sentence_of_digits_takes_the_language_of_the_reply() {
        assert_eq!(
            lang_of("Қалай жағдайың? 2024. Сіз қайдасыз?", Lang::Ru),
            vec![Lang::Kk, Lang::Kk, Lang::Kk]
        );
        assert_eq!(
            lang_of("Hello. 2024. Thanks.", Lang::Ru),
            vec![Lang::En, Lang::En, Lang::En]
        );
        assert_eq!(
            lang_of("Привет. 2024. Пока.", Lang::En),
            vec![Lang::Ru, Lang::Ru, Lang::Ru]
        );
    }

    #[test]
    fn a_reply_of_only_digits_takes_the_configured_language() {
        assert_eq!(lang_of("2024", Lang::Kk), vec![Lang::Kk]);
        assert_eq!(lang_of("12 + 30 = 42", Lang::En), vec![Lang::En]);
    }

    #[test]
    fn a_language_code_is_read_case_insensitively_and_unknown_ones_are_refused() {
        assert_eq!(Lang::parse(" KK "), Some(Lang::Kk));
        assert_eq!(Lang::parse("de"), None);
    }
}
