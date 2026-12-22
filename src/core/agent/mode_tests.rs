use super::*;
use jumabek_sdk::{MethodInfo, ModuleMetadata};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Tool {
    metadata: ModuleMetadata,
    runs: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl SkillModule for Tool {
    fn get_metadata(&self) -> &ModuleMetadata {
        &self.metadata
    }

    fn health_check(&self) -> bool {
        true
    }

    fn available_methods(&self) -> Vec<MethodInfo> {
        vec![
            MethodInfo {
                method: "look".to_string(),
                description: "only looks".to_string(),
                args_description: "anything".to_string(),
                read_only: true,
            },
            MethodInfo {
                method: "change".to_string(),
                description: "changes something".to_string(),
                args_description: "anything".to_string(),
                read_only: false,
            },
        ]
    }

    async fn execute(&self, method: &str, _args: &str) -> Result<SkillOutput, SkillError> {
        self.runs.fetch_add(1, Ordering::SeqCst);
        Ok(SkillOutput::Text(format!("{method} ran")))
    }
}

pub(super) struct Ui {
    says_yes: bool,
    pub(super) permissions: Vec<String>,
    pub(super) described: Vec<String>,
    pub(super) statuses: Vec<String>,
    replies: Vec<String>,
    choices: usize,
    while_asking: Option<Box<dyn Fn() + Send + Sync>>,
}

impl Ui {
    pub(super) fn saying(says_yes: bool) -> Ui {
        Ui {
            says_yes,
            permissions: Vec::new(),
            described: Vec::new(),
            statuses: Vec::new(),
            replies: Vec::new(),
            choices: 0,
            while_asking: None,
        }
    }

    pub(super) fn meanwhile(mut self, happening: impl Fn() + Send + Sync + 'static) -> Ui {
        self.while_asking = Some(Box::new(happening));
        self
    }
}

#[async_trait::async_trait]
impl UserInterface for Ui {
    async fn read_request(&mut self) -> JumabekResult<Option<String>> {
        self.choices += 1;
        Ok(None)
    }

    async fn show_response(&mut self, text: &str) -> JumabekResult<()> {
        self.replies.push(text.to_string());
        Ok(())
    }

    async fn show_status(&mut self, text: &str) -> JumabekResult<()> {
        self.statuses.push(text.to_string());
        Ok(())
    }

    async fn show_error(&mut self, _text: &str) -> JumabekResult<()> {
        Ok(())
    }

    async fn ask_permission(
        &mut self,
        action: &str,
        description: &str,
        _risk_level: &str,
    ) -> JumabekResult<bool> {
        self.permissions.push(action.to_string());
        self.described.push(description.to_string());
        if let Some(happening) = &self.while_asking {
            happening();
        }
        Ok(self.says_yes)
    }

    async fn prompt_choice(
        &mut self,
        _message: &str,
        _options: &[crate::core::task::Choice],
    ) -> JumabekResult<String> {
        self.choices += 1;
        Ok(String::new())
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

pub(super) async fn model_serving(
    choose: impl Fn(&str) -> String + Send + Sync + 'static,
) -> (String, Arc<std::sync::Mutex<Vec<(String, String)>>>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let choose = Arc::new(choose);
    let seen: Arc<std::sync::Mutex<Vec<(String, String)>>> = Arc::default();
    let noted = Arc::clone(&seen);

    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };

            let choose = Arc::clone(&choose);
            let noted = Arc::clone(&noted);

            tokio::spawn(async move {
                let mut received = Vec::new();
                let mut chunk = [0u8; 4096];

                loop {
                    let read = socket.read(&mut chunk).await.unwrap_or(0);
                    if read == 0 {
                        break;
                    }
                    received.extend_from_slice(&chunk[..read]);

                    if let Some(end) = find(&received, b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&received[..end]).to_lowercase();
                        let length = head
                            .lines()
                            .find_map(|line| line.strip_prefix("content-length:"))
                            .and_then(|value| value.trim().parse::<usize>().ok())
                            .unwrap_or(0);

                        if received.len() >= end + 4 + length {
                            break;
                        }
                    }
                }

                let text = String::from_utf8_lossy(&received).to_string();
                let body = text
                    .split("\r\n\r\n")
                    .nth(1)
                    .unwrap_or_default()
                    .to_string();
                let model = serde_json::from_str::<serde_json::Value>(&body)
                    .ok()
                    .and_then(|v| v["model"].as_str().map(str::to_string))
                    .unwrap_or_default();

                let content = choose(&model);
                noted.lock().unwrap().push((model, body));

                let body = serde_json::json!({
                    "choices": [{ "message": { "role": "assistant", "content": content } }]
                })
                .to_string();

                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = socket.write_all(reply.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
        }
    });

    (format!("http://127.0.0.1:{port}"), seen)
}

pub(super) async fn model_that_says(script: Vec<String>) -> String {
    model_that_says_noting(script).await.0
}

pub(super) async fn model_that_says_noting(
    script: Vec<String>,
) -> (String, Arc<std::sync::Mutex<Vec<(String, String)>>>) {
    let asked = AtomicUsize::new(0);
    model_serving(move |_| {
        script[asked.fetch_add(1, Ordering::SeqCst).min(script.len() - 1)].clone()
    })
    .await
}

pub(super) async fn models_that_say(
    scripts: Vec<(&'static str, Vec<String>)>,
) -> (String, Arc<std::sync::Mutex<Vec<(String, String)>>>) {
    let asked: Vec<AtomicUsize> = scripts.iter().map(|_| AtomicUsize::new(0)).collect();
    model_serving(
        move |model| match scripts.iter().position(|(name, _)| *name == model) {
            Some(at) => {
                let script = &scripts[at].1;
                script[asked[at]
                    .fetch_add(1, Ordering::SeqCst)
                    .min(script.len() - 1)]
                .clone()
            }
            None => finished(),
        },
    )
    .await
}

fn call(method: &str, args: &str) -> String {
    serde_json::json!({
        "message": "working on it",
        "is_done": false,
        "actions": [{ "type": "ExecuteModule", "module": "tool", "method": method, "args": args }]
    })
    .to_string()
}

pub(super) fn finished() -> String {
    serde_json::json!({ "message": "all done", "is_done": true, "actions": [] }).to_string()
}

fn many_calls_then_done(calls: usize) -> Vec<String> {
    let mut script: Vec<String> = (0..calls).map(|n| call("look", &n.to_string())).collect();
    script.push(finished());
    script
}

pub(super) async fn agent_in(mode: WorkMode, base_uri: &str) -> (Arc<Agent>, Arc<AtomicUsize>) {
    agent_with(mode, base_uri, "").await
}

async fn agent_with(mode: WorkMode, base_uri: &str, extra: &str) -> (Arc<Agent>, Arc<AtomicUsize>) {
    let db = std::env::temp_dir().join(format!("jumabek-modes-{}.db", uuid::Uuid::new_v4()));
    let text = format!(
        "[memory]\ndb_path = '{}'\n[llm]\nmodel = 'm'\nbase_uri = '{}'\nretry_max_retries = 1\n\
         [agent]\nmode = '{}'\n{}",
        db.display(),
        base_uri,
        mode.id(),
        extra
    );
    let mut config: Config = toml::from_str(&text).expect("the test config did not parse");
    config.system_prompt = "You are a test.".to_string();
    config.knowledge.suggest = false;

    let memory = Memory::open(&db, "cli").await.expect("memory");
    let runs = Arc::new(AtomicUsize::new(0));

    let mut registry = SkillRegistry::new();
    registry.register(Box::new(Tool {
        metadata: ModuleMetadata {
            name: "tool".to_string(),
            version: "1.0.0".to_string(),
            description: "a stand-in skill".to_string(),
            settings: Vec::new(),
        },
        runs: Arc::clone(&runs),
    }) as Box<dyn SkillModule>);

    let agent = Agent::new(config, memory, registry, InterfaceMode::Cli).expect("agent");
    (agent, runs)
}

pub(super) async fn agent_with_no_model(mode: WorkMode) -> (Arc<Agent>, Arc<AtomicUsize>) {
    agent_in(mode, "http://127.0.0.1:1").await
}

pub(super) fn response(actions: Vec<ActionType>) -> AgentResponse {
    AgentResponse {
        message: String::new(),
        is_done: false,
        actions,
        topic_changed: None,
        lang: None,
    }
}

fn execute(method: &str, args: &str) -> ActionType {
    ActionType::ExecuteModule {
        module: "tool".to_string(),
        method: method.to_string(),
        args: args.to_string(),
        parallel: false,
    }
}

fn permission() -> ActionType {
    ActionType::PermissionRequest {
        action: "clean the cache".to_string(),
        description: "it is large".to_string(),
        risk_level: "low".to_string(),
    }
}

fn question() -> ActionType {
    ActionType::PromptToUser {
        message: "which one?".to_string(),
        options: Vec::new(),
    }
}

pub(super) fn unattended() -> Grant {
    Grant {
        skills: vec!["*".to_string()],
        new_skills: false,
    }
}

pub(super) async fn told(
    agent: &Agent,
    ui: &mut Ui,
    task: &TaskObject,
    actions: Vec<ActionType>,
) -> String {
    match agent
        .run_actions(ui, task, &response(actions))
        .await
        .expect("the turn failed")
    {
        StepOutcome::Continue(text) => text,
        StepOutcome::Finished => "[finished]".to_string(),
        StepOutcome::Aborted(why) => why,
    }
}

#[tokio::test]
async fn a_working_turn_without_a_message_runs_its_action_and_says_nothing() {
    let silent = serde_json::json!({
        "is_done": false,
        "actions": [{ "type": "ExecuteModule", "module": "tool", "method": "look", "args": "x" }]
    })
    .to_string();
    let model = model_that_says(vec![silent, finished()]).await;
    let (agent, runs) = agent_in(WorkMode::Auto, &model).await;
    let mut ui = Ui::saying(false);

    let task = agent.new_task("t", "look".to_string()).await;
    let ended = agent.run(&mut ui, task).await.expect("the run failed");

    assert!(ended.finished, "it stopped early: {}", ended.text);
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    assert_eq!(ui.replies, vec!["all done".to_string()]);
}

#[tokio::test]
async fn a_finished_turn_without_a_message_says_nothing() {
    let quiet = serde_json::json!({ "message": "", "is_done": true, "actions": [] }).to_string();
    let (model, seen) = model_that_says_noting(vec![quiet]).await;
    let (agent, runs) = agent_in(WorkMode::Auto, &model).await;
    let mut ui = Ui::saying(false);

    let task = agent.new_task("t", "*knock*".to_string()).await;
    let ended = agent.run(&mut ui, task).await.expect("the run failed");

    assert!(ended.finished, "it did not finish: {}", ended.text);
    assert_eq!(runs.load(Ordering::SeqCst), 0);
    assert!(ui.replies.is_empty(), "it said: {:?}", ui.replies);
    assert_eq!(seen.lock().unwrap().len(), 1, "it was asked again");
}

#[tokio::test]
async fn a_root_agent_keeps_going_past_ten_iterations_without_asking_to() {
    let model = model_that_says(many_calls_then_done(14)).await;
    let (agent, runs) = agent_in(WorkMode::Auto, &model).await;
    let mut ui = Ui::saying(false);

    let task = agent.new_task("t", "keep looking".to_string()).await;
    let ended = agent.run(&mut ui, task).await.expect("the run failed");

    assert!(ended.finished, "it stopped early: {}", ended.text);
    assert_eq!(runs.load(Ordering::SeqCst), 14);
    assert!(
        ui.permissions.is_empty(),
        "it asked to carry on: {:?}",
        ui.permissions
    );
}

#[tokio::test]
async fn a_sub_agent_keeps_going_past_the_old_group_budget_of_forty() {
    let model = model_that_says(many_calls_then_done(45)).await;
    let (agent, runs) = agent_in(WorkMode::Auto, &model).await;
    let mut ui = Ui::saying(false);

    let parent = agent.new_task("parent", "delegate".to_string()).await;
    let group = agent.group_for(&parent).await;
    assert!(group.is_some(), "no group was opened");

    let child = agent
        .new_child_task(&parent, "keep looking", "", group)
        .await;
    let ended = agent.run(&mut ui, child).await.expect("the run failed");

    assert!(ended.finished, "the sub-agent died: {}", ended.text);
    assert_eq!(runs.load(Ordering::SeqCst), 45);
}

#[tokio::test]
async fn auto_grants_a_permission_request_without_prompting() {
    let (agent, _) = agent_with_no_model(WorkMode::Auto).await;
    let mut ui = Ui::saying(false);
    let mut task = agent.new_task("t", "x".to_string()).await;
    task.mode = WorkMode::Auto;

    let said = told(&agent, &mut ui, &task, vec![permission()]).await;

    assert!(said.contains("[PERMISSION] granted"), "{said}");
    assert!(ui.permissions.is_empty(), "somebody was asked");
}

#[tokio::test]
async fn auto_refuses_a_command_a_safety_rule_matches_without_prompting() {
    let (agent, runs) = agent_with_no_model(WorkMode::Auto).await;
    let mut ui = Ui::saying(true);
    let mut task = agent.new_task("t", "x".to_string()).await;
    task.role = Some(roles::DOER.to_string());
    task.mode = WorkMode::Auto;

    let said = told(
        &agent,
        &mut ui,
        &task,
        vec![execute("change", "rm -rf /tmp/build")],
    )
    .await;

    assert!(said.contains("[REFUSED]"), "{said}");
    assert_eq!(runs.load(Ordering::SeqCst), 0, "the command ran anyway");
    assert!(ui.permissions.is_empty(), "somebody was asked");
}

#[tokio::test]
async fn auto_lets_an_unattended_task_through_when_no_safety_rule_matches() {
    let (agent, runs) = agent_with_no_model(WorkMode::Auto).await;
    let mut ui = Ui::saying(false);
    let mut task = agent.new_task("t", "x".to_string()).await;
    task.role = Some(roles::DOER.to_string());
    task.mode = WorkMode::Auto;
    task.grant = Some(unattended());

    let said = told(
        &agent,
        &mut ui,
        &task,
        vec![permission(), execute("change", "tidy up")],
    )
    .await;

    assert!(said.contains("[PERMISSION] granted"), "{said}");
    assert_eq!(runs.load(Ordering::SeqCst), 1, "the call did not run");
    assert!(ui.permissions.is_empty(), "somebody was asked");
}

#[tokio::test(start_paused = true)]
async fn manual_denies_an_unattended_task_that_asks_when_nobody_answers() {
    let (agent, _) = agent_with_no_model(WorkMode::Manual).await;
    let mut ui = Ui::saying(true);
    let mut task = agent.new_task("t", "x".to_string()).await;
    task.mode = WorkMode::Manual;
    task.grant = Some(unattended());

    let said = told(&agent, &mut ui, &task, vec![permission()]).await;

    assert!(said.contains("[PERMISSION ERROR] denied"), "{said}");
    assert!(
        ui.permissions.is_empty(),
        "a task with nobody at the keyboard prompted it directly"
    );
}

#[tokio::test]
async fn manual_asks_before_every_command() {
    let (agent, runs) = agent_with_no_model(WorkMode::Manual).await;
    let mut ui = Ui::saying(true);
    let mut task = agent.new_task("t", "x".to_string()).await;
    task.role = Some(roles::DOER.to_string());
    task.mode = WorkMode::Manual;

    told(&agent, &mut ui, &task, vec![execute("look", "a")]).await;
    told(&agent, &mut ui, &task, vec![execute("change", "b")]).await;

    assert_eq!(ui.permissions, vec!["tool::look", "tool::change"]);
    assert_eq!(runs.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn manual_does_not_run_a_command_the_user_declined() {
    let (agent, runs) = agent_with_no_model(WorkMode::Manual).await;
    let mut ui = Ui::saying(false);
    let mut task = agent.new_task("t", "x".to_string()).await;
    task.role = Some(roles::DOER.to_string());
    task.mode = WorkMode::Manual;

    let said = told(&agent, &mut ui, &task, vec![execute("change", "b")]).await;

    assert!(said.contains("did not allow"), "{said}");
    assert_eq!(runs.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn plan_refuses_a_method_that_is_not_read_only() {
    let (agent, runs) = agent_with_no_model(WorkMode::Plan).await;
    let mut ui = Ui::saying(true);
    let mut task = agent.new_task("t", "x".to_string()).await;
    task.mode = WorkMode::Plan;

    let said = told(&agent, &mut ui, &task, vec![execute("change", "b")]).await;

    assert!(said.contains("PLAN MODE"), "{said}");
    assert_eq!(runs.load(Ordering::SeqCst), 0, "a change ran in plan mode");
    assert!(ui.permissions.is_empty());
}

#[tokio::test]
async fn plan_allows_a_method_that_declares_itself_read_only() {
    let (agent, runs) = agent_with_no_model(WorkMode::Plan).await;
    let mut ui = Ui::saying(true);
    let mut task = agent.new_task("t", "x".to_string()).await;
    task.mode = WorkMode::Plan;

    let said = told(&agent, &mut ui, &task, vec![execute("look", "a")]).await;

    assert!(said.contains("look ran"), "{said}");
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    assert!(
        ui.permissions.is_empty(),
        "plan mode asked about a read-only call"
    );
}

#[tokio::test]
async fn watch_refuses_a_question_and_a_permission_request_without_prompting() {
    let (agent, _) = agent_with_no_model(WorkMode::Watch).await;
    let mut ui = Ui::saying(true);
    let mut task = agent.new_task("t", "x".to_string()).await;
    task.mode = WorkMode::Watch;

    let said = told(&agent, &mut ui, &task, vec![question()]).await;
    assert!(said.contains("WATCH MODE"), "{said}");

    let said = told(&agent, &mut ui, &task, vec![permission()]).await;
    assert!(said.contains("WATCH MODE"), "{said}");

    assert!(ui.permissions.is_empty(), "the user was asked a permission");
    assert_eq!(ui.choices, 0, "the user was asked a question");
}

#[tokio::test]
async fn a_sub_agent_starts_in_the_mode_of_the_agent_that_spawned_it() {
    let (agent, _) = agent_with_no_model(WorkMode::Manual).await;

    for mode in WorkMode::ALL {
        let mut parent = agent.new_task("parent", "x".to_string()).await;
        parent.mode = mode;

        let child = agent.new_child_task(&parent, "y", "", None).await;

        assert_eq!(child.mode, mode);
    }
}

#[tokio::test]
async fn a_new_task_takes_the_mode_the_agent_is_in_now() {
    let (agent, _) = agent_with_no_model(WorkMode::Manual).await;
    assert_eq!(
        agent.new_task("a", "x".to_string()).await.mode,
        WorkMode::Manual
    );

    agent.set_work_mode(WorkMode::Plan).await;

    assert_eq!(
        agent.new_task("b", "x".to_string()).await.mode,
        WorkMode::Plan
    );
}

#[tokio::test]
async fn an_agent_without_a_mode_in_its_config_works_manually() {
    let db = std::env::temp_dir().join(format!("jumabek-modes-{}.db", uuid::Uuid::new_v4()));
    let text = format!(
        "[memory]\ndb_path = '{}'\n[llm]\nmodel = 'm'\nbase_uri = 'http://127.0.0.1:1'\n[agent]\n",
        db.display()
    );
    let mut config: Config = toml::from_str(&text).unwrap();
    config.system_prompt = "x".to_string();
    config.knowledge.suggest = false;
    let memory = Memory::open(&db, "cli").await.unwrap();

    let agent = Agent::new(config, memory, SkillRegistry::new(), InterfaceMode::Cli).unwrap();

    assert_eq!(agent.work_mode().await, WorkMode::Manual);
}

fn chunk(module: &str) -> ActionType {
    ActionType::GenerateChunk {
        module_name: module.to_string(),
        chunk_index: 1,
        total_chunks: 2,
        code_chunk: "fn main() {}".to_string(),
        dependencies: Vec::new(),
        language: "rust".to_string(),
    }
}

#[tokio::test]
async fn auto_approves_writing_a_skill_without_prompting() {
    let (agent, _) = agent_with_no_model(WorkMode::Auto).await;
    let mut ui = Ui::saying(false);
    let mut task = agent.new_task("t", "x".to_string()).await;
    task.role = Some(roles::BUILDER.to_string());
    task.mode = WorkMode::Auto;

    let said = told(&agent, &mut ui, &task, vec![chunk("newtool")]).await;

    assert!(!said.contains("PERMISSION ERROR"), "{said}");
    assert!(ui.permissions.is_empty(), "somebody was asked");
    assert!(
        agent.engine.is_approved("newtool").await,
        "the build went unapproved"
    );
}

#[tokio::test]
async fn manual_still_asks_before_writing_a_skill() {
    let (agent, _) = agent_with_no_model(WorkMode::Manual).await;
    let mut ui = Ui::saying(false);
    let mut task = agent.new_task("t", "x".to_string()).await;
    task.role = Some(roles::BUILDER.to_string());
    task.mode = WorkMode::Manual;

    told(&agent, &mut ui, &task, vec![chunk("newtool")]).await;

    assert_eq!(ui.permissions.len(), 1);
}

#[tokio::test]
async fn auto_schedules_a_job_without_prompting() {
    let (agent, _) = agent_with_no_model(WorkMode::Auto).await;
    let mut ui = Ui::saying(false);
    let mut task = agent.new_task("t", "x".to_string()).await;
    task.mode = WorkMode::Auto;

    let job = ActionType::ScheduleJob {
        name: "later".to_string(),
        task: "say hello".to_string(),
        schedule: "in 3h".to_string(),
        grant: unattended(),
    };
    let said = told(&agent, &mut ui, &task, vec![job]).await;

    assert!(said.contains("[JOB CREATED]"), "{said}");
    assert!(ui.permissions.is_empty(), "somebody was asked");
}

#[tokio::test]
async fn auto_lets_a_skill_knock_on_the_inbox_without_prompting() {
    let (agent, _) = agent_with_no_model(WorkMode::Auto).await;
    let mut ui = Ui::saying(false);
    let mut task = agent.new_task("t", "x".to_string()).await;
    task.mode = WorkMode::Auto;

    let allowed = agent
        .approve_inbox_key(&mut ui, &task, "mybot", "why not", "nothing")
        .await
        .unwrap();

    assert!(allowed);
    assert!(ui.permissions.is_empty(), "somebody was asked");
}

#[tokio::test]
async fn manual_still_asks_before_an_inbox_key() {
    let (agent, _) = agent_with_no_model(WorkMode::Manual).await;
    let mut ui = Ui::saying(false);
    let task = agent.new_task("t", "x".to_string()).await;

    let allowed = agent
        .approve_inbox_key(&mut ui, &task, "mybot", "why not", "nothing")
        .await
        .unwrap();

    assert!(!allowed);
    assert_eq!(ui.permissions.len(), 1);
}

#[tokio::test]
async fn auto_widens_rights_the_agent_called_critical_without_prompting() {
    let (agent, _) = agent_with_no_model(WorkMode::Auto).await;
    let mut ui = Ui::saying(false);
    let mut task = task_as(&agent, roles::DOER).await;
    task.mode = WorkMode::Auto;
    task.grant = Some(Grant {
        skills: vec!["telegram".to_string()],
        new_skills: false,
    });

    let ask = ActionType::RequestGrant {
        skills: vec!["tool".to_string()],
        new_skills: false,
        why: "needs it".to_string(),
        critical: true,
    };
    let said = told(&agent, &mut ui, &task, vec![ask]).await;

    assert!(said.contains("[RIGHTS] granted"), "{said}");
    assert!(ui.permissions.is_empty(), "somebody was asked");
}

#[tokio::test]
async fn a_read_only_method_is_shown_to_the_model_as_read_only() {
    let (agent, _) = agent_with_no_model(WorkMode::Manual).await;

    let skills = agent.skill_descriptions().await;
    let json = serde_json::to_value(&skills).unwrap();
    let methods = json[0]["available_methods"].as_array().unwrap();

    let look = methods.iter().find(|m| m["method"] == "look").unwrap();
    let change = methods.iter().find(|m| m["method"] == "change").unwrap();
    assert_eq!(look["read_only"], true);
    assert!(change.get("read_only").is_none(), "{change}");
}

pub(super) const THREE_MODELS: &str =
    "\n[llm.intelligence]\nlow = 'low-m'\nmedium = 'medium-m'\nhigh = 'high-m'\n";

pub(super) async fn task_as(agent: &Agent, role: &str) -> TaskObject {
    let mut task = agent.new_task("t", "x".to_string()).await;
    task.role = Some(role.to_string());
    task
}

#[tokio::test]
async fn the_orchestrator_is_refused_a_method_that_changes_things_and_told_to_delegate() {
    let (agent, runs) = agent_with_no_model(WorkMode::Auto).await;
    let mut ui = Ui::saying(true);
    let task = task_as(&agent, roles::ORCHESTRATOR).await;

    let said = told(&agent, &mut ui, &task, vec![execute("change", "b")]).await;

    assert!(said.contains("[ROLE ORCHESTRATOR]"), "{said}");
    assert!(
        said.contains("SpawnAgent") && said.contains("doer"),
        "{said}"
    );
    assert_eq!(
        runs.load(Ordering::SeqCst),
        0,
        "the orchestrator acted itself"
    );
}

#[tokio::test]
async fn the_orchestrator_may_call_a_read_only_method() {
    let (agent, runs) = agent_with_no_model(WorkMode::Auto).await;
    let mut ui = Ui::saying(true);
    let task = task_as(&agent, roles::ORCHESTRATOR).await;

    let said = told(&agent, &mut ui, &task, vec![execute("look", "a")]).await;

    assert!(said.contains("look ran"), "{said}");
    assert_eq!(runs.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_reader_is_refused_a_method_that_changes_things() {
    let (agent, runs) = agent_with_no_model(WorkMode::Auto).await;
    let mut ui = Ui::saying(true);
    let task = task_as(&agent, roles::READER).await;

    let said = told(&agent, &mut ui, &task, vec![execute("change", "b")]).await;

    assert!(said.contains("[ROLE READER]"), "{said}");
    assert_eq!(runs.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_thinker_is_refused_every_skill_call() {
    let (agent, runs) = agent_with_no_model(WorkMode::Auto).await;
    let mut ui = Ui::saying(true);
    let task = task_as(&agent, roles::THINKER).await;

    for method in ["look", "change"] {
        let said = told(&agent, &mut ui, &task, vec![execute(method, "a")]).await;
        assert!(said.contains("[ROLE THINKER]"), "{method}: {said}");
    }
    assert_eq!(runs.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_doer_may_call_a_method_that_changes_things() {
    let (agent, runs) = agent_with_no_model(WorkMode::Auto).await;
    let mut ui = Ui::saying(true);
    let task = task_as(&agent, roles::DOER).await;

    told(&agent, &mut ui, &task, vec![execute("change", "b")]).await;

    assert_eq!(runs.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn only_a_builder_may_write_a_skill() {
    let (agent, _) = agent_with_no_model(WorkMode::Auto).await;
    let mut ui = Ui::saying(true);

    for role in [
        roles::ORCHESTRATOR,
        roles::READER,
        roles::THINKER,
        roles::DOER,
    ] {
        let task = task_as(&agent, role).await;
        let said = told(&agent, &mut ui, &task, vec![chunk("newtool")]).await;
        assert!(
            said.contains("[ROLE "),
            "a {role} was let write a skill: {said}"
        );
    }

    let task = task_as(&agent, roles::BUILDER).await;
    let said = told(&agent, &mut ui, &task, vec![chunk("newtool")]).await;
    assert!(!said.contains("[ROLE "), "the builder was refused: {said}");
}

#[tokio::test]
async fn plan_mode_still_stops_a_doer_that_the_role_would_let_through() {
    let (agent, runs) = agent_with_no_model(WorkMode::Plan).await;
    let mut ui = Ui::saying(true);
    let mut task = task_as(&agent, roles::DOER).await;
    task.mode = WorkMode::Plan;

    let said = told(&agent, &mut ui, &task, vec![execute("change", "b")]).await;

    assert!(said.contains("PLAN MODE"), "{said}");
    assert_eq!(runs.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_job_acts_as_a_doer_and_one_that_may_write_skills_as_a_builder() {
    assert_eq!(roles::for_unattended(&unattended()), roles::DOER);

    let grant = Grant {
        new_skills: true,
        ..unattended()
    };
    assert_eq!(roles::for_unattended(&grant), roles::BUILDER);
}

#[tokio::test]
async fn a_spawn_with_a_role_nobody_defined_is_refused_and_the_roles_are_listed() {
    let (agent, _) = agent_with_no_model(WorkMode::Auto).await;
    let mut ui = Ui::saying(true);
    let task = task_as(&agent, roles::ORCHESTRATOR).await;

    let spawn = ActionType::SpawnAgent {
        task: "do it".to_string(),
        reason: String::new(),
        role: "wizard".to_string(),
    };
    let said = told(&agent, &mut ui, &task, vec![spawn]).await;

    assert!(said.contains("no role called 'wizard'"), "{said}");
    for name in ["orchestrator", "reader", "thinker", "doer", "builder"] {
        assert!(said.contains(name), "{name} is missing from: {said}");
    }
}

#[tokio::test]
async fn nobody_can_spawn_a_second_orchestrator() {
    let (agent, _) = agent_with_no_model(WorkMode::Auto).await;
    let mut ui = Ui::saying(true);
    let task = task_as(&agent, roles::ORCHESTRATOR).await;

    let spawn = ActionType::SpawnAgent {
        task: "do it".to_string(),
        reason: String::new(),
        role: "orchestrator".to_string(),
    };
    let said = told(&agent, &mut ui, &task, vec![spawn]).await;

    assert!(said.contains("only one"), "{said}");
}

#[tokio::test]
async fn a_childs_model_level_comes_from_its_role_and_leaves_the_parents_alone() {
    let (agent, _) = agent_with_no_model_but(THREE_MODELS).await;
    let parent = agent.new_task("parent", "x".to_string()).await;

    let reader = agent.new_child_task(&parent, "y", "reader", None).await;
    let doer = agent.new_child_task(&parent, "y", "", None).await;

    assert_eq!(agent.role_of(&reader).await.level, Level::Low);
    assert_eq!(agent.role_of(&doer).await.level, Level::Medium);
    assert_eq!(
        agent.role_of(&parent).await.level,
        Level::High,
        "making a child moved its parent"
    );

    let config = agent.config.read().await;
    let model = |task: &TaskObject| {
        let role = roles::resolve(&config, task.role.as_deref().unwrap()).unwrap();
        target_for(&config, role.level, role.model.as_deref()).model
    };
    assert_eq!(model(&reader), "low-m");
    assert_eq!(model(&doer), "medium-m");
    assert_eq!(model(&parent), "high-m");
}

async fn agent_with_no_model_but(extra: &str) -> (Arc<Agent>, Arc<AtomicUsize>) {
    agent_with(WorkMode::Auto, "http://127.0.0.1:1", extra).await
}

#[tokio::test]
async fn a_role_level_set_in_the_config_is_the_one_used() {
    let (agent, _) = agent_with_no_model_but(&format!(
        "{THREE_MODELS}\n[roles.reader]\nlevel = 'high'\n\n[roles.thinker]\nmodel = 'special'\n"
    ))
    .await;
    let parent = agent.new_task("parent", "x".to_string()).await;

    let reader = agent.new_child_task(&parent, "y", "reader", None).await;
    assert_eq!(agent.role_of(&reader).await.level, Level::High);

    let thinker = agent.new_child_task(&parent, "y", "thinker", None).await;
    let config = agent.config.read().await;
    let role = roles::resolve(&config, "thinker").unwrap();
    assert_eq!(
        target_for(&config, role.level, role.model.as_deref()).model,
        "special"
    );
    drop(config);
    assert_eq!(agent.role_of(&thinker).await.name, "thinker");
}

#[tokio::test]
async fn a_level_with_no_model_named_falls_back_to_the_one_model() {
    let (agent, _) = agent_with_no_model(WorkMode::Auto).await;
    let config = agent.config.read().await;

    for level in Level::ALL {
        assert_eq!(target_for(&config, level, None).model, "m", "{level}");
    }
}

#[tokio::test]
async fn two_unreadable_answers_in_a_row_do_not_change_the_model() {
    let script = vec![
        "this is not json".to_string(),
        "neither is this".to_string(),
        finished(),
    ];
    let (model, seen) = model_that_says_noting(script).await;
    let (agent, _) = agent_with(WorkMode::Auto, &model, THREE_MODELS).await;
    let mut ui = Ui::saying(false);

    let task = agent.new_task("t", "hello".to_string()).await;
    let ended = agent.run(&mut ui, task).await.expect("the run failed");

    assert!(ended.finished, "{}", ended.text);
    let models: Vec<String> = seen
        .lock()
        .unwrap()
        .iter()
        .map(|(m, _)| m.clone())
        .collect();
    assert_eq!(
        models,
        vec!["high-m"; 3],
        "the model changed after a bad answer"
    );
}

fn spawn(role: &str, task: &str) -> String {
    serde_json::json!({
        "message": "handing it on",
        "is_done": false,
        "actions": [{ "type": "SpawnAgent", "role": role, "task": task }]
    })
    .to_string()
}

#[tokio::test]
async fn in_a_mail_run_the_reader_is_answered_by_the_low_model_and_the_doer_by_the_medium_one() {
    let (model, seen) = models_that_say(vec![
        (
            "high-m",
            vec![
                spawn("reader", "fetch the new messages"),
                spawn("doer", "send the prepared replies"),
                finished(),
            ],
        ),
        ("low-m", vec![call("look", "inbox"), finished()]),
        ("medium-m", vec![call("change", "send"), finished()]),
    ])
    .await;
    let (agent, runs) = agent_with(WorkMode::Auto, &model, THREE_MODELS).await;
    let mut ui = Ui::saying(false);

    let task = agent
        .new_task("mail", "deal with my mail".to_string())
        .await;
    agent.run(&mut ui, task).await.expect("the run failed");

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while runs.load(Ordering::SeqCst) < 2 && std::time::Instant::now() < deadline {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(
        runs.load(Ordering::SeqCst),
        2,
        "the reader and the doer did not both get to call their skill"
    );

    let requests = seen.lock().unwrap().clone();
    let model_of = |marker: &str| -> Vec<String> {
        requests
            .iter()
            .filter(|(_, body)| body.contains(marker))
            .map(|(model, _)| model.clone())
            .collect()
    };

    let reader = model_of("You are working as the reader.");
    let doer = model_of("You are working as the doer.");
    let orchestrator = model_of("You are working as the orchestrator.");

    assert!(
        !reader.is_empty() && reader.iter().all(|m| m == "low-m"),
        "{reader:?}"
    );
    assert!(
        !doer.is_empty() && doer.iter().all(|m| m == "medium-m"),
        "{doer:?}"
    );
    assert!(
        !orchestrator.is_empty() && orchestrator.iter().all(|m| m == "high-m"),
        "{orchestrator:?}"
    );
}

async fn spawning(agent: &Agent, from: &str, role: &str) -> String {
    let mut ui = Ui::saying(true);
    let task = task_as(agent, from).await;
    let spawn = ActionType::SpawnAgent {
        task: "do it".to_string(),
        reason: String::new(),
        role: role.to_string(),
    };
    told(agent, &mut ui, &task, vec![spawn]).await
}

#[tokio::test]
async fn a_reader_cannot_spawn_a_doer_to_do_what_it_may_not() {
    let (agent, _) = agent_with_no_model(WorkMode::Auto).await;
    let said = spawning(&agent, roles::READER, "doer").await;
    assert!(said.contains("[ROLE READER]"), "{said}");
}

#[tokio::test]
async fn a_doer_cannot_spawn_a_builder() {
    let (agent, _) = agent_with_no_model(WorkMode::Auto).await;
    let said = spawning(&agent, roles::DOER, "builder").await;
    assert!(said.contains("[ROLE DOER]"), "{said}");
}

#[tokio::test]
async fn a_doer_may_spawn_a_reader() {
    let (agent, _) = agent_with_no_model(WorkMode::Auto).await;
    let said = spawning(&agent, roles::DOER, "reader").await;
    assert!(!said.contains("[ROLE"), "{said}");
}

async fn delegate(agent: &Agent, role: &str) -> TaskObject {
    let root = task_as(agent, roles::ORCHESTRATOR).await;
    agent.new_child_task(&root, "do it", role, None).await
}

type Outcome = (String, Vec<String>);

fn run_meanwhile(
    agent: &Arc<Agent>,
    task: TaskObject,
    actions: Vec<ActionType>,
) -> tokio::task::JoinHandle<Outcome> {
    let agent = Arc::clone(agent);
    tokio::spawn(async move {
        let mut ui = Ui::saying(true);
        let said = told(&agent, &mut ui, &task, actions).await;
        (said, ui.permissions)
    })
}

async fn the_request_that_arrives(agent: &Agent) -> crate::core::asking::Wanted {
    for _ in 0..500 {
        if let Some(wanted) = agent.outstanding().await.into_iter().next() {
            return wanted;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("nothing was put to the user");
}

async fn finished_with(run: tokio::task::JoinHandle<Outcome>) -> Outcome {
    tokio::time::timeout(std::time::Duration::from_secs(10), run)
        .await
        .expect("the agent never moved again")
        .expect("the run panicked")
}

#[tokio::test]
async fn in_manual_mode_a_doers_command_waits_for_the_users_allow() {
    let (agent, runs) = agent_with_no_model(WorkMode::Manual).await;
    let doer = delegate(&agent, roles::DOER).await;
    let run = run_meanwhile(&agent, doer, vec![execute("change", "tidy up")]);

    let asked = the_request_that_arrives(&agent).await;
    assert!(asked.line().contains("tool::change"), "{}", asked.line());
    assert_eq!(
        runs.load(Ordering::SeqCst),
        0,
        "it ran before the user said yes"
    );
    assert!(!run.is_finished(), "it did not wait");

    agent
        .decide(&asked.id, crate::core::asking::Reply::Allowed(true))
        .await
        .expect("the user's answer was not taken");

    let (said, direct) = finished_with(run).await;
    assert!(said.contains("change ran"), "{said}");
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    assert!(
        direct.is_empty(),
        "the detached interface was asked: {direct:?}"
    );
}

#[tokio::test]
async fn a_denied_doer_command_does_not_run() {
    let (agent, runs) = agent_with_no_model(WorkMode::Manual).await;
    let doer = delegate(&agent, roles::DOER).await;
    let run = run_meanwhile(&agent, doer, vec![execute("change", "tidy up")]);

    let asked = the_request_that_arrives(&agent).await;
    agent
        .decide(&asked.id, crate::core::asking::Reply::Allowed(false))
        .await
        .expect("the user's answer was not taken");

    let (said, _) = finished_with(run).await;
    assert!(said.contains("did not allow"), "{said}");
    assert_eq!(runs.load(Ordering::SeqCst), 0, "a refused command ran");
}

#[tokio::test]
async fn in_manual_mode_a_builder_may_write_a_skill_after_the_user_allows_it() {
    let (agent, _) = agent_with_no_model(WorkMode::Manual).await;
    let builder = delegate(&agent, roles::BUILDER).await;
    let run = run_meanwhile(&agent, builder, vec![chunk("newtool")]);

    let asked = the_request_that_arrives(&agent).await;
    assert!(asked.line().contains("newtool"), "{}", asked.line());
    assert!(!agent.engine.is_approved("newtool").await);

    agent
        .decide(&asked.id, crate::core::asking::Reply::Allowed(true))
        .await
        .expect("the user's answer was not taken");

    let (said, direct) = finished_with(run).await;
    assert!(!said.contains("PERMISSION ERROR"), "{said}");
    assert!(agent.engine.is_approved("newtool").await);
    assert!(
        direct.is_empty(),
        "the detached interface was asked: {direct:?}"
    );
}

#[tokio::test]
async fn a_safety_match_in_a_sub_agent_asks_the_user_in_manual_mode() {
    let (agent, runs) = agent_with_no_model(WorkMode::Manual).await;
    let doer = delegate(&agent, roles::DOER).await;
    let run = run_meanwhile(&agent, doer, vec![execute("change", "rm -rf /tmp/build")]);

    let asked = the_request_that_arrives(&agent).await;
    assert!(
        asked.line().contains("safety rule"),
        "the safety match was not explained: {}",
        asked.line()
    );
    assert!(!asked.line().contains("(low risk)"), "{}", asked.line());

    agent
        .decide(&asked.id, crate::core::asking::Reply::Allowed(true))
        .await
        .expect("the user's answer was not taken");

    let (said, _) = finished_with(run).await;
    assert!(said.contains("change ran"), "{said}");
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    assert!(
        agent.outstanding().await.is_empty(),
        "the user was asked twice for one command"
    );
}

#[tokio::test]
async fn the_orchestrator_cannot_allow_a_request_meant_for_the_user() {
    let (agent, runs) = agent_with_no_model(WorkMode::Manual).await;
    let doer = delegate(&agent, roles::DOER).await;
    let run = run_meanwhile(&agent, doer, vec![execute("change", "tidy up")]);
    let asked = the_request_that_arrives(&agent).await;

    let orchestrator = task_as(&agent, roles::ORCHESTRATOR).await;
    let decide = ActionType::Decide {
        id: asked.id.clone(),
        allow: true,
        answer: String::new(),
        why: "looks fine".to_string(),
    };
    let said = told(&agent, &mut Ui::saying(true), &orchestrator, vec![decide]).await;

    assert!(said.contains("[DECIDE REFUSED]"), "{said}");
    assert_eq!(
        runs.load(Ordering::SeqCst),
        0,
        "the orchestrator let it run"
    );
    assert_eq!(
        agent.outstanding().await.len(),
        1,
        "the request was settled"
    );

    let listed = told(
        &agent,
        &mut Ui::saying(true),
        &orchestrator,
        vec![ActionType::Decide {
            id: "nothing".to_string(),
            allow: true,
            answer: String::new(),
            why: String::new(),
        }],
    )
    .await;
    assert!(
        !listed.contains(&asked.id),
        "the orchestrator was shown the user's request: {listed}"
    );

    run.abort();
}

#[tokio::test(start_paused = true)]
async fn a_jobs_sub_agent_in_manual_mode_is_still_denied_without_asking() {
    let (agent, runs) = agent_with_no_model(WorkMode::Manual).await;
    let mut parent = task_as(&agent, roles::ORCHESTRATOR).await;
    parent.unattended = true;
    let mut child = agent
        .new_child_task(&parent, "do it", roles::DOER, None)
        .await;
    child.grant = Some(unattended());
    assert!(
        child.unattended,
        "the job's child was taken for an attended one"
    );

    let mut ui = Ui::saying(true);
    let said = told(
        &agent,
        &mut ui,
        &child,
        vec![execute("change", "rm -rf /tmp/build")],
    )
    .await;
    assert!(said.contains("NOT GRANTED"), "{said}");

    let said = told(&agent, &mut ui, &child, vec![permission()]).await;
    assert!(said.contains("[PERMISSION ERROR] denied"), "{said}");

    assert_eq!(runs.load(Ordering::SeqCst), 0);
    assert!(ui.permissions.is_empty(), "the interface was asked");
    assert!(
        agent.outstanding().await.iter().all(|w| !w.user_only),
        "the user was asked about an unattended run"
    );
}

#[tokio::test]
async fn in_auto_mode_a_doer_never_asks() {
    let (agent, runs) = agent_with_no_model(WorkMode::Auto).await;
    let doer = delegate(&agent, roles::DOER).await;
    let mut ui = Ui::saying(false);

    let said = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        told(&agent, &mut ui, &doer, vec![execute("change", "tidy up")]),
    )
    .await
    .expect("an auto-mode doer waited for somebody");

    assert!(said.contains("change ran"), "{said}");
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    assert!(ui.permissions.is_empty());
    assert!(agent.outstanding().await.is_empty());
}

#[tokio::test]
async fn stopping_a_waiting_doer_cancels_its_pending_request() {
    let (agent, runs) = agent_with_no_model(WorkMode::Manual).await;
    let doer = delegate(&agent, roles::DOER).await;
    let cancel = crate::core::control::Cancel::new();

    let run = {
        let agent = Arc::clone(&agent);
        let cancel = cancel.clone();
        tokio::spawn(crate::core::control::CANCEL.scope(cancel, async move {
            let mut ui = Ui::saying(true);
            told(&agent, &mut ui, &doer, vec![execute("change", "tidy up")]).await
        }))
    };

    the_request_that_arrives(&agent).await;
    cancel.cancel();

    let said = tokio::time::timeout(std::time::Duration::from_secs(10), run)
        .await
        .expect("a stopped doer kept waiting")
        .expect("the run panicked");

    assert!(said.contains("did not allow"), "{said}");
    assert_eq!(runs.load(Ordering::SeqCst), 0);
    assert!(
        agent.outstanding().await.is_empty(),
        "the request outlived the agent that asked"
    );
}

#[tokio::test]
async fn the_pending_request_names_the_asking_agent_and_role() {
    let (agent, _) = agent_with_no_model(WorkMode::Manual).await;
    let doer = delegate(&agent, roles::DOER).await;
    let id = doer.agent_id.clone();
    let run = run_meanwhile(&agent, doer, vec![execute("change", "tidy up")]);

    let asked = the_request_that_arrives(&agent).await;

    assert_eq!(asked.asked_by, id);
    assert_eq!(asked.role.as_deref(), Some(roles::DOER));
    assert!(asked.user_only);
    assert!(asked.line().contains(&id[..8]), "{}", asked.line());
    assert!(asked.line().contains("doer"), "{}", asked.line());
    assert!(asked.how_to_answer().contains(&asked.id));

    run.abort();
}
