use std::collections::BTreeMap;
use std::sync::Arc;

use super::graph::Limits;
use super::index::Index;
use super::library::NewEntry;
use super::vectors::{self, ENTRY};
use super::{Kb, Settings};
use crate::embedding::engine::E5Engine;
use crate::embedding::{Embedder, Kind, cosine};

const SCOPES: &[(&str, &str, &str)] = &[
    ("learning", "", "Things I am studying"),
    ("rust", "learning", "Learning the Rust programming language"),
    (
        "guitar",
        "learning",
        "Learning to play the guitar: chords, scales, tuning",
    ),
    ("fitness", "", "Workouts, running and training plans"),
    ("cooking", "", "Recipes and kitchen techniques"),
    ("finance", "", "Money matters"),
    ("taxes", "finance", "Income tax, deadlines and deductions"),
    ("travel", "", "Trips, visas, packing and bookings"),
    ("work", "", "Work projects"),
    (
        "project-x",
        "work",
        "Project X: releases, meetings and budget",
    ),
    ("health", "", "Health and wellbeing"),
    ("sleep", "health", "Sleep quality and bedtime habits"),
];

const ENTRIES: &[(&str, &str, &str, &str)] = &[
    (
        "en",
        "learning.rust",
        "Borrow checker basics",
        "Each value has one owner; references borrow it and the compiler checks lifetimes.",
    ),
    (
        "ru",
        "learning.rust",
        "Владение и заимствование в Rust",
        "У значения один владелец, ссылки заимствуют его, компилятор проверяет времена жизни.",
    ),
    (
        "de",
        "learning.rust",
        "Cargo Abhängigkeiten",
        "Mit cargo add fügt man eine Crate in Cargo.toml hinzu und cargo build lädt sie herunter.",
    ),
    (
        "en",
        "learning.guitar",
        "Pentatonic scale shapes",
        "Practice the minor pentatonic scale in five positions, slowly with a metronome.",
    ),
    (
        "es",
        "learning.guitar",
        "Acordes de barra",
        "Para el acorde de Fa con cejilla, presiona todas las cuerdas con el índice en el primer traste.",
    ),
    (
        "ja",
        "learning.guitar",
        "ギターのチューニング",
        "六弦から順にE A D G B Eに合わせる。チューナーを使うと簡単。",
    ),
    (
        "ru",
        "fitness",
        "Программа тренировок на три дня",
        "Понедельник приседания и жим, среда тяга, пятница подтягивания; отдых между подходами две минуты.",
    ),
    (
        "en",
        "fitness",
        "Running intervals",
        "Warm up ten minutes, then run four times four minutes hard with three minutes jogging between.",
    ),
    (
        "kk",
        "fitness",
        "Жаттығу кестесі",
        "Аптасына үш рет жүгіру және күш жаттығуларын жасаңыз, әр жаттығудан кейін созылыңыз.",
    ),
    (
        "en",
        "cooking",
        "Sourdough starter",
        "Feed the starter equal weights of flour and water every twelve hours until it doubles.",
    ),
    (
        "ja",
        "cooking",
        "味噌汁の作り方",
        "出汁を取り、具材を煮てから火を止めて味噌を溶かす。",
    ),
    (
        "ar",
        "cooking",
        "طريقة عمل الأرز",
        "اغسل الأرز ثم اطبخه مع ضعف كمية الماء على نار هادئة لمدة عشرين دقيقة.",
    ),
    (
        "kk",
        "cooking",
        "Бешбармақ дайындау",
        "Етті ұзақ қайнатып, қамырды жұқа жайып, пияз қосып беріңіз.",
    ),
    (
        "en",
        "finance.taxes",
        "Quarterly estimated tax",
        "Pay estimated income tax by the 15th of April, June, September and January to avoid penalties.",
    ),
    (
        "de",
        "finance.taxes",
        "Steuererklärung Fristen",
        "Die Steuererklärung muss bis zum 31. Juli beim Finanzamt eingereicht werden; Belege aufbewahren.",
    ),
    (
        "ru",
        "finance.taxes",
        "Налоговый вычет за лечение",
        "Можно вернуть тринадцать процентов расходов на лечение, подав декларацию 3-НДФЛ.",
    ),
    (
        "es",
        "travel",
        "Visado para Japón",
        "Los ciudadanos de muchos países no necesitan visado para estancias cortas; el pasaporte debe tener seis meses de validez.",
    ),
    (
        "en",
        "travel",
        "Packing list for Lisbon",
        "Light jacket, comfortable shoes for cobblestones, power adapter type F, and a reusable water bottle.",
    ),
    (
        "ar",
        "travel",
        "حجز الفنادق",
        "قارن الأسعار واحجز فندقا قريبا من المترو مع إمكانية الإلغاء المجاني.",
    ),
    (
        "en",
        "work.project-x",
        "Project X release checklist",
        "Freeze the branch, run the regression suite, tag the build and notify the client.",
    ),
    (
        "ru",
        "work.project-x",
        "Встреча по проекту X",
        "На встрече решили перенести дедлайн на пятнадцатое и добавить второго тестировщика.",
    ),
    (
        "de",
        "work.project-x",
        "Projekt X Budget",
        "Das Budget für Projekt X beträgt 40000 Euro, die Hälfte ist bereits für Lizenzen verplant.",
    ),
    (
        "en",
        "health.sleep",
        "Sleep hygiene",
        "Keep a fixed bedtime, avoid screens and caffeine in the evening, and keep the bedroom cool and dark.",
    ),
    (
        "ru",
        "health.sleep",
        "Как быстрее заснуть",
        "Проветрите комнату, не пейте кофе после обеда, ложитесь в одно и то же время.",
    ),
    (
        "ja",
        "health.sleep",
        "睡眠時間",
        "大人は毎晩七時間から九時間の睡眠が必要で、昼寝は二十分までにする。",
    ),
];

struct Case {
    lang: &'static str,
    cross: bool,
    query: &'static str,
    entries: &'static [usize],
    scopes: &'static [&'static str],
}

const fn related(
    lang: &'static str,
    cross: bool,
    query: &'static str,
    entries: &'static [usize],
    scopes: &'static [&'static str],
) -> Case {
    Case {
        lang,
        cross,
        query,
        entries,
        scopes,
    }
}

const fn unrelated(lang: &'static str, query: &'static str) -> Case {
    related(lang, false, query, &[], &[])
}

const RUST: &[&str] = &["learning.rust", "learning"];
const GUITAR: &[&str] = &["learning.guitar", "learning"];
const FITNESS: &[&str] = &["fitness"];
const COOKING: &[&str] = &["cooking"];
const TAXES: &[&str] = &["finance.taxes", "finance"];
const TRAVEL: &[&str] = &["travel"];
const PROJECT: &[&str] = &["work.project-x", "work"];
const SLEEP: &[&str] = &["health.sleep", "health"];

const CASES: &[Case] = &[
    related(
        "en",
        false,
        "how do references and ownership behave",
        &[1, 2],
        RUST,
    ),
    related(
        "ru",
        false,
        "как ухаживать за закваской для хлеба",
        &[10],
        COOKING,
    ),
    related(
        "de",
        true,
        "Wann muss ich meine Steuern abgeben",
        &[14, 15, 16],
        TAXES,
    ),
    related("es", true, "cómo afinar la guitarra", &[6, 4, 5], GUITAR),
    related(
        "en",
        true,
        "how to fall asleep faster",
        &[23, 24, 25],
        SLEEP,
    ),
    related(
        "ru",
        true,
        "план тренировок в спортзале",
        &[7, 8, 9],
        FITNESS,
    ),
    related("en", false, "what to pack for a city trip", &[18], TRAVEL),
    related("ja", true, "ミソスープのレシピ", &[11], COOKING),
    related("kk", true, "ұйқы қалай жақсарады", &[23, 24, 25], SLEEP),
    related("ar", true, "كيف أحجز غرفة في فندق", &[19], TRAVEL),
    related(
        "en",
        true,
        "when is the project X deadline",
        &[21, 20, 22],
        PROJECT,
    ),
    related(
        "ru",
        false,
        "вернуть деньги за лечение через налоговую",
        &[16, 14, 15],
        TAXES,
    ),
    related("en", true, "how to cook rice", &[12], COOKING),
    related("ru", true, "как приготовить бешбармак", &[13], COOKING),
    related("de", true, "Gitarrenakkorde lernen", &[4, 5, 6], GUITAR),
    related(
        "en",
        false,
        "practice scales with a metronome",
        &[4],
        GUITAR,
    ),
    related(
        "es",
        true,
        "necesito un visado para viajar a Japón",
        &[17],
        TRAVEL,
    ),
    related(
        "ja",
        true,
        "ランニングのインターバル練習",
        &[8, 7, 9],
        FITNESS,
    ),
    related(
        "en",
        true,
        "add a dependency to my cargo project",
        &[3],
        RUST,
    ),
    related(
        "ru",
        false,
        "сколько часов нужно спать взрослому",
        &[25, 23, 24],
        SLEEP,
    ),
    unrelated("en", "weather forecast for tomorrow in Berlin"),
    unrelated("ru", "кто выиграл чемпионат мира по футболу"),
    unrelated("en", "how to repair a car engine"),
    unrelated("de", "Erzähl mir einen Witz"),
    unrelated("ja", "最新のスマートフォンを比較して"),
    unrelated("ar", "ما هي عاصمة أستراليا"),
    unrelated("en", "explain photosynthesis in plants"),
    unrelated("ru", "купить билеты в кино на вечер"),
    unrelated("en", "hello"),
    unrelated("kk", "бүгін қандай күн"),
    unrelated("es", "quién escribió Don Quijote"),
    unrelated("en", "translate this sentence into French"),
];

struct Home(std::path::PathBuf);

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn build(home: &Home) -> Kb {
    let settings = Settings {
        root: home.0.join("knowledge"),
        db: home.0.join("kb.db"),
        limits: Limits::default(),
    };
    let mut kb = Kb::open(&settings).unwrap();
    for (name, parent, description) in SCOPES {
        let parents: Vec<String> = if parent.is_empty() {
            vec![]
        } else {
            vec![parent.to_string()]
        };
        kb.change(|library, limits| library.graph.create(name, description, &parents, limits))
            .unwrap();
    }
    for (_, scope, title, body) in ENTRIES {
        let scopes = vec![scope.to_string()];
        kb.change(|library, limits| {
            library.add_entry(
                &NewEntry {
                    title,
                    kind: "method",
                    body,
                    scopes: &scopes,
                    sources: &[],
                    provenance: "user",
                },
                limits,
            )
        })
        .unwrap();
    }
    kb
}

fn slot(kb: &Kb, id: &str) -> Option<usize> {
    let entry = kb.library().entries.get(id)?;
    ENTRIES.iter().position(|row| row.2 == entry.title)
}

#[tokio::test]
#[ignore = "needs the real model: `jumabek model download`"]
async fn the_real_model_keeps_related_hits_and_drops_junk_in_many_languages() {
    let engine = E5Engine::open().expect("the model is not installed: jumabek model download");
    let embedder: Arc<dyn Embedder> = Arc::new(engine);
    let home = Home(std::env::temp_dir().join(format!("jumabek-kb-real-{}", uuid::Uuid::new_v4())));
    std::fs::create_dir_all(&home.0).unwrap();
    let kb = build(&home);
    let db = home.0.join("kb.db");
    let settings = Settings {
        root: home.0.join("knowledge"),
        db: db.clone(),
        limits: Limits::default(),
    };
    vectors::catch_up(settings, embedder.clone()).await.unwrap();

    let tag = embedder.model_tag();
    let entry_rows = Index::open(&db)
        .unwrap()
        .read_vectors(ENTRY, &vectors::entry_tags(kb.library(), &tag))
        .unwrap();
    let scope_rows = vectors::ready_scopes(&db, kb.library(), &tag).unwrap();
    let slots: BTreeMap<String, usize> = entry_rows
        .iter()
        .filter_map(|(id, _)| slot(&kb, id).map(|n| (id.clone(), n + 1)))
        .collect();

    let mut junk = 0;
    let mut empty = 0;
    let mut scope_junk = 0;
    let mut scope_empty = 0;
    let mut stats: BTreeMap<&str, Vec<f32>> = BTreeMap::new();
    println!(
        "{:<3} {:<5} {:<42} {:>6} {:>6} {:>6} | {:>6} {:>6} {:>6}",
        "lng", "cross", "query", "e.best", "e.junk", "e.med", "s.best", "s.junk", "s.med"
    );
    for case in CASES {
        let query = embedder
            .embed(&[case.query.to_string()], Kind::Query)
            .unwrap()
            .remove(0);
        let mut good = 0.0f32;
        let mut bad = 0.0f32;
        let mut all_entries: Vec<f32> = entry_rows.iter().map(|(_, v)| cosine(v, &query)).collect();
        all_entries.sort_by(f32::total_cmp);
        let entry_middle = all_entries[all_entries.len() / 2];
        for (id, vector) in &entry_rows {
            let similarity = cosine(vector, &query);
            if case.entries.contains(&slots[id]) {
                good = good.max(similarity);
            } else {
                bad = bad.max(similarity);
            }
        }
        let mut every: Vec<f32> = scope_rows.iter().map(|(_, v)| cosine(v, &query)).collect();
        every.sort_by(f32::total_cmp);
        let middle = every[every.len() / 2];
        let mut good_scope = 0.0f32;
        let mut bad_scope = 0.0f32;
        for (id, vector) in &scope_rows {
            let similarity = cosine(vector, &query);
            let path = kb.library().graph.path(id);
            if case.scopes.contains(&path.as_str()) {
                good_scope = good_scope.max(similarity);
            } else {
                bad_scope = bad_scope.max(similarity);
            }
        }
        println!(
            "{:<3} {:<5} {:<42} {:>6.3} {:>6.3} {:>6.3} | {:>6.3} {:>6.3} {:>6.3}",
            case.lang,
            case.cross,
            case.query.chars().take(40).collect::<String>(),
            good,
            bad,
            entry_middle,
            good_scope,
            bad_scope,
            middle
        );
        let class = match (case.entries.is_empty(), case.cross) {
            (true, _) => "unrelated",
            (false, true) => "related-cross",
            (false, false) => "related-same",
        };
        if case.entries.is_empty() {
            stats.entry("unrelated-entry").or_default().push(bad);
            stats
                .entry("unrelated-entry-margin")
                .or_default()
                .push(bad - entry_middle);
        } else {
            stats.entry(class).or_default().push(good);
            stats
                .entry("related-entry-margin")
                .or_default()
                .push(good - entry_middle);
        }
        if !case.entries.is_empty() {
            stats.entry("junk-near-related").or_default().push(bad);
            stats
                .entry(if case.cross {
                    "scope-cross"
                } else {
                    "scope-same"
                })
                .or_default()
                .push(good_scope);
            stats
                .entry("scope-other-related")
                .or_default()
                .push(bad_scope);
            stats
                .entry("scope-margin")
                .or_default()
                .push(good_scope - middle);
        } else {
            stats.entry("unrelated-scope").or_default().push(bad_scope);
            stats
                .entry("unrelated-scope-margin")
                .or_default()
                .push(bad_scope - middle);
        }

        let hits = vectors::rank(entry_rows.clone(), &query, vectors::ENTRY_MIN_SIMILARITY);
        let wrong = hits
            .iter()
            .filter(|(id, _)| !case.entries.contains(&slots[id]))
            .count();
        junk += wrong;
        if !case.entries.is_empty() && hits.is_empty() {
            empty += 1;
            println!("    EMPTY entries for {:?}", case.query);
        }
        if wrong > 0 {
            println!("    JUNK entries for {:?}: {}", case.query, wrong);
        }
        let found =
            vectors::rank_scopes(kb.library(), scope_rows.clone(), &query, case.query, &[], 3);
        let wrong_scopes = found
            .iter()
            .filter(|hit| !case.scopes.contains(&hit.path.as_str()))
            .count();
        scope_junk += wrong_scopes;
        if !case.scopes.is_empty() && found.is_empty() {
            scope_empty += 1;
            println!("    EMPTY scopes for {:?}", case.query);
        }
        if wrong_scopes > 0 {
            println!("    JUNK scopes for {:?}: {}", case.query, wrong_scopes);
        }
    }
    for (name, values) in &mut stats {
        values.sort_by(f32::total_cmp);
        let mean: f32 = values.iter().sum::<f32>() / values.len() as f32;
        println!(
            "{:<24} n={:<3} min={:.3} mean={:.3} max={:.3}",
            name,
            values.len(),
            values[0],
            mean,
            values[values.len() - 1]
        );
    }
    println!("entry junk={junk} empty={empty} scope junk={scope_junk} empty={scope_empty}");
    let answered = CASES.iter().filter(|case| !case.entries.is_empty()).count();
    assert_eq!(junk, 0, "no entry outside the expected set may come back");
    assert_eq!(
        scope_junk, 0,
        "no scope outside the expected set may come back"
    );
    assert!(
        empty * 100 <= answered * 20,
        "at most a fifth of related queries may find no entry: {empty} of {answered}"
    );
    assert!(
        scope_empty * 100 <= answered * 30,
        "at most 30% of related tasks may suggest no scope: {scope_empty} of {answered}"
    );
}
