use crate::voice::sentences::Lang;

const WORDS: &[(&str, &str)] = &[
    ("wi-fi", "вай-фай"),
    ("wifi", "вай-фай"),
    ("bluetooth", "блютуз"),
    ("youtube", "ютуб"),
    ("google", "гугл"),
    ("gmail", "джимейл"),
    ("telegram", "телеграм"),
    ("whatsapp", "уатсап"),
    ("windows", "виндоус"),
    ("mac", "мак"),
    ("macos", "мак-о-эс"),
    ("ios", "ай-о-эс"),
    ("iphone", "айфон"),
    ("ipad", "айпэд"),
    ("android", "андроид"),
    ("spotify", "спотифай"),
    ("netflix", "нетфликс"),
    ("docker", "докер"),
    ("github", "гитхаб"),
    ("gitlab", "гитлаб"),
    ("git", "гит"),
    ("python", "пайтон"),
    ("rust", "раст"),
    ("node", "нод"),
    ("node.js", "нод джей-эс"),
    ("java", "джава"),
    ("javascript", "джаваскрипт"),
    ("typescript", "тайпскрипт"),
    ("linux", "линукс"),
    ("ubuntu", "убунту"),
    ("debian", "дебиан"),
    ("zigbee", "зигби"),
    ("tailscale", "тейлскейл"),
    ("aqara", "акара"),
    ("philips", "филипс"),
    ("hue", "хью"),
    ("huawei", "хуавей"),
    ("ikea", "икея"),
    ("xiaomi", "сяоми"),
    ("samsung", "самсунг"),
    ("apple", "эпл"),
    ("amazon", "амазон"),
    ("alexa", "алекса"),
    ("siri", "сири"),
    ("yandex", "яндекс"),
    ("instagram", "инстаграм"),
    ("facebook", "фейсбук"),
    ("tiktok", "тикток"),
    ("twitter", "твиттер"),
    ("discord", "дискорд"),
    ("zoom", "зум"),
    ("skype", "скайп"),
    ("chrome", "хром"),
    ("firefox", "файерфокс"),
    ("edge", "эдж"),
    ("safari", "сафари"),
    ("openai", "оупен-эй-ай"),
    ("chatgpt", "чат-джи-пи-ти"),
    ("gpt", "джи-пи-ти"),
    ("claude", "клод"),
    ("anthropic", "энтропик"),
    ("nvidia", "энвидиа"),
    ("intel", "интел"),
    ("asus", "асус"),
    ("sony", "сони"),
    ("xbox", "иксбокс"),
    ("playstation", "плейстейшн"),
    ("steam", "стим"),
    ("tesla", "тесла"),
    ("uber", "убер"),
    ("report", "репорт"),
    ("example", "экзампл"),
    ("readme", "ридми"),
    ("config", "конфиг"),
    ("email", "имейл"),
    ("e-mail", "имейл"),
    ("mail", "мейл"),
    ("online", "онлайн"),
    ("offline", "офлайн"),
    ("internet", "интернет"),
    ("router", "роутер"),
    ("server", "сервер"),
    ("client", "клиент"),
    ("login", "логин"),
    ("password", "пароль"),
    ("user", "юзер"),
    ("admin", "админ"),
    ("root", "рут"),
    ("file", "файл"),
    ("folder", "фолдер"),
    ("download", "даунлоад"),
    ("upload", "аплоад"),
    ("update", "апдейт"),
    ("backup", "бэкап"),
    ("restart", "рестарт"),
    ("reset", "ресет"),
    ("start", "старт"),
    ("stop", "стоп"),
    ("play", "плей"),
    ("pause", "пауза"),
    ("mute", "мьют"),
    ("volume", "вольюм"),
    ("smart", "смарт"),
    ("home", "хоум"),
    ("light", "лайт"),
    ("lamp", "лэмп"),
    ("sensor", "сенсор"),
    ("switch", "свитч"),
    ("hub", "хаб"),
    ("app", "эп"),
    ("apps", "эпс"),
    ("store", "стор"),
    ("cloud", "клауд"),
    ("chat", "чат"),
    ("bot", "бот"),
    ("token", "токен"),
    ("ok", "окей"),
    ("okay", "окей"),
    ("hello", "хеллоу"),
    ("hi", "хай"),
    ("yes", "йес"),
    ("no", "ноу"),
    ("wow", "вау"),
    ("pro", "про"),
    ("max", "макс"),
    ("mini", "мини"),
    ("plus", "плюс"),
    ("air", "эйр"),
    ("ultra", "ультра"),
    ("led", "лэд"),
    ("ram", "рэм"),
    ("lan", "лэн"),
    ("wan", "вэн"),
    ("pdf", "пэ-дэ-эф"),
    ("json", "джейсон"),
    ("npm", "эн-пи-эм"),
    ("cargo", "карго"),
    ("shell", "шелл"),
    ("terminal", "терминал"),
    ("browser", "браузер"),
    ("screenshot", "скриншот"),
    ("wallpaper", "обои"),
    ("notebook", "ноутбук"),
    ("laptop", "лэптоп"),
    ("tablet", "планшет"),
    ("monitor", "монитор"),
    ("speaker", "спикер"),
    ("camera", "камера"),
    ("print", "принт"),
    ("scan", "скан"),
    ("link", "линк"),
    ("site", "сайт"),
    ("website", "вебсайт"),
    ("web", "веб"),
    ("blog", "блог"),
    ("post", "пост"),
    ("like", "лайк"),
    ("jumabek", "Джумабек"),
];

const KAZAKH_WORDS: &[(&str, &str)] = &[("jumabek", "Жумабек")];

const EXTENSIONS: &[(&str, &str)] = &[
    ("txt", "тэ-икс-тэ"),
    ("pdf", "пэ-дэ-эф"),
    ("exe", "экзе"),
    ("com", "ком"),
    ("kz", "кей-зет"),
    ("ru", "ру"),
    ("jpg", "джейпег"),
    ("jpeg", "джейпег"),
    ("json", "джейсон"),
    ("png", "пэ-эн-гэ"),
    ("doc", "док"),
    ("docx", "докс"),
    ("xls", "экс-эл-эс"),
    ("xlsx", "экс-эл-эс-икс"),
    ("csv", "цэ-эс-вэ"),
    ("md", "эм-дэ"),
    ("py", "пай"),
    ("rs", "эр-эс"),
    ("js", "джей-эс"),
    ("ts", "тэ-эс"),
    ("html", "эйч-ти-эм-эл"),
    ("htm", "эйч-ти-эм"),
    ("css", "си-эс-эс"),
    ("mp3", "эм-пэ-три"),
    ("mp4", "эм-пэ-четыре"),
    ("zip", "зип"),
    ("log", "лог"),
    ("ini", "ини"),
    ("yml", "ямл"),
    ("yaml", "ямл"),
    ("toml", "томл"),
    ("sh", "эс-эйч"),
    ("bat", "бат"),
    ("wav", "вэв"),
    ("gif", "гиф"),
    ("svg", "эс-ви-джи"),
    ("apk", "эй-пи-кей"),
    ("iso", "айсо"),
    ("rar", "рар"),
    ("tar", "тар"),
    ("gz", "джи-зед"),
    ("sql", "эс-кью-эл"),
    ("cfg", "конфиг"),
    ("conf", "конф"),
    ("tmp", "темп"),
    ("db", "дэ-бэ"),
    ("bin", "бин"),
    ("dll", "ди-эл-эл"),
    ("lock", "лок"),
    ("pptx", "пэ-пэ-тэ-икс"),
    ("ppt", "пэ-пэ-тэ"),
    ("rtf", "эр-ти-эф"),
    ("mov", "мов"),
    ("mkv", "эм-кей-ви"),
    ("avi", "ави"),
    ("flac", "флак"),
    ("ogg", "огг"),
    ("m4a", "эм-четыре-эй"),
    ("webp", "веб-пи"),
    ("heic", "хейк"),
    ("org", "орг"),
    ("net", "нет"),
    ("io", "ай-оу"),
    ("dev", "дев"),
    ("app", "эп"),
    ("ai", "эй-ай"),
    ("info", "инфо"),
    ("edu", "эду"),
    ("gov", "гов"),
    ("me", "ми"),
    ("tv", "ти-ви"),
    ("by", "бай"),
    ("ua", "ю-эй"),
    ("uk", "ю-кей"),
    ("us", "ю-эс"),
    ("eu", "е-ю"),
    ("de", "дэ-е"),
    ("cn", "си-эн"),
    ("jp", "джей-пи"),
    ("xyz", "икс-уай-зед"),
    ("cpp", "си-плюс-плюс"),
    ("go", "го"),
    ("php", "пи-эйч-пи"),
];

const UNITS: &[(&str, &str, &str, &str)] = &[
    ("gb", "гигабайт", "гигабайт", "гигабайта"),
    ("mb", "мегабайт", "мегабайт", "мегабайта"),
    ("kb", "килобайт", "килобайт", "килобайта"),
    ("tb", "терабайт", "терабайт", "терабайта"),
    ("khz", "килогерц", "килогерц", "килогерца"),
    ("mhz", "мегагерц", "мегагерц", "мегагерца"),
    ("ghz", "гигагерц", "гигагерц", "гигагерца"),
    ("hz", "герц", "герц", "герца"),
    ("kwh", "киловатт-час", "киловатт-сағат", "киловатт-часа"),
    ("kw", "киловатт", "киловатт", "киловатта"),
    (
        "fps",
        "кадров в секунду",
        "секундына кадр",
        "кадра в секунду",
    ),
    (
        "mbps",
        "мегабит в секунду",
        "секундына мегабит",
        "мегабита в секунду",
    ),
    (
        "gbps",
        "гигабит в секунду",
        "секундына гигабит",
        "гигабита в секунду",
    ),
    (
        "kbps",
        "килобит в секунду",
        "секундына килобит",
        "килобита в секунду",
    ),
    (
        "mb/s",
        "мегабайт в секунду",
        "секундына мегабайт",
        "мегабайта в секунду",
    ),
    (
        "km/h",
        "километров в час",
        "сағатына километр",
        "километра в час",
    ),
    (
        "kmh",
        "километров в час",
        "сағатына километр",
        "километра в час",
    ),
    (
        "m/s",
        "метров в секунду",
        "секундына метр",
        "метра в секунду",
    ),
    ("mph", "миль в час", "сағатына миль", "мили в час"),
    (
        "rpm",
        "оборотов в минуту",
        "минутына айналым",
        "оборота в минуту",
    ),
    ("kg", "килограмм", "килограмм", "килограмма"),
    ("km", "километр", "километр", "километра"),
    ("cm", "сантиметр", "сантиметр", "сантиметра"),
    ("mm", "миллиметр", "миллиметр", "миллиметра"),
    ("ms", "миллисекунд", "миллисекунд", "миллисекунды"),
    ("ml", "миллилитр", "миллилитр", "миллилитра"),
    ("w", "ватт", "ватт", "ватта"),
    ("v", "вольт", "вольт", "вольта"),
    ("a", "ампер", "ампер", "ампера"),
    ("m", "метр", "метр", "метра"),
    ("s", "секунд", "секунд", "секунды"),
    ("h", "час", "сағат", "часа"),
    ("l", "литр", "литр", "литра"),
];

const RU_FRACTIONS: &[&str] = &[
    "десятая",
    "десятых",
    "сотая",
    "сотых",
    "тысячная",
    "тысячных",
];

const KK_DENOMINATORS: &[&str] = &["оннан", "жүзден", "мыңнан"];

const KK_NUMBERS: &[&str] = &[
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
    "он",
    "жиырма",
    "отыз",
    "қырық",
    "елу",
    "алпыс",
    "жетпіс",
    "сексен",
    "тоқсан",
    "жүз",
    "мың",
];

const KAZAKH_SUFFIXES: &[&str] = &[
    "ға", "ге", "қа", "ке", "на", "не", "да", "де", "та", "те", "нан", "нен", "дан", "ден", "тан",
    "тен", "ның", "нің", "дың", "дің", "тың", "тің", "мен", "бен", "пен", "ды", "ді", "ты", "ті",
    "ны", "ні", "дағы", "дегі", "тағы", "тегі", "ым", "ім", "мыз", "міз", "ыңыз", "іңіз", "сы",
    "сі", "ын", "ін", "ында", "інде", "нда", "нде", "ымен", "імен", "ң",
];

const RUSSIAN_ENDINGS: &[&str] = &[
    "а", "я", "у", "ю", "е", "и", "ы", "ки", "ка", "ку", "ке", "ом", "ем", "ов", "ах", "ях", "ам",
    "ям", "ами", "ями", "ей", "ой", "ого", "ому", "ий", "ый",
];

const ENGLISH_LETTERS: [&str; 26] = [
    "эй",
    "би",
    "си",
    "ди",
    "и",
    "эф",
    "джи",
    "эйч",
    "ай",
    "джей",
    "кей",
    "эл",
    "эм",
    "эн",
    "оу",
    "пи",
    "кью",
    "ар",
    "эс",
    "ти",
    "ю",
    "ви",
    "дабл-ю",
    "икс",
    "уай",
    "зед",
];

const RUSSIAN_LETTERS: [&str; 26] = [
    "а",
    "бэ",
    "цэ",
    "дэ",
    "е",
    "эф",
    "гэ",
    "ха",
    "и",
    "йот",
    "ка",
    "эль",
    "эм",
    "эн",
    "о",
    "пэ",
    "ку",
    "эр",
    "эс",
    "тэ",
    "у",
    "вэ",
    "дубль-вэ",
    "икс",
    "игрек",
    "зэт",
];

const DIGRAPHS: &[(&str, &str)] = &[
    ("tion", "шн"),
    ("sion", "жн"),
    ("igh", "ай"),
    ("tch", "ч"),
    ("dge", "дж"),
    ("sch", "ск"),
    ("sh", "ш"),
    ("ch", "ч"),
    ("th", "т"),
    ("ph", "ф"),
    ("ck", "к"),
    ("kh", "х"),
    ("zh", "ж"),
    ("qu", "кв"),
    ("oo", "у"),
    ("ee", "и"),
    ("ea", "и"),
    ("ou", "ау"),
    ("ow", "ау"),
    ("oa", "оу"),
    ("ai", "эй"),
    ("ay", "эй"),
    ("ei", "эй"),
    ("oi", "ой"),
    ("oy", "ой"),
    ("aw", "о"),
    ("au", "о"),
    ("ew", "ю"),
    ("ie", "и"),
    ("ng", "нг"),
    ("wh", "в"),
    ("wr", "р"),
    ("kn", "н"),
    ("gh", "г"),
];

const SILENT_E_WORDS: &[&str] = &[
    "have", "give", "live", "love", "some", "come", "done", "none", "gone", "more", "were",
];

pub fn is_latin(c: char) -> bool {
    c.is_alphabetic()
        && matches!(
            c as u32,
            0x41..=0x5A
                | 0x61..=0x7A
                | 0xC0..=0x2FF
                | 0x1D00..=0x1DBF
                | 0x1E00..=0x1EFF
                | 0x2C60..=0x2C7F
                | 0xA720..=0xA7FF
                | 0xFB00..=0xFB06
                | 0xFF21..=0xFF3A
                | 0xFF41..=0xFF5A
        )
}

fn is_cyrillic(c: char) -> bool {
    matches!(c as u32, 0x0400..=0x052F) && c.is_alphabetic()
}

pub fn cyrillic(text: &str, lang: Lang) -> String {
    if lang == Lang::En || !text.chars().any(is_latin) {
        return text.to_string();
    }

    let mut out = String::with_capacity(text.len() * 2);
    let mut token = String::new();
    let mut flow = Flow::default();

    for c in text.chars() {
        if c.is_whitespace() {
            flush(&mut token, &mut out, lang, &mut flow);
            out.push(c);
        } else {
            token.push(c);
        }
    }
    flush(&mut token, &mut out, lang, &mut flow);

    out.chars().filter(|c| !is_latin(*c)).collect()
}

#[derive(Default)]
struct Flow {
    after_digit: bool,
    decimal: bool,
    kk_stage: u8,
}

fn flush(token: &mut String, out: &mut String, lang: Lang, flow: &mut Flow) {
    if token.is_empty() {
        return;
    }
    let decimal_unit = if flow.decimal {
        decimal_unit(token, lang)
    } else {
        None
    };
    match decimal_unit {
        Some(said) => out.push_str(&said),
        None => out.push_str(&speak_token(token, lang, flow.after_digit)),
    }
    flow.after_digit = token
        .chars()
        .rev()
        .find(|c| c.is_alphanumeric())
        .is_some_and(|c| c.is_ascii_digit());
    advance_decimal(token, lang, flow);
    token.clear();
}

fn advance_decimal(token: &str, lang: Lang, flow: &mut Flow) {
    let clean = token.ends_with(char::is_alphanumeric);
    let word: String = token
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect();
    if lang == Lang::Kk {
        flow.kk_stage = match flow.kk_stage {
            1 if KK_DENOMINATORS.contains(&word.as_str()) => 2,
            2 if KK_NUMBERS.contains(&word.as_str()) => 2,
            _ if word == "бүтін" => 1,
            _ => 0,
        };
        flow.decimal = clean && flow.kk_stage == 2;
    } else {
        flow.decimal = clean && RU_FRACTIONS.contains(&word.as_str());
    }
}

fn decimal_unit(token: &str, lang: Lang) -> Option<String> {
    let start = token.find(char::is_alphanumeric)?;
    let end = token
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_alphanumeric())
        .map(|(i, c)| i + c.len_utf8())?;
    let key = key_of(&token[start..end]);
    let (_, _, kk, decimal) = UNITS.iter().find(|(k, _, _, _)| *k == key)?;
    let said = if lang == Lang::Kk { kk } else { decimal };
    Some(format!("{}{}{}", &token[..start], said, &token[end..]))
}

fn speak_token(token: &str, lang: Lang, after_digit: bool) -> String {
    if !token.chars().any(is_latin) {
        return token.to_string();
    }
    let Some(start) = token.find(char::is_alphanumeric) else {
        return token.to_string();
    };
    let end = token
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_alphanumeric())
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(token.len());

    format!(
        "{}{}{}",
        &token[..start],
        speak_core(&token[start..end], lang, after_digit),
        &token[end..]
    )
}

fn speak_core(core: &str, lang: Lang, after_digit: bool) -> String {
    if let Some(at) = core.find(is_cyrillic) {
        let (left, right) = core.split_at(at);
        let head = if left.chars().any(is_latin) {
            let said = speak_core(
                left.trim_end_matches(['-', '–', '\'', '’', '_']),
                lang,
                after_digit,
            );
            if left.ends_with(['-', '–']) && !is_case_suffix(right) {
                format!("{said}-")
            } else {
                said
            }
        } else {
            left.to_string()
        };
        let tail = match right.find(is_latin) {
            Some(j) => format!("{}{}", &right[..j], speak_core(&right[j..], lang, false)),
            None => right.to_string(),
        };
        return format!("{head}{tail}");
    }

    let key = key_of(core);
    if let Some(word) = dictionary(&key, lang) {
        return word;
    }
    if (after_digit || key.contains('/'))
        && let Some(unit) = unit(&key, lang)
    {
        return unit;
    }
    if let Some(mail) = email(core, lang) {
        return mail;
    }
    if let Some(dotted) = dotted(core, lang, true) {
        return dotted;
    }
    if core.contains('/') {
        return core
            .split('/')
            .map(|part| speak_part(part, lang, false))
            .collect::<Vec<_>>()
            .join("/");
    }
    speak_part(core, lang, after_digit)
}

fn is_case_suffix(right: &str) -> bool {
    let word: String = right
        .chars()
        .take_while(|c| is_cyrillic(*c))
        .flat_map(char::to_lowercase)
        .collect();
    KAZAKH_SUFFIXES.contains(&word.as_str()) || RUSSIAN_ENDINGS.contains(&word.as_str())
}

fn key_of(text: &str) -> String {
    text.chars()
        .filter(|c| !matches!(c, '\'' | '’'))
        .flat_map(char::to_lowercase)
        .collect()
}

fn dictionary(key: &str, lang: Lang) -> Option<String> {
    if lang == Lang::Kk
        && let Some((_, word)) = KAZAKH_WORDS.iter().find(|(k, _)| *k == key)
    {
        return Some(word.to_string());
    }
    WORDS
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, word)| word.to_string())
}

fn unit(key: &str, lang: Lang) -> Option<String> {
    UNITS
        .iter()
        .find(|(k, _, _, _)| *k == key)
        .map(|(_, ru, kk, _)| {
            if lang == Lang::Kk {
                kk.to_string()
            } else {
                ru.to_string()
            }
        })
}

fn dot_word(lang: Lang) -> &'static str {
    if lang == Lang::Kk {
        "нүкте"
    } else {
        "точка"
    }
}

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-')
}

fn dotted(text: &str, lang: Lang, last_is_extension: bool) -> Option<String> {
    let segments: Vec<&str> = text.split('.').collect();
    if segments.len() < 2
        || segments
            .iter()
            .any(|s| s.is_empty() || !s.chars().all(is_name_char))
        || !text.chars().any(is_latin)
    {
        return None;
    }
    let last = segments[segments.len() - 1];
    if last_is_extension
        && !(last.starts_with(|c: char| c.is_ascii_alphabetic()) && (1..=6).contains(&last.len()))
    {
        return None;
    }

    let mut spoken: Vec<String> = Vec::new();
    for (i, segment) in segments.iter().enumerate() {
        if last_is_extension && i == segments.len() - 1 {
            spoken.push(extension(segment, lang));
        } else {
            spoken.push(speak_part(segment, lang, false));
        }
    }
    Some(spoken.join(&format!(" {} ", dot_word(lang))))
}

fn email(text: &str, lang: Lang) -> Option<String> {
    let (local, domain) = text.split_once('@')?;
    if local.is_empty() || domain.contains('@') || !domain.contains('.') {
        return None;
    }
    let local_ok = local
        .chars()
        .all(|c| is_name_char(c) || matches!(c, '.' | '+' | '%'));
    if !local_ok {
        return None;
    }
    let said_local = dotted(local, lang, false).unwrap_or_else(|| speak_part(local, lang, false));
    let said_domain = dotted(domain, lang, true)?;
    Some(format!("{said_local} собака {said_domain}"))
}

fn extension(segment: &str, lang: Lang) -> String {
    let key = segment.to_lowercase();
    if let Some((_, said)) = EXTENSIONS.iter().find(|(k, _)| *k == key) {
        return said.to_string();
    }
    if !key.is_empty() && key.chars().all(|c| c.is_ascii_lowercase()) && key.len() <= 4 {
        return key
            .chars()
            .map(|c| RUSSIAN_LETTERS[(c as u8 - b'a') as usize])
            .collect::<Vec<_>>()
            .join("-");
    }
    speak_part(segment, lang, false)
}

fn speak_part(part: &str, lang: Lang, after_digit: bool) -> String {
    let key = key_of(part);
    if let Some(word) = dictionary(&key, lang) {
        return word;
    }

    let mut out = String::new();
    let mut piece = String::new();
    let mut first = true;
    for c in part.chars() {
        if matches!(c, '-' | '_') {
            out.push_str(&speak_piece(&piece, lang, after_digit && first));
            out.push(if c == '-' { '-' } else { ' ' });
            piece.clear();
            first = false;
        } else if !matches!(c, '\'' | '’') {
            piece.push(c);
        }
    }
    out.push_str(&speak_piece(&piece, lang, after_digit && first));
    out
}

fn speak_piece(piece: &str, lang: Lang, after_digit: bool) -> String {
    let chars: Vec<char> = piece.chars().collect();
    let mut out = String::new();
    let mut i = 0;

    while i < chars.len() {
        if !is_latin(chars[i]) {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && is_latin(chars[i]) {
            i += 1;
        }
        let run: String = chars[start..i].iter().collect();
        let digit_before = if start > 0 {
            chars[start - 1].is_ascii_digit()
        } else {
            after_digit
        };

        let said_unit = if digit_before {
            unit(&key_of(&folded(&run)), lang)
        } else {
            None
        };
        match said_unit {
            Some(said) => {
                if start > 0 {
                    out.push(' ');
                }
                out.push_str(&said);
            }
            None => {
                if start > 0 && digit_before && run.chars().count() == 1 {
                    out.push(' ');
                }
                out.push_str(&speak_run(&run, lang));
            }
        }
    }

    out
}

fn fold_char(c: char) -> &'static str {
    let lower = c.to_lowercase().next().unwrap_or(c);
    match lower {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => "a",
        'ç' | 'ć' | 'ĉ' => "c",
        'č' => "ch",
        'ď' | 'đ' | 'ð' => "d",
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ė' | 'ę' | 'ě' => "e",
        'ĝ' | 'ğ' => "g",
        'ĥ' => "h",
        'ì' | 'í' | 'î' | 'ï' | 'ī' | 'ĩ' | 'ı' => "i",
        'ĵ' => "j",
        'ķ' => "k",
        'ĺ' | 'ļ' | 'ľ' | 'ł' => "l",
        'ñ' | 'ń' | 'ň' => "n",
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ő' => "o",
        'ŕ' | 'ř' => "r",
        'ś' | 'ŝ' | 'ş' => "s",
        'š' => "sh",
        'ţ' | 'ť' => "t",
        'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' => "u",
        'ŵ' => "w",
        'ý' | 'ÿ' | 'ŷ' => "y",
        'ź' | 'ż' => "z",
        'ž' => "zh",
        'ß' => "ss",
        'æ' => "ae",
        'œ' => "oe",
        'þ' => "th",
        'ĳ' => "ij",
        '\u{FB00}' => "ff",
        '\u{FB01}' => "fi",
        '\u{FB02}' => "fl",
        '\u{FB03}' => "ffi",
        '\u{FB04}' => "ffl",
        '\u{FB05}' | '\u{FB06}' => "st",
        _ => "",
    }
}

fn folded(run: &str) -> String {
    let mut out = String::with_capacity(run.len());
    for c in run.chars() {
        if c.is_ascii_alphabetic() {
            out.push(c);
        } else if matches!(c as u32, 0xFF21..=0xFF3A | 0xFF41..=0xFF5A) {
            let base = if c as u32 >= 0xFF41 {
                c as u32 - 0xFF41 + 'a' as u32
            } else {
                c as u32 - 0xFF21 + 'A' as u32
            };
            out.push(char::from_u32(base).unwrap_or('a'));
        } else {
            let said = fold_char(c);
            if c.is_uppercase() {
                out.push_str(&said.to_uppercase());
            } else {
                out.push_str(said);
            }
        }
    }
    out
}

fn speak_run(run: &str, lang: Lang) -> String {
    let ascii = folded(run);
    if ascii.is_empty() {
        return String::new();
    }
    let key = ascii.to_lowercase();
    if let Some(word) = dictionary(&key, lang) {
        return word;
    }
    if let Some(number) = roman(&ascii, lang) {
        return number;
    }

    let pieces = camel_pieces(&ascii);
    pieces
        .iter()
        .map(|piece| speak_word(piece, lang))
        .collect::<Vec<_>>()
        .join("-")
}

fn speak_word(word: &str, lang: Lang) -> String {
    let key = word.to_lowercase();
    if let Some(said) = dictionary(&key, lang) {
        return said;
    }
    if word.len() == 1 {
        return ENGLISH_LETTERS[(key.as_bytes()[0] - b'a') as usize].to_string();
    }
    let vowels = key.chars().filter(|c| "aeiouy".contains(*c)).count();
    let upper = word.chars().all(|c| c.is_ascii_uppercase());
    if upper && (word.len() <= 4 || (vowels == 0 && word.len() <= 6)) {
        return key
            .chars()
            .map(|c| ENGLISH_LETTERS[(c as u8 - b'a') as usize])
            .collect::<Vec<_>>()
            .join("-");
    }
    translit(&key)
}

fn camel_pieces(word: &str) -> Vec<String> {
    let chars: Vec<char> = word.chars().collect();
    let mut pieces: Vec<String> = Vec::new();
    let mut current = String::new();

    for (i, c) in chars.iter().enumerate() {
        if i > 0 {
            let prev = chars[i - 1];
            let next_lower = chars.get(i + 1).is_some_and(|n| n.is_ascii_lowercase());
            let boundary = (prev.is_ascii_lowercase() && c.is_ascii_uppercase())
                || (prev.is_ascii_uppercase() && c.is_ascii_uppercase() && next_lower);
            if boundary {
                pieces.push(std::mem::take(&mut current));
            }
        }
        current.push(*c);
    }
    pieces.push(current);
    pieces
}

fn roman(word: &str, lang: Lang) -> Option<String> {
    if word.len() < 2 || !word.chars().all(|c| matches!(c, 'I' | 'V' | 'X' | 'L')) {
        return None;
    }
    let value = |c: char| match c {
        'I' => 1i64,
        'V' => 5,
        'X' => 10,
        _ => 50,
    };
    let chars: Vec<char> = word.chars().collect();
    let mut total = 0i64;
    for (i, c) in chars.iter().enumerate() {
        let here = value(*c);
        if chars.get(i + 1).is_some_and(|n| value(*n) > here) {
            total -= here;
        } else {
            total += here;
        }
    }
    if !(1..=39).contains(&total) || roman_of(total as u64) != word {
        return None;
    }
    let total = total as u64;
    Some(if lang == Lang::Kk {
        crate::voice::numbers::kk_words(total)
    } else {
        crate::voice::numbers::ru_words(total, false)
    })
}

fn roman_of(mut n: u64) -> String {
    let mut out = String::new();
    for (value, text) in [(10, "X"), (9, "IX"), (5, "V"), (4, "IV"), (1, "I")] {
        while n >= value {
            out.push_str(text);
            n -= value;
        }
    }
    out
}

fn translit(word: &str) -> String {
    let chars: Vec<char> = word.chars().filter(char::is_ascii_lowercase).collect();
    let n = chars.len();
    let vowel = |c: char| matches!(c, 'a' | 'e' | 'i' | 'o' | 'u' | 'y');
    let mut end = n;
    let mut suffix = "";
    let mut long_at: Option<usize> = None;

    if n >= 3 && chars[n - 2] == 'l' && chars[n - 1] == 'e' && !vowel(chars[n - 3]) {
        end = n - 2;
        suffix = "л";
    } else if n >= 4 && chars[n - 1] == 'e' && !vowel(chars[n - 2]) {
        end = n - 1;
        if matches!(chars[n - 3], 'a' | 'i' | 'o' | 'u') && !SILENT_E_WORDS.contains(&word) {
            long_at = Some(n - 3);
        }
    }

    let starts = |i: usize, pattern: &str| {
        let wanted: Vec<char> = pattern.chars().collect();
        i + wanted.len() <= end && chars[i..i + wanted.len()] == wanted[..]
    };

    let mut out = String::new();
    let mut i = 0;
    while i < end {
        let c = chars[i];
        if long_at == Some(i) {
            out.push_str(match c {
                'a' => "эй",
                'i' => "ай",
                'o' => "оу",
                _ => "ю",
            });
            i += 1;
            continue;
        }
        if let Some((pattern, said)) = DIGRAPHS.iter().find(|(p, _)| starts(i, p)) {
            out.push_str(said);
            i += pattern.len();
            continue;
        }
        if i + 1 < end && chars[i + 1] == c && !vowel(c) && !matches!(c, 'c' | 'x') {
            i += 1;
            continue;
        }

        let next = chars.get(i + 1).copied().filter(|_| i + 1 < end);
        let said = match c {
            'a' => "а",
            'b' => "б",
            'c' if matches!(next, Some('e' | 'i' | 'y')) => "с",
            'c' | 'k' | 'q' => "к",
            'd' => "д",
            'e' if i == 0 || vowel(chars[i - 1]) => "э",
            'e' => "е",
            'f' => "ф",
            'g' => "г",
            'h' => "х",
            'i' => "и",
            'j' => "дж",
            'l' => "л",
            'm' => "м",
            'n' => "н",
            'o' => "о",
            'p' => "п",
            'r' => "р",
            's' => "с",
            't' => "т",
            'u' if i > 0 && next.is_some_and(|n| !vowel(n)) && !vowel(chars[i - 1]) => "а",
            'u' => "у",
            'v' | 'w' => "в",
            'x' => "кс",
            'y' if i == 0 => "й",
            'y' => "и",
            'z' => "з",
            _ => "",
        };
        out.push_str(said);
        i += 1;
    }
    out.push_str(suffix);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voice::sentences;

    fn ru(text: &str) -> String {
        cyrillic(text, Lang::Ru)
    }

    fn kk(text: &str) -> String {
        cyrillic(text, Lang::Kk)
    }

    #[test]
    fn a_file_name_and_a_host_are_spoken_with_the_dot_as_a_word() {
        assert_eq!(
            ru("Файл лежит в report.txt, ссылка example.com."),
            "Файл лежит в репорт точка тэ-икс-тэ, ссылка экзампл точка ком."
        );
        assert_eq!(kk("Файл report.txt"), "Файл репорт нүкте тэ-икс-тэ");
    }

    #[test]
    fn extensions_are_spoken_the_usual_way() {
        for (said, expected) in [
            ("a.pdf", "эй точка пэ-дэ-эф"),
            ("setup.exe", "сетап точка экзе"),
            ("shop.kz", "шоп точка кей-зет"),
            ("site.ru", "сайт точка ру"),
            ("photo.jpg", "фото точка джейпег"),
            ("data.json", "дата точка джейсон"),
            ("main.rs", "мэйн точка эр-эс"),
        ] {
            assert_eq!(ru(said), expected, "{said}");
        }
    }

    #[test]
    fn brands_and_tech_words_come_from_the_dictionary() {
        assert_eq!(
            ru("Подключил колонку к Wi-Fi и открыл YouTube."),
            "Подключил колонку к вай-фай и открыл ютуб."
        );
        assert_eq!(
            ru("Telegram, WhatsApp, iPhone, Android, GitHub, Zigbee, IKEA"),
            "телеграм, уатсап, айфон, андроид, гитхаб, зигби, икея"
        );
    }

    #[test]
    fn the_name_of_the_assistant_has_a_russian_and_a_kazakh_form() {
        assert_eq!(ru("JumaBek"), "Джумабек");
        assert_eq!(kk("JumaBek"), "Жумабек");
    }

    #[test]
    fn a_suffix_after_a_latin_word_is_attached_to_the_spoken_word() {
        assert_eq!(kk("WhatsApp-на"), "уатсапна");
        assert_eq!(kk("Wi-Fi-ға"), "вай-файға");
        assert_eq!(kk("iPhone-ға"), "айфонға");
        assert_eq!(kk("WhatsApp-қа хабарлама"), "уатсапқа хабарлама");
        assert_eq!(kk("Wi-Fiға"), "вай-файға");
    }

    #[test]
    fn acronyms_are_read_letter_by_letter_and_other_words_by_reading_rules() {
        assert_eq!(ru("USB"), "ю-эс-би");
        assert_eq!(ru("API"), "эй-пи-ай");
        assert_eq!(ru("TV"), "ти-ви");
        assert_eq!(ru("CPU"), "си-пи-ю");
        assert_eq!(ru("LED"), "лэд");
        assert_eq!(ru("name"), "нэйм");
        assert_eq!(ru("table"), "табл");
        assert_eq!(ru("SmartThings"), "смарт-тингс");
        assert_eq!(ru("GPT-4"), "джи-пи-ти-4");
    }

    #[test]
    fn units_after_a_number_are_words_and_roman_numerals_are_numbers() {
        assert_eq!(ru("Осталось 5 GB"), "Осталось 5 гигабайт");
        assert_eq!(ru("Занято 5GB"), "Занято 5 гигабайт");
        assert_eq!(ru("Потребление 2 kWh"), "Потребление 2 киловатт-час");
        assert_eq!(ru("Ветер 5 km/h"), "Ветер 5 километров в час");
        assert_eq!(kk("Жел 5 m/s"), "Жел 5 секундына метр");
        assert_eq!(ru("Глава IV"), "Глава четыре");
        assert_eq!(ru("Витамин A"), "Витамин эй");
    }

    #[test]
    fn hue_and_huawei_are_brands_in_both_languages() {
        assert_eq!(ru("Philips Hue"), "филипс хью");
        assert_eq!(kk("Philips Hue"), "филипс хью");
        assert_eq!(ru("Huawei"), "хуавей");
    }

    #[test]
    fn a_g_after_a_digit_is_a_letter_and_not_a_gram() {
        assert_eq!(ru("Сеть 5G и 4G"), "Сеть 5 джи и 4 джи");
        assert_eq!(kk("5G"), "5 джи");
        assert_eq!(ru("Вес 3 kg"), "Вес 3 килограмм");
    }

    fn piped(text: &str, lang: Lang) -> String {
        cyrillic(&crate::voice::numbers::spoken(text, lang), lang)
    }

    #[test]
    fn a_unit_after_a_decimal_number_takes_the_genitive_singular() {
        for (text, expected) in [
            ("2,5 GB", "две целых пять десятых гигабайта"),
            ("2.5 GB", "две целых пять десятых гигабайта"),
            ("0,25 kg", "ноль целых двадцать пять сотых килограмма"),
            ("1,5 kWh", "одна целая пять десятых киловатт-часа"),
            ("3,5 km/h", "три целых пять десятых километра в час"),
            ("1,5 MB", "одна целая пять десятых мегабайта"),
            ("1,5 TB", "одна целая пять десятых терабайта"),
        ] {
            assert_eq!(piped(text, Lang::Ru), expected, "{text}");
        }
        assert_eq!(piped("2,5 GB", Lang::Kk), "екі бүтін оннан бес гигабайт");
        assert_eq!(
            piped("1250,5 km/h", Lang::Kk),
            "мың екі жүз елу бүтін оннан бес сағатына километр"
        );
    }

    #[test]
    fn a_hyphen_before_a_whole_russian_word_stays_and_before_a_case_suffix_goes() {
        assert_eq!(ru("LED-лампа"), "лэд-лампа");
        assert_eq!(ru("USB-порт"), "ю-эс-би-порт");
        assert_eq!(ru("Wi-Fi-роутер"), "вай-фай-роутер");
        assert_eq!(kk("USB-ге"), "ю-эс-биге");
        assert_eq!(ru("SMS-ки"), "эс-эм-эски");
        assert_eq!(ru("Wi-Fi-я"), "вай-файя");
    }

    #[test]
    fn an_email_address_is_spoken_with_sobaka_and_dots() {
        assert_eq!(
            ru("Пиши ivan.petrov@mail.ru"),
            "Пиши иван точка петров собака мейл точка ру"
        );
    }

    #[test]
    fn text_without_latin_letters_and_english_text_are_returned_untouched() {
        assert_eq!(ru("Привет, 5 градусов."), "Привет, 5 градусов.");
        assert_eq!(cyrillic("Open the file.", Lang::En), "Open the file.");
    }

    #[test]
    fn rewriting_never_splits_or_merges_sentences_or_changes_digits() {
        let text =
            "Файл report.txt отправлен в Telegram. Версия 3.2.1 вышла, размер 5 GB! Пиши a@b.com?";
        let said = ru(text);
        assert_eq!(sentences::split(text).len(), sentences::split(&said).len());
        assert!(said.contains("3.2.1"));
        assert!(said.contains(" 5 гигабайт"));
    }

    #[test]
    fn odd_unicode_never_panics_and_leaves_no_latin_letters() {
        let alphabet: Vec<&str> = vec![
            "a", "Z", "é", "ß", "İ", "ł", "ﬁ", "Ａ", "ｚ", "Ǆ", "ʰ", "ɐ", "я", "қ", "5", "-", "_",
            ".", "@", "/", "'", "’", " ", "\u{301}", "🙂", "wi-fi", "Wi-Fi", "GB", "km/h", "IV",
            "x.y", "a@b.c", "iPhone", "XMLHttp", "ǅ", "ǈ", "ʼ", "Å", "ꟻ",
        ];
        let mut state = 99u64;
        for _ in 0..30000 {
            let mut text = String::new();
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            for _ in 0..(state >> 60) + 1 {
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                text.push_str(alphabet[(state >> 33) as usize % alphabet.len()]);
            }
            for lang in [Lang::Ru, Lang::Kk] {
                let said = cyrillic(&text, lang);
                assert!(!said.chars().any(is_latin), "{text:?} -> {said:?}");
            }
        }
    }
}
