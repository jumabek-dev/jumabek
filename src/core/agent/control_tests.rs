use super::mode_tests::{THREE_MODELS, Ui, finished, models_that_say, task_as, told, unattended};
use super::*;
use jumabek_sdk::{MethodInfo, ModuleMetadata};
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Clone)]
struct Gate {
    started: Arc<AtomicUsize>,
    killed: Arc<AtomicUsize>,
    release: Arc<tokio::sync::Semaphore>,
}

impl Gate {
    fn new() -> Gate {
        Gate {
            started: Arc::default(),
            killed: Arc::default(),
            release: Arc::new(tokio::sync::Semaphore::new(0)),
        }
    }

    fn started(&self) -> usize {
        self.started.load(Ordering::SeqCst)
    }

    fn killed(&self) -> usize {
        self.killed.load(Ordering::SeqCst)
    }

    fn open(&self, calls: usize) {
        self.release.add_permits(calls);
    }
}

struct Slow {
    metadata: ModuleMetadata,
    gate: Gate,
}

#[async_trait::async_trait]
impl SkillModule for Slow {
    fn get_metadata(&self) -> &ModuleMetadata {
        &self.metadata
    }

    fn health_check(&self) -> bool {
        true
    }

    fn available_methods(&self) -> Vec<MethodInfo> {
        vec![MethodInfo {
            method: "wait".to_string(),
            description: "waits at a gate".to_string(),
            args_description: "nothing".to_string(),
            read_only: true,
        }]
    }

    async fn execute(&self, _method: &str, _args: &str) -> Result<SkillOutput, SkillError> {
        self.gate.started.fetch_add(1, Ordering::SeqCst);

        tokio::select! {
            permit = self.gate.release.acquire() => {
                permit.expect("the gate closed").forget();
                Ok(SkillOutput::Text("through the gate".to_string()))
            }
            _ = crate::core::control::cancelled_here() => {
                self.gate.killed.fetch_add(1, Ordering::SeqCst);
                Err(SkillError::ExecutionFailed("killed".to_string()))
            }
        }
    }
}

type Seen = Arc<std::sync::Mutex<Vec<(String, String)>>>;

struct Rig {
    agent: Arc<Agent>,
    gate: Gate,
    seen: Seen,
}

impl Rig {
    fn asked(&self, model: &str) -> Vec<String> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|(name, _)| name == model)
            .map(|(_, body)| body.clone())
            .collect()
    }

    fn requests_in_all(&self) -> usize {
        self.seen.lock().unwrap().len()
    }
}

fn temp_db() -> std::path::PathBuf {
    std::env::temp_dir().join(format!("jumabek-steer-{}.db", uuid::Uuid::new_v4()))
}

async fn agent_over(db: &std::path::Path, base_uri: &str, gate: Option<Gate>) -> Arc<Agent> {
    let text = format!(
        "[memory]\ndb_path = '{}'\n[llm]\nmodel = 'm'\nbase_uri = '{}'\nretry_max_retries = 1\n\
         [agent]\nmode = 'auto'\n{}",
        db.display(),
        base_uri,
        THREE_MODELS
    );
    let mut config: Config = toml::from_str(&text).expect("the test config did not parse");
    config.system_prompt = "You are a test.".to_string();

    let memory = Memory::open(db, "cli").await.expect("memory");
    let mut registry = SkillRegistry::new();
    if let Some(gate) = gate {
        registry.register(Box::new(Slow {
            metadata: ModuleMetadata {
                name: "slow".to_string(),
                version: "1.0.0".to_string(),
                description: "waits at a gate".to_string(),
                settings: Vec::new(),
            },
            gate,
        }) as Box<dyn SkillModule>);
    }

    config.knowledge.suggest = false;
    Agent::new(config, memory, registry, InterfaceMode::Cli).expect("agent")
}

async fn rig(scripts: Vec<(&'static str, Vec<String>)>) -> Rig {
    let (uri, seen) = models_that_say(scripts).await;
    let gate = Gate::new();
    let agent = agent_over(&temp_db(), &uri, Some(gate.clone())).await;
    agent.ensure_root().await;
    Rig { agent, gate, seen }
}

fn turn(message: &str, action: serde_json::Value) -> String {
    serde_json::json!({ "message": message, "is_done": false, "actions": [action] }).to_string()
}

fn wait_at_the_gate(message: &str) -> String {
    turn(
        message,
        serde_json::json!({
            "type": "ExecuteModule", "module": "slow", "method": "wait", "args": ""
        }),
    )
}

fn spawn_a(role: &str, task: &str) -> String {
    turn(
        "handing it on",
        serde_json::json!({ "type": "SpawnAgent", "role": role, "task": task }),
    )
}

fn only_says(message: &str) -> String {
    serde_json::json!({ "message": message, "is_done": true, "actions": [] }).to_string()
}

async fn until(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !ready() {
        assert!(
            std::time::Instant::now() < deadline,
            "gave up waiting for {what}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(15)).await;
    }
}

async fn state_of(agent: &Agent, id: &str) -> Option<AgentState> {
    agent.agents.get(id).await.map(|entry| entry.state)
}

async fn until_state(agent: &Agent, id: &str, wanted: AgentState) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while state_of(agent, id).await != Some(wanted) {
        assert!(
            std::time::Instant::now() < deadline,
            "{id} never reached {wanted}, it is {:?}",
            state_of(agent, id).await
        );
        tokio::time::sleep(std::time::Duration::from_millis(15)).await;
    }
}

async fn until_over(agent: &Agent, id: &str) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !state_of(agent, id)
        .await
        .is_some_and(|state| state.is_over())
    {
        assert!(
            std::time::Instant::now() < deadline,
            "{id} never ended, it is {:?}",
            state_of(agent, id).await
        );
        tokio::time::sleep(std::time::Duration::from_millis(15)).await;
    }
}

fn child_id_in(said: &str) -> String {
    said.lines()
        .find_map(|line| line.strip_prefix("[SUBAGENT] "))
        .and_then(|rest| rest.split_whitespace().next())
        .unwrap_or_else(|| panic!("no child was started: {said}"))
        .to_string()
}

async fn spawn_doer(rig: &Rig, errand: &str) -> (TaskObject, String) {
    let root = task_as(&rig.agent, roles::ORCHESTRATOR).await;
    let said = told(
        &rig.agent,
        &mut Ui::saying(true),
        &root,
        vec![ActionType::SpawnAgent {
            task: errand.to_string(),
            reason: String::new(),
            role: "doer".to_string(),
        }],
    )
    .await;
    (root, child_id_in(&said))
}

async fn say(rig: &Rig, root: &TaskObject, action: ActionType) -> String {
    told(&rig.agent, &mut Ui::saying(true), root, vec![action]).await
}

fn message_to(id: &str, text: &str) -> ActionType {
    ActionType::MessageAgent {
        agent_id: id.to_string(),
        text: text.to_string(),
    }
}

fn status_of(id: &str) -> ActionType {
    ActionType::AgentStatus {
        agent_id: id.to_string(),
    }
}

#[tokio::test]
async fn an_instruction_for_a_running_child_waits_for_its_next_checkpoint_instead_of_cutting_in() {
    let rig = rig(vec![(
        "medium-m",
        vec![wait_at_the_gate("starting"), finished()],
    )])
    .await;
    let (root, child) = spawn_doer(&rig, "wait for the gate").await;
    until("the child to be inside its skill call", || {
        rig.gate.started() == 1
    })
    .await;

    let said = say(&rig, &root, message_to(&child, "NEW-ORDER-77")).await;
    assert!(said.contains("[MESSAGE]"), "{said}");

    let before = rig.asked("medium-m");
    assert_eq!(before.len(), 1, "the child was asked something mid-action");
    assert!(
        !before[0].contains("NEW-ORDER-77"),
        "the instruction cut into a step that was already running"
    );

    rig.gate.open(1);
    until_over(&rig.agent, &child).await;

    let after = rig.asked("medium-m");
    assert_eq!(after.len(), 2);
    assert!(
        after[1].contains("NEW-ORDER-77"),
        "the instruction never reached the child"
    );
    assert!(after[1].contains("[INSTRUCTION from agent"), "{}", after[1]);
}

#[tokio::test]
async fn a_child_with_few_steps_to_report_hands_them_over_without_another_model_call() {
    let rig = rig(vec![("medium-m", vec![wait_at_the_gate("starting")])]).await;
    let (root, child) = spawn_doer(&rig, "wait for the gate").await;
    until("the child to be inside its skill call", || {
        rig.gate.started() == 1
    })
    .await;

    let before = rig.requests_in_all();
    let said = say(&rig, &root, status_of(&child)).await;

    assert!(said.contains("[STATUS]"), "{said}");
    assert!(
        said.contains("skill · slow.wait"),
        "no steps listed: {said}"
    );
    assert_eq!(
        rig.requests_in_all(),
        before,
        "answering a short status cost a model call"
    );

    let again = say(&rig, &root, status_of(&child)).await;
    assert!(
        again.contains("nothing new since the last report"),
        "the same steps were handed over twice: {again}"
    );
}

#[tokio::test]
async fn a_child_with_many_steps_writes_the_account_itself_with_its_own_model() {
    let rig = rig(vec![(
        "medium-m",
        vec![
            wait_at_the_gate("starting"),
            only_says("SUMMARY-FROM-THE-CHILD"),
            finished(),
        ],
    )])
    .await;
    let (root, child) = spawn_doer(&rig, "wait for the gate").await;
    until("the child to be inside its skill call", || {
        rig.gate.started() == 1
    })
    .await;

    for n in 0..40 {
        let chatter: String = (0..600).map(|i| format!("word{n}x{i} ")).collect();
        rig.agent
            .events
            .record(&child, EventKind::Result, &chatter)
            .await;
    }

    let said = say(&rig, &root, status_of(&child)).await;
    assert!(said.contains("writes a summary itself"), "{said}");
    assert_eq!(
        rig.asked("medium-m").len(),
        1,
        "the summary was written before the child reached a checkpoint"
    );

    rig.gate.open(1);

    let root_id = rig.agent.session_id.clone();
    let mut note = None;
    for _ in 0..1000 {
        note = rig
            .agent
            .mailbox
            .pending(&root_id)
            .await
            .unwrap()
            .into_iter()
            .find(|mail| mail.text.contains("SUMMARY-FROM-THE-CHILD"));
        if note.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let note = note.expect("the summary never reached the asker's mailbox");
    assert_eq!(note.from, child);

    let asked = rig.asked("medium-m");
    assert!(asked[1].contains("STATUS REPORT"), "{}", asked[1]);
    assert!(
        rig.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, body)| body.contains("STATUS REPORT"))
            .all(|(model, _)| model == "medium-m"),
        "somebody else's model wrote the child's account"
    );
}

#[tokio::test]
async fn a_paused_child_holds_at_its_checkpoint_and_carries_on_when_resumed() {
    let rig = rig(vec![(
        "medium-m",
        vec![
            wait_at_the_gate("first"),
            wait_at_the_gate("second"),
            finished(),
        ],
    )])
    .await;
    let (root, child) = spawn_doer(&rig, "two steps").await;
    until("the child to be inside its first call", || {
        rig.gate.started() == 1
    })
    .await;

    let said = say(
        &rig,
        &root,
        ActionType::PauseAgent {
            agent_id: child.clone(),
        },
    )
    .await;
    assert!(said.contains("[PAUSE]"), "{said}");

    rig.gate.open(1);
    tokio::time::sleep(std::time::Duration::from_millis(400)).await;

    assert_eq!(
        rig.gate.started(),
        1,
        "the child took another step while paused"
    );
    assert_eq!(
        rig.asked("medium-m").len(),
        1,
        "the child asked the model while paused"
    );
    assert_eq!(state_of(&rig.agent, &child).await, Some(AgentState::Paused));

    say(
        &rig,
        &root,
        ActionType::ResumeAgent {
            agent_id: child.clone(),
        },
    )
    .await;
    until("the child to take its second step", || {
        rig.gate.started() == 2
    })
    .await;

    rig.gate.open(1);
    until_state(&rig.agent, &child, AgentState::Finished).await;
}

#[tokio::test]
async fn stopping_a_child_stops_its_own_child_and_kills_the_skill_call_each_was_in() {
    let rig = rig(vec![
        (
            "medium-m",
            vec![
                spawn_a("reader", "wait too"),
                wait_at_the_gate("the child waits"),
                finished(),
            ],
        ),
        (
            "low-m",
            vec![wait_at_the_gate("the grandchild waits"), finished()],
        ),
    ])
    .await;
    let (root, child) = spawn_doer(&rig, "start a helper and wait").await;
    until("both of them to be inside a skill call", || {
        rig.gate.started() == 2
    })
    .await;

    let grandchild = rig
        .agent
        .agents
        .descendants(&child)
        .await
        .into_iter()
        .next()
        .expect("the child never started its own")
        .agent_id;

    let said = say(
        &rig,
        &root,
        ActionType::StopAgent {
            agent_id: child.clone(),
        },
    )
    .await;
    assert!(said.contains("[STOP]"), "{said}");

    until_state(&rig.agent, &child, AgentState::Stopped).await;
    until_state(&rig.agent, &grandchild, AgentState::Stopped).await;
    assert_eq!(
        rig.gate.killed(),
        2,
        "a skill call outlived the agent that was waiting on it"
    );

    let report = rig
        .agent
        .mailbox
        .pending(&rig.agent.session_id)
        .await
        .unwrap()
        .into_iter()
        .find(|mail| mail.from == child)
        .expect("the parent was never told its child was stopped");
    assert!(report.text.contains("was stopped"), "{}", report.text);
}

#[tokio::test]
async fn interrupting_the_root_stops_what_it_started_but_leaves_a_job_running() {
    let rig = rig(vec![("medium-m", vec![wait_at_the_gate("waiting")])]).await;
    let (_root, child) = spawn_doer(&rig, "wait for the gate").await;
    until("the child to be inside its skill call", || {
        rig.gate.started() == 1
    })
    .await;

    let job = rig
        .agent
        .agents
        .register(
            AgentEntry::new("job:9", "a nightly job")
                .of_kind(AgentKind::Job)
                .under(Some(rig.agent.session_id.clone()), 0),
        )
        .await;

    rig.agent.interrupt().await;

    until_state(&rig.agent, &child, AgentState::Stopped).await;
    assert_eq!(rig.gate.killed(), 1, "the skill call was left running");
    assert!(
        !job.cancel.is_cancelled(),
        "interrupting a turn stopped a job that is not part of it"
    );
    assert_eq!(
        state_of(&rig.agent, &rig.agent.session_id).await,
        Some(AgentState::Waiting)
    );
}

#[tokio::test]
async fn a_message_to_an_agent_that_has_ended_is_reported_back_as_undeliverable() {
    let rig = rig(vec![]).await;
    let root = task_as(&rig.agent, roles::ORCHESTRATOR).await;

    let mut child = rig.agent.new_child_task(&root, "x", "doer", None).await;
    child.agent_id = "gone-child".to_string();
    rig.agent
        .register_task(&child, Some(root.agent_id.clone()), AgentState::Running)
        .await;
    rig.agent
        .agents
        .finished("gone-child", AgentState::Finished)
        .await;

    let said = say(&rig, &root, message_to("gone-child", "one more thing")).await;

    assert!(said.contains("UNDELIVERABLE"), "{said}");
    assert_eq!(
        rig.agent.mailbox.pending("gone-child").await.unwrap().len(),
        0,
        "mail was left for an agent that will never read it"
    );
}

#[tokio::test]
async fn a_parent_is_never_given_somebody_elses_child_to_steer() {
    let rig = rig(vec![]).await;
    let root = task_as(&rig.agent, roles::ORCHESTRATOR).await;
    rig.agent
        .agents
        .register(AgentEntry::new("stranger", "not mine").of_kind(AgentKind::Sub))
        .await;

    let said = say(&rig, &root, message_to("stranger", "hello")).await;

    assert!(said.contains("not one of yours"), "{said}");
}

#[tokio::test]
async fn thirty_reports_waiting_for_a_parent_are_all_read_on_its_next_turn() {
    let rig = rig(vec![]).await;
    let mut root = rig.agent.new_task("t", "x".to_string()).await;

    for n in 0..30 {
        rig.agent
            .deliver(NewMail::new(
                root.agent_id.clone(),
                format!("child-{n}"),
                MailKind::ChildReport,
                format!("report number {n}"),
            ))
            .await
            .expect("a report was refused");
    }

    rig.agent.intake(&mut root).await;

    let read = root.system_response.expect("nothing was read");
    for n in 0..30 {
        assert!(
            read.contains(&format!("[SUBAGENT] report number {n}")),
            "report {n} was dropped"
        );
    }
}

#[tokio::test]
async fn a_note_left_for_a_job_starts_every_run_of_it_from_then_on() {
    let rig = rig(vec![("medium-m", vec![finished()])]).await;
    let root = task_as(&rig.agent, roles::ORCHESTRATOR).await;

    let job = rig
        .agent
        .jobs()
        .add(NewJob {
            name: "headlines".to_string(),
            task: "Fetch the headlines".to_string(),
            schedule: Schedule::parse("every 1h").expect("a schedule"),
            grant: unattended(),
        })
        .await
        .expect("the job was not stored");

    let said = say(
        &rig,
        &root,
        ActionType::AttachContext {
            target: format!("job:{job}"),
            text: "USE-THE-NEW-FEED".to_string(),
        },
    )
    .await;
    assert!(said.contains("[CONTEXT]"), "{said}");

    for _ in 0..2 {
        rig.agent
            .run_job(
                &mut Ui::saying(false),
                "Fetch the headlines".to_string(),
                unattended(),
                job,
            )
            .await
            .expect("the run failed");
    }

    let asked = rig.asked("medium-m");
    assert_eq!(asked.len(), 2);
    for (run, body) in asked.iter().enumerate() {
        assert!(
            body.contains("USE-THE-NEW-FEED"),
            "run {run} did not start with the note"
        );
    }
}

#[tokio::test]
async fn a_note_for_a_job_that_does_not_exist_is_refused_rather_than_kept() {
    let rig = rig(vec![]).await;
    let root = task_as(&rig.agent, roles::ORCHESTRATOR).await;

    let said = say(
        &rig,
        &root,
        ActionType::AttachContext {
            target: "job:404".to_string(),
            text: "anything".to_string(),
        },
    )
    .await;

    assert!(said.contains("there is no job 404"), "{said}");
    assert!(
        rig.agent
            .mailbox
            .notes_for("job:404")
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn a_note_for_an_inbox_thread_is_kept_for_that_thread_alone() {
    let rig = rig(vec![("medium-m", vec![finished()])]).await;
    let root = task_as(&rig.agent, roles::ORCHESTRATOR).await;

    say(
        &rig,
        &root,
        ActionType::AttachContext {
            target: "inbox:telegram:asiya".to_string(),
            text: "SHE-PREFERS-RUSSIAN".to_string(),
        },
    )
    .await;

    let hers = Origin {
        source: "telegram".to_string(),
        who: "asiya".to_string(),
    };
    let his = Origin {
        source: "telegram".to_string(),
        who: "bolat".to_string(),
    };

    rig.agent
        .run_detached("hello".to_string(), unattended(), hers)
        .await
        .expect("her run failed");
    rig.agent
        .run_detached("hello".to_string(), unattended(), his)
        .await
        .expect("his run failed");

    let asked = rig.asked("medium-m");
    assert_eq!(asked.len(), 2);
    assert!(asked[0].contains("SHE-PREFERS-RUSSIAN"));
    assert!(
        !asked[1].contains("SHE-PREFERS-RUSSIAN"),
        "somebody else's thread was given her note"
    );
}

#[tokio::test]
async fn an_urgent_note_is_read_before_everything_else_that_is_waiting() {
    let rig = rig(vec![]).await;
    let root_task = rig.agent.new_task("t", "x".to_string()).await;
    let root = root_task.agent_id.clone();

    let child = rig
        .agent
        .new_child_task(&root_task, "x", "doer", None)
        .await;
    rig.agent
        .register_task(&child, Some(root.clone()), AgentState::Running)
        .await;

    rig.agent
        .deliver(NewMail::new(
            root.clone(),
            child.agent_id.clone(),
            MailKind::Notify,
            "NORMAL-NOTE",
        ))
        .await
        .unwrap();
    rig.agent
        .deliver(NewMail::new(
            root.clone(),
            "somebody",
            MailKind::ChildReport,
            "A-REPORT",
        ))
        .await
        .unwrap();

    let said = told(
        &rig.agent,
        &mut Ui::saying(true),
        &child,
        vec![ActionType::NotifyParent {
            priority: "urgent".to_string(),
            text: "URGENT-NOTE".to_string(),
        }],
    )
    .await;
    assert!(said.contains("[NOTIFY]"), "{said}");

    let mut parent = root_task;
    rig.agent.intake(&mut parent).await;
    let read = parent.system_response.expect("nothing was read");

    let at = |needle: &str| {
        read.find(needle)
            .unwrap_or_else(|| panic!("{needle} missing: {read}"))
    };
    assert!(at("URGENT-NOTE") < at("NORMAL-NOTE"), "{read}");
    assert!(at("URGENT-NOTE") < at("A-REPORT"), "{read}");
    assert!(read.contains("[URGENT from agent"), "{read}");
}

#[tokio::test]
async fn a_job_can_tell_the_root_something_without_ending() {
    let rig = rig(vec![]).await;
    let root_task = rig.agent.new_task("t", "x".to_string()).await;

    let mut job = task_as(&rig.agent, roles::DOER).await;
    job.agent_id = "job:5".to_string();
    rig.agent
        .register_task(&job, None, AgentState::Running)
        .await;

    let said = told(
        &rig.agent,
        &mut Ui::saying(true),
        &job,
        vec![ActionType::NotifyParent {
            priority: "normal".to_string(),
            text: "HALFWAY-THERE".to_string(),
        }],
    )
    .await;
    assert!(said.contains("[NOTIFY]"), "{said}");

    let waiting = rig
        .agent
        .mailbox
        .pending(&root_task.agent_id)
        .await
        .unwrap();
    assert_eq!(waiting.len(), 1);
    assert!(waiting[0].text.contains("HALFWAY-THERE"));
}

#[tokio::test]
async fn the_root_has_nobody_to_notify() {
    let rig = rig(vec![]).await;
    let root = task_as(&rig.agent, roles::DOER).await;

    let said = told(
        &rig.agent,
        &mut Ui::saying(true),
        &root,
        vec![ActionType::NotifyParent {
            priority: "normal".to_string(),
            text: "hello?".to_string(),
        }],
    )
    .await;

    assert!(said.contains("[NOTIFY ERROR]"), "{said}");
}

#[tokio::test]
async fn what_a_child_thought_never_reaches_its_parents_next_request() {
    let rig = rig(vec![
        (
            "medium-m",
            vec![wait_at_the_gate("SECRET-CHILD-THOUGHT"), finished()],
        ),
        ("high-m", vec![finished()]),
    ])
    .await;
    let (_root, child) = spawn_doer(&rig, "think hard").await;
    until("the child to be inside its skill call", || {
        rig.gate.started() == 1
    })
    .await;

    let child_task = rig
        .agent
        .agents
        .get(&child)
        .await
        .expect("the child is on record")
        .task_id;
    let kept = rig.agent.memory().task_messages(&child_task).await.unwrap();
    assert!(
        kept.iter()
            .any(|m| m.content.contains("SECRET-CHILD-THOUGHT")),
        "the child's reasoning was never stored, so this test proves nothing"
    );

    let task = rig.agent.new_task("the-turn", "hello".to_string()).await;
    rig.agent
        .run(&mut Ui::saying(false), task)
        .await
        .expect("the parent's turn failed");

    let parents = rig.asked("high-m");
    assert!(!parents.is_empty(), "the parent never asked the model");
    for body in parents {
        assert!(
            !body.contains("SECRET-CHILD-THOUGHT"),
            "the child's reasoning leaked into the parent's request"
        );
    }

    rig.gate.open(1);
}

#[tokio::test]
async fn a_child_that_was_running_when_the_program_stopped_picks_up_again_under_the_same_id() {
    let (uri, seen) = models_that_say(vec![("medium-m", vec![finished()])]).await;
    let db = temp_db();

    let (child_id, old_root) = {
        let before = agent_over(&db, &uri, None).await;
        let root = before.new_task("t", "x".to_string()).await;
        let child = before
            .new_child_task(&root, "tidy the notes", "doer", None)
            .await;
        before
            .register_task(&child, Some(before.session_id.clone()), AgentState::Running)
            .await;
        (child.agent_id.clone(), before.session_id.clone())
    };

    let after = agent_over(&db, &uri, None).await;
    assert_ne!(after.session_id, old_root, "the restart kept the old root");
    assert_eq!(after.resume_agents().await, 1);

    until_state(&after, &child_id, AgentState::Finished).await;

    let entry = after
        .agents
        .get(&child_id)
        .await
        .expect("the child is gone");
    assert_eq!(
        entry.parent_id.as_deref(),
        Some(after.session_id.as_str()),
        "the child still reports to a root that no longer exists"
    );

    let waiting = after.mailbox.pending(&after.session_id).await.unwrap();
    assert!(
        waiting
            .iter()
            .any(|mail| mail.kind == MailKind::ChildReport && mail.text.contains("tidy the notes")),
        "the new root was never told how it ended: {waiting:?}"
    );

    let bodies: Vec<String> = seen
        .lock()
        .unwrap()
        .iter()
        .map(|(_, b)| b.clone())
        .collect();
    assert!(
        bodies.iter().any(|body| body.contains("[RESUMED]")),
        "the resumed child was not told it had been restarted"
    );
}

#[tokio::test]
async fn a_paused_child_is_still_paused_after_a_restart() {
    let (uri, _) = models_that_say(vec![("medium-m", vec![finished()])]).await;
    let db = temp_db();

    let child_id = {
        let before = agent_over(&db, &uri, None).await;
        let root = before.new_task("t", "x".to_string()).await;
        let child = before.new_child_task(&root, "wait", "doer", None).await;
        before
            .register_task(&child, Some(before.session_id.clone()), AgentState::Running)
            .await;
        before.agents.hold(&child.agent_id, true).await;
        child.agent_id.clone()
    };

    let after = agent_over(&db, &uri, None).await;
    assert_eq!(after.resume_agents().await, 1);

    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(
        state_of(&after, &child_id).await,
        Some(AgentState::Paused),
        "a held agent ran on after a restart"
    );

    after.resume_agent(&child_id).await.expect("resume");
    until_state(&after, &child_id, AgentState::Finished).await;
}

#[tokio::test]
async fn a_watcher_gets_a_childs_past_and_then_what_it_does_next() {
    let rig = rig(vec![(
        "medium-m",
        vec![wait_at_the_gate("working"), finished()],
    )])
    .await;
    let (_root, child) = spawn_doer(&rig, "wait for the gate").await;
    until("the child to be inside its skill call", || {
        rig.gate.started() == 1
    })
    .await;

    let mut watching = rig.agent.subscribe(&child).await.expect("subscribe");
    assert!(
        watching
            .history
            .iter()
            .any(|event| event.kind == EventKind::Status && event.text.starts_with("started")),
        "the past was not replayed: {:?}",
        watching.history
    );
    assert!(
        watching
            .history
            .iter()
            .any(|event| event.text.contains("skill · slow.wait")),
        "the step it is on was not shown"
    );

    rig.gate.open(1);

    let mut live = Vec::new();
    let heard = tokio::time::timeout(std::time::Duration::from_secs(20), async {
        while let Some(event) = watching.next().await {
            live.push(event.text.clone());
            if event.text == "finished" {
                return;
            }
        }
    })
    .await;
    assert!(heard.is_ok(), "never heard it finish; heard {live:?}");
    assert!(
        live.iter().any(|text| text.contains("through the gate")),
        "the result of the step was not announced: {live:?}"
    );
}

#[tokio::test]
async fn the_user_can_write_to_a_running_agent_and_it_reads_it_as_the_users() {
    let rig = rig(vec![(
        "medium-m",
        vec![wait_at_the_gate("starting"), finished()],
    )])
    .await;
    let (_root, child) = spawn_doer(&rig, "wait for the gate").await;
    until("the child to be inside its skill call", || {
        rig.gate.started() == 1
    })
    .await;

    let short = child.chars().take(8).collect::<String>();
    rig.agent
        .send_as_user(&short, "FROM-THE-KEYBOARD")
        .await
        .expect("the message was refused");

    rig.gate.open(1);
    until_over(&rig.agent, &child).await;

    let asked = rig.asked("medium-m");
    assert!(
        asked[1].contains("[INSTRUCTION from the user] FROM-THE-KEYBOARD"),
        "{}",
        asked[1]
    );
}

#[tokio::test]
async fn the_tree_lists_each_agent_under_the_one_that_started_it() {
    let rig = rig(vec![
        (
            "medium-m",
            vec![spawn_a("reader", "wait too"), wait_at_the_gate("waits")],
        ),
        ("low-m", vec![wait_at_the_gate("waits")]),
    ])
    .await;
    let (_root, child) = spawn_doer(&rig, "start a helper").await;
    until("both to be inside a skill call", || rig.gate.started() == 2).await;

    let tree = rig.agent.agent_tree().await;
    let at = |id: &str| tree.iter().position(|entry| entry.agent_id == id);

    let root = at(&rig.agent.session_id).expect("the root is missing");
    let kid = at(&child).expect("the child is missing");
    let grandkid = tree
        .iter()
        .position(|entry| entry.parent_id.as_deref() == Some(child.as_str()))
        .expect("the grandchild is missing");

    assert!(root < kid && kid < grandkid, "{tree:?}");
}

fn inbox_run(
    agent: &Agent,
    who: &str,
    grant: Grant,
) -> impl std::future::Future<Output = TaskObject> {
    let who = who.to_string();
    async move {
        let mut run = agent.new_task("run", "answer her".to_string()).await;
        run.agent_id = format!("inbox:telegram:{who}:{}", uuid::Uuid::new_v4());
        run.role = Some(roles::DOER.to_string());
        run.grant = Some(grant);
        run
    }
}

fn urgent(text: &str) -> ActionType {
    ActionType::NotifyParent {
        priority: "urgent".to_string(),
        text: text.to_string(),
    }
}

#[tokio::test]
async fn an_urgent_note_from_an_inbox_run_never_lets_the_root_act_outside_that_runs_grant() {
    let rig = rig(vec![("high-m", vec![finished()])]).await;
    rig.agent
        .answer_urgent_notes(Arc::new(crate::core::scheduler::PlainNotifier));

    let run = inbox_run(
        &rig.agent,
        "asiya",
        Grant {
            skills: vec!["telegram".to_string()],
            new_skills: false,
        },
    )
    .await;
    rig.agent
        .register_task(&run, None, AgentState::Running)
        .await;

    let said = told(
        &rig.agent,
        &mut Ui::saying(true),
        &run,
        vec![urgent("do it now")],
    )
    .await;
    assert!(said.contains("[NOTIFY]"), "{said}");

    tokio::time::sleep(std::time::Duration::from_millis(600)).await;

    assert!(
        rig.asked("high-m").is_empty(),
        "the idle root started a turn, with no grant, because a confined run asked"
    );
    assert_eq!(
        rig.agent
            .mailbox
            .pending(&rig.agent.session_id)
            .await
            .unwrap()
            .len(),
        1,
        "the note was not left for the user's next turn"
    );
}

#[tokio::test]
async fn an_urgent_note_from_a_sub_agent_wakes_an_idle_root() {
    let rig = rig(vec![("high-m", vec![finished()])]).await;
    rig.agent
        .answer_urgent_notes(Arc::new(crate::core::scheduler::PlainNotifier));

    let root = task_as(&rig.agent, roles::ORCHESTRATOR).await;
    let child = rig.agent.new_child_task(&root, "x", "doer", None).await;
    rig.agent
        .register_task(&child, Some(root.agent_id.clone()), AgentState::Running)
        .await;

    told(
        &rig.agent,
        &mut Ui::saying(true),
        &child,
        vec![urgent("the disk is full")],
    )
    .await;

    until("the root to take a turn", || {
        !rig.asked("high-m").is_empty()
    })
    .await;
    assert!(rig.asked("high-m")[0].contains("the disk is full"));
}

#[tokio::test]
async fn two_root_turns_never_run_at_once() {
    let rig = rig(vec![(
        "high-m",
        vec![wait_at_the_gate("first"), finished(), finished()],
    )])
    .await;

    let mut turns = Vec::new();
    for words in ["one", "two"] {
        let agent = Arc::clone(&rig.agent);
        turns.push(tokio::spawn(async move {
            agent.handle(&mut Ui::saying(true), words.to_string()).await
        }));
    }

    until("a turn to be inside the skill call", || {
        rig.gate.started() == 1
    })
    .await;
    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
    assert_eq!(
        rig.asked("high-m").len(),
        1,
        "a second root turn began while the first was still going"
    );

    rig.gate.open(1);
    for turn in turns {
        turn.await.unwrap().expect("a turn failed");
    }
    assert_eq!(rig.asked("high-m").len(), 3);
}

#[tokio::test]
async fn two_concurrent_conversations_from_one_source_never_see_each_others_mail_or_notes() {
    let rig = rig(vec![(
        "medium-m",
        vec![
            wait_at_the_gate("waiting"),
            wait_at_the_gate("waiting"),
            wait_at_the_gate("again"),
            wait_at_the_gate("again"),
            finished(),
        ],
    )])
    .await;

    let mut runs = Vec::new();
    for who in ["asiya", "bolat"] {
        let agent = Arc::clone(&rig.agent);
        runs.push(tokio::spawn(async move {
            agent
                .run_detached(
                    "hello".to_string(),
                    unattended(),
                    Origin {
                        source: "telegram".to_string(),
                        who: who.to_string(),
                    },
                )
                .await
        }));
    }
    until("both to be inside the skill call", || {
        rig.gate.started() == 2
    })
    .await;

    let going: Vec<String> = rig
        .agent
        .agents
        .all()
        .await
        .into_iter()
        .filter(|entry| entry.kind == AgentKind::Inbox && !entry.state.is_over())
        .map(|entry| entry.agent_id)
        .collect();
    assert_eq!(going.len(), 2, "one run replaced the other: {going:?}");

    let root = task_as(&rig.agent, roles::ORCHESTRATOR).await;
    say(
        &rig,
        &root,
        ActionType::AttachContext {
            target: "inbox:telegram:asiya".to_string(),
            text: "ONLY-FOR-ASIYA".to_string(),
        },
    )
    .await;

    let hers = going
        .iter()
        .find(|id| id.starts_with("inbox:telegram:asiya:"))
        .expect("her run is not on record");
    let his = going
        .iter()
        .find(|id| id.starts_with("inbox:telegram:bolat:"))
        .expect("his run is not on record");
    assert_eq!(rig.agent.mailbox.pending(hers).await.unwrap().len(), 1);
    assert!(
        rig.agent.mailbox.pending(his).await.unwrap().is_empty(),
        "his run was handed her note"
    );

    rig.gate.open(2);
    until("both to take a second step", || rig.gate.started() == 4).await;
    rig.gate.open(2);
    for run in runs {
        run.await.unwrap().expect("a run failed");
    }

    let bodies = rig.asked("medium-m");
    assert!(
        bodies
            .iter()
            .any(|b| b.contains("asiya") && b.contains("ONLY-FOR-ASIYA"))
    );
    assert!(
        bodies
            .iter()
            .filter(|b| b.contains("bolat"))
            .all(|b| !b.contains("ONLY-FOR-ASIYA")),
        "his conversation read her note"
    );
}

#[tokio::test]
async fn an_agent_that_cannot_be_resumed_is_marked_failed_and_not_tried_again() {
    let db = temp_db();
    {
        let before = agent_over(&db, "http://127.0.0.1:1", None).await;
        before
            .agents
            .register(
                AgentEntry::new("lost", "nothing was kept of it")
                    .of_kind(AgentKind::Sub)
                    .under(Some(before.session_id.clone()), 1),
            )
            .await;
    }

    let after = agent_over(&db, "http://127.0.0.1:1", None).await;
    assert_eq!(after.resume_agents().await, 0);
    assert_eq!(state_of(&after, "lost").await, Some(AgentState::Failed));

    let third = agent_over(&db, "http://127.0.0.1:1", None).await;
    assert!(
        third.agents.left_running().await.is_empty(),
        "it is still marked as running and would be tried again"
    );
}

#[tokio::test]
async fn stopping_an_agent_that_is_only_on_record_marks_it_stopped_for_good() {
    let db = temp_db();
    {
        let before = agent_over(&db, "http://127.0.0.1:1", None).await;
        before
            .agents
            .register(AgentEntry::new("ghost", "x").of_kind(AgentKind::Sub))
            .await;
    }

    let after = agent_over(&db, "http://127.0.0.1:1", None).await;
    assert_eq!(after.stop_agent("ghost").await, Ok(1));
    assert_eq!(state_of(&after, "ghost").await, Some(AgentState::Stopped));
    assert!(after.agents.left_running().await.is_empty());
}

#[tokio::test]
async fn history_older_than_the_limit_is_pruned_and_the_recent_is_kept() {
    let db = temp_db();
    let agent = agent_over(&db, "http://127.0.0.1:1", None).await;

    for id in ["old", "recent"] {
        agent
            .agents
            .register(AgentEntry::new(id, "x").of_kind(AgentKind::Sub))
            .await;
        agent.agents.finished(id, AgentState::Finished).await;
        agent.note(id, EventKind::Action, "did something").await;
        agent
            .mailbox
            .post(NewMail::new(id, "x", MailKind::Notify, "hello"))
            .await
            .unwrap();
        agent.mailbox.take(id).await.unwrap();
    }
    agent
        .mailbox
        .post(NewMail::new("old", "x", MailKind::Notify, "never read"))
        .await
        .unwrap();

    let long_ago = (chrono::Utc::now() - chrono::Duration::days(90)).to_rfc3339();
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute(
        "UPDATE agents SET ended_at = ?1 WHERE agent_id = 'old'",
        [&long_ago],
    )
    .unwrap();
    conn.execute(
        "UPDATE agent_events SET created_at = ?1 WHERE agent_id = 'old'",
        [&long_ago],
    )
    .unwrap();
    conn.execute(
        "UPDATE agent_mail SET delivered_at = ?1 WHERE to_agent = 'old' AND delivered_at IS NOT NULL",
        [&long_ago],
    )
    .unwrap();

    assert!(agent.prune_history().await > 0);

    let agent = agent_over(&db, "http://127.0.0.1:1", None).await;
    assert!(
        agent.agents.get("old").await.is_none(),
        "an old agent survived"
    );
    assert!(agent.events.history("old").await.unwrap().is_empty());
    assert!(agent.agents.get("recent").await.is_some());
    assert!(!agent.events.history("recent").await.unwrap().is_empty());
    assert_eq!(
        agent.mailbox.pending("old").await.unwrap().len(),
        1,
        "mail nobody had read was thrown away"
    );
}

#[tokio::test]
async fn the_tree_leaves_out_agents_that_ended_long_ago_but_they_can_still_be_looked_up() {
    let db = temp_db();
    let agent = agent_over(&db, "http://127.0.0.1:1", None).await;
    agent
        .agents
        .register(AgentEntry::new("ancient", "x").of_kind(AgentKind::Sub))
        .await;
    agent.agents.finished("ancient", AgentState::Finished).await;

    let long_ago = (chrono::Utc::now() - chrono::Duration::days(20)).to_rfc3339();
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute("UPDATE agents SET ended_at = ?1", [&long_ago])
        .unwrap();

    assert!(
        agent
            .agent_tree()
            .await
            .iter()
            .all(|entry| entry.agent_id != "ancient"),
        "an agent from weeks ago is still in the tree"
    );
    assert!(agent.agents.get("ancient").await.is_some());
}

#[tokio::test]
async fn notes_left_for_a_job_can_be_taken_back() {
    let rig = rig(vec![("medium-m", vec![finished()])]).await;
    let root = task_as(&rig.agent, roles::ORCHESTRATOR).await;
    let job = rig
        .agent
        .jobs()
        .add(NewJob {
            name: "headlines".to_string(),
            task: "Fetch".to_string(),
            schedule: Schedule::parse("every 1h").unwrap(),
            grant: unattended(),
        })
        .await
        .unwrap();

    say(
        &rig,
        &root,
        ActionType::AttachContext {
            target: format!("job:{job}"),
            text: "STALE-ADVICE".to_string(),
        },
    )
    .await;
    let said = say(
        &rig,
        &root,
        ActionType::ManageJobs {
            operation: "clear_notes".to_string(),
            id: job,
        },
    )
    .await;
    assert!(said.contains("1 note(s) taken back"), "{said}");

    rig.agent
        .run_job(
            &mut Ui::saying(false),
            "Fetch".to_string(),
            unattended(),
            job,
        )
        .await
        .unwrap();
    assert!(!rig.asked("medium-m")[0].contains("STALE-ADVICE"));
}

#[tokio::test]
async fn a_watcher_of_all_agents_sees_events_from_a_child_and_a_job() {
    let rig = rig(vec![(
        "medium-m",
        vec![wait_at_the_gate("working"), finished()],
    )])
    .await;
    let (_root, child) = spawn_doer(&rig, "wait for the gate").await;
    until("the child to be inside its skill call", || {
        rig.gate.started() == 1
    })
    .await;

    let mut everybody = rig.agent.subscribe_all(100).await.expect("subscribe");
    assert!(
        everybody
            .history
            .iter()
            .any(|seen| seen.event.agent_id == child && seen.role.as_deref() == Some("doer")),
        "the recent past of the child was not included: {:?}",
        everybody.history
    );

    let mut job = rig.agent.new_task("job-run", "do it".to_string()).await;
    job.agent_id = "job:5:abc".to_string();
    job.role = Some(roles::DOER.to_string());
    rig.agent
        .register_task(&job, None, AgentState::Running)
        .await;
    rig.agent
        .note(&job.agent_id, EventKind::Action, "reading the feed")
        .await;
    rig.gate.open(1);

    let mut kinds = std::collections::HashSet::new();
    let heard = tokio::time::timeout(std::time::Duration::from_secs(20), async {
        while let Some(seen) = everybody.next().await {
            if seen.event.agent_id == job.agent_id || seen.event.agent_id == child {
                kinds.insert(seen.kind);
            }
            if kinds.contains(&AgentKind::Job) && kinds.contains(&AgentKind::Sub) {
                return;
            }
        }
    })
    .await;
    assert!(heard.is_ok(), "only heard from {kinds:?}");
}

#[tokio::test]
async fn a_confined_sub_reparented_to_the_root_after_restart_cannot_wake_it() {
    let rig = rig(vec![("high-m", vec![finished()])]).await;
    rig.agent
        .answer_urgent_notes(Arc::new(crate::core::scheduler::PlainNotifier));

    let root = task_as(&rig.agent, roles::ORCHESTRATOR).await;
    let mut child = rig.agent.new_child_task(&root, "x", "doer", None).await;
    child.grant = Some(Grant {
        skills: vec!["telegram".to_string()],
        new_skills: false,
    });
    rig.agent
        .register_task(&child, Some(root.agent_id.clone()), AgentState::Running)
        .await;

    told(
        &rig.agent,
        &mut Ui::saying(true),
        &child,
        vec![urgent("do it now")],
    )
    .await;
    tokio::time::sleep(std::time::Duration::from_millis(600)).await;

    assert!(
        rig.asked("high-m").is_empty(),
        "a sub that carries a grant woke a root that has none"
    );
    assert_eq!(
        rig.agent
            .mailbox
            .pending(&rig.agent.session_id)
            .await
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn an_auto_turn_is_skipped_while_mail_from_a_confined_sender_is_pending() {
    let rig = rig(vec![("high-m", vec![finished()])]).await;
    rig.agent
        .answer_urgent_notes(Arc::new(crate::core::scheduler::PlainNotifier));

    let run = inbox_run(
        &rig.agent,
        "asiya",
        Grant {
            skills: vec!["telegram".to_string()],
            new_skills: false,
        },
    )
    .await;
    rig.agent
        .register_task(&run, None, AgentState::Running)
        .await;
    told(
        &rig.agent,
        &mut Ui::saying(true),
        &run,
        vec![ActionType::NotifyParent {
            priority: "normal".to_string(),
            text: "from the confined run".to_string(),
        }],
    )
    .await;

    let root = task_as(&rig.agent, roles::ORCHESTRATOR).await;
    let child = rig.agent.new_child_task(&root, "x", "doer", None).await;
    rig.agent
        .register_task(&child, Some(root.agent_id.clone()), AgentState::Running)
        .await;
    told(
        &rig.agent,
        &mut Ui::saying(true),
        &child,
        vec![urgent("the disk is full")],
    )
    .await;
    tokio::time::sleep(std::time::Duration::from_millis(600)).await;

    assert!(
        rig.asked("high-m").is_empty(),
        "the root took an unattended turn with confined mail waiting"
    );
}

#[tokio::test]
async fn attaching_context_to_a_single_inbox_run_reaches_that_run() {
    let rig = rig(vec![("high-m", vec![finished()])]).await;
    let run = inbox_run(
        &rig.agent,
        "asiya",
        Grant {
            skills: vec!["telegram".to_string()],
            new_skills: false,
        },
    )
    .await;
    rig.agent
        .register_task(&run, None, AgentState::Running)
        .await;

    let root = task_as(&rig.agent, roles::ORCHESTRATOR).await;
    let said = say(
        &rig,
        &root,
        ActionType::AttachContext {
            target: run.agent_id.clone(),
            text: "JUST-FOR-THIS-RUN".to_string(),
        },
    )
    .await;

    assert!(said.contains("sent to"), "{said}");
    assert_eq!(
        rig.agent
            .mailbox
            .pending(&run.agent_id)
            .await
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn a_pending_permission_request_from_a_job_blocks_the_unattended_root_turn() {
    let rig = rig(vec![("high-m", vec![finished()])]).await;
    rig.agent
        .answer_urgent_notes(Arc::new(crate::core::scheduler::PlainNotifier));

    let run = inbox_run(
        &rig.agent,
        "asiya",
        Grant {
            skills: vec!["telegram".to_string()],
            new_skills: false,
        },
    )
    .await;
    rig.agent
        .register_task(&run, None, AgentState::Running)
        .await;

    let asking = {
        let agent = Arc::clone(&rig.agent);
        let run = run.clone();
        tokio::spawn(async move {
            agent
                .ask_upward(
                    &run,
                    crate::core::asking::Ask::Permission {
                        action: "rm".to_string(),
                        description: "remove it".to_string(),
                        risk_level: "high".to_string(),
                    },
                )
                .await
        })
    };
    until("the request to reach the root", || {
        futures::executor::block_on(rig.agent.mailbox.pending(&rig.agent.session_id))
            .map(|mail| !mail.is_empty())
            .unwrap_or(false)
    })
    .await;
    let waiting = rig
        .agent
        .mailbox
        .pending(&rig.agent.session_id)
        .await
        .unwrap();
    assert!(waiting.iter().all(|mail| mail.confined), "{waiting:?}");

    let root = task_as(&rig.agent, roles::ORCHESTRATOR).await;
    let child = rig.agent.new_child_task(&root, "x", "doer", None).await;
    rig.agent
        .register_task(&child, Some(root.agent_id.clone()), AgentState::Running)
        .await;
    told(
        &rig.agent,
        &mut Ui::saying(true),
        &child,
        vec![urgent("the disk is full")],
    )
    .await;
    tokio::time::sleep(std::time::Duration::from_millis(600)).await;

    assert!(
        rig.asked("high-m").is_empty(),
        "an unattended root turn was started with a confined agent's request waiting"
    );
    asking.abort();
}

#[tokio::test]
async fn decide_is_refused_in_a_turn_nobody_is_watching() {
    let rig = rig(vec![("high-m", vec![finished()])]).await;
    let root = task_as(&rig.agent, roles::ORCHESTRATOR).await;

    let said = super::control::UNATTENDED
        .scope(
            true,
            say(
                &rig,
                &root,
                ActionType::Decide {
                    id: "abc".to_string(),
                    allow: true,
                    answer: String::new(),
                    why: String::new(),
                },
            ),
        )
        .await;

    assert!(said.contains("[DECIDE REFUSED]"), "{said}");
}

async fn add_agent(rig: &Rig, parent: &TaskObject) -> TaskObject {
    let gid = rig.agent.group_of(&parent.agent_id).await;
    let child = rig.agent.new_child_task(parent, "x", "doer", gid).await;
    rig.agent
        .register_task(&child, Some(parent.agent_id.clone()), AgentState::Running)
        .await;
    child
}

async fn root_and_one_doer(rig: &Rig) -> (TaskObject, TaskObject) {
    let mut root = task_as(&rig.agent, roles::ORCHESTRATOR).await;
    let gid = rig.agent.group_for(&root).await.expect("a group");
    root.group = rig.agent.group_view(&gid).await;
    let doer = add_agent(rig, &root).await;
    (root, doer)
}

fn question_id_in(said: &str) -> String {
    said.split("question ")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .unwrap_or_else(|| panic!("no question id in: {said}"))
        .to_string()
}

fn ask(to: &str, wait_sec: u64) -> ActionType {
    ActionType::AskAgent {
        to: to.to_string(),
        message: "which folder?".to_string(),
        wait_sec,
    }
}

fn answer(id: &str, text: &str) -> ActionType {
    ActionType::AnswerAgent {
        question_id: id.to_string(),
        text: text.to_string(),
    }
}

async fn mail_texts(rig: &Rig, agent_id: &str) -> Vec<String> {
    rig.agent
        .mailbox
        .pending(agent_id)
        .await
        .unwrap()
        .into_iter()
        .map(|mail| mail.text)
        .collect()
}

#[tokio::test]
async fn an_answer_to_a_question_reaches_the_asker_without_polling() {
    let rig = rig(vec![("high-m", vec![finished()])]).await;
    let (root, doer) = root_and_one_doer(&rig).await;

    let asked = say(&rig, &root, ask(&doer.agent_id, 0)).await;
    let id = question_id_in(&asked);
    say(&rig, &doer, answer(&id, "the one in Documents")).await;

    let mail = mail_texts(&rig, &root.agent_id).await;
    assert!(
        mail.iter()
            .any(|m| m.contains("[ANSWER to question") && m.contains("the one in Documents")),
        "{mail:?}"
    );
}

#[tokio::test]
async fn a_question_to_an_agent_that_finishes_without_answering_is_reported_undeliverable() {
    let rig = rig(vec![(
        "medium-m",
        vec![wait_at_the_gate("starting"), finished()],
    )])
    .await;
    let (mut root, doer_id) = spawn_doer(&rig, "work").await;
    let gid = rig.agent.group_of(&root.agent_id).await.expect("group");
    root.group = rig.agent.group_view(&gid).await;
    until("the doer to start", || rig.gate.started() == 1).await;

    let asked = say(&rig, &root, ask(&doer_id, 0)).await;
    assert!(asked.contains("[ASK]"), "{asked}");
    rig.gate.open(1);
    until_over(&rig.agent, &doer_id).await;

    until("the asker to be told", || {
        futures::executor::block_on(mail_texts(&rig, &root.agent_id))
            .iter()
            .any(|m| m.contains("[UNDELIVERABLE]"))
    })
    .await;
}

#[tokio::test]
async fn ask_with_wait_returns_the_answer_inline_when_it_comes_in_time() {
    let rig = rig(vec![("high-m", vec![finished()])]).await;
    let (root, doer) = root_and_one_doer(&rig).await;

    let waiting = {
        let agent = Arc::clone(&rig.agent);
        let root = root.clone();
        let to = doer.agent_id.clone();
        tokio::spawn(async move { agent.ask_agent(&root, &to, "which folder?", 20).await })
    };
    until("the question to be put", || {
        futures::executor::block_on(rig.agent.questions.involving(&root.agent_id))
            .map(|all| !all.is_empty())
            .unwrap_or(false)
    })
    .await;
    let id = futures::executor::block_on(rig.agent.questions.involving(&root.agent_id)).unwrap()[0]
        .id
        .clone();
    say(&rig, &doer, answer(&id, "the one in Documents")).await;

    let said = waiting.await.unwrap();
    assert!(said.contains("the one in Documents"), "{said}");
    assert!(
        !mail_texts(&rig, &root.agent_id)
            .await
            .iter()
            .any(|m| m.contains("[ANSWER to question")),
        "the answer was handed over inline and mailed as well"
    );
}

fn request_from(asker: &str, id: &str) -> crate::core::asking::Wanted {
    crate::core::asking::Wanted {
        id: id.to_string(),
        asked_by: asker.to_string(),
        role: None,
        ask: crate::core::asking::Ask::Question {
            message: "which?".to_string(),
            options: Vec::new(),
        },
        user_only: false,
    }
}

fn decide_on(id: &str) -> ActionType {
    ActionType::Decide {
        id: id.to_string(),
        allow: false,
        answer: "the first".to_string(),
        why: String::new(),
    }
}

#[tokio::test]
async fn the_parent_of_the_asker_may_decide() {
    let rig = rig(vec![("high-m", vec![finished()])]).await;
    let (_, parent) = root_and_one_doer(&rig).await;
    let asker = add_agent(&rig, &parent).await;
    let _rx = rig
        .agent
        .waiting
        .open(request_from(&asker.agent_id, "req1"))
        .await;

    let said = say(&rig, &parent, decide_on("req1")).await;

    assert!(said.contains("[DECIDED]"), "{said}");
}

#[tokio::test]
async fn an_agent_cannot_settle_a_request_that_is_not_from_its_child() {
    let rig = rig(vec![("high-m", vec![finished()])]).await;
    let (root, parent) = root_and_one_doer(&rig).await;
    let stranger = add_agent(&rig, &root).await;
    let asker = add_agent(&rig, &parent).await;
    let _rx = rig
        .agent
        .waiting
        .open(request_from(&asker.agent_id, "req1"))
        .await;

    let said = say(&rig, &stranger, decide_on("req1")).await;

    assert!(said.contains("[DECIDE REFUSED]"), "{said}");
    assert!(
        rig.agent.waiting.peek("req1").await.is_some(),
        "it was settled anyway"
    );
}

#[tokio::test]
async fn the_root_may_decide_when_the_user_is_present() {
    let rig = rig(vec![("high-m", vec![finished()])]).await;
    let (root, parent) = root_and_one_doer(&rig).await;
    let asker = add_agent(&rig, &parent).await;
    let _rx = rig
        .agent
        .waiting
        .open(request_from(&asker.agent_id, "req1"))
        .await;

    let said = say(&rig, &root, decide_on("req1")).await;

    assert!(said.contains("[DECIDED]"), "{said}");
}

#[tokio::test]
async fn outstanding_shows_only_requests_the_caller_may_settle() {
    let rig = rig(vec![("high-m", vec![finished()])]).await;
    let (root, mine) = root_and_one_doer(&rig).await;
    let other = add_agent(&rig, &root).await;
    let my_child = add_agent(&rig, &mine).await;
    let their_child = add_agent(&rig, &other).await;
    let _a = rig
        .agent
        .waiting
        .open(request_from(&my_child.agent_id, "mine"))
        .await;
    let _b = rig
        .agent
        .waiting
        .open(request_from(&their_child.agent_id, "theirs"))
        .await;

    let shown = rig.agent.outstanding_for(&mine).await;

    assert_eq!(
        shown.iter().map(|w| w.id.as_str()).collect::<Vec<_>>(),
        vec!["mine"]
    );
}

#[tokio::test]
async fn a_sub_spawned_in_an_unattended_turn_cannot_decide_a_jobs_request() {
    let rig = rig(vec![(
        "medium-m",
        vec![
            turn(
                "settling it",
                serde_json::to_value(decide_on("req1")).unwrap(),
            ),
            finished(),
        ],
    )])
    .await;
    let root = task_as(&rig.agent, roles::ORCHESTRATOR).await;
    let sub = rig.agent.new_child_task(&root, "x", "doer", None).await;
    let sub_id = sub.agent_id.clone();

    let mut job = rig.agent.new_child_task(&root, "job", "doer", None).await;
    job.agent_id = "job:7".to_string();
    rig.agent
        .register_task(&job, None, AgentState::Running)
        .await;
    rig.agent.agents.reparent("job:7", &sub_id).await;
    let _rx = rig.agent.waiting.open(request_from("job:7", "req1")).await;

    super::control::UNATTENDED
        .scope(true, async {
            rig.agent
                .launch(
                    sub,
                    root.agent_id.clone(),
                    "x".to_string(),
                    AgentState::Running,
                )
                .await
        })
        .await;
    until_over(&rig.agent, &sub_id).await;

    assert!(
        rig.agent.waiting.peek("req1").await.is_some(),
        "an agent started by an unattended turn answered for the user"
    );
}

fn board_post(to: &str, body: &str) -> ActionType {
    ActionType::PostToBoard {
        kind: "task".to_string(),
        to: to.to_string(),
        body: body.to_string(),
        entry: 0,
        state: String::new(),
    }
}

fn board_move(entry: i64, state: &str) -> ActionType {
    ActionType::PostToBoard {
        kind: String::new(),
        to: String::new(),
        body: String::new(),
        entry,
        state: state.to_string(),
    }
}

fn read_board() -> ActionType {
    ActionType::RequestData {
        source: "board".to_string(),
        query: String::new(),
        limit: 5,
    }
}

#[tokio::test]
async fn two_agents_claiming_one_board_entry_only_one_wins() {
    let rig = rig(vec![("high-m", vec![finished()])]).await;
    let (root, one) = root_and_one_doer(&rig).await;
    let two = add_agent(&rig, &root).await;
    let posted = say(&rig, &root, board_post("", "read the logs")).await;
    assert!(posted.contains("wrote #1"), "{posted}");

    let (a, b) = tokio::join!(
        say(&rig, &one, board_move(1, "claimed")),
        say(&rig, &two, board_move(1, "claimed"))
    );

    let won = [&a, &b]
        .iter()
        .filter(|s| s.contains("now claimed"))
        .count();
    let lost = [&a, &b]
        .iter()
        .filter(|s| s.contains("[BOARD REFUSED]"))
        .count();
    assert_eq!((won, lost), (1, 1), "{a} / {b}");
}

#[tokio::test]
async fn only_the_owner_moves_a_claimed_entry() {
    let rig = rig(vec![("high-m", vec![finished()])]).await;
    let (root, owner) = root_and_one_doer(&rig).await;
    let other = add_agent(&rig, &root).await;
    say(&rig, &root, board_post("", "read the logs")).await;
    say(&rig, &owner, board_move(1, "claimed")).await;

    let said = say(&rig, &other, board_move(1, "done")).await;

    assert!(said.contains("[BOARD REFUSED]"), "{said}");
    let entries = rig
        .agent
        .board
        .entries(&root.group.unwrap().id)
        .await
        .unwrap();
    assert_eq!(entries[0].state, crate::core::board::EntryState::Claimed);
}

#[tokio::test]
async fn the_creator_of_the_group_may_move_an_entry_somebody_else_claimed() {
    let rig = rig(vec![("high-m", vec![finished()])]).await;
    let (root, owner) = root_and_one_doer(&rig).await;
    say(&rig, &root, board_post("", "read the logs")).await;
    say(&rig, &owner, board_move(1, "claimed")).await;

    let said = say(&rig, &root, board_move(1, "done")).await;

    assert!(said.contains("now done"), "{said}");
}

#[tokio::test]
async fn reading_the_board_twice_returns_only_new_entries() {
    let rig = rig(vec![("high-m", vec![finished()])]).await;
    let (root, reader) = root_and_one_doer(&rig).await;
    say(&rig, &root, board_post("", "alpha-finding")).await;

    let first = say(&rig, &reader, read_board()).await;
    let second = say(&rig, &reader, read_board()).await;
    say(&rig, &root, board_post("", "beta-finding")).await;
    let third = say(&rig, &reader, read_board()).await;

    assert!(first.contains("alpha-finding"), "{first}");
    assert!(!second.contains("alpha-finding"), "{second}");
    assert!(
        third.contains("beta-finding") && !third.contains("alpha-finding"),
        "{third}"
    );
}

#[tokio::test]
async fn a_board_post_notifies_the_addressed_member() {
    let rig = rig(vec![("high-m", vec![finished()])]).await;
    let (root, doer) = root_and_one_doer(&rig).await;
    let body = format!("check the parser {} TAILMARK", "x".repeat(300));

    say(&rig, &root, board_post(&doer.agent_id, &body)).await;

    let mail = mail_texts(&rig, &doer.agent_id).await;
    let note = mail
        .iter()
        .find(|m| m.contains("[BOARD #1"))
        .expect("no note");
    assert!(note.contains("check the parser"), "{note}");
    assert!(
        !note.contains("TAILMARK"),
        "the whole body was sent: {note}"
    );
}

#[tokio::test]
async fn a_job_cannot_decide_its_childs_permission_request() {
    let rig = rig(vec![("high-m", vec![finished()])]).await;
    let root = task_as(&rig.agent, roles::ORCHESTRATOR).await;
    let mut job = rig.agent.new_child_task(&root, "job", "doer", None).await;
    job.agent_id = "job:9".to_string();
    rig.agent
        .register_task(&job, None, AgentState::Running)
        .await;
    let asker = add_agent(&rig, &job).await;
    let rx = rig
        .agent
        .waiting
        .open(request_from(&asker.agent_id, "req1"))
        .await;
    drop(rx);

    let said = say(&rig, &job, decide_on("req1")).await;

    assert!(said.contains("[DECIDE REFUSED]"), "{said}");
}

#[tokio::test]
async fn a_board_post_from_a_narrower_member_leaves_the_recipients_rights_alone() {
    let rig = rig(vec![("high-m", vec![finished()])]).await;
    let (root, mut poster) = root_and_one_doer(&rig).await;
    let listener = add_agent(&rig, &root).await;
    poster.grant = Some(Grant {
        skills: Vec::new(),
        new_skills: false,
    });

    say(&rig, &poster, board_post("", "found something")).await;

    let mail = rig.agent.mailbox.pending(&listener.agent_id).await.unwrap();
    assert!(
        mail.iter()
            .any(|m| m.text.contains("[BOARD #") && m.narrow.is_none()),
        "{mail:?}"
    );
}

#[tokio::test]
async fn a_jobs_sub_reparented_to_the_root_after_restart_still_cannot_decide() {
    let rig = rig(vec![("high-m", vec![finished()])]).await;
    let root = task_as(&rig.agent, roles::ORCHESTRATOR).await;
    let mut job = rig.agent.new_child_task(&root, "job", "doer", None).await;
    job.agent_id = "job:3:abc".to_string();
    job.unattended = true;
    rig.agent
        .register_task(&job, None, AgentState::Running)
        .await;
    let sub = rig.agent.new_child_task(&job, "x", "doer", None).await;
    rig.agent
        .register_task(&sub, Some(job.agent_id.clone()), AgentState::Running)
        .await;

    let id = sub.agent_id.clone();
    let mut sub: TaskObject = serde_json::from_str(&serde_json::to_string(&sub).unwrap()).unwrap();
    sub.agent_id = id;
    rig.agent
        .agents
        .reparent(&sub.agent_id, &rig.agent.session_id)
        .await;

    let asker = add_agent(&rig, &sub).await;
    let _rx = rig
        .agent
        .waiting
        .open(request_from(&asker.agent_id, "req1"))
        .await;

    let said = say(&rig, &sub, decide_on("req1")).await;

    assert!(said.contains("[DECIDE REFUSED]"), "{said}");
}

#[tokio::test]
async fn a_sub_of_the_attended_root_may_still_decide_for_its_child() {
    let rig = rig(vec![("high-m", vec![finished()])]).await;
    let (_, sub) = root_and_one_doer(&rig).await;
    let asker = add_agent(&rig, &sub).await;
    let _rx = rig
        .agent
        .waiting
        .open(request_from(&asker.agent_id, "req1"))
        .await;

    let said = say(&rig, &sub, decide_on("req1")).await;

    assert!(!sub.unattended && said.contains("[DECIDED]"), "{said}");
}

#[derive(Clone, Default)]
struct Heard(Arc<std::sync::Mutex<Vec<String>>>);

impl crate::core::scheduler::Notifier for Heard {
    fn notify(&self, text: String) {
        self.0.lock().unwrap().push(text);
    }
}

impl Heard {
    fn all(&self) -> String {
        self.0.lock().unwrap().join("\n")
    }
}

async fn listening(rig: &Rig) -> Heard {
    let heard = Heard::default();
    rig.agent.answer_urgent_notes(Arc::new(heard.clone()));
    heard
}

async fn quiet_for_a_while(rig: &Rig) {
    tokio::time::sleep(std::time::Duration::from_millis(900)).await;
    let _ = rig;
}

async fn unread_reports(rig: &Rig) -> usize {
    rig.agent
        .mailbox
        .pending(&rig.agent.session_id)
        .await
        .unwrap()
        .iter()
        .filter(|mail| mail.kind == MailKind::ChildReport)
        .count()
}

#[tokio::test]
async fn an_idle_root_tells_the_user_when_its_sub_agent_finishes() {
    let rig = rig(vec![
        ("high-m", vec![only_says("The doer is done: ALL-GOOD")]),
        ("medium-m", vec![finished()]),
    ])
    .await;
    let heard = listening(&rig).await;

    spawn_doer(&rig, "tidy the desk").await;

    until("the root to tell the user", || {
        heard.all().contains("ALL-GOOD")
    })
    .await;
    let asked = rig.asked("high-m");
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert!(
        asked[0].contains("[SUBAGENT]") && asked[0].contains("tidy the desk"),
        "{}",
        asked[0]
    );
    assert_eq!(unread_reports(&rig).await, 0);
}

#[tokio::test]
async fn two_sub_agents_finishing_together_are_told_in_one_turn() {
    let rig = rig(vec![
        ("high-m", vec![only_says("Both are done")]),
        ("medium-m", vec![finished()]),
    ])
    .await;
    let heard = listening(&rig).await;

    let root = task_as(&rig.agent, roles::ORCHESTRATOR).await;
    for errand in ["first errand", "second errand"] {
        say(
            &rig,
            &root,
            ActionType::SpawnAgent {
                task: errand.to_string(),
                reason: String::new(),
                role: "doer".to_string(),
            },
        )
        .await;
    }

    until("the root to tell the user", || {
        heard.all().contains("Both are done")
    })
    .await;
    quiet_for_a_while(&rig).await;

    let asked = rig.asked("high-m");
    assert_eq!(asked.len(), 1, "one turn per report: {asked:?}");
    assert!(
        asked[0].contains("first errand") && asked[0].contains("second errand"),
        "{}",
        asked[0]
    );
}

#[tokio::test]
async fn a_busy_root_reads_the_report_at_its_next_checkpoint_without_a_turn_of_its_own() {
    let rig = rig(vec![
        (
            "high-m",
            vec![
                spawn_a("doer", "quick errand"),
                wait_at_the_gate("waiting"),
                only_says("Finished, and the doer too"),
            ],
        ),
        ("medium-m", vec![finished()]),
    ])
    .await;
    let heard = listening(&rig).await;

    let agent = Arc::clone(&rig.agent);
    let turn = tokio::spawn(async move {
        agent
            .handle(&mut Ui::saying(true), "go".to_string())
            .await
            .unwrap();
    });

    until("the root to wait at the gate", || rig.gate.started() == 1).await;
    until("the doer to be done", || rig.asked("medium-m").len() == 1).await;
    quiet_for_a_while(&rig).await;
    assert_eq!(rig.asked("high-m").len(), 2, "a turn started while busy");

    rig.gate.open(1);
    turn.await.unwrap();
    quiet_for_a_while(&rig).await;

    let asked = rig.asked("high-m");
    assert_eq!(asked.len(), 3, "{asked:?}");
    assert!(asked[2].contains("[SUBAGENT]"), "{}", asked[2]);
    assert!(!heard.all().contains("Finished"), "{}", heard.all());
    assert_eq!(unread_reports(&rig).await, 0);
}

#[tokio::test]
async fn a_report_turn_cannot_start_new_sub_agents() {
    let rig = rig(vec![
        (
            "high-m",
            vec![spawn_a("doer", "again"), only_says("Nothing more to start")],
        ),
        ("medium-m", vec![finished()]),
    ])
    .await;
    let heard = listening(&rig).await;

    spawn_doer(&rig, "first and only").await;

    until("the root to tell the user", || {
        heard.all().contains("Nothing more to start")
    })
    .await;
    quiet_for_a_while(&rig).await;

    let asked = rig.asked("high-m");
    assert_eq!(asked.len(), 2, "{asked:?}");
    assert!(asked[1].contains("[SUBAGENT ERROR]"), "{}", asked[1]);
    assert_eq!(rig.asked("medium-m").len(), 1, "a second agent started");
}

#[tokio::test]
async fn report_turns_in_a_row_are_capped_until_the_user_speaks() {
    let rig = rig(vec![
        ("high-m", vec![only_says("Told")]),
        ("medium-m", vec![finished()]),
    ])
    .await;
    let heard = listening(&rig).await;
    rig.agent
        .report_turns
        .store(control::MAX_REPORT_TURNS, Ordering::SeqCst);

    let (_, child) = spawn_doer(&rig, "one too many").await;
    until_over(&rig.agent, &child).await;
    quiet_for_a_while(&rig).await;

    assert!(rig.asked("high-m").is_empty());
    assert_eq!(unread_reports(&rig).await, 1);

    rig.agent
        .handle(&mut Ui::saying(true), "hello".to_string())
        .await
        .unwrap();
    assert_eq!(rig.agent.report_turns.load(Ordering::SeqCst), 0);
    let asked = rig.asked("high-m");
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert!(asked[0].contains("[SUBAGENT]"), "{}", asked[0]);
    assert_eq!(unread_reports(&rig).await, 0);
    assert!(heard.all().is_empty(), "{}", heard.all());
}

#[tokio::test]
async fn with_reporting_switched_off_the_report_waits_for_the_user() {
    let rig = rig(vec![
        ("high-m", vec![only_says("Told")]),
        ("medium-m", vec![finished()]),
    ])
    .await;
    rig.agent.config.write().await.agent.report_subagents = false;
    let _heard = listening(&rig).await;

    let (_, child) = spawn_doer(&rig, "quietly").await;
    until_over(&rig.agent, &child).await;
    quiet_for_a_while(&rig).await;

    assert!(rig.asked("high-m").is_empty());
    assert_eq!(unread_reports(&rig).await, 1);
}

#[tokio::test]
async fn a_stopped_sub_agent_is_reported_to_the_user_too() {
    let rig = rig(vec![
        ("high-m", vec![only_says("The doer was stopped")]),
        ("medium-m", vec![wait_at_the_gate("starting"), finished()]),
    ])
    .await;
    let heard = listening(&rig).await;

    let (root, child) = spawn_doer(&rig, "slow errand").await;
    until("the doer to be inside its skill call", || {
        rig.gate.started() == 1
    })
    .await;
    say(&rig, &root, ActionType::StopAgent { agent_id: child }).await;

    until("the root to tell the user", || {
        heard.all().contains("The doer was stopped")
    })
    .await;
    let asked = rig.asked("high-m");
    assert!(asked[0].contains("was stopped"), "{}", asked[0]);
}

#[tokio::test]
async fn a_sub_agent_that_gave_up_is_reported_to_the_user_too() {
    let stuck =
        serde_json::json!({ "message": "I am stuck", "is_done": false, "actions": [] }).to_string();
    let rig = rig(vec![
        ("high-m", vec![only_says("The doer failed")]),
        ("medium-m", vec![stuck]),
    ])
    .await;
    let heard = listening(&rig).await;

    spawn_doer(&rig, "hopeless errand").await;

    until("the root to tell the user", || {
        heard.all().contains("The doer failed")
    })
    .await;
    let asked = rig.asked("high-m");
    assert!(
        asked[0].contains("[SUBAGENT]")
            && (asked[0].contains("did NOT finish") || asked[0].contains("died")),
        "{}",
        asked[0]
    );
}

#[tokio::test]
async fn a_report_turn_leaves_no_said_row_for_its_own_prompt_in_the_chat() {
    let rig = rig(vec![
        ("high-m", vec![only_says("The doer is done: CHAT-REPLY")]),
        ("medium-m", vec![finished()]),
    ])
    .await;
    let heard = listening(&rig).await;

    spawn_doer(&rig, "tidy the desk").await;
    until("the root to tell the user", || {
        heard.all().contains("CHAT-REPLY")
    })
    .await;
    quiet_for_a_while(&rig).await;

    let page = rig.agent.memory().chat_before(None, 20).await.unwrap();
    assert!(
        page.rows
            .iter()
            .all(|row| row.kind != crate::memory::chat::Kind::Said),
        "{:?}",
        page.rows
    );
    assert!(
        page.rows
            .iter()
            .any(|row| row.kind == crate::memory::chat::Kind::Reply
                && row.text.contains("CHAT-REPLY")),
        "{:?}",
        page.rows
    );
}

#[tokio::test]
async fn a_user_turn_that_reads_the_reports_first_leaves_nothing_for_a_report_turn() {
    let rig = rig(vec![
        ("high-m", vec![only_says("Told")]),
        ("medium-m", vec![finished()]),
    ])
    .await;
    let heard = listening(&rig).await;

    let held = rig.agent.root_turn.lock().await;
    let (_, child) = spawn_doer(&rig, "raced").await;
    until_over(&rig.agent, &child).await;
    quiet_for_a_while(&rig).await;

    rig.agent
        .mailbox
        .take_kinds(&rig.agent.session_id, &[MailKind::ChildReport])
        .await
        .unwrap();
    drop(held);
    quiet_for_a_while(&rig).await;

    assert!(
        rig.asked("high-m").is_empty(),
        "a report turn ran on nothing"
    );
    assert!(heard.all().is_empty(), "{}", heard.all());
}
