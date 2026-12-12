use super::mode_tests::{Ui, agent_in, model_that_says};
use super::*;

const PROSE: &str = "Плату вижу, но картинки пока нет.";

async fn texts(agent: &Agent, agent_id: &str) -> Vec<String> {
    agent
        .events
        .history(agent_id)
        .await
        .unwrap()
        .into_iter()
        .map(|e| e.text)
        .collect()
}

#[tokio::test]
async fn a_model_that_only_ever_answers_in_prose_still_gets_its_text_to_the_user() {
    let model = model_that_says(vec![PROSE.to_string()]).await;
    let (agent, _) = agent_in(WorkMode::Auto, &model).await;
    let mut ui = Ui::saying(false);

    let task = agent.new_task("t", "what do you see".to_string()).await;
    let id = task.agent_id.clone();
    let ended = agent.run(&mut ui, task).await.expect("the turn failed");

    assert!(ended.finished);
    assert_eq!(ended.text, PROSE);
    assert!(
        ui.statuses
            .iter()
            .any(|s| s.contains("answered in plain text")),
        "{:?}",
        ui.statuses
    );

    let events = texts(&agent, &id).await;
    assert!(
        events
            .iter()
            .any(|t| t.contains("answered in plain text; structured output not followed")),
        "{events:?}"
    );
}

#[tokio::test]
async fn every_unreadable_answer_leaves_a_diagnostic_with_the_start_of_the_output() {
    let model = model_that_says(vec![PROSE.to_string()]).await;
    let (agent, _) = agent_in(WorkMode::Auto, &model).await;
    let mut ui = Ui::saying(false);

    let task = agent.new_task("t", "what do you see".to_string()).await;
    let id = task.agent_id.clone();
    agent.run(&mut ui, task).await.unwrap();

    let diagnostics: Vec<String> = texts(&agent, &id)
        .await
        .into_iter()
        .filter(|t| t.starts_with("unreadable answer ·"))
        .collect();

    assert_eq!(diagnostics.len(), 3, "{diagnostics:?}");
    let first = &diagnostics[0];
    assert!(first.contains("protocol openai"), "{first}");
    assert!(first.contains("mode tool"), "{first}");
    assert!(first.contains("host 127.0.0.1:"), "{first}");
    assert!(first.contains("model m"), "{first}");
    assert!(first.contains(PROSE), "{first}");
}

#[tokio::test]
async fn truncated_json_still_fails_the_turn() {
    let model = model_that_says(vec![r#"{"message":"half a sen"#.to_string()]).await;
    let (agent, _) = agent_in(WorkMode::Auto, &model).await;
    let mut ui = Ui::saying(false);

    let task = agent.new_task("t", "x".to_string()).await;
    let id = task.agent_id.clone();
    let failed = agent.run(&mut ui, task).await.unwrap_err();

    assert!(matches!(failed, JumabekError::ParseError(_)), "{failed:?}");
    assert!(
        texts(&agent, &id)
            .await
            .iter()
            .any(|t| t.starts_with("unreadable answer ·") && t.contains("half a sen"))
    );
}

#[tokio::test]
async fn a_sub_agent_answering_in_prose_hands_that_text_back_as_its_report() {
    let model = model_that_says(vec![PROSE.to_string()]).await;
    let (agent, _) = agent_in(WorkMode::Auto, &model).await;
    let mut ui = Ui::saying(false);

    let parent = agent.new_task("parent", "delegate".to_string()).await;
    let group = agent.group_for(&parent).await;
    let child = agent.new_child_task(&parent, "look", "", group).await;
    let ended = agent.run(&mut ui, child).await.expect("the sub-agent died");

    assert!(ended.finished);
    assert_eq!(ended.text, PROSE);
}

fn config_with(extra: &str) -> Config {
    toml::from_str(&format!(
        "[memory]\n[llm]\nmodel = 'm'\nbase_uri = 'http://x'\n{extra}\n[agent]\n"
    ))
    .expect("the test config did not parse")
}

#[test]
fn structured_output_defaults_to_auto() {
    let config = config_with("");
    assert_eq!(
        target_for(&config, Level::Medium, None).structured_output,
        crate::core::llm::StructuredOutput::Auto
    );
}

#[test]
fn levels_and_roles_inherit_the_global_structured_output_unless_they_set_their_own() {
    use crate::core::llm::StructuredOutput as S;

    let config = config_with(
        "structured_output = 'json_schema'\n\
         [llm.intelligence]\nlow = 'a'\nmedium = 'b'\nhigh = 'c'\n\
         [llm.intelligence.endpoints.low]\nstructured_output = 'off'\n\
         [llm.intelligence.endpoints.high]\nstructured_output = 'tool'\n\
         [roles.scribe]\nlevel = 'low'\n",
    );

    assert_eq!(
        target_for(&config, Level::Low, None).structured_output,
        S::Off
    );
    assert_eq!(
        target_for(&config, Level::Medium, None).structured_output,
        S::JsonSchema
    );
    assert_eq!(
        target_for(&config, Level::High, None).structured_output,
        S::Tool
    );
    assert_eq!(
        target_for(&config, Level::Low, Some("override-model")).structured_output,
        S::Off
    );
}
