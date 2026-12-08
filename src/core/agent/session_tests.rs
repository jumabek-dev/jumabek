//! Context compression and topic sessions, run against the stand-in model: what
//! the model is sent once the conversation outgrows its window, what happens to
//! a session when the subject changes, and how an old one is found, reopened and
//! corrected.

use super::mode_tests::{
    THREE_MODELS, Ui, finished, model_serving, models_that_say, task_as, told,
};
use super::*;
use crate::memory::sessions::SessionRow;

type Seen = Arc<std::sync::Mutex<Vec<(String, String)>>>;

const OLD_SUMMARY_JSON: &str =
    r#"{"title":"Принтер","summary":"Настраивали принтеры по сети","keywords":["принтер","сеть"]}"#;

/// The bodies of every request a model was sent, oldest first.
fn asked(seen: &Seen, model: &str) -> Vec<String> {
    seen.lock()
        .unwrap()
        .iter()
        .filter(|(name, _)| name == model)
        .map(|(_, body)| body.clone())
        .collect()
}

/// `low_uri` replaces where the cheap model lives, for a summariser that is down.
async fn agent_over(db: &std::path::Path, base_uri: &str, low_uri: Option<&str>) -> Arc<Agent> {
    let low = low_uri
        .map(|uri| format!("base_uri = '{uri}'\n"))
        .unwrap_or_default();
    let text = format!(
        "[memory]\ndb_path = '{}'\n[llm]\nmodel = 'm'\nbase_uri = '{}'\nretry_max_retries = 1\n\
         [agent]\nmode = 'auto'\n{}\n\
         [llm.intelligence.endpoints.high]\ncontext_token_limit = 12000\n\
         [llm.intelligence.endpoints.medium]\ncontext_token_limit = 12000\n\
         [llm.intelligence.endpoints.low]\ncontext_token_limit = 12000\n{}",
        db.display(),
        base_uri,
        THREE_MODELS,
        low
    );
    let mut config: Config = toml::from_str(&text).expect("the test config did not parse");
    config.system_prompt = "You are a test.".to_string();

    let memory = Memory::open(db, "cli").await.expect("memory");
    let agent =
        Agent::new(config, memory, SkillRegistry::new(), InterfaceMode::Cli).expect("agent");
    agent.ensure_root().await;
    agent
}

fn temp_db() -> std::path::PathBuf {
    std::env::temp_dir().join(format!("jumabek-sessions-{}.db", uuid::Uuid::new_v4()))
}

async fn agent_with(scripts: Vec<(&'static str, Vec<String>)>) -> (Arc<Agent>, Seen) {
    let (uri, seen) = models_that_say(scripts).await;
    (agent_over(&temp_db(), &uri, None).await, seen)
}

/// Text that costs about `tokens` tokens, starting with a tag to find it by.
fn padded(tag: &str, tokens: usize) -> String {
    let chunk = "lorem ipsum dolor sit amet consectetur ";
    let per = crate::token_counter::count(chunk).max(1);
    // The counter reads a repeated phrase as a little cheaper than it looks.
    format!("{tag} {}", chunk.repeat(tokens * 3 / 2 / per + 1))
}

async fn say(agent: &Agent, task: &str, user: &str, assistant: &str) {
    agent
        .memory()
        .log(NewMessage::new(Role::User, user).task(task))
        .await
        .unwrap();
    agent
        .memory()
        .log(NewMessage::new(Role::Assistant, assistant).task(task))
        .await
        .unwrap();
}

async fn say_a_lot(agent: &Agent, groups: std::ops::RangeInclusive<usize>) {
    for n in groups {
        say(
            agent,
            &format!("old-{n}"),
            &padded(&format!("OLD-{n}-ASKED"), 700),
            &padded(&format!("OLD-{n}-ANSWERED"), 700),
        )
        .await;
    }
}

async fn turn(agent: &Agent, said: &str) {
    let mut ui = Ui::saying(false);
    agent
        .handle(&mut ui, said.to_string())
        .await
        .expect("the turn failed");
}

fn answer(extra: serde_json::Value) -> String {
    let mut base = serde_json::json!({ "message": "ok", "is_done": false, "actions": [] });
    for (key, value) in extra.as_object().unwrap() {
        base[key] = value.clone();
    }
    base.to_string()
}

fn search(query: &str) -> serde_json::Value {
    serde_json::json!([{ "type": "SearchSessions", "query": query }])
}

fn summary_key(agent: &Agent) -> String {
    agent.memory().session_id().to_string()
}

#[tokio::test]
async fn history_over_seventy_percent_is_folded_into_a_summary_by_the_low_model() {
    let (agent, seen) = agent_with(vec![
        ("high-m", vec![finished()]),
        ("low-m", vec!["SUMMARY-ONE".to_string()]),
    ])
    .await;
    say_a_lot(&agent, 1..=6).await;

    turn(&agent, "what next").await;

    let summariser = asked(&seen, "low-m");
    assert_eq!(summariser.len(), 1, "the cheap model was not asked once");
    assert!(
        summariser[0].contains("OLD-1-ASKED"),
        "it was not shown the old part"
    );

    let sent = asked(&seen, "high-m");
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains("SUMMARY-ONE"), "the summary was not sent");
    assert!(
        !sent[0].contains("OLD-1-ASKED"),
        "the folded messages were sent as well"
    );
    assert!(
        sent[0].contains("OLD-6-ANSWERED"),
        "the newest group was lost"
    );

    let kept = agent
        .memory()
        .running_summary("session", &summary_key(&agent))
        .await
        .unwrap()
        .expect("the summary was not stored");
    assert_eq!(kept.text, "SUMMARY-ONE");
}

#[tokio::test]
async fn a_second_compression_folds_the_previous_summary_into_the_new_one() {
    let (agent, seen) = agent_with(vec![
        ("high-m", vec![finished()]),
        (
            "low-m",
            vec!["SUMMARY-ONE".to_string(), "SUMMARY-TWO".to_string()],
        ),
    ])
    .await;
    say_a_lot(&agent, 1..=6).await;
    turn(&agent, "first").await;

    for n in 7..=12 {
        say(
            &agent,
            &format!("old-{n}"),
            &padded(&format!("OLD-{n}-ASKED"), 700),
            &padded(&format!("OLD-{n}-ANSWERED"), 700),
        )
        .await;
    }
    turn(&agent, "second").await;

    let summariser = asked(&seen, "low-m");
    assert_eq!(summariser.len(), 2);
    assert!(
        summariser[1].contains("SUMMARY-ONE"),
        "the second summary did not start from the first"
    );

    let last = asked(&seen, "high-m").pop().unwrap();
    assert!(last.contains("SUMMARY-TWO"));
    assert!(
        !last.contains("SUMMARY-ONE"),
        "the old summary was sent next to its replacement"
    );
}

#[tokio::test]
async fn a_summariser_that_is_down_leaves_the_old_trim_and_the_turn_still_succeeds() {
    let (uri, seen) = models_that_say(vec![("high-m", vec![finished()])]).await;
    let agent = agent_over(&temp_db(), &uri, Some("http://127.0.0.1:1")).await;
    say_a_lot(&agent, 1..=12).await;

    turn(&agent, "what next").await;

    let sent = asked(&seen, "high-m");
    assert_eq!(sent.len(), 1, "the turn did not get to the model");
    assert!(
        sent[0].contains("were trimmed"),
        "no marker of what was dropped"
    );
    assert!(
        agent
            .memory()
            .running_summary("session", &summary_key(&agent))
            .await
            .unwrap()
            .is_none(),
        "a summary was stored although none was written"
    );
}

#[tokio::test]
async fn a_sub_agents_context_is_compressed_on_its_own_and_not_the_roots() {
    let (agent, seen) = agent_with(vec![
        ("high-m", vec![finished()]),
        ("medium-m", vec![finished()]),
        ("low-m", vec!["CHILD-SUMMARY".to_string()]),
    ])
    .await;

    let parent = agent.new_task("parent", "x".to_string()).await;
    let child = agent.new_child_task(&parent, "go on", "doer", None).await;
    // One task, many turns: all of them share the child's task id.
    for n in 1..=6 {
        for (role, tag) in [(Role::User, "ASKED"), (Role::Assistant, "DID")] {
            agent
                .memory()
                .log(
                    NewMessage::new(role, padded(&format!("CHILD-{n}-{tag}"), 700))
                        .task(&child.task_id)
                        .parent(Some("parent".to_string())),
                )
                .await
                .unwrap();
        }
    }

    let mut ui = Ui::saying(false);
    let ended = agent
        .run(&mut ui, child.clone())
        .await
        .expect("the run failed");
    assert!(ended.finished);

    let sent = asked(&seen, "medium-m");
    assert_eq!(sent.len(), 1);
    assert!(
        sent[0].contains("CHILD-SUMMARY"),
        "the child was not sent its summary"
    );
    assert!(!sent[0].contains("CHILD-1-ASKED"));

    let per_task = agent
        .memory()
        .running_summary("task", &child.task_id)
        .await
        .unwrap()
        .expect("the child's summary was not stored");
    assert_eq!(per_task.text, "CHILD-SUMMARY");
    assert!(
        agent
            .memory()
            .running_summary("session", &summary_key(&agent))
            .await
            .unwrap()
            .is_none(),
        "the child's compression touched the root's summary"
    );
    assert!(
        asked(&seen, "high-m").is_empty(),
        "the root was asked something"
    );
}

#[tokio::test]
async fn a_changed_topic_closes_the_session_with_a_summary_and_the_turn_goes_on_in_a_new_one() {
    let (agent, seen) = agent_with(vec![
        (
            "high-m",
            vec![
                answer(serde_json::json!({
                    "topic_changed": { "title": "Рецепты" },
                    "actions": search("принтер")
                })),
                finished(),
            ],
        ),
        ("low-m", vec![OLD_SUMMARY_JSON.to_string()]),
    ])
    .await;
    let first = agent.memory().session_id();
    say(
        &agent,
        "old-1",
        "SEED-RAW-ASKED настроим принтер",
        "SEED-RAW-ANSWERED готово",
    )
    .await;

    turn(&agent, "а теперь расскажи про борщ").await;

    let closed = agent.memory().session(first).await.unwrap().unwrap();
    assert_eq!(closed.title, "Принтер");
    assert_eq!(closed.summary, "Настраивали принтеры по сети");
    assert!(closed.keywords.contains("сеть"));
    assert!(closed.ended_at.is_some(), "the old session was left open");

    let now = agent.memory().session_id();
    assert_ne!(now, first, "the turn stayed in the old session");
    assert_eq!(
        agent.memory().session(now).await.unwrap().unwrap().title,
        "Рецепты"
    );

    let in_new = agent.memory().root_messages_of(now).await.unwrap();
    assert!(
        in_new
            .iter()
            .any(|m| m.content == "а теперь расскажи про борщ"),
        "what the user just said did not land in the new session"
    );
    let in_old = agent.memory().root_messages_of(first).await.unwrap();
    assert!(
        !in_old.iter().any(|m| m.content.contains("борщ")),
        "what the user just said was filed under the old topic"
    );

    let sent = asked(&seen, "high-m");
    assert_eq!(sent.len(), 2, "the turn did not carry on");
    assert!(sent[1].contains("Принтер"), "{}", sent[1]);
    assert!(!sent[1].contains("SEED-RAW"), "the old messages came along");
}

#[tokio::test]
async fn a_topic_switch_still_happens_when_the_summariser_is_down() {
    let (uri, _seen) = models_that_say(vec![(
        "high-m",
        vec![
            answer(serde_json::json!({ "topic_changed": { "title": "Рецепты" }, "actions": search("x") })),
            finished(),
        ],
    )])
    .await;
    let agent = agent_over(&temp_db(), &uri, Some("http://127.0.0.1:1")).await;
    let first = agent.memory().session_id();
    say(
        &agent,
        "old-1",
        "SEED-RAW-ASKED настроим принтер",
        "SEED-RAW-ANSWERED готово",
    )
    .await;

    turn(&agent, "теперь борщ").await;

    let closed = agent.memory().session(first).await.unwrap().unwrap();
    assert!(closed.ended_at.is_some());
    assert!(
        !closed.summary.trim().is_empty(),
        "no record was left of the old topic"
    );
    assert_ne!(agent.memory().session_id(), first);
}

#[tokio::test]
async fn a_topic_named_before_anything_was_said_only_names_the_session() {
    let (uri, _seen) = models_that_say(vec![(
        "high-m",
        vec![answer(serde_json::json!({
            "topic_changed": { "title": "Первая тема" },
            "is_done": true
        }))],
    )])
    .await;
    let agent = agent_over(&temp_db(), &uri, None).await;
    let first = agent.memory().session_id();

    turn(&agent, "привет").await;

    assert_eq!(
        agent.memory().session_id(),
        first,
        "an empty session was closed"
    );
    assert_eq!(
        agent.memory().session(first).await.unwrap().unwrap().title,
        "Первая тема"
    );
}

#[tokio::test]
async fn a_new_sessions_first_request_lists_recent_titles_instead_of_old_messages() {
    let (agent, seen) = agent_with(vec![("high-m", vec![finished()])]).await;
    let old = agent.memory().session_id();
    say(&agent, "old-1", "SEED-RAW-ASKED", "SEED-RAW-ANSWERED").await;
    agent
        .memory()
        .finish_session(old, "Принтер", "Настраивали принтеры по сети", "принтер")
        .await
        .unwrap();
    agent.memory().open_session("cli", None).await.unwrap();

    turn(&agent, "привет").await;

    let sent = asked(&seen, "high-m");
    assert!(sent[0].contains("EARLIER TOPICS"), "{}", sent[0]);
    assert!(
        sent[0].contains("Принтер — Настраивали принтеры по сети"),
        "{}",
        sent[0]
    );
    assert!(
        !sent[0].contains("SEED-RAW"),
        "the old session's messages were carried over"
    );
}

#[tokio::test]
async fn only_as_many_earlier_topics_as_configured_are_listed() {
    let (agent, _seen) = agent_with(vec![("high-m", vec![finished()])]).await;
    for n in 1..=7 {
        let id = agent.memory().session_id();
        say(&agent, &format!("t-{n}"), &format!("question {n}"), "ok").await;
        agent
            .memory()
            .finish_session(id, &format!("Topic {n}"), &format!("About {n}"), "")
            .await
            .unwrap();
        agent.memory().open_session("cli", None).await.unwrap();
    }

    let topics = agent.memory().recent_topics(5).await.unwrap();

    assert_eq!(topics.len(), 5);
    assert_eq!(topics[0].title, "Topic 7", "newest first");
    assert_eq!(topics[4].title, "Topic 3");
}

#[tokio::test]
async fn a_session_nobody_summarised_is_listed_by_what_was_first_said_in_it() {
    let (agent, _seen) = agent_with(vec![("high-m", vec![finished()])]).await;
    say(&agent, "t-1", "почини принтер в офисе", "хорошо").await;
    agent.memory().open_session("cli", None).await.unwrap();

    let topics = agent.memory().recent_topics(5).await.unwrap();

    assert_eq!(topics.len(), 1);
    assert!(
        topics[0].title.contains("почини принтер"),
        "{:?}",
        topics[0]
    );
}

async fn finished_session(agent: &Agent, title: &str, summary: &str) -> i64 {
    let id = agent.memory().session_id();
    agent
        .memory()
        .finish_session(id, title, summary, "")
        .await
        .unwrap();
    agent.memory().open_session("cli", None).await.unwrap();
    id
}

#[tokio::test]
async fn searching_sessions_finds_one_by_another_form_of_a_russian_word_in_its_summary() {
    let (agent, _seen) = agent_with(vec![("high-m", vec![finished()])]).await;
    let id = finished_session(&agent, "Конфиги", "Разбирали файлами конфигурации сервера").await;
    finished_session(&agent, "Борщ", "Варили суп").await;

    let mut ui = Ui::saying(false);
    let task = task_as(&agent, roles::ORCHESTRATOR).await;
    let said = told(
        &agent,
        &mut ui,
        &task,
        vec![ActionType::SearchSessions {
            query: "файл".to_string(),
        }],
    )
    .await;

    assert!(said.contains(&format!("#{id}")), "{said}");
    assert!(said.contains("Конфиги"), "{said}");
    assert!(!said.contains("Борщ"), "{said}");
}

#[tokio::test]
async fn resuming_a_session_summarises_this_one_reopens_the_old_one_and_loads_its_summary() {
    let (agent, seen) = agent_with(vec![
        ("high-m", vec![finished()]),
        ("low-m", vec![OLD_SUMMARY_JSON.to_string()]),
    ])
    .await;
    let old = agent.memory().session_id();
    for n in 1..=7 {
        say(
            &agent,
            &format!("t-{n}"),
            &format!("OLD-{n}-ASKED"),
            &format!("OLD-{n}-ANSWERED"),
        )
        .await;
    }
    finished_session(&agent, "Принтер", "SUMMARY-OLD").await;
    let current = agent.memory().session_id();
    say(&agent, "now-1", "вернёмся к принтеру", "ищу").await;

    let mut ui = Ui::saying(false);
    let task = task_as(&agent, roles::ORCHESTRATOR).await;
    let said = told(
        &agent,
        &mut ui,
        &task,
        vec![ActionType::ResumeSession { session_id: old }],
    )
    .await;

    assert!(said.contains("[SESSION RESUMED]"), "{said}");
    assert!(said.contains("SUMMARY-OLD"), "{said}");
    assert_eq!(agent.memory().session_id(), old);
    let reopened = agent.memory().session(old).await.unwrap().unwrap();
    assert!(
        reopened.ended_at.is_none(),
        "the old session is still closed"
    );
    let left = agent.memory().session(current).await.unwrap().unwrap();
    assert!(left.ended_at.is_some() && !left.summary.is_empty());

    turn(&agent, "продолжаем").await;
    let sent = asked(&seen, "high-m").pop().unwrap();
    assert!(sent.contains("SUMMARY-OLD"), "the summary was not loaded");
    assert!(
        sent.contains("OLD-7-ANSWERED"),
        "the recent tail was not loaded"
    );
    assert!(
        !sent.contains("OLD-1-ASKED"),
        "the whole old session came back instead of its summary and tail"
    );
}

#[tokio::test]
async fn resuming_a_session_that_does_not_exist_changes_nothing() {
    let (agent, _seen) = agent_with(vec![("high-m", vec![finished()])]).await;
    let here = agent.memory().session_id();

    let mut ui = Ui::saying(false);
    let task = task_as(&agent, roles::ORCHESTRATOR).await;
    let said = told(
        &agent,
        &mut ui,
        &task,
        vec![ActionType::ResumeSession { session_id: 999 }],
    )
    .await;

    assert!(said.contains("no session #999"), "{said}");
    assert_eq!(agent.memory().session_id(), here);
}

#[tokio::test]
async fn updating_a_summary_replaces_it_and_keeps_the_old_wording() {
    let (agent, _seen) = agent_with(vec![("high-m", vec![finished()])]).await;
    let id = finished_session(&agent, "Принтер", "Принтер стоит в офисе").await;

    let mut ui = Ui::saying(false);
    let task = task_as(&agent, roles::ORCHESTRATOR).await;
    let said = told(
        &agent,
        &mut ui,
        &task,
        vec![ActionType::UpdateSessionSummary {
            session_id: id,
            title: String::new(),
            summary: "Принтер стоит дома".to_string(),
        }],
    )
    .await;

    assert!(said.contains("[SESSION UPDATED]"), "{said}");
    let row: SessionRow = agent.memory().session(id).await.unwrap().unwrap();
    assert_eq!(row.summary, "Принтер стоит дома");
    assert_eq!(row.title, "Принтер", "the title was lost with the summary");

    let versions = agent.memory().summary_versions(id).await.unwrap();
    assert_eq!(versions.len(), 1);
    assert_eq!(versions[0].summary, "Принтер стоит в офисе");
    assert_eq!(versions[0].replaced_by, "model");

    let found = agent.memory().search_sessions("дом", 5).await.unwrap();
    assert_eq!(found.len(), 1, "the search still reads the old wording");
}

#[tokio::test]
async fn correcting_the_live_sessions_summary_reaches_the_context_it_reads_from() {
    let (agent, seen) = agent_with(vec![("high-m", vec![finished()])]).await;

    let mut ui = Ui::saying(false);
    let task = task_as(&agent, roles::ORCHESTRATOR).await;
    told(
        &agent,
        &mut ui,
        &task,
        vec![ActionType::UpdateSessionSummary {
            session_id: 0,
            title: "Поездка".to_string(),
            summary: "CORRECTED-FACT билеты куплены".to_string(),
        }],
    )
    .await;
    turn(&agent, "дальше").await;

    let sent = asked(&seen, "high-m").pop().unwrap();
    assert!(sent.contains("CORRECTED-FACT"), "{sent}");
}

#[tokio::test]
async fn a_summary_cannot_be_updated_to_nothing() {
    let (agent, _seen) = agent_with(vec![("high-m", vec![finished()])]).await;

    let mut ui = Ui::saying(false);
    let task = task_as(&agent, roles::ORCHESTRATOR).await;
    let said = told(
        &agent,
        &mut ui,
        &task,
        vec![ActionType::UpdateSessionSummary {
            session_id: 0,
            title: String::new(),
            summary: "  ".to_string(),
        }],
    )
    .await;

    assert!(said.contains("[SESSION ERROR]"), "{said}");
}

#[tokio::test]
async fn a_sub_agent_cannot_switch_or_edit_topics() {
    let (agent, _seen) = agent_with(vec![("high-m", vec![finished()])]).await;
    let parent = agent.new_task("parent", "x".to_string()).await;
    let child = agent.new_child_task(&parent, "y", "doer", None).await;
    let here = agent.memory().session_id();

    let mut ui = Ui::saying(false);
    let said = told(
        &agent,
        &mut ui,
        &child,
        vec![ActionType::ResumeSession { session_id: 1 }],
    )
    .await;

    assert!(said.contains("[SESSION ERROR]"), "{said}");
    assert_eq!(agent.memory().session_id(), here);
}

#[tokio::test]
async fn a_sub_agent_started_before_a_topic_switch_still_reports_to_the_current_root() {
    let (agent, _seen) = agent_with(vec![
        ("high-m", vec![finished()]),
        ("low-m", vec![finished()]),
    ])
    .await;
    let first = agent.memory().session_id();
    say(&agent, "old-1", "настроим принтер", "готово").await;
    let root = agent.session_id.clone();

    let mut ui = Ui::saying(true);
    let task = task_as(&agent, roles::ORCHESTRATOR).await;
    told(
        &agent,
        &mut ui,
        &task,
        vec![ActionType::SpawnAgent {
            task: "look around".to_string(),
            reason: String::new(),
            role: "reader".to_string(),
        }],
    )
    .await;

    agent
        .change_topic("Рецепты")
        .await
        .expect("the switch failed");
    assert_ne!(agent.memory().session_id(), first);

    let mut report = None;
    for _ in 0..1000 {
        report = agent
            .mailbox
            .pending(&root)
            .await
            .unwrap()
            .into_iter()
            .find(|mail| mail.kind == MailKind::ChildReport);
        if report.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let report = report.expect("the report never reached the root");

    let child = agent
        .agents
        .get(&report.from)
        .await
        .expect("the child is on record");
    assert_eq!(child.parent_id.as_deref(), Some(root.as_str()));
    assert_eq!(
        agent.session_id, root,
        "the root changed its id with the session"
    );
}

#[test]
fn a_topic_change_may_be_a_bare_title_a_title_object_or_nothing() {
    let read = |text: &str| -> Option<String> {
        let response: AgentResponse = serde_json::from_str(text).expect("the answer did not parse");
        response.topic_changed.map(|change| change.title)
    };

    assert_eq!(
        read(r#"{"message":"","is_done":true,"topic_changed":{"title":"Борщ"}}"#).as_deref(),
        Some("Борщ")
    );
    assert_eq!(
        read(r#"{"message":"","is_done":true,"topic_changed":"Борщ"}"#).as_deref(),
        Some("Борщ")
    );
    assert_eq!(
        read(r#"{"message":"","is_done":true,"topic_changed":null}"#),
        None
    );
    assert_eq!(read(r#"{"message":"","is_done":true}"#), None);
}

#[test]
fn session_actions_arrive_with_their_ids_as_numbers_or_as_text() {
    let by_number: ActionType =
        serde_json::from_str(r#"{"type":"ResumeSession","session_id":4}"#).unwrap();
    let by_text: ActionType =
        serde_json::from_str(r#"{"type":"ResumeSession","session_id":"4"}"#).unwrap();

    assert_eq!(by_number, by_text);
}

#[tokio::test]
async fn a_report_logged_during_a_topic_switch_reaches_the_new_session() {
    // The model that writes the old topic's summary is the moment, mid-switch,
    // when a sub-agent's report lands.
    let slot: Arc<std::sync::OnceLock<Arc<Agent>>> = Arc::default();
    let hook = Arc::clone(&slot);
    let (uri, _seen) = model_serving(move |model| {
        if model != "low-m" {
            return finished();
        }
        if let Some(agent) = hook.get() {
            let agent = Arc::clone(agent);
            tokio::spawn(async move {
                agent
                    .memory()
                    .log(NewMessage::new(Role::User, "REPORT-DURING-SWITCH").task("late"))
                    .await
                    .unwrap();
            });
        }
        OLD_SUMMARY_JSON.to_string()
    })
    .await;
    let agent = agent_over(&temp_db(), &uri, None).await;
    let _ = slot.set(Arc::clone(&agent));
    let first = agent.memory().session_id();
    say(&agent, "old-1", "настроим принтер", "готово").await;

    agent
        .change_topic("Рецепты")
        .await
        .expect("the switch failed");
    let now = agent.memory().session_id();
    assert_ne!(now, first);

    let found = |rows: Vec<crate::memory::StoredMessage>| {
        rows.iter().any(|m| m.content == "REPORT-DURING-SWITCH")
    };
    let mut landed = false;
    for _ in 0..250 {
        landed = found(agent.memory().root_messages_of(now).await.unwrap())
            || found(agent.memory().root_messages_of(first).await.unwrap());
        if landed {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    assert!(landed, "the message was never logged");
    assert!(
        found(agent.memory().root_messages_of(now).await.unwrap()),
        "the message went into the session that was being closed"
    );
}

fn long_ago() -> String {
    (chrono::Utc::now() - chrono::Duration::days(40)).to_rfc3339()
}

#[tokio::test]
async fn running_summaries_of_ended_work_are_pruned_with_its_history_and_a_sessions_never() {
    let db = temp_db();
    let agent = agent_over(&db, "http://127.0.0.1:1", None).await;
    let memory = agent.memory();

    for (scope, key) in [
        ("task", "gone-task"),
        ("task", "live-task"),
        ("thread", "inbox:quiet:x"),
        ("thread", "inbox:busy:y"),
        ("session", "999"),
    ] {
        memory
            .set_running_summary(scope, key, "S", 1)
            .await
            .unwrap();
    }
    agent
        .agents
        .register(AgentEntry::new("live-agent", "work").working_on("live-task", None))
        .await;
    memory
        .log(
            NewMessage::new(Role::User, "still talking")
                .task("t")
                .parent(Some("inbox:busy:y".to_string())),
        )
        .await
        .unwrap();
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute("UPDATE running_summaries SET updated_at = ?1", [long_ago()])
        .unwrap();

    agent.prune_history().await;

    let has = |scope: &'static str, key: &'static str| {
        let memory = agent.memory();
        async move { memory.running_summary(scope, key).await.unwrap().is_some() }
    };
    assert!(
        !has("task", "gone-task").await,
        "work that is over kept its summary"
    );
    assert!(
        !has("thread", "inbox:quiet:x").await,
        "a quiet thread kept its summary"
    );
    assert!(
        has("task", "live-task").await,
        "a live agent lost its summary"
    );
    assert!(
        has("thread", "inbox:busy:y").await,
        "a thread in use lost its summary"
    );
    assert!(
        has("session", "999").await,
        "a session's summary was pruned"
    );
}

#[tokio::test]
async fn resuming_a_session_older_than_history_days_still_hides_sub_agent_transcripts() {
    let (uri, seen) = models_that_say(vec![
        ("high-m", vec![finished()]),
        ("low-m", vec![OLD_SUMMARY_JSON.to_string()]),
    ])
    .await;
    let db = temp_db();
    let agent = agent_over(&db, &uri, None).await;
    let old = agent.memory().session_id();

    say(&agent, "root-1", "ROOT-ASKED", "ROOT-ANSWERED").await;
    agent
        .agents
        .register(
            AgentEntry::new("sub-agent", "errand")
                .of_kind(AgentKind::Sub)
                .under(Some(agent.session_id.clone()), 1)
                .working_on("sub-1", None),
        )
        .await;
    say(
        &agent,
        "sub-1",
        "SUB-TRANSCRIPT-ASKED",
        "SUB-TRANSCRIPT-DID",
    )
    .await;
    agent
        .agents
        .finished("sub-agent", AgentState::Finished)
        .await;
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute(
            "UPDATE agents SET ended_at = ?1 WHERE agent_id = 'sub-agent'",
            [long_ago()],
        )
        .unwrap();

    agent.prune_history().await;
    assert!(
        agent
            .agents
            .get("sub-agent")
            .await
            .is_none_or(|e| e.state != AgentState::Running),
        "the sub-agent is still around"
    );

    finished_session(&agent, "Принтер", "SUMMARY-OLD").await;
    let mut ui = Ui::saying(false);
    let task = task_as(&agent, roles::ORCHESTRATOR).await;
    told(
        &agent,
        &mut ui,
        &task,
        vec![ActionType::ResumeSession { session_id: old }],
    )
    .await;
    turn(&agent, "продолжаем").await;

    let sent = asked(&seen, "high-m").pop().unwrap();
    assert!(
        sent.contains("ROOT-ANSWERED"),
        "the root's own messages are gone"
    );
    assert!(
        !sent.contains("SUB-TRANSCRIPT"),
        "a pruned sub-agent's transcript came back into the root's context"
    );
}

struct Fresh {
    metadata: jumabek_sdk::ModuleMetadata,
}

#[async_trait::async_trait]
impl SkillModule for Fresh {
    fn get_metadata(&self) -> &jumabek_sdk::ModuleMetadata {
        &self.metadata
    }
    fn health_check(&self) -> bool {
        true
    }
    fn available_methods(&self) -> Vec<jumabek_sdk::MethodInfo> {
        vec![jumabek_sdk::MethodInfo {
            method: "look".to_string(),
            description: "only looks".to_string(),
            args_description: "anything".to_string(),
            read_only: true,
        }]
    }
    async fn execute(&self, _method: &str, _args: &str) -> Result<SkillOutput, SkillError> {
        Ok(SkillOutput::Text("seen".to_string()))
    }
}

#[tokio::test]
async fn restore_is_refused_while_a_run_holds_the_gate() {
    let (agent, _seen) = agent_with(vec![]).await;
    let _run = agent.restoring.clone().read_owned().await;

    let refused = agent
        .restore_snapshot("any-snapshot")
        .await
        .expect_err("a restore ran under a working run");
    assert!(refused.contains("still working"), "{refused}");
}

#[tokio::test]
async fn a_run_started_during_restore_waits_and_then_sees_reloaded_skills() {
    let (agent, seen) = agent_with(vec![("high-m", vec![finished()])]).await;

    // Stands in for a restore in progress: it holds the gate.
    let restoring = agent.restoring.clone().write_owned().await;
    let started = Arc::clone(&agent);
    let run = tokio::spawn(async move {
        let mut ui = Ui::saying(false);
        started.handle(&mut ui, "hello".to_string()).await
    });

    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(!run.is_finished(), "a turn ran while a restore was going");
    assert!(
        asked(&seen, "high-m").is_empty(),
        "the model was asked during the restore"
    );

    // The restore loads the skills again, then lets go.
    let mut fresh = SkillRegistry::new();
    fresh.register(Box::new(Fresh {
        metadata: jumabek_sdk::ModuleMetadata {
            name: "reloaded_skill".to_string(),
            version: "1.0.0".to_string(),
            description: "a stand-in skill".to_string(),
            settings: Vec::new(),
        },
    }));
    *agent.registry.write().await = fresh;
    drop(restoring);

    tokio::time::timeout(std::time::Duration::from_secs(10), run)
        .await
        .expect("the turn never started after the restore")
        .unwrap()
        .expect("the turn failed");
    let sent = asked(&seen, "high-m").join("\n");
    assert!(
        sent.contains("reloaded_skill"),
        "the turn did not see the skills loaded again"
    );
}

#[tokio::test]
async fn restore_is_refused_while_an_agent_is_running() {
    let (agent, _seen) = agent_with(vec![]).await;
    agent
        .agents()
        .register(
            crate::core::agents::AgentEntry::new("sub-busy", "still at it")
                .of_kind(crate::core::agents::Kind::Sub),
        )
        .await;

    let refused = agent
        .restore_snapshot("any-snapshot")
        .await
        .expect_err("a restore ran under a working agent");

    assert!(refused.contains("still working"), "{refused}");
    assert!(
        refused.contains("sub-busy"),
        "it does not say who is working: {refused}"
    );
}
