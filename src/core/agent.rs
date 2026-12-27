use chrono::Local;
use jumabek_sdk::{SkillError, SkillOutput};

use crate::configs::Config;
use crate::core::agents::{AgentEntry, AgentRegistry, Kind as AgentKind, State as AgentState};
use crate::core::context::ContextBuilder;
use crate::core::events::{EventKind, EventLog};
use crate::core::intelligence::{Level, Standing};
use crate::core::jobs::{JobStore, NewJob, Schedule, State};
use crate::core::languages::Language;
use crate::core::llm::{LlmClient, RequestTarget};
use crate::core::mailbox::{self, MailKind, Mailbox, NewMail};
use crate::core::planner;
use crate::core::profile;
use crate::core::roles;
use crate::core::safety;
use crate::core::scheduler::Notifier;
use crate::core::self_improvement::{Chunk, Outcome, Progress, SelfImprovement};
use crate::core::task::{
    ActionType, AgentResponse, Constraints, Grant, InterfaceMode, Origin, SystemInfo, TaskObject,
    TaskObjectSkill, TaskObjectSkillMethod,
};
use crate::core::work_mode::{self, WorkMode};
use crate::error::{JumabekError, JumabekResult};
use crate::interfaces::UserInterface;
use crate::memory::chat::Kind as ChatKind;
use crate::memory::{Memory, NewMessage, Role, TurnUsage};
use crate::skill_layer::SkillRegistry;
use crate::skill_layer::rpc_client::SkillRpcClient;
use control::{Flow, STOPPED, kind_of, run_stoppably};
pub use control::{Overview, Seen};
use jumabek_sdk::SkillModule;
use std::sync::Arc;
use tokio::sync::RwLock;

const INDEXED_CONTENT_LIMIT: usize = 2_000;

const SKILL_METHOD_BUDGET: usize = 2_000;

const KB_BUDGET: usize = 2_000;

const PLAYBOOK_BUDGET: usize = 2_000;

const THREAD_MESSAGES: u32 = 60;

const BOARD_PAGE_MAX: usize = 50;

const BOARD_EXCERPT_CHARS: usize = 120;

const BELL: &str = "\x07";

const REMIND_BEFORE_GIVING_UP: std::time::Duration = std::time::Duration::from_secs(60);

const PARSE_RETRIES: u32 = 2;

const UNREADABLE_PREVIEW: usize = 400;

const PLAIN_TEXT_NOTE: &str = "answered in plain text; structured output not followed";

const PARSE_CORRECTION: &str = "Your previous answer could not be read as an agent response and \
     was discarded. Answer the same request again. Reply with one JSON object and nothing else: no \
     prose before or after it, no markdown fence. If the last answer was cut off, make this one \
     shorter.";

const STALL_CORRECTION: &str = "Your last answer said is_done: false but sent no action that \
     does anything, so nothing actually ran — an empty actions list does nothing, and \
     RespondToUser only shows text. A message like \"one moment\" or \"checking now\" is not \
     itself an action. Either send a real action (ExecuteModule, PromptToUser, SpawnAgent, ...) \
     this turn, or set is_done: true if you are actually finished.";

const STUCK_MESSAGE: &str = "agent stuck repeating itself, stopped";

const MAX_IDLE_TURNS: u32 = 6;

pub const CAPABILITIES: [&str; 39] = [
    "ExecuteModule",
    "PermissionRequest",
    "PromptToUser",
    "RequestData",
    "Remember",
    "ProjectNote",
    "KnowledgeSearch",
    "KnowledgeRead",
    "KnowledgeWrite",
    "KnowledgeUpdate",
    "KnowledgeDelete",
    "KnowledgeUsage",
    "KnowledgeScope",
    "KnowledgePlaybook",
    "KnowledgeRefactor",
    "Forget",
    "RequestInboxKey",
    "RequestSecret",
    "SetSetting",
    "SpawnAgent",
    "MessageAgent",
    "AgentStatus",
    "StopAgent",
    "PauseAgent",
    "ResumeAgent",
    "AttachContext",
    "NotifyParent",
    "PostToBoard",
    "AskAgent",
    "AnswerAgent",
    "RequestGrant",
    "Decide",
    "ScheduleJob",
    "ManageJobs",
    "GenerateChunk",
    "RespondToUser",
    "SearchSessions",
    "ResumeSession",
    "UpdateSessionSummary",
];

const MAX_DEPTH: u32 = 2;

const CIRCLING_REPEATS: usize = 3;

const CIRCLING_NOTE: &str = "\n[CIRCLING] you have sent the same thing several turns in a row and \
     it is not getting you anywhere. Try something different, or finish with what you have and \
     say what is missing.";

const STALL_FINGERPRINT: &str = "__stall__";

fn is_stall(response: &AgentResponse) -> bool {
    !response.is_done
        && response
            .actions
            .iter()
            .all(|action| matches!(action, ActionType::RespondToUser))
}

fn sent_no_actions(response: &AgentResponse) -> bool {
    response.actions.is_empty() && !response.is_done
}

fn in_the_chat(task: &TaskObject) -> bool {
    task.depth == 0 && task.parent_task_id.is_none() && task.origin.is_none() && !task.unattended
}

fn call_row(task: &TaskObject, module: &str, method: &str, text: &str) -> NewMessage {
    let row = NewMessage::new(Role::Skill, text).task(&task.task_id);
    if in_the_chat(task) {
        row.call(format!("{} · {}", module, method))
    } else {
        row
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Pace {
    Moving,
    Repeating,
    Stuck,
}

#[derive(Default)]
struct Stagnation {
    idle_turns: u32,
    messages: std::collections::VecDeque<String>,
}

impl Stagnation {
    fn observe(&mut self, response: &AgentResponse) -> Pace {
        if !is_stall(response) {
            self.idle_turns = 0;
            self.messages.clear();
            return Pace::Moving;
        }

        self.idle_turns += 1;
        if self.idle_turns >= MAX_IDLE_TURNS {
            return Pace::Stuck;
        }

        self.messages.push_back(response.message.trim().to_string());
        if self.messages.len() > CIRCLING_REPEATS {
            self.messages.pop_front();
        }
        if is_circling(&self.messages) {
            self.messages.clear();
            return Pace::Repeating;
        }

        Pace::Moving
    }
}

fn execute_fingerprint(response: &AgentResponse) -> Option<String> {
    if is_stall(response) {
        return Some(STALL_FINGERPRINT.to_string());
    }

    let mut calls: Vec<String> = response
        .actions
        .iter()
        .filter_map(|action| match action {
            ActionType::ExecuteModule {
                module,
                method,
                args,
                ..
            } => Some(format!("{module}::{method}::{args}")),
            _ => None,
        })
        .collect();

    if calls.is_empty() {
        return None;
    }

    calls.sort();
    Some(calls.join("\n"))
}

fn is_circling(recent: &std::collections::VecDeque<String>) -> bool {
    recent.len() >= CIRCLING_REPEATS && recent.iter().all(|call| call == &recent[0])
}

fn callable_methods(skill: &dyn SkillModule, calls: roles::Calls) -> Vec<jumabek_sdk::MethodInfo> {
    skill
        .available_methods()
        .into_iter()
        .filter(|m| calls != roles::Calls::ReadOnly || m.read_only)
        .collect()
}

fn methods_size(skill: &dyn SkillModule, calls: roles::Calls) -> usize {
    callable_methods(skill, calls)
        .iter()
        .map(|m| m.method.len() + m.description.len() + m.args_description.len())
        .sum()
}

fn within_budget(
    registry: &SkillRegistry,
    calls: roles::Calls,
) -> std::collections::HashSet<String> {
    let mut sized: Vec<(String, usize)> = registry
        .all()
        .map(|skill| {
            (
                skill.get_metadata().name.clone(),
                methods_size(skill, calls),
            )
        })
        .collect();

    sized.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));

    let mut spent = 0;
    let mut chosen = std::collections::HashSet::new();

    for (name, size) in sized {
        if spent + size > SKILL_METHOD_BUDGET {
            continue;
        }
        spent += size;
        chosen.insert(name);
    }

    chosen
}

fn catalog(
    registry: &SkillRegistry,
    expanded: &std::collections::HashSet<String>,
    calls: roles::Calls,
    grant: Option<&Grant>,
) -> Vec<TaskObjectSkill> {
    if calls == roles::Calls::None {
        return Vec::new();
    }

    let affordable = within_budget(registry, calls);

    registry
        .all()
        .filter_map(|skill| {
            let metadata = skill.get_metadata();
            let methods = callable_methods(skill, calls);

            if grant.is_some_and(|grant| !grant.allows(&metadata.name)) {
                return None;
            }

            let show_methods =
                affordable.contains(&metadata.name) || expanded.contains(&metadata.name);

            Some(TaskObjectSkill {
                name: metadata.name.clone(),
                description: metadata.description.clone(),
                available_methods: if show_methods {
                    methods
                        .into_iter()
                        .map(|m| TaskObjectSkillMethod {
                            method: m.method,
                            description: m.description,
                            args_description: m.args_description,
                            read_only: m.read_only,
                        })
                        .collect()
                } else {
                    Vec::new()
                },
                for_you: None,
            })
        })
        .collect()
}

const DELEGATE_MARK: &str = "delegate to a doer";
const MIXED_MARK: &str =
    "read-only methods only; anything that changes something: delegate to a doer";

fn role_catalog(
    registry: &SkillRegistry,
    expanded: &std::collections::HashSet<String>,
    role: &roles::Role,
    grant: Option<&Grant>,
) -> Vec<TaskObjectSkill> {
    let mut skills = catalog(registry, expanded, role.powers.calls, grant);

    if role.powers.calls != roles::Calls::ReadOnly || !role.actions().contains(&"SpawnAgent") {
        return skills;
    }

    for skill in &mut skills {
        let Some(module) = registry.get(&skill.name) else {
            continue;
        };
        let methods = module.available_methods();
        let callable = methods.iter().filter(|m| m.read_only).count();
        if callable == 0 {
            skill.for_you = Some(DELEGATE_MARK.to_string());
        } else if callable < methods.len() {
            skill.for_you = Some(MIXED_MARK.to_string());
        }
    }

    skills
}

fn model_for(config: &Config, level: Level, role_model: Option<&str>) -> String {
    if let Some(own) = role_model {
        return own.to_string();
    }
    let named = config.llm.intelligence.model(level);
    if named.is_empty() {
        config.llm.model.clone()
    } else {
        named.to_string()
    }
}

fn context_limit_for(config: &Config, level: Level) -> u32 {
    config
        .llm
        .intelligence
        .endpoint(level)
        .and_then(|e| e.context_token_limit)
        .unwrap_or(config.llm.context_token_limit)
}

fn target_for(config: &Config, level: Level, role_model: Option<&str>) -> RequestTarget {
    let overrides = config.llm.intelligence.endpoint(level);

    let base_uri = overrides
        .and_then(|e| e.base_uri.as_deref())
        .unwrap_or(&config.llm.base_uri);
    let reasoning_effort = overrides
        .and_then(|e| e.reasoning_effort.as_deref())
        .unwrap_or(&config.llm.reasoning_effort);
    let structured_output = overrides
        .and_then(|e| e.structured_output)
        .unwrap_or(config.llm.structured_output);
    let protocol_raw = overrides
        .and_then(|e| e.protocol.as_deref())
        .unwrap_or(&config.llm.protocol);
    let protocol = crate::core::llm::Protocol::parse(protocol_raw).unwrap_or_default();
    let max_tokens = overrides
        .and_then(|e| e.max_tokens)
        .unwrap_or(config.llm.max_tokens);

    RequestTarget {
        protocol,
        model: model_for(config, level, role_model),
        endpoint: crate::core::llm::chat_endpoint(base_uri, protocol),
        api_key: config.api_key_for(level).to_string(),
        reasoning_effort: reasoning_effort.trim().to_string(),
        structured_output,
        max_tokens,
    }
}

pub struct Agent {
    config: RwLock<Config>,
    memory: Memory,
    jobs: JobStore,
    registry: RwLock<SkillRegistry>,
    engine: SelfImprovement,
    expanded: RwLock<std::collections::HashSet<String>>,
    llm: RwLock<LlmClient>,
    context: RwLock<ContextBuilder>,
    mode: RwLock<InterfaceMode>,
    work_mode: RwLock<WorkMode>,
    session_id: String,
    agents: Arc<AgentRegistry>,
    me: std::sync::OnceLock<std::sync::Weak<Agent>>,
    notifier: std::sync::RwLock<Arc<dyn Notifier>>,
    mailbox: Mailbox,
    events: EventLog,
    urgent: tokio::sync::Notify,
    root_turn: tokio::sync::Mutex<()>,
    report_turns: std::sync::atomic::AtomicU32,
    restoring: Arc<tokio::sync::RwLock<()>>,
    board: crate::core::board::Board,
    questions: crate::core::questions::Questions,
    memberships: RwLock<std::collections::HashMap<String, String>>,
    project: RwLock<Option<String>>,
    knowledge: RwLock<Option<crate::knowledge::Settings>>,
    kb_embedder: RwLock<Option<Arc<dyn crate::embedding::Embedder>>>,
    suggested: RwLock<Vec<String>>,
    waiting: crate::core::asking::Waiting,
    applied: RwLock<std::collections::HashMap<String, std::collections::BTreeMap<String, String>>>,
}

enum StepOutcome {
    Continue(String),
    Finished,
    Aborted(String),
}

impl Agent {
    pub fn new(
        config: Config,
        memory: Memory,
        registry: SkillRegistry,
        mode: InterfaceMode,
    ) -> JumabekResult<Arc<Self>> {
        let llm = LlmClient::new(&config)?;
        let context =
            ContextBuilder::new(config.system_prompt.clone(), config.llm.context_token_limit);
        let jobs = JobStore::open(&config.db_path())?;
        let board = crate::core::board::Board::open(&config.db_path())?;
        let agents = AgentRegistry::persistent(&config.db_path())?;
        let mailbox = Mailbox::open(&config.db_path())?;
        let questions = crate::core::questions::Questions::open(&config.db_path())?;
        let events = EventLog::open(&config.db_path())?;
        let work_mode = config.agent.mode;
        let kb_embedder = memory.embedder();
        let applied: std::collections::HashMap<_, _> = registry
            .all()
            .map(|skill| {
                let name = skill.get_metadata().name.clone();
                let settings = config.settings_for_skill(&name);
                (name, settings)
            })
            .collect();

        let agent = Arc::new(Agent {
            config: RwLock::new(config),
            memory,
            jobs,
            registry: RwLock::new(registry),
            engine: SelfImprovement::new(),
            expanded: RwLock::new(std::collections::HashSet::new()),
            llm: RwLock::new(llm),
            context: RwLock::new(context),
            mode: RwLock::new(mode),
            work_mode: RwLock::new(work_mode),
            session_id: uuid::Uuid::new_v4().to_string(),
            agents: Arc::new(agents),
            me: std::sync::OnceLock::new(),
            notifier: std::sync::RwLock::new(Arc::new(crate::core::scheduler::PlainNotifier)),
            mailbox,
            events,
            urgent: tokio::sync::Notify::new(),
            root_turn: tokio::sync::Mutex::new(()),
            report_turns: std::sync::atomic::AtomicU32::new(0),
            restoring: Arc::new(tokio::sync::RwLock::new(())),
            board,
            questions,
            memberships: RwLock::new(std::collections::HashMap::new()),
            project: RwLock::new(None),
            knowledge: RwLock::new(None),
            kb_embedder: RwLock::new(kb_embedder),
            suggested: RwLock::new(Vec::new()),
            waiting: crate::core::asking::Waiting::new(),
            applied: RwLock::new(applied),
        });

        let _ = agent.me.set(Arc::downgrade(&agent));
        Ok(agent)
    }

    pub fn notify_through(&self, notifier: Arc<dyn Notifier>) {
        if let Ok(mut current) = self.notifier.write() {
            *current = notifier;
        }
    }

    fn tell(&self, text: String) {
        let notifier = match self.notifier.read() {
            Ok(current) => Arc::clone(&current),
            Err(_) => return,
        };
        notifier.notify(text);
    }

    fn shared(&self) -> Option<Arc<Agent>> {
        self.me.get().and_then(std::sync::Weak::upgrade)
    }

    fn notifier_handle(&self) -> Arc<dyn Notifier> {
        match self.notifier.read() {
            Ok(current) => Arc::clone(&current),
            Err(_) => Arc::new(crate::core::scheduler::PlainNotifier),
        }
    }

    pub async fn reload(&self) -> JumabekResult<Vec<String>> {
        let files = self.config.read().await.files.clone();
        let (fresh, _) = match files {
            Some(files) => Config::load_from(&files)?,
            None => Config::load()?,
        };
        self.apply_config(fresh).await
    }

    async fn apply_config(&self, fresh: Config) -> JumabekResult<Vec<String>> {
        let mut changed: Vec<String> = Vec::new();

        {
            let current = self.config.read().await;

            if current.agent.mode != fresh.agent.mode {
                changed.push(format!(
                    "mode {} -> {}",
                    current.agent.mode, fresh.agent.mode
                ));
                *self.work_mode.write().await = fresh.agent.mode;
            }
            if current.agent.max_fix_iterations != fresh.agent.max_fix_iterations {
                changed.push(format!(
                    "max_fix_iterations {} -> {}",
                    current.agent.max_fix_iterations, fresh.agent.max_fix_iterations
                ));
            }
            if current.agent.recent_sessions != fresh.agent.recent_sessions {
                changed.push(format!(
                    "recent_sessions {} -> {}",
                    current.agent.recent_sessions, fresh.agent.recent_sessions
                ));
            }
            if current.llm.compress_at_percent != fresh.llm.compress_at_percent {
                changed.push(format!(
                    "compress_at_percent {} -> {}",
                    current.llm.compress_at_percent, fresh.llm.compress_at_percent
                ));
            }
            if current.llm.model != fresh.llm.model {
                changed.push(format!(
                    "model {} -> {}",
                    current.llm.model, fresh.llm.model
                ));
            }
            if current.llm.base_uri != fresh.llm.base_uri {
                changed.push(format!(
                    "endpoint {} -> {}",
                    current.llm.base_uri, fresh.llm.base_uri
                ));
            }
            if current.api_key != fresh.api_key {
                changed.push("api key".to_string());
            }
            if current.system_prompt != fresh.system_prompt {
                changed.push(format!(
                    "prompt {} -> {} characters",
                    current.system_prompt.chars().count(),
                    fresh.system_prompt.chars().count()
                ));
            }

            if current.agent.stt_provider != fresh.agent.stt_provider
                || current.agent.stt_url != fresh.agent.stt_url
            {
                changed.push(
                    "speech recognition changed — turn voice off and on to use it".to_string(),
                );
            }
            if current.agent.tts_provider != fresh.agent.tts_provider
                || current.agent.tts_url != fresh.agent.tts_url
                || current.agent.tts_voices != fresh.agent.tts_voices
            {
                changed.push("speech output changed — turn voice off and on to use it".to_string());
            }
            if current.agent.speaker_provider != fresh.agent.speaker_provider
                || current.agent.speaker_url != fresh.agent.speaker_url
                || current.agent.speaker_threshold != fresh.agent.speaker_threshold
                || current.agent.speaker_margin != fresh.agent.speaker_margin
            {
                changed.push(
                    "speaker recognition changed — turn voice off and on to use it".to_string(),
                );
            }
            if current.voice_servers != fresh.voice_servers {
                changed.push("voice_servers changed — restart to use it".to_string());
            }
            if current.memory.db_path != fresh.memory.db_path {
                changed.push("db_path changed — restart to use it".to_string());
            }
            if current.inbox.enabled != fresh.inbox.enabled
                || current.inbox.port != fresh.inbox.port
            {
                changed.push("inbox port or switch changed — restart to rebind".to_string());
            }
        }

        let llm = LlmClient::new(&fresh)?;
        let context =
            ContextBuilder::new(fresh.system_prompt.clone(), fresh.llm.context_token_limit);

        changed.extend(self.respawn_changed_skills(&fresh).await);

        *self.llm.write().await = llm;
        *self.context.write().await = context;
        *self.config.write().await = fresh;

        Ok(changed)
    }

    async fn respawn_changed_skills(&self, fresh: &Config) -> Vec<String> {
        self.respawn_skills(fresh, &crate::skill_layer::loader::binary_for)
            .await
    }

    async fn respawn_skills(
        &self,
        fresh: &Config,
        binary_of: &(dyn Fn(&str) -> Option<std::path::PathBuf> + Sync),
    ) -> Vec<String> {
        let installed: Vec<(String, std::path::PathBuf)> = {
            let registry = self.registry.read().await;
            registry
                .all()
                .filter_map(|skill| {
                    let name = skill.get_metadata().name.clone();
                    binary_of(&name).map(|path| (name, path))
                })
                .collect()
        };

        let mut restarted = Vec::new();

        for (name, path) in installed {
            let wanted = fresh.settings_for_skill(&name);
            let current = self.applied.read().await.get(&name).cloned();

            match current {
                Some(current) if current == wanted => continue,
                None => {
                    self.applied.write().await.insert(name, wanted);
                    continue;
                }
                Some(_) => {}
            }

            match SkillRpcClient::spawn_with_settings(&path, wanted.clone()).await {
                Ok(client) => {
                    self.registry
                        .write()
                        .await
                        .register(Box::new(client) as Box<dyn SkillModule>);
                    self.applied.write().await.insert(name.clone(), wanted);
                    restarted.push(format!("{} restarted with new settings", name));
                }
                Err(e) => restarted.push(format!("{} could not be restarted: {}", name, e)),
            }
        }

        restarted
    }

    async fn role_of(&self, task: &TaskObject) -> roles::Role {
        let config = self.config.read().await;
        task.role
            .as_deref()
            .and_then(|name| roles::resolve(&config, name))
            .or_else(|| roles::resolve(&config, roles::DOER))
            .expect("the doer is built in")
    }

    pub async fn inbox_grants(
        &self,
    ) -> std::collections::BTreeMap<String, crate::core::task::Grant> {
        self.config.read().await.inbox.grants.clone()
    }

    pub async fn set_mode(&self, mode: InterfaceMode) {
        *self.mode.write().await = mode;
    }

    pub async fn work_mode(&self) -> WorkMode {
        *self.work_mode.read().await
    }

    pub async fn set_work_mode(&self, mode: WorkMode) {
        *self.work_mode.write().await = mode;
    }

    pub fn memory(&self) -> &Memory {
        &self.memory
    }

    pub fn board(&self) -> &crate::core::board::Board {
        &self.board
    }

    pub fn jobs(&self) -> &JobStore {
        &self.jobs
    }

    pub async fn run_detached(
        &self,
        task: String,
        grant: Grant,
        origin: Origin,
    ) -> JumabekResult<String> {
        let _gate = self.restoring.read().await;
        let mut detached = crate::core::scheduler::detached_ui();
        let notes = self.notes_block(&thread_key(&origin)).await;
        let mut job_task = self
            .new_task(&uuid::Uuid::new_v4().to_string(), format!("{task}{notes}"))
            .await;
        job_task.agent_id = format!("{}:{}", thread_key(&origin), uuid::Uuid::new_v4());
        job_task.parent_task_id = Some(thread_key(&origin));
        job_task.role = Some(roles::for_unattended(&grant).to_string());
        job_task.grant = Some(grant);
        job_task.origin = Some(origin);
        job_task.unattended = true;
        Ok(self.run(&mut detached, job_task).await?.text)
    }

    pub async fn run_job(
        &self,
        ui: &mut dyn UserInterface,
        task: String,
        grant: Grant,
        job_id: i64,
    ) -> JumabekResult<String> {
        let _gate = self.restoring.read().await;
        let notes = self.notes_block(&format!("job:{}", job_id)).await;
        let mut job_task = self
            .new_task(&uuid::Uuid::new_v4().to_string(), format!("{task}{notes}"))
            .await;
        job_task.agent_id = format!("job:{}:{}", job_id, uuid::Uuid::new_v4());
        job_task.role = Some(roles::for_unattended(&grant).to_string());
        job_task.grant = Some(grant);
        job_task.unattended = true;
        Ok(self.run(ui, job_task).await?.text)
    }

    pub async fn handle(&self, ui: &mut dyn UserInterface, request: String) -> JumabekResult<()> {
        self.report_turns
            .store(0, std::sync::atomic::Ordering::SeqCst);
        self.take_turn(ui, request).await
    }

    /// A root turn nobody typed: the request comes from the agent itself, so it
    /// does not count as the user speaking.
    pub(super) async fn take_turn(
        &self,
        ui: &mut dyn UserInterface,
        request: String,
    ) -> JumabekResult<()> {
        let turn = self.root_turn.lock().await;
        self.run_turn(ui, request, turn).await
    }

    /// Runs a root turn the caller already holds the turn lock for, so it can
    /// look at the world once nobody else can start one before it.
    pub(super) async fn run_turn(
        &self,
        ui: &mut dyn UserInterface,
        request: String,
        _turn: tokio::sync::MutexGuard<'_, ()>,
    ) -> JumabekResult<()> {
        let _gate = self.restoring.read().await;
        let task_id = uuid::Uuid::new_v4().to_string();
        let heard = crate::voice::speaker::claim(&request);
        let mut task = self.new_task(&task_id, request).await;
        if let Some(heard) = heard {
            task.speaker = Some(heard.hint());
            self.note(&task.agent_id, EventKind::Status, &heard.event_text())
                .await;
        }
        let ended = self.run(ui, task).await.map(|_| ());
        self.reports_left_unread().await;
        ended
    }

    fn run<'a>(
        &'a self,
        ui: &'a mut dyn UserInterface,
        task: TaskObject,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = JumabekResult<Ended>> + Send + 'a>>
    {
        self.run_as(ui, task, AgentState::Running)
    }

    fn run_as<'a>(
        &'a self,
        ui: &'a mut dyn UserInterface,
        task: TaskObject,
        starting: AgentState,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = JumabekResult<Ended>> + Send + 'a>>
    {
        let caller = task.agent_id.clone();
        let parent = crate::skill_layer::current_caller();
        Box::pin(crate::skill_layer::CALLER.scope(caller, async move {
            let _gate = self.restoring.read().await;
            let handle = self.register_task(&task, parent, starting).await;
            self.watched(ui, task, handle).await
        }))
    }

    fn run_registered<'a>(
        &'a self,
        ui: &'a mut dyn UserInterface,
        task: TaskObject,
        handle: crate::core::agents::Handle,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = JumabekResult<Ended>> + Send + 'a>>
    {
        let caller = task.agent_id.clone();
        Box::pin(crate::skill_layer::CALLER.scope(caller, self.watched(ui, task, handle)))
    }

    async fn register_task(
        &self,
        task: &TaskObject,
        parent: Option<String>,
        starting: AgentState,
    ) -> crate::core::agents::Handle {
        let kind = kind_of(task);

        let parent = match kind {
            AgentKind::Main => None,
            AgentKind::Job | AgentKind::Inbox => Some(self.session_id.clone()),
            AgentKind::Sub => parent,
        };

        self.agents
            .register(
                AgentEntry::new(&task.agent_id, &task.message)
                    .of_kind(kind)
                    .under(parent, task.depth)
                    .working_on(&task.task_id, serde_json::to_string(task).ok())
                    .starting_as(starting)
                    .belonging(
                        task.group.as_ref().map(|group| group.id.clone()),
                        task.role.clone(),
                    ),
            )
            .await
    }

    async fn watched(
        &self,
        ui: &mut dyn UserInterface,
        task: TaskObject,
        handle: crate::core::agents::Handle,
    ) -> JumabekResult<Ended> {
        let agent_id = task.agent_id.clone();
        let kind = kind_of(&task);

        self.note(
            &agent_id,
            EventKind::Status,
            &format!("started · {}", task.message.trim()),
        )
        .await;

        if kind == AgentKind::Main && task.grant.is_none() {
            self.kb_warm().await;
        }

        if kind == AgentKind::Main
            && let Some(offer) = self.scope_suggestion(&task).await
        {
            let _ = ui.show_status(&format!("knowledge · {}", offer)).await;
        }

        let outcome = crate::core::control::CANCEL
            .scope(handle.cancel.clone(), self.run_loop(ui, task))
            .await;

        let stopped = handle.cancel.is_cancelled();
        let state = match &outcome {
            _ if kind == AgentKind::Main => AgentState::Waiting,
            _ if stopped => AgentState::Stopped,
            Ok(ended) if ended.finished => AgentState::Finished,
            _ => AgentState::Failed,
        };
        self.agents.finished(&agent_id, state).await;
        if kind != AgentKind::Main {
            self.report_unanswered(&agent_id).await;
        }
        self.note(
            &agent_id,
            EventKind::Status,
            &closing_note(&outcome, stopped),
        )
        .await;

        outcome
    }

    pub fn agents(&self) -> Arc<AgentRegistry> {
        Arc::clone(&self.agents)
    }

    async fn run_loop(
        &self,
        ui: &mut dyn UserInterface,
        mut task: TaskObject,
    ) -> JumabekResult<Ended> {
        let mut last_message = String::new();
        let mut recent_calls: std::collections::VecDeque<String> =
            std::collections::VecDeque::new();
        let mut stagnation = Stagnation::default();

        let cancel = self
            .agents
            .handle(&task.agent_id)
            .map(|handle| handle.cancel);

        loop {
            if let Flow::Stop = self.checkpoint(&task).await {
                return Ok(Ended::stopped(STOPPED.to_string()));
            }

            task.mode = self.work_mode().await;
            self.agents.iteration(&task.agent_id, task.iteration).await;
            self.agents.doing(&task.agent_id, "thinking").await;

            if task.group.is_none()
                && let Some(id) = self.group_of(&task.agent_id).await
            {
                task.group = self.group_view(&id).await;
            }

            self.intake(&mut task).await;

            self.count_group_iteration(&task).await;

            let profile = self.profile_block(&task).await;
            let role = self.role_of(&task).await;
            let level = role.level;
            let target = target_for(&*self.config.read().await, level, role.model.as_deref());
            task.intelligence = if self.config.read().await.llm.intelligence.enabled() {
                Some(Standing {
                    level,
                    model: target.model.clone(),
                })
            } else {
                None
            };
            task.capabilities = role.actions().iter().map(|a| a.to_string()).collect();
            task.skills = self.skills_for(&task, &role).await;
            task.knowledge = self.knowledge_block(&role).await;
            let (context, token_limit) = {
                let config = self.config.read().await;
                let limit = context_limit_for(&config, level);
                (self.context.read().await.for_turn(limit, &role), limit)
            };
            let built = self.build_context(ui, &task, &context, &profile).await?;

            if built.trimmed_messages > 0 {
                ui.show_status(&format!(
                    "context {} tokens, trimmed: {} older messages hidden",
                    built.total_tokens, built.trimmed_messages
                ))
                .await?;
            } else if built.total_tokens * 2 > token_limit as usize {
                ui.show_status(&format!(
                    "context {} of {} tokens",
                    built.total_tokens, token_limit
                ))
                .await?;
            }

            let drawn_live = ui.streams() && task.depth == 0;
            let reply = tokio::select! {
                reply = self.ask_until_readable(ui, &task.agent_id, &built.messages, &target, drawn_live) => reply?,
                _ = async {
                    match &cancel {
                        Some(cancel) => cancel.cancelled().await,
                        None => std::future::pending::<()>().await,
                    }
                } => return Ok(Ended::stopped(STOPPED.to_string())),
            };
            if let Some(change) = &reply.response.topic_changed
                && sessions::owns_topics(&task)
                && let Err(e) = self.change_topic(&change.title).await
            {
                self.tell(format!("  x topic · not switched: {}", e));
            }

            self.log_turn(&task, &reply.response, &reply.raw_content)
                .await?;
            if !reply.response.message.trim().is_empty() {
                self.note(&task.agent_id, EventKind::Llm, &reply.response.message)
                    .await;
            }

            if let Err(e) = self
                .memory
                .log_usage(&TurnUsage {
                    agent_id: &task.agent_id,
                    task_id: &task.task_id,
                    role: &role.name,
                    model: &target.model,
                    protocol: target.protocol.id(),
                    reported: reply.usage.as_ref(),
                    estimated_in: built.total_tokens as u32,
                    estimated_out: crate::token_counter::count_message(
                        "assistant",
                        &reply.raw_content,
                    ) as u32,
                    composition: built.composition,
                })
                .await
            {
                self.tell(format!("  x tokens · not recorded: {}", e));
            }

            if let Some(counted) = reply.usage {
                let far_off = counted.billed_input().abs_diff(built.total_tokens as u32)
                    > built.total_tokens as u32 / 4;
                let cached = counted.cache_read.unwrap_or(0) > 0;

                if far_off || cached {
                    ui.show_status(&format!(
                        "tokens counted {} · guessed {}{}",
                        counted.describe(),
                        built.total_tokens,
                        if counted.says_anything_about_caching() {
                            ""
                        } else {
                            " (this endpoint reports no cache figures)"
                        }
                    ))
                    .await?;
                }
            }

            if !reply.response.message.trim().is_empty() && !sent_no_actions(&reply.response) {
                last_message = reply.response.message.clone();
                if task.depth == 0 {
                    if !drawn_live || reply.plain_text {
                        ui.show_reply(&reply.response.message, reply.response.lang)
                            .await?;
                    }
                } else {
                    ui.show_status(&format!("subagent · {}", first_line(&last_message)))
                        .await?;
                }
            }

            match self.run_actions(ui, &task, &reply.response).await? {
                StepOutcome::Finished => return Ok(Ended::done(last_message)),
                StepOutcome::Aborted(reason) => {
                    if task.depth == 0 {
                        ui.show_error(&reason).await?;
                    }
                    return Ok(Ended::stopped(reason));
                }
                StepOutcome::Continue(mut system_response) => {
                    let mut circling = false;
                    if let Some(fingerprint) = execute_fingerprint(&reply.response) {
                        recent_calls.push_back(fingerprint);
                        if recent_calls.len() > CIRCLING_REPEATS {
                            recent_calls.pop_front();
                        }
                        if is_circling(&recent_calls) {
                            recent_calls.clear();
                            circling = true;
                        }
                    } else {
                        recent_calls.clear();
                    }

                    match stagnation.observe(&reply.response) {
                        Pace::Stuck => {
                            if task.depth == 0 {
                                ui.show_error(STUCK_MESSAGE).await?;
                            }
                            return Ok(Ended::stopped(STUCK_MESSAGE.to_string()));
                        }
                        Pace::Repeating => circling = true,
                        Pace::Moving => {}
                    }

                    if circling {
                        system_response.push_str(CIRCLING_NOTE);
                    }

                    task.iteration += 1;
                    task.system_response = Some(system_response);
                }
            }
        }
    }

    async fn history_for(
        &self,
        task: &TaskObject,
    ) -> JumabekResult<Vec<crate::memory::StoredMessage>> {
        if let Some(origin) = &task.origin {
            return self
                .memory
                .thread(&thread_key(origin), THREAD_MESSAGES)
                .await;
        }

        if reads_the_whole_session(task) {
            return self.memory.session_without_agents().await;
        }

        Ok(own_messages(
            self.memory.task_messages(&task.task_id).await?,
            &task.task_id,
        ))
    }

    async fn profile_block(&self, task: &TaskObject) -> crate::core::context::Profile {
        let root = std::env::current_dir()
            .ok()
            .and_then(|cwd| crate::core::project::find_root(&cwd));
        self.profile_block_in(task, root.as_deref()).await
    }

    async fn profile_block_in(
        &self,
        task: &TaskObject,
        root: Option<&std::path::Path>,
    ) -> crate::core::context::Profile {
        let project = self.project.read().await.clone();
        let facts = self
            .memory
            .facts_for(&task.message, project.as_deref())
            .await
            .unwrap_or_default();

        let (pinned, fetched): (Vec<_>, Vec<_>) = facts.into_iter().partition(|fact| fact.pinned);

        let mut stable = profile::block(&pinned, &profile::read_notes());

        let knowledge = root
            .map(crate::core::project::context_block)
            .unwrap_or_default();
        if !knowledge.is_empty() {
            stable = if stable.is_empty() {
                knowledge
            } else {
                format!("{}\n\n{}", stable, knowledge)
            };
        }

        let fragment = self.role_prompt(task.role.as_ref()).await;
        if !fragment.trim().is_empty() {
            let named = format!(
                "You are working as the {}.\n{}",
                task.role.as_deref().unwrap_or("agent"),
                fragment.trim()
            );
            stable = if stable.is_empty() {
                named
            } else {
                format!("{}\n\n{}", stable, named)
            };
        }

        crate::core::context::Profile {
            stable,
            volatile: profile::fetched_block(&fetched),
        }
    }

    async fn ask_once(
        &self,
        ui: &mut dyn UserInterface,
        sent: &[crate::core::task::LlmMessage],
        target: &crate::core::llm::RequestTarget,
        live: bool,
    ) -> Result<crate::core::llm::LlmReply, crate::core::llm::Failed> {
        let client = self.llm.read().await.clone();

        if !live {
            return client.ask_as(sent, target).await;
        }

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        let mut whole = String::new();
        let mut asking = Box::pin(client.ask_watched(sent, target, Some(tx)));

        ui.stream_begin().await?;

        let outcome = loop {
            tokio::select! {
                biased;

                Some(fresh) = rx.recv() => {
                    whole.push_str(&fresh);
                    ui.stream_update(&whole).await?;
                }

                reply = &mut asking => break reply,
            }
        };

        match &outcome {
            Ok(reply)
                if !reply.response.message.trim().is_empty()
                    && !sent_no_actions(&reply.response) =>
            {
                ui.stream_end_reply(Some(&reply.response.message), reply.response.lang)
                    .await?
            }
            _ => ui.stream_end(None).await?,
        }

        outcome
    }

    async fn ask_until_readable(
        &self,
        ui: &mut dyn UserInterface,
        agent_id: &str,
        messages: &[crate::core::task::LlmMessage],
        target: &RequestTarget,
        live: bool,
    ) -> JumabekResult<crate::core::llm::LlmReply> {
        let mut attempt = 0;

        loop {
            let mut sent = messages.to_vec();
            if attempt > 0 {
                sent.push(crate::core::task::LlmMessage::new(
                    "system",
                    PARSE_CORRECTION,
                ));
            }

            let failed = match self.ask_once(ui, &sent, target, live).await {
                Ok(reply) => return Ok(reply),
                Err(failed) => failed,
            };

            let JumabekError::ParseError(detail) = &failed.error else {
                return Err(failed.error);
            };

            self.note_unreadable(agent_id, target, &failed).await;

            if attempt < PARSE_RETRIES {
                attempt += 1;
                ui.show_status(&format!(
                    "unreadable answer, asking again ({}/{}): {}",
                    attempt,
                    PARSE_RETRIES,
                    first_line(detail)
                ))
                .await?;
                continue;
            }

            if let Some(raw) = &failed.raw
                && let Some(response) = crate::core::llm::plain_text_answer(raw)
            {
                self.note(agent_id, EventKind::Status, PLAIN_TEXT_NOTE)
                    .await;
                ui.show_status(PLAIN_TEXT_NOTE).await?;
                return Ok(crate::core::llm::LlmReply {
                    raw_content: response.message.clone(),
                    response,
                    usage: None,
                    plain_text: true,
                });
            }

            return Err(failed.error);
        }
    }

    async fn note_unreadable(
        &self,
        agent_id: &str,
        target: &RequestTarget,
        failed: &crate::core::llm::Failed,
    ) {
        let raw = failed.raw.as_deref().unwrap_or("");
        self.note(
            agent_id,
            EventKind::Status,
            &format!(
                "unreadable answer · protocol {} · mode {} · host {} · model {} · output: {}",
                target.protocol.id(),
                failed.mode,
                target.host(),
                target.model,
                raw.chars().take(UNREADABLE_PREVIEW).collect::<String>()
            ),
        )
        .await;
    }

    async fn new_task(&self, task_id: &str, request: String) -> TaskObject {
        let max_fix_iterations = self.config.read().await.agent.max_fix_iterations;

        TaskObject {
            task_id: task_id.to_string(),
            agent_id: self.session_id.clone(),
            parent_task_id: None,
            message: request,
            system_info: system_info(),
            system_response: None,
            skills: self.skill_descriptions().await,
            capabilities: CAPABILITIES.iter().map(|c| c.to_string()).collect(),
            constraints: Constraints { max_fix_iterations },
            iteration: 0,
            fix_iteration: 0,
            depth: 0,
            role: Some(roles::ORCHESTRATOR.to_string()),
            group: None,
            grant: None,
            origin: None,
            intelligence: None,
            interface_mode: *self.mode.read().await,
            mode: self.work_mode().await,
            unattended: false,
            knowledge: None,
            speaker: None,
        }
    }

    async fn new_child_task(
        &self,
        parent: &TaskObject,
        request: &str,
        role: &str,
        group_id: Option<String>,
    ) -> TaskObject {
        let mut child = self
            .new_task(&uuid::Uuid::new_v4().to_string(), request.to_string())
            .await;
        child.agent_id = uuid::Uuid::new_v4().to_string();
        child.parent_task_id = Some(parent.task_id.clone());
        child.depth = parent.depth + 1;
        child.mode = parent.mode;
        child.unattended = parent.unattended
            || matches!(kind_of(parent), AgentKind::Job | AgentKind::Inbox)
            || control::unattended();

        child.grant = match self.role_grant(role).await {
            Some(from_role) => Some(match &parent.grant {
                Some(inherited) => inherited.narrow(&from_role),
                None => from_role,
            }),
            None => parent.grant.clone(),
        };

        child.role = Some(if role.trim().is_empty() {
            roles::DOER.to_string()
        } else {
            role.trim().to_string()
        });

        if let Some(id) = group_id {
            self.join_group(&child.agent_id, &id).await;
            child.group = self.group_view(&id).await;
        }

        child
    }

    async fn count_group_iteration(&self, task: &TaskObject) {
        let Some(group) = &task.group else {
            return;
        };

        if let Err(e) = self.board.spend(&group.id).await {
            self.tell(format!("  x board · {}", e));
        }
    }

    async fn use_board(
        &self,
        task: &TaskObject,
        kind: &str,
        to: &str,
        body: &str,
        entry: i64,
        state: &str,
    ) -> String {
        let Some(group) = &task.group else {
            return "[BOARD ERROR] you are not working in a group, so there is no board. \
                    Spawn an agent to open one."
                .to_string();
        };

        if entry > 0 {
            let Some(wanted) = crate::core::board::EntryState::parse(state) else {
                return format!(
                    "[BOARD ERROR] '{}' is not a state. Use claimed or done.",
                    state
                );
            };

            use crate::core::board::Moved;
            return match self
                .board
                .move_entry(&group.id, entry, &task.agent_id, wanted)
                .await
            {
                Ok(Moved::Done) => format!("[BOARD] #{} is now {}", entry, wanted.as_str()),
                Ok(Moved::NoSuchEntry) => format!(
                    "[BOARD ERROR] there is no entry #{} on your group's board",
                    entry
                ),
                Ok(Moved::HeldBy { owner, state }) => format!(
                    "[BOARD REFUSED] #{} is already {} by {}. Only they, or the agent that \
                     opened the group, may move it. Take another entry.",
                    entry,
                    state.as_str(),
                    short_id(&owner)
                ),
                Err(e) => format!("[BOARD ERROR] {}", e),
            };
        }

        if body.trim().is_empty() {
            return "[BOARD ERROR] an entry needs a body".to_string();
        }

        let Some(wanted) = crate::core::board::Kind::parse(kind) else {
            return format!(
                "[BOARD ERROR] '{}' is not a kind. Use task, finding, decision or question.",
                kind
            );
        };

        let addressee = if to.trim().is_empty() {
            crate::core::board::EVERYONE
        } else {
            to.trim()
        };

        match self
            .board
            .post(&group.id, &task.agent_id, addressee, wanted, body)
            .await
        {
            Ok(id) => {
                let told = self
                    .tell_board_members(task, &group.id, id, wanted, addressee, body)
                    .await;
                format!(
                    "[BOARD] wrote #{} as a {}; {} told",
                    id,
                    wanted.as_str(),
                    told
                )
            }
            Err(e) => format!("[BOARD ERROR] {}", e),
        }
    }

    async fn read_board(
        &self,
        task: &TaskObject,
        group: &crate::core::task::GroupView,
        query: &str,
        limit: u32,
    ) -> String {
        let size = (limit as usize).clamp(1, BOARD_PAGE_MAX);
        let mut words = query.split_whitespace();
        let history = words
            .next()
            .is_some_and(|w| w.eq_ignore_ascii_case("history") || w.eq_ignore_ascii_case("all"));
        let page = words
            .next()
            .and_then(|n| n.parse::<usize>().ok())
            .unwrap_or(1)
            .max(1)
            - 1;

        let header = format!(
            "group {} · {} · with {}",
            group.id,
            first_line(&group.goal),
            if group.members.is_empty() {
                "nobody yet".to_string()
            } else {
                group.members.join(", ")
            }
        );

        if history {
            return match self.board.history_page(&group.id, page, size).await {
                Ok((entries, total)) => format!(
                    "[BOARD] {} · history page {} of {} entries ({} per page; \
                     query 'history {}' goes further back)\n{}",
                    header,
                    page + 1,
                    total,
                    size,
                    page + 2,
                    crate::core::board::as_text(&entries, &task.agent_id, task.role.as_deref())
                ),
                Err(e) => format!("[ERROR] the board: {}", e),
            };
        }

        let seen = self
            .board
            .cursor(&task.agent_id, &group.id)
            .await
            .unwrap_or(0);
        match self.board.entries_after(&group.id, seen, size + 1).await {
            Ok(mut entries) => {
                let more = entries.len() > size;
                entries.truncate(size);
                if let Some(last) = entries.last() {
                    let _ = self
                        .board
                        .set_cursor(&task.agent_id, &group.id, last.id)
                        .await;
                }
                format!(
                    "[BOARD] {} · new since you last looked{}\n{}",
                    header,
                    if more {
                        ", and there is more: read again"
                    } else {
                        ""
                    },
                    if entries.is_empty() {
                        "nothing new (query 'history' reads the whole board)".to_string()
                    } else {
                        crate::core::board::as_text(&entries, &task.agent_id, task.role.as_deref())
                    }
                )
            }
            Err(e) => format!("[ERROR] the board: {}", e),
        }
    }

    async fn tell_board_members(
        &self,
        task: &TaskObject,
        group_id: &str,
        entry: i64,
        kind: crate::core::board::Kind,
        addressee: &str,
        body: &str,
    ) -> usize {
        let mut told = 0;
        for member in self.agents.snapshot().await {
            if member.agent_id == task.agent_id || member.state.is_over() {
                continue;
            }
            let in_group = member.group_id.as_deref() == Some(group_id)
                || self.group_of(&member.agent_id).await.as_deref() == Some(group_id);
            let meant = addressee == crate::core::board::EVERYONE
                || addressee == member.agent_id
                || member.role.as_deref() == Some(addressee);
            if !in_group || !meant {
                continue;
            }

            let line = first_line(body);
            let excerpt = match line.char_indices().nth(BOARD_EXCERPT_CHARS) {
                Some((at, _)) => format!("{}…", &line[..at]),
                None => line,
            };
            let sent = self
                .deliver(
                    NewMail::new(
                        member.agent_id.clone(),
                        mailbox::SYSTEM,
                        MailKind::Notify,
                        format!(
                            "[BOARD #{} {} from {} to {}] {}\n(RequestData source 'board' reads it \
                             in full.)",
                            entry,
                            kind.as_str(),
                            short_id(&task.agent_id),
                            if addressee == crate::core::board::EVERYONE {
                                "everyone".to_string()
                            } else {
                                short_id(addressee)
                            },
                            excerpt
                        ),
                    )
                    .confined(control::is_confined(task)),
                )
                .await;
            if sent.is_ok() {
                told += 1;
            }
        }
        told
    }

    async fn ask_agent(&self, task: &TaskObject, to: &str, message: &str, wait_sec: u64) -> String {
        let Some(group) = &task.group else {
            return "[ASK ERROR] you can only talk to agents in your own group, and you are \
                    not in one."
                .to_string();
        };

        if message.trim().is_empty() {
            return "[ASK ERROR] say something".to_string();
        }

        let members = self.agents.snapshot().await;
        let Some(target) = members.iter().find(|entry| {
            entry.group_id.as_deref() == Some(group.id.as_str())
                && entry.agent_id != task.agent_id
                && (entry.agent_id == to.trim() || entry.role.as_deref() == Some(to.trim()))
        }) else {
            return format!(
                "[ASK ERROR] nobody called '{}' is in your group. In it right now: {}",
                to,
                if group.members.is_empty() {
                    "only you".to_string()
                } else {
                    group.members.join(", ")
                }
            );
        };

        let question = short_id(&uuid::Uuid::new_v4().to_string());
        if let Err(e) = self
            .questions
            .ask(&question, &task.agent_id, &target.agent_id, message.trim())
            .await
        {
            return format!("[ASK ERROR] the question was not kept: {}", e);
        }

        let sent = self
            .deliver(
                NewMail::new(
                    target.agent_id.clone(),
                    mailbox::SYSTEM,
                    MailKind::Notify,
                    format!(
                        "[QUESTION {} from {}{}] {}\nAnswer with AnswerAgent {{\"question_id\":\"{}\",\
                         \"text\":\"...\"}}; it goes straight back to whoever asked. Put anything \
                         the group should keep on the board.",
                        question,
                        short_id(&task.agent_id),
                        match &task.role {
                            Some(role) => format!(" the {}", role),
                            None => String::new(),
                        },
                        message.trim(),
                        question
                    ),
                )
                .narrowing(task.grant.clone())
                .confined(control::is_confined(task)),
            )
            .await;
        if let Err(why) = sent {
            let _ = self.questions.give_up(&question).await;
            return why;
        }

        if wait_sec > 0 {
            let cap = self.config.read().await.inbox.ask_timeout_sec;
            let patience = std::time::Duration::from_secs(wait_sec.min(cap.max(1)));
            return match self.questions.wait_for(&question, patience).await {
                Some(q) if q.state == crate::core::questions::QuestionState::Answered => format!(
                    "[ANSWER to question {} from {}] {}",
                    question,
                    short_id(&target.agent_id),
                    q.answer.unwrap_or_default()
                ),
                Some(_) => format!(
                    "[ASK UNDELIVERABLE] question {}: {} ended without answering.",
                    question,
                    short_id(&target.agent_id)
                ),
                None => format!(
                    "[ASK] question {} to {} is still unanswered after {}s. Carry on; the answer \
                     reaches you by mail when it comes, or RequestData source 'questions' shows \
                     where it stands.",
                    question,
                    short_id(&target.agent_id),
                    patience.as_secs()
                ),
            };
        }

        format!(
            "[ASK] question {} sent to {}. Its answer reaches you by mail on a later turn, and \
             you are told if it ends without answering; RequestData source 'questions' shows \
             where it stands. It works under your rights as well as its own while it answers.",
            question,
            short_id(&target.agent_id)
        )
    }

    async fn answer_agent(&self, task: &TaskObject, question_id: &str, text: &str) -> String {
        let id = question_id.trim().trim_start_matches('#');
        if text.trim().is_empty() {
            return "[ANSWER ERROR] say what the answer is".to_string();
        }

        let Ok(Some(found)) = self.questions.get(id).await else {
            return format!(
                "[ANSWER ERROR] there is no question '{}'. {}",
                id,
                self.questions_text(&task.agent_id).await
            );
        };
        if found.to != task.agent_id {
            return format!("[ANSWER ERROR] question {} was not put to you.", id);
        }

        let answered = match self.questions.answer(id, &task.agent_id, text.trim()).await {
            Ok(Some(answered)) => answered,
            Ok(None) => {
                return format!(
                    "[ANSWER ERROR] question {} is already {}.",
                    id,
                    found.state.as_str()
                );
            }
            Err(e) => return format!("[ANSWER ERROR] {}", e),
        };

        if self.questions.is_awaited(id) {
            return format!(
                "[ANSWER] question {} answered; {} was waiting and has it now.",
                id,
                short_id(&answered.from)
            );
        }

        let sent = self
            .deliver(
                NewMail::new(
                    answered.from.clone(),
                    mailbox::SYSTEM,
                    MailKind::Notify,
                    format!(
                        "[ANSWER to question {} from {}{}] {}",
                        id,
                        short_id(&task.agent_id),
                        match &task.role {
                            Some(role) => format!(" the {}", role),
                            None => String::new(),
                        },
                        text.trim()
                    ),
                )
                .confined(control::is_confined(task)),
            )
            .await;
        match sent {
            Ok(()) => format!(
                "[ANSWER] question {} answered; it is in {}'s mailbox.",
                id,
                short_id(&answered.from)
            ),
            Err(why) => format!(
                "[ANSWER] question {} answered, but the asker cannot read it: {}",
                id, why
            ),
        }
    }

    pub(super) async fn questions_text(&self, agent: &str) -> String {
        match self.questions.involving(agent).await {
            Ok(all) => crate::core::questions::as_text(&all, agent),
            Err(e) => format!("(questions unreadable: {})", e),
        }
    }

    async fn report_unanswered(&self, agent_id: &str) {
        let Ok(lost) = self.questions.abandon(agent_id).await else {
            return;
        };
        for question in lost {
            self.leave_report(
                &question.from,
                format!(
                    "[UNDELIVERABLE] question {} to {} was never answered: it ended first. \
                     Ask someone else or do without. The question was: {}",
                    question.id,
                    short_id(agent_id),
                    first_line(&question.text)
                ),
                false,
            )
            .await;
        }
    }

    async fn ask_upward(
        &self,
        task: &TaskObject,
        ask: crate::core::asking::Ask,
    ) -> Option<crate::core::asking::Reply> {
        use crate::core::asking::Wanted;

        let wanted = Wanted {
            id: short_id(&uuid::Uuid::new_v4().to_string()),
            asked_by: task.agent_id.clone(),
            role: task.role.clone(),
            ask,
            user_only: false,
        };

        let id = wanted.id.clone();
        let said = wanted.line();
        let how = wanted.how_to_answer();
        let tag = if wanted.wants_words() {
            "QUESTION ASKED"
        } else {
            "PERMISSION ASKED"
        };
        let answer = self.waiting.open(wanted).await;

        self.tell(format!("{}  ? {} · {}", BELL, said, how));

        if let Some(parent) = self.parent_of(&task.agent_id).await {
            self.leave_report(
                &parent,
                format!(
                    "[{}] {}. You spawned it, so this is yours to settle: answer with Decide, \
                     or put it to the user yourself first if you are not sure. It is stopped \
                     until you do.\n  id: {}",
                    tag, said, id
                ),
                control::is_confined(task),
            )
            .await;
        }

        let patience =
            std::time::Duration::from_secs(self.config.read().await.inbox.ask_timeout_sec.max(30));

        self.wait_for_an_answer(answer, &id, &said, &how, patience)
            .await
    }

    async fn wait_for_an_answer(
        &self,
        answer: tokio::sync::oneshot::Receiver<crate::core::asking::Reply>,
        id: &str,
        said: &str,
        how: &str,
        patience: std::time::Duration,
    ) -> Option<crate::core::asking::Reply> {
        let mut answer = answer;
        let remind_after = patience.saturating_sub(REMIND_BEFORE_GIVING_UP);

        let waited = tokio::select! {
            reply = &mut answer => return reply.ok(),
            _ = tokio::time::sleep(remind_after) => remind_after,
        };

        let left = patience.saturating_sub(waited);
        self.tell(format!(
            "{}  ? still waiting · {} · {} · giving up in {}s",
            BELL,
            said,
            how,
            left.as_secs()
        ));

        match tokio::time::timeout(left, answer).await {
            Ok(Ok(reply)) => Some(reply),
            _ => {
                self.waiting.close(id).await;
                self.tell(format!(
                    "{}  x nobody answered in {}s, so it went unanswered: {}. Whoever asked \
                     carried on without it.",
                    BELL,
                    patience.as_secs(),
                    said
                ));
                None
            }
        }
    }

    pub async fn decide(&self, id: &str, reply: crate::core::asking::Reply) -> Option<String> {
        let wanted = self.waiting.answer(id, reply).await?;
        Some(wanted.line())
    }

    pub async fn outstanding(&self) -> Vec<crate::core::asking::Wanted> {
        self.waiting.outstanding().await
    }

    async fn may_settle(&self, task: &TaskObject, wanted: &crate::core::asking::Wanted) -> bool {
        if wanted.user_only {
            return false;
        }
        if !self.user_is_behind(task).await {
            return false;
        }
        if self.parent_of(&wanted.asked_by).await.as_deref() == Some(task.agent_id.as_str()) {
            return true;
        }
        kind_of(task) == AgentKind::Main
    }

    async fn user_is_behind(&self, task: &TaskObject) -> bool {
        if control::unattended() || task.unattended {
            return false;
        }
        let mut at = Some(task.agent_id.clone());
        for _ in 0..16 {
            let Some(id) = at else { break };
            let Some(entry) = self.agents.get(&id).await else {
                if id.starts_with("job:") || id.starts_with("inbox:") {
                    return false;
                }
                break;
            };
            if matches!(entry.kind, AgentKind::Job | AgentKind::Inbox) {
                return false;
            }
            at = entry.parent_id;
        }
        true
    }

    async fn asks_the_user(&self, task: &TaskObject) -> bool {
        task.depth > 0 && task.mode == WorkMode::Manual && self.user_is_behind(task).await
    }

    async fn ask_the_user(
        &self,
        task: &TaskObject,
        ask: crate::core::asking::Ask,
    ) -> Option<crate::core::asking::Reply> {
        use crate::core::asking::Wanted;

        let wanted = Wanted {
            id: short_id(&uuid::Uuid::new_v4().to_string()),
            asked_by: task.agent_id.clone(),
            role: task.role.clone(),
            ask,
            user_only: true,
        };

        let id = wanted.id.clone();
        let said = wanted.line();
        let how = wanted.how_to_answer();
        let answer = self.waiting.open(wanted).await;

        self.tell(format!("{}  ? {} · {}", BELL, said, how));
        self.note(
            &task.agent_id,
            EventKind::Status,
            &format!("WAITING FOR THE USER #{} · {} · {}", id, said, how),
        )
        .await;

        let reply = tokio::select! {
            reply = answer => reply.ok(),
            _ = crate::core::control::cancelled_here() => None,
        };

        self.waiting.close(&id).await;
        reply
    }

    async fn outstanding_for(&self, task: &TaskObject) -> Vec<crate::core::asking::Wanted> {
        let mut mine = Vec::new();
        for wanted in self.waiting.outstanding().await {
            if self.may_settle(task, &wanted).await {
                mine.push(wanted);
            }
        }
        mine
    }

    async fn expand_grant(
        &self,
        ui: &mut dyn UserInterface,
        task: &TaskObject,
        wanted: &Grant,
        why: &str,
        critical: bool,
    ) -> JumabekResult<String> {
        let ceiling = self.config.read().await.grants.ceiling.clone();
        let verdict = decide_grant(
            task.grant.as_ref(),
            wanted,
            &ceiling,
            critical,
            task.depth == 0,
        );

        if let Some((outcome, by)) = verdict.recorded() {
            self.audit(&task.agent_id, wanted, why, outcome, by).await;
        }

        match verdict {
            Verdict::NotUnderGrant => {
                return Ok(
                    "[RIGHTS] you are not working under a restricted grant; nothing is \
                     being withheld from you."
                        .to_string(),
                );
            }

            Verdict::NothingAsked => {
                return Ok("[RIGHTS ERROR] name what you need".to_string());
            }

            Verdict::AboveCeiling => {
                return Ok(format!(
                    "[RIGHTS REFUSED] {} is above the ceiling set in config.toml, which nothing \
                     at runtime can raise. The ceiling allows {}. Finish without it or report \
                     that you could not.",
                    wanted.describe(),
                    ceiling.describe()
                ));
            }

            Verdict::SentUpward => {
                if let Some(parent) = self.parent_of(&task.agent_id).await {
                    self.leave_report(
                        &parent,
                        format!(
                            "[RIGHTS] {} needs {} and calls it critical: {}. Nobody was there \
                             to ask. Decide it, or put it to the user.",
                            short_id(&task.agent_id),
                            wanted.describe(),
                            why
                        ),
                        control::is_confined(task),
                    )
                    .await;
                }

                return Ok(format!(
                    "[RIGHTS QUEUED] nobody is at the keyboard, so {} has gone up to whoever \
                     spawned you. Carry on with what you have; do not wait.",
                    wanted.describe()
                ));
            }

            Verdict::GrantedByMainAgent => {
                self.widen_grant(task, wanted, "widened to").await;

                return Ok(format!(
                    "[RIGHTS] granted {} — it was inside the ceiling and you did not call it \
                     critical. It applies from your next turn.",
                    wanted.describe()
                ));
            }

            Verdict::PutToTheUser => {}
        }

        {
            let auto = task.mode.grants_permission_requests();
            let allowed = auto
                || ui
                    .ask_permission(
                        &format!("widen its own rights to {}", wanted.describe()),
                        why,
                        "high",
                    )
                    .await?;

            self.audit(
                &task.agent_id,
                wanted,
                why,
                if allowed { "granted" } else { "refused" },
                if auto { "user (auto mode)" } else { "user" },
            )
            .await;

            if !allowed {
                return Ok(format!(
                    "[RIGHTS REFUSED] the user said no to {}. Finish without it.",
                    wanted.describe()
                ));
            }

            self.widen_grant(task, wanted, "the user granted").await;
            Ok(format!("[RIGHTS] granted {}", wanted.describe()))
        }
    }

    async fn widen_grant(&self, task: &TaskObject, wanted: &Grant, said: &str) {
        let _ = self
            .deliver(
                NewMail::new(
                    task.agent_id.clone(),
                    mailbox::SYSTEM,
                    MailKind::Notify,
                    format!("[RIGHTS] {} {}", said, wanted.describe()),
                )
                .widening(wanted.clone()),
            )
            .await;
    }

    async fn audit(&self, who: &str, wanted: &Grant, why: &str, verdict: &str, by: &str) {
        if let Err(e) = self
            .board
            .audit(who, &wanted.describe(), why, verdict, by)
            .await
        {
            self.tell(format!("  x rights · the record was not written: {}", e));
        }
    }

    async fn parent_of(&self, agent_id: &str) -> Option<String> {
        self.agents
            .get(agent_id)
            .await
            .and_then(|entry| entry.parent_id)
    }

    async fn role_exists(&self, name: &str) -> bool {
        roles::resolve(&*self.config.read().await, name).is_some()
    }

    async fn role_names(&self) -> String {
        roles::names(&*self.config.read().await).join(", ")
    }

    async fn role_grant(&self, name: &str) -> Option<Grant> {
        let name = name.trim();
        if name.is_empty() {
            return None;
        }
        roles::resolve(&*self.config.read().await, name)?.grant
    }

    async fn role_prompt(&self, name: Option<&String>) -> String {
        let Some(name) = name else {
            return String::new();
        };
        roles::resolve(&*self.config.read().await, name)
            .map(|role| role.prompt)
            .unwrap_or_default()
    }

    async fn group_for(&self, task: &TaskObject) -> Option<String> {
        if let Some(group) = &task.group {
            return Some(group.id.clone());
        }

        let id = format!("g-{}", &task.task_id[..task.task_id.len().min(8)]);
        if let Err(e) = self
            .board
            .open_group(&id, &task.message, &task.agent_id)
            .await
        {
            self.tell(format!("  x board · could not open a group: {}", e));
            return None;
        }

        self.join_group(&task.agent_id, &id).await;
        Some(id)
    }

    async fn join_group(&self, agent_id: &str, group_id: &str) {
        self.memberships
            .write()
            .await
            .insert(agent_id.to_string(), group_id.to_string());
    }

    async fn group_of(&self, agent_id: &str) -> Option<String> {
        self.memberships.read().await.get(agent_id).cloned()
    }

    async fn group_view(&self, id: &str) -> Option<crate::core::task::GroupView> {
        let group = self.board.group(id).await.ok().flatten()?;
        Some(crate::core::task::GroupView {
            id: group.id,
            goal: group.goal,
            members: self
                .agents
                .snapshot()
                .await
                .into_iter()
                .filter(|entry| entry.group_id.as_deref() == Some(id))
                .map(|entry| match entry.role {
                    Some(role) => format!("{} ({})", entry.agent_id, role),
                    None => entry.agent_id,
                })
                .collect(),
        })
    }

    async fn skill_descriptions(&self) -> Vec<TaskObjectSkill> {
        let registry = self.registry.read().await;
        let expanded = self.expanded.read().await;

        catalog(&registry, &expanded, roles::Calls::Any, None)
    }

    async fn skills_for(&self, task: &TaskObject, role: &roles::Role) -> Vec<TaskObjectSkill> {
        let registry = self.registry.read().await;
        let expanded = self.expanded.read().await;

        role_catalog(&registry, &expanded, role, task.grant.as_ref())
    }

    async fn expand_skill(&self, name: &str) -> bool {
        if self.registry.read().await.get(name).is_none() {
            return false;
        }
        self.expanded.write().await.insert(name.to_string());
        true
    }

    async fn log_turn(
        &self,
        task: &TaskObject,
        response: &AgentResponse,
        raw_content: &str,
    ) -> JumabekResult<()> {
        let mut recorded_task = task.clone();
        if let Some(text) = &mut recorded_task.system_response {
            *text = setup::withhold_secret_values(text);
        }
        let task = &recorded_task;
        let raw_content = &setup::withhold_written_secrets(raw_content);
        let sent = match &task.system_response {
            Some(response) => truncate_for_index(response),
            None => task.message.clone(),
        };
        let task_json = serde_json::to_string(task)
            .map_err(|e| JumabekError::ParseError(format!("cannot encode task object: {}", e)))?;
        let level = task.intelligence.as_ref().map(|s| s.level.id().to_string());
        let chat = in_the_chat(task);
        let typed = chat && task.system_response.is_none() && !control::self_started();
        let answered = chat && !response.message.trim().is_empty() && !sent_no_actions(response);

        self.memory
            .log(
                NewMessage::new(Role::User, sent)
                    .task(&task.task_id)
                    .parent(task.parent_task_id.clone())
                    .raw(task_json)
                    .shown_as(typed.then_some(ChatKind::Said)),
            )
            .await?;

        self.memory
            .log(
                NewMessage::new(Role::Assistant, response.message.clone())
                    .task(&task.task_id)
                    .parent(task.parent_task_id.clone())
                    .level(level)
                    .raw(raw_content.to_string())
                    .shown_as(answered.then_some(ChatKind::Reply)),
            )
            .await?;

        Ok(())
    }

    async fn run_actions(
        &self,
        ui: &mut dyn UserInterface,
        task: &TaskObject,
        response: &AgentResponse,
    ) -> JumabekResult<StepOutcome> {
        let plan = planner::plan(&response.actions);

        if plan.parallel_groups() > 0 {
            ui.show_status(&format!("plan: {}", plan.describe()))
                .await?;
        }

        let mut results: Vec<String> = Vec::new();
        let mut recorded = 0;

        for stage in &plan.stages {
            for result in &results[recorded..] {
                let result = setup::withhold_secret_values(result);
                self.note(&task.agent_id, EventKind::Result, &result).await;
            }
            recorded = results.len();

            if let Flow::Stop = self.checkpoint(task).await {
                return Ok(StepOutcome::Aborted(STOPPED.to_string()));
            }

            let mut refused = false;
            for action in stage_actions(stage) {
                if let Some(refusal) = refuse_outside_grant(task, action) {
                    results.push(refusal);
                    refused = true;
                } else if let Some(refusal) = self.refuse_by_mode(task, action).await {
                    results.push(refusal);
                    refused = true;
                }
            }

            if refused {
                continue;
            }

            for action in stage_actions(stage) {
                let ActionType::ExecuteModule {
                    module,
                    method,
                    args,
                    ..
                } = action
                else {
                    continue;
                };

                let flagged = safety::classify(args);

                if task.mode.refuses_safety_matches() {
                    if let Some(verdict) = flagged {
                        results.push(format!(
                            "[REFUSED] a safety rule stops this ({}) and in {} mode that is \
                             final: nobody is asked. It was not run: {}",
                            verdict.reason, task.mode, args
                        ));
                        refused = true;
                    }
                    continue;
                }

                if let Some(outcome) = self.check_safety(ui, task, module, method, args).await? {
                    return Ok(outcome);
                }

                if flagged.is_none()
                    && task.mode.confirms_every_command()
                    && (!nobody_to_ask(task) || self.asks_the_user(task).await)
                    && !self.confirm_command(ui, task, module, method, args).await?
                {
                    results.push(format!(
                        "[PERMISSION ERROR] the user did not allow {}::{}. It was not run.",
                        module, method
                    ));
                    refused = true;
                }
            }

            if refused {
                continue;
            }

            if let planner::Stage::Parallel(list) = stage {
                self.agents
                    .doing(
                        &task.agent_id,
                        &format!("{} steps at once", stage_actions(stage).len()),
                    )
                    .await;

                self.note(
                    &task.agent_id,
                    EventKind::Action,
                    &format!("{} steps at once", stage_actions(stage).len()),
                )
                .await;

                match self.run_parallel(ui, task, list).await? {
                    Ok(mut batch) => results.append(&mut batch),
                    Err(outcome) => return Ok(outcome),
                }
                continue;
            }

            let action = stage_actions(stage)[0];
            self.agents.doing(&task.agent_id, &action.label()).await;
            self.note(&task.agent_id, EventKind::Action, &action.label())
                .await;

            match action {
                ActionType::RespondToUser => {}

                ActionType::ExecuteModule {
                    module,
                    method,
                    args,
                    ..
                } => {
                    self.expand_skill(module).await;
                    ui.show_status(&format!("{} · {}", module, method)).await?;

                    let registry = self.registry.read().await;
                    let Some(skill) = registry.get(module) else {
                        drop(registry);
                        results.push(format!(
                            "[ERROR] unknown skill '{}'. Available: {}",
                            module,
                            self.available_names().await
                        ));
                        continue;
                    };

                    if let Some(needed) = self.setup_needed(skill.get_metadata()).await {
                        drop(registry);
                        if !self.user_is_behind(task).await {
                            self.tell(format!(
                                "{}  background task: {}",
                                BELL,
                                needed.replace("[SETUP NEEDED] ", "")
                            ));
                        }
                        results.push(needed);
                        continue;
                    }

                    match run_stoppably(skill.execute(method, args)).await {
                        Ok(output) => {
                            let text = render_output(output);
                            self.memory
                                .log(call_row(task, module, method, &text))
                                .await?;
                            results.push(format!("[{}::{}] {}", module, method, text));
                        }
                        Err(err) => {
                            let wrapped = JumabekError::SkillError(err);
                            self.memory
                                .log(call_row(task, module, method, &wrapped.to_string()))
                                .await?;

                            if !wrapped.is_recoverable() {
                                return Ok(StepOutcome::Aborted(wrapped.to_string()));
                            }
                            results.push(format!("[{}::{}] {}", module, method, wrapped));
                        }
                    }
                }

                ActionType::PermissionRequest {
                    action,
                    description,
                    risk_level,
                } => {
                    if task.mode.grants_permission_requests() {
                        self.memory
                            .log(
                                NewMessage::new(
                                    Role::System,
                                    format!("permission granted automatically for '{}'", action),
                                )
                                .task(&task.task_id),
                            )
                            .await?;
                        results.push(format!("[PERMISSION] granted: {} (auto mode)", action));
                        continue;
                    }

                    self.agents.waiting(&task.agent_id, true).await;

                    let allowed = if nobody_to_ask(task) {
                        use crate::core::asking::Ask;
                        let asked = Ask::Permission {
                            action: action.clone(),
                            description: description.clone(),
                            risk_level: risk_level.clone(),
                        };
                        let reply = if self.asks_the_user(task).await {
                            self.ask_the_user(task, asked).await
                        } else {
                            self.ask_upward(task, asked).await
                        };
                        crate::core::asking::granted(reply.as_ref())
                    } else {
                        ui.ask_permission(action, description, risk_level).await?
                    };

                    self.agents.waiting(&task.agent_id, false).await;
                    let verdict = if allowed { "granted" } else { "denied" };

                    self.memory
                        .log(
                            NewMessage::new(
                                Role::System,
                                format!("permission {} for '{}'", verdict, action),
                            )
                            .task(&task.task_id),
                        )
                        .await?;

                    if !allowed {
                        return Ok(StepOutcome::Aborted(format!(
                            "[PERMISSION ERROR] denied: {}. The task cannot continue without it.",
                            action
                        )));
                    }

                    results.push(format!("[PERMISSION] granted: {}", action));
                }

                ActionType::PromptToUser { message, options } => {
                    self.agents.waiting(&task.agent_id, true).await;

                    if nobody_to_ask(task) {
                        use crate::core::asking::{Ask, Reply};

                        let asked = Ask::Question {
                            message: message.clone(),
                            options: options.iter().map(|o| o.label.clone()).collect(),
                        };

                        let heard = if self.asks_the_user(task).await {
                            self.ask_the_user(task, asked).await
                        } else {
                            self.ask_upward(task, asked).await
                        };
                        self.agents.waiting(&task.agent_id, false).await;

                        results.push(match heard {
                            Some(Reply::Said(said)) => {
                                self.memory
                                    .log(NewMessage::new(Role::User, &said).task(&task.task_id))
                                    .await?;
                                format!("[USER] {}", said)
                            }
                            _ => "[NO ONE TO ASK] nobody answered in time. Decide it yourself \
                                  from what you have, state the assumption, and carry on."
                                .to_string(),
                        });
                        continue;
                    }

                    let answer = if options.is_empty() {
                        ui.show_response(message).await?;
                        match ui.read_request().await? {
                            Some(text) => text,
                            None => {
                                return Ok(StepOutcome::Aborted(
                                    "No answer given, task stopped.".to_string(),
                                ));
                            }
                        }
                    } else {
                        ui.prompt_choice(message, options).await?
                    };
                    self.agents.waiting(&task.agent_id, false).await;

                    self.memory
                        .log(NewMessage::new(Role::User, &answer).task(&task.task_id))
                        .await?;

                    results.push(format!("[USER] {}", answer));
                }

                ActionType::RequestData {
                    source,
                    query,
                    limit,
                } => {
                    if source == "skill" {
                        let name = query.trim();
                        if self.expand_skill(name).await {
                            ui.show_status(&format!("skill · {}", name)).await?;
                            results.push(format!(
                                "[SKILL] the methods of '{}' are now listed in your skills field",
                                name
                            ));
                        } else {
                            results.push(format!(
                                "[ERROR] no skill called '{}'. Available: {}",
                                name,
                                self.available_names().await
                            ));
                        }
                        continue;
                    }

                    if source == "facts" {
                        let named = query.trim().to_lowercase();
                        *self.project.write().await = if named.is_empty() {
                            None
                        } else {
                            Some(named.clone())
                        };

                        ui.show_status(&format!(
                            "facts · {}",
                            if named.is_empty() {
                                "everything"
                            } else {
                                &named
                            }
                        ))
                        .await?;

                        let facts = self
                            .memory
                            .facts_for(
                                if named.is_empty() {
                                    &task.message
                                } else {
                                    &named
                                },
                                if named.is_empty() {
                                    None
                                } else {
                                    Some(named.as_str())
                                },
                            )
                            .await
                            .unwrap_or_default();

                        results.push(if named.is_empty() {
                            format!(
                                "[FACTS] no longer working on any project in particular.\n{}",
                                crate::memory::facts::render(&facts)
                            )
                        } else {
                            format!(
                                "[FACTS] '{}' is the project you are on now; what is known about \
                                 it is weighted up from here on.\n{}",
                                named,
                                crate::memory::facts::render(&facts)
                            )
                        });
                        continue;
                    }

                    if source == "board" {
                        let Some(group) = &task.group else {
                            results.push(
                                "[ERROR] you are not working in a group, so there is no board"
                                    .to_string(),
                            );
                            continue;
                        };

                        ui.show_status("board").await?;

                        results.push(self.read_board(task, group, query, *limit).await);
                        continue;
                    }

                    if source == "questions" {
                        ui.show_status("questions").await?;
                        results.push(format!(
                            "[QUESTIONS] {}",
                            self.questions_text(&task.agent_id).await
                        ));
                        continue;
                    }

                    if source == "agents" {
                        ui.show_status("agents").await?;

                        let running = self.agents.others(&task.agent_id).await;

                        results.push(format!(
                            "[AGENTS] {}",
                            crate::core::agents::as_text(&running)
                        ));
                        continue;
                    }

                    if source != "memory" {
                        results.push(format!(
                            "[ERROR] unknown data source '{}', only 'memory', 'skill', 'facts', 'agents', 'board' and 'questions' are supported",
                            source
                        ));
                        continue;
                    }

                    ui.show_status(&format!("memory · {}", query)).await?;
                    let mut hits = self.memory.search(query, *limit).await?;

                    if hits.is_empty()
                        && let Some(widened) = self.widen_query(query).await
                    {
                        ui.show_status(&format!("memory · retry · {}", widened))
                            .await?;
                        hits = self.memory.search(&widened, *limit).await?;
                    }

                    if hits.is_empty() {
                        results.push(format!("[MEMORY] nothing found for '{}'", query));
                    } else {
                        let mut block = format!("[MEMORY] {} result(s):", hits.len());
                        for hit in hits {
                            block.push_str(&format!(
                                "\n  session {} {} [{}] {}",
                                hit.session_id, hit.created_at, hit.role, hit.content
                            ));
                        }
                        results.push(block);
                    }
                }

                ActionType::RequestInboxKey {
                    module,
                    why,
                    skills,
                } => {
                    let text = self.issue_inbox_key(ui, task, module, why, skills).await?;
                    results.push(text);
                }

                ActionType::RequestSecret {
                    target,
                    why,
                    op,
                    value,
                } => {
                    let text = self.secret_action(ui, task, target, why, op, value).await?;
                    results.push(text);
                }

                ActionType::SetSetting { path, value } => {
                    let text = self.set_setting_action(ui, task, path, value).await?;
                    results.push(text);
                }

                ActionType::Remember {
                    subject,
                    key,
                    value,
                    note,
                    owner,
                    scope,
                    scope_ref,
                    pinned,
                    also,
                } => {
                    let wanted = Keeping {
                        subject,
                        key,
                        value,
                        note,
                        owner,
                        scope,
                        scope_ref,
                        pinned: *pinned,
                        also: *also,
                    };
                    let text = self.remember(ui, &wanted).await?;
                    results.push(text);
                }

                ActionType::ProjectNote {
                    op,
                    id,
                    title,
                    kind,
                    tags,
                    body,
                    expires,
                    pinned,
                    query,
                } => {
                    let note = crate::core::project::Note {
                        op: op.clone(),
                        id: id.clone(),
                        title: title.clone(),
                        kind: kind.clone(),
                        tags: tags.clone(),
                        body: body.clone(),
                        expires: expires.clone(),
                        pinned: *pinned,
                        query: query.clone(),
                    };
                    let text = self.project_note(ui, task, &note).await?;
                    results.push(text);
                }

                ActionType::KnowledgeSearch { .. }
                | ActionType::KnowledgeRead { .. }
                | ActionType::KnowledgeWrite { .. }
                | ActionType::KnowledgeUpdate { .. }
                | ActionType::KnowledgeDelete { .. }
                | ActionType::KnowledgeUsage { .. }
                | ActionType::KnowledgeScope { .. }
                | ActionType::KnowledgePlaybook { .. }
                | ActionType::KnowledgeRefactor { .. } => {
                    let text = self.knowledge(ui, task, action).await?;
                    results.push(text);
                }

                ActionType::Forget { subject, key } => {
                    if subject.trim().is_empty() {
                        results.push("[FORGET ERROR] which subject?".to_string());
                        continue;
                    }

                    let key = (!key.trim().is_empty()).then_some(key.as_str());
                    let removed = self.memory.forget(subject, key).await?;

                    ui.show_status(&format!("forget · {}", subject)).await?;
                    results.push(format!(
                        "[FORGOTTEN] {} fact(s) about '{}' removed",
                        removed, subject
                    ));
                }

                ActionType::ScheduleJob {
                    name,
                    task: job_task,
                    schedule,
                    grant,
                } => {
                    let text = self
                        .create_job(ui, task, name, job_task, schedule, grant)
                        .await?;
                    results.push(text);
                }

                ActionType::ManageJobs { operation, id } => {
                    let text = self.manage_jobs(operation, *id).await?;
                    results.push(text);
                }

                ActionType::SpawnAgent {
                    task: subtask,
                    reason,
                    role,
                } => {
                    if subtask.trim().is_empty() {
                        results.push(
                            "[SUBAGENT ERROR] a spawned agent needs a task to work on".to_string(),
                        );
                        continue;
                    }

                    if control::reporting() {
                        results.push(
                            "[SUBAGENT ERROR] this turn only tells the user what the finished \
                             agents reported. Do not start new ones: say what is still to be \
                             done and let the user decide."
                                .to_string(),
                        );
                        continue;
                    }

                    if task.depth >= MAX_DEPTH {
                        results.push(format!(
                            "[SUBAGENT ERROR] already {} levels deep, which is the limit. \
                             Do the work here instead of delegating it again.",
                            task.depth
                        ));
                        continue;
                    }

                    let Some(me) = self.shared() else {
                        results.push(
                            "[SUBAGENT ERROR] this agent cannot spawn another one. \
                             Do the work here."
                                .to_string(),
                        );
                        continue;
                    };

                    ui.show_status(&format!("subagent · {}", first_line(subtask)))
                        .await?;
                    if !reason.trim().is_empty() {
                        ui.show_status(&format!("subagent · because {}", first_line(reason)))
                            .await?;
                    }

                    let wanted = role.trim();
                    if !wanted.is_empty() && !self.role_exists(wanted).await {
                        results.push(format!(
                            "[SUBAGENT ERROR] there is no role called '{}'. Known roles: {}. \
                             Spawn without a role to get a doer.",
                            wanted,
                            self.role_names().await
                        ));
                        continue;
                    }

                    if wanted == roles::ORCHESTRATOR {
                        results.push(
                            "[SUBAGENT ERROR] the orchestrator is the root agent, and there is \
                             only one. Pick reader, thinker, doer or builder."
                                .to_string(),
                        );
                        continue;
                    }

                    let mine = self.role_of(task).await;
                    if mine.name != roles::ORCHESTRATOR {
                        let asked = if wanted.is_empty() {
                            roles::DOER
                        } else {
                            wanted
                        };
                        let theirs = roles::resolve(&*self.config.read().await, asked);
                        if theirs.is_some_and(|theirs| !theirs.powers.within(mine.powers)) {
                            results.push(format!(
                                "[ROLE {}] you may not hand work to a {}: it could do what you \
                                 may not. Report what needs doing instead.",
                                mine.name.to_uppercase(),
                                asked
                            ));
                            continue;
                        }
                    }

                    let group_id = self.group_for(task).await;

                    if task.group.is_none()
                        && let Some(id) = &group_id
                    {
                        self.leave_report(
                            &task.agent_id,
                            format!(
                                "[GROUP] you opened group {} for this work. Everything you spawn \
                                 from here shares it, along with one board. RequestData \
                                 source 'board' reads it.",
                                id
                            ),
                            false,
                        )
                        .await;
                    }
                    let child = self
                        .new_child_task(task, subtask, wanted, group_id.clone())
                        .await;
                    let shown_id = child.agent_id.clone();
                    let errand = first_line(subtask);

                    me.launch(
                        child,
                        task.agent_id.clone(),
                        errand.clone(),
                        AgentState::Running,
                    )
                    .await;

                    results.push(format!(
                        "[SUBAGENT] {}{} is now working on '{}' on its own. Do not wait for it — \
                         carry on, or answer the user. Its report reaches you at your next \
                         step, or, if you are idle by then, in a turn of its own in which you \
                         tell the user how it went; RequestData source 'agents' shows what it is doing meanwhile.{}",
                        shown_id,
                        if wanted.is_empty() {
                            String::new()
                        } else {
                            format!(" as {}", wanted)
                        },
                        errand,
                        match &group_id {
                            Some(id) => format!(
                                " You share group {} with it; RequestData source 'board' is where \
                                 you both leave findings.",
                                id
                            ),
                            None => String::new(),
                        }
                    ));
                }

                ActionType::MessageAgent { agent_id, text } => {
                    results.push(self.message_agent(task, agent_id, text).await);
                }

                ActionType::AgentStatus { agent_id } => {
                    results.push(self.agent_status(task, agent_id).await);
                }

                ActionType::StopAgent { agent_id } => {
                    results.push(self.control_agent(task, agent_id, MailKind::Stop).await);
                }

                ActionType::PauseAgent { agent_id } => {
                    results.push(self.control_agent(task, agent_id, MailKind::Pause).await);
                }

                ActionType::ResumeAgent { agent_id } => {
                    results.push(self.control_agent(task, agent_id, MailKind::Resume).await);
                }

                ActionType::AttachContext { target, text } => {
                    results.push(self.attach_context(task, target, text).await);
                }

                ActionType::NotifyParent { priority, text } => {
                    results.push(self.notify_parent(task, priority, text).await);
                }

                ActionType::PostToBoard {
                    kind,
                    to,
                    body,
                    entry,
                    state,
                } => {
                    results.push(self.use_board(task, kind, to, body, *entry, state).await);
                }

                ActionType::AskAgent {
                    to,
                    message,
                    wait_sec,
                } => {
                    results.push(self.ask_agent(task, to, message, *wait_sec).await);
                }

                ActionType::AnswerAgent { question_id, text } => {
                    results.push(self.answer_agent(task, question_id, text).await);
                }

                ActionType::Decide {
                    id,
                    allow,
                    answer,
                    why,
                } => {
                    let named = id.trim();
                    if control::unattended() {
                        results.push(format!(
                            "[DECIDE REFUSED] #{} waits for the user: this turn began on its \
                             own and nobody is here to answer for them.",
                            named
                        ));
                        continue;
                    }
                    if let Some(wanted) = self.waiting.peek(named).await
                        && !self.may_settle(task, &wanted).await
                    {
                        results.push(if wanted.user_only {
                            format!(
                                "[DECIDE REFUSED] #{} is for the user alone: they have been \
                                 asked and the agent waits for their answer. No agent can \
                                 answer it for them, you included.",
                                named
                            )
                        } else {
                            format!(
                                "[DECIDE REFUSED] #{} is not yours to settle: only whoever \
                                 spawned the agent that asked, or the root while the user is \
                                 present, may.",
                                named
                            )
                        });
                        continue;
                    }
                    let reply = if answer.trim().is_empty() {
                        crate::core::asking::Reply::Allowed(*allow)
                    } else {
                        crate::core::asking::Reply::Said(answer.trim().to_string())
                    };

                    let text = match self.decide(named, reply).await {
                        Some(said) => format!(
                            "[DECIDED] #{} — {} {}. The agent was waiting on this and is moving \
                             again.{}",
                            named,
                            if answer.trim().is_empty() {
                                if *allow { "allowed" } else { "refused" }
                            } else {
                                "answered"
                            },
                            said,
                            if why.trim().is_empty() {
                                String::new()
                            } else {
                                format!(" You said: {}", why.trim())
                            }
                        ),
                        None => format!(
                            "[DECIDE ERROR] #{} could not be settled that way — it was already \
                             answered, it ran out of patience, or you gave a verdict where words \
                             were wanted (or the other way round). Waiting now:\n{}",
                            named,
                            crate::core::asking::as_text(&self.outstanding_for(task).await)
                        ),
                    };

                    ui.show_status(&first_line(&text)).await?;
                    results.push(text);
                }

                ActionType::RequestGrant {
                    skills,
                    new_skills,
                    why,
                    critical,
                } => {
                    let wanted = Grant {
                        skills: skills.clone(),
                        new_skills: *new_skills,
                    };
                    results.push(self.expand_grant(ui, task, &wanted, why, *critical).await?);
                }

                ActionType::GenerateChunk {
                    module_name,
                    chunk_index,
                    total_chunks,
                    code_chunk,
                    dependencies,
                    language,
                } => {
                    let Some(language) = Language::parse(language) else {
                        results.push(format!(
                            "[BUILD REJECTED] '{}' is not a language this machine can build. \
                             Use one of: {}. Nothing was buffered; start again from chunk 1.",
                            language,
                            Language::ALL
                                .iter()
                                .map(|l| l.id())
                                .collect::<Vec<_>>()
                                .join(", ")
                        ));
                        continue;
                    };

                    if !self.engine.is_approved(module_name).await {
                        let already_loaded = self.registry.read().await.get(module_name).is_some();

                        let (what, description, risk) = if already_loaded {
                            (
                                format!("rebuild the '{}' skill in {}", module_name, language),
                                format!(
                                    "Replace the existing '{}' skill with newly written {} code. \
                                     The current version is kept as .previous.",
                                    module_name, language
                                ),
                                "high",
                            )
                        } else {
                            (
                                format!("write a new skill '{}' in {}", module_name, language),
                                format!(
                                    "Write, build and install a new skill '{}' in {}. \
                                     The code is written by the model and built on this \
                                     machine; once installed it loads in every future session.",
                                    module_name, language
                                ),
                                "medium",
                            )
                        };

                        let auto = task.mode.grants_permission_requests();
                        let allowed = if auto {
                            true
                        } else if self.asks_the_user(task).await {
                            self.agents.waiting(&task.agent_id, true).await;
                            let reply = self
                                .ask_the_user(
                                    task,
                                    crate::core::asking::Ask::Permission {
                                        action: what.clone(),
                                        description: description.clone(),
                                        risk_level: risk.to_string(),
                                    },
                                )
                                .await;
                            self.agents.waiting(&task.agent_id, false).await;
                            crate::core::asking::granted(reply.as_ref())
                        } else {
                            ui.ask_permission(&what, &description, risk).await?
                        };

                        self.memory
                            .log(
                                NewMessage::new(
                                    Role::System,
                                    format!(
                                        "skill build {} for '{}'{}",
                                        if allowed { "approved" } else { "refused" },
                                        module_name,
                                        if auto { " (auto mode)" } else { "" }
                                    ),
                                )
                                .task(&task.task_id),
                            )
                            .await?;

                        if !allowed {
                            return Ok(StepOutcome::Aborted(format!(
                                "[PERMISSION ERROR] refused to build '{}'. Use the skills you \
                                 already have, or explain what is missing.",
                                module_name
                            )));
                        }

                        self.engine.approve(module_name).await;
                    }

                    if chunk_index >= total_chunks {
                        ui.show_status(&format!(
                            "{}: last chunk in, assembling and compiling — this takes a \
                             minute or two, nothing is stuck",
                            module_name
                        ))
                        .await?;
                    }

                    let progress = self
                        .engine
                        .accept_chunk(
                            &self.config.read().await.preflight.clone(),
                            self.config.read().await.agent.max_fix_iterations,
                            Chunk {
                                module: module_name,
                                index: *chunk_index,
                                total: *total_chunks,
                                code: code_chunk,
                                dependencies,
                                language,
                            },
                        )
                        .await?;

                    match progress {
                        Progress::Buffered { received, total } => {
                            ui.show_status(&format!(
                                "{}: chunk {}/{} received",
                                module_name, received, total
                            ))
                            .await?;
                            results.push(format!(
                                "[BUILD] {} — {}/{} chunks buffered, send the rest",
                                module_name, received, total
                            ));
                        }

                        Progress::Rejected(reason) => {
                            results.push(format!("[BUILD ERROR] {}: {}", module_name, reason));
                        }

                        Progress::Built(outcome) => {
                            let text = self.finish_build(ui, task, module_name, outcome).await?;
                            results.push(text);
                        }
                    }
                }

                ActionType::SearchSessions { query } => {
                    ui.show_status(&format!("sessions · {}", query)).await?;
                    results.push(self.search_sessions_text(query).await);
                }

                ActionType::ResumeSession { session_id } => {
                    results.push(self.resume_session(task, *session_id).await);
                }

                ActionType::UpdateSessionSummary {
                    session_id,
                    title,
                    summary,
                } => {
                    results.push(
                        self.update_session_summary(task, *session_id, title, summary)
                            .await,
                    );
                }
            }
        }

        for result in &results[recorded..] {
            let result = setup::withhold_secret_values(result);
            self.note(&task.agent_id, EventKind::Result, &result).await;
        }

        if response.is_done {
            return Ok(StepOutcome::Finished);
        }

        if results.is_empty() {
            return Ok(StepOutcome::Continue(STALL_CORRECTION.to_string()));
        }

        Ok(StepOutcome::Continue(results.join("\n")))
    }

    async fn issue_inbox_key(
        &self,
        ui: &mut dyn UserInterface,
        task: &TaskObject,
        module: &str,
        why: &str,
        skills: &[String],
    ) -> JumabekResult<String> {
        if task.grant.is_some() {
            return Ok(
                "[NOT GRANTED] a background task cannot open the door for anyone.".to_string(),
            );
        }

        if !crate::core::workshop::is_valid_module_name(module) {
            return Ok(format!(
                "[INBOX ERROR] '{}' is not a skill name — lowercase letters, digits and \
                 underscores, starting with a letter.",
                module
            ));
        }

        if !self.config.read().await.inbox.enabled {
            return Ok(
                "[INBOX ERROR] the inbox is switched off. Ask the user to run `jumabek inbox on` \
                 and restart, then try again."
                    .to_string(),
            );
        }

        let listed = if skills.is_empty() {
            "nothing — it can only wake you and pass a message".to_string()
        } else {
            skills.join(", ")
        };

        let auto = task.mode.grants_permission_requests();
        let allowed = self
            .approve_inbox_key(ui, task, module, why, &listed)
            .await?;

        if !allowed {
            return Ok(format!(
                "[PERMISSION ERROR] the user refused '{}' access to the inbox. Do not ask again \
                 in this conversation.",
                module
            ));
        }

        let config_path = crate::configs::find_file("config.toml")?;
        let secrets_path = crate::configs::find_file("secrets.toml")
            .unwrap_or_else(|_| config_path.with_file_name("secrets.toml"));

        crate::core::inbox::issue::issue(&config_path, &secrets_path, module, skills)?;

        self.memory
            .log(
                NewMessage::new(
                    Role::System,
                    format!(
                        "inbox key issued to {} for {}{}",
                        module,
                        listed,
                        if auto { " (auto mode)" } else { "" }
                    ),
                )
                .task(&task.task_id),
            )
            .await?;

        ui.show_status(&format!("inbox · {} may now knock", module))
            .await?;

        Ok(format!(
            "[INBOX KEY ISSUED] '{}' has a token and may knock. It reaches the skill within a \
             few seconds, when the changed files are picked up — the skill is restarted then, so \
             do not call it in this same turn. From the skill, read the token from \
             JUMABEK_SKILL_INBOX_TOKEN and POST to http://127.0.0.1:{}/notify with \
             {{\"source\":\"{}\",\"kind\":\"notify\",\"text\":\"...\"}} and an Authorization: \
             Bearer header.",
            module,
            self.config.read().await.inbox.port,
            module
        ))
    }

    async fn approve_inbox_key(
        &self,
        ui: &mut dyn UserInterface,
        task: &TaskObject,
        module: &str,
        why: &str,
        listed: &str,
    ) -> JumabekResult<bool> {
        if task.mode.grants_permission_requests() {
            return Ok(true);
        }

        ui.ask_permission(
            &format!("let '{}' knock on the inbox", module),
            &format!(
                "{}\n\nIt will be able to push work in at any time, running as: {}\n\
                 It can never write skills or run commands the safety rules stop.\n\n\
                 A token is generated and written to secrets.toml; the rights go to \
                 config.toml. Nothing is shown to the model.",
                if why.trim().is_empty() {
                    "No reason given."
                } else {
                    why
                },
                listed
            ),
            "high",
        )
        .await
    }

    async fn remember(
        &self,
        ui: &mut dyn UserInterface,
        wanted: &Keeping<'_>,
    ) -> JumabekResult<String> {
        use crate::memory::facts::{Fact, Scope};

        let mut saved: Vec<String> = Vec::new();
        let mut replaced: Vec<String> = Vec::new();

        if !wanted.subject.trim().is_empty()
            && !wanted.key.trim().is_empty()
            && !wanted.value.trim().is_empty()
        {
            let Some(owner) = crate::memory::facts::owner_of(wanted.owner) else {
                return Ok(format!(
                    "[REMEMBER REFUSED] a fact is either yours or 'shared'; '{}' is neither. \
                     Only the user can put a fact against somebody else.",
                    wanted.owner
                ));
            };

            let Some(scope) = Scope::parse(wanted.scope) else {
                return Ok(format!(
                    "[REMEMBER ERROR] '{}' is not a scope. Use global, language or project.",
                    wanted.scope
                ));
            };

            let mut fact = Fact::new(wanted.subject, wanted.key, wanted.value)
                .owned_by(&owner)
                .about(scope, wanted.scope_ref);
            fact.pinned = wanted.pinned;

            let written = self.memory.remember(&fact, wanted.also).await?;
            replaced = written.replaced;
            saved.push(format!(
                "{} {} = {}",
                wanted.subject, wanted.key, wanted.value
            ));
        }

        if !wanted.note.trim().is_empty() {
            profile::append_note(wanted.note)?;
            saved.push(wanted.note.trim().to_string());
        }

        if saved.is_empty() {
            return Ok(
                "[REMEMBER ERROR] give either subject, key and value together, or a note"
                    .to_string(),
            );
        }

        for line in &saved {
            ui.show_status(&format!("remember · {}", line)).await?;
        }

        let overwritten = if replaced.is_empty() {
            String::new()
        } else {
            format!(
                " It took the place of {} — say so if that was not what you meant.",
                replaced
                    .iter()
                    .map(|old| format!("'{}'", first_line(old)))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };

        Ok(format!(
            "[REMEMBERED] {}.{} This is in front of you from now on — do not tell the user you \
             saved it unless they asked.",
            saved.join("; "),
            overwritten
        ))
    }

    async fn create_job(
        &self,
        ui: &mut dyn UserInterface,
        task: &TaskObject,
        name: &str,
        job_task: &str,
        schedule: &str,
        grant: &Grant,
    ) -> JumabekResult<String> {
        if task.grant.is_some() {
            return Ok("[NOT GRANTED] a background job cannot create other jobs.".to_string());
        }

        if job_task.trim().is_empty() {
            return Ok("[JOB ERROR] a job needs a task to run".to_string());
        }

        let parsed = match Schedule::parse(schedule) {
            Ok(parsed) => parsed,
            Err(e) => return Ok(format!("[JOB ERROR] {}", e)),
        };

        let name = if name.trim().is_empty() {
            first_line(job_task)
        } else {
            name.to_string()
        };

        let auto = task.mode.grants_permission_requests();
        let allowed = auto
            || ui
                .ask_permission(
                    &format!("run '{}' in the background", name),
                    &format!(
                        "{}\n\nWhen: {}\nIt does: {}\nIt may use: {}\n\n\
                     It runs unattended and will not be able to ask you anything.",
                        name,
                        parsed.describe(),
                        first_line(job_task),
                        grant.describe()
                    ),
                    if grant.new_skills { "high" } else { "medium" },
                )
                .await?;

        if !allowed {
            return Ok(format!(
                "[JOB REFUSED] the user did not approve the background job '{}'.",
                name
            ));
        }

        let id = self
            .jobs
            .add(NewJob {
                name: name.clone(),
                task: job_task.to_string(),
                schedule: parsed.clone(),
                grant: grant.clone(),
            })
            .await?;

        self.memory
            .log(
                NewMessage::new(
                    Role::System,
                    format!(
                        "background job {} created: {} ({}){}",
                        id,
                        name,
                        schedule,
                        if auto { " (auto mode)" } else { "" }
                    ),
                )
                .task(&task.task_id),
            )
            .await?;

        ui.show_status(&format!("job {} · {} · {}", id, name, parsed.describe()))
            .await?;

        Ok(format!(
            "[JOB CREATED] '{}' is job {}, {}. Tell the user its number so they can stop it.",
            name,
            id,
            parsed.describe()
        ))
    }

    async fn manage_jobs(&self, operation: &str, id: i64) -> JumabekResult<String> {
        match operation.trim().to_lowercase().as_str() {
            "list" | "" => {
                let jobs = self.jobs.all().await?;
                if jobs.is_empty() {
                    return Ok("[JOBS] none are scheduled".to_string());
                }

                let mut block = format!("[JOBS] {}:", jobs.len());
                for job in jobs {
                    block.push_str(&format!(
                        "\n  {} [{}] {} — {} — ran {} time(s){}",
                        job.id,
                        job.state.as_str(),
                        job.name,
                        job.schedule.describe(),
                        job.runs,
                        match &job.last_result {
                            Some(last) => format!(", last: {}", first_line(last)),
                            None => String::new(),
                        }
                    ));
                }
                Ok(block)
            }

            "stop" | "cancel" | "remove" | "delete" => {
                if self.jobs.remove(id).await? {
                    Ok(format!("[JOB STOPPED] job {} is gone", id))
                } else {
                    Ok(format!("[JOB ERROR] there is no job {}", id))
                }
            }

            "clear_notes" | "forget_notes" => {
                let gone = self.mailbox.clear_notes(&format!("job:{}", id)).await?;
                Ok(format!(
                    "[JOBS] {} note(s) taken back from job {}; its next run starts without them",
                    gone, id
                ))
            }

            "pause" => Ok(self.switch_job(id, State::Paused, "paused").await?),
            "resume" => Ok(self.switch_job(id, State::Running, "running again").await?),

            other => Ok(format!(
                "[JOB ERROR] unknown operation '{}'. Use list, stop, pause, resume or clear_notes.",
                other
            )),
        }
    }

    async fn switch_job(&self, id: i64, state: State, said: &str) -> JumabekResult<String> {
        if self.jobs.set_state(id, state).await? {
            Ok(format!("[JOB] job {} is {}", id, said))
        } else {
            Ok(format!("[JOB ERROR] there is no job {}", id))
        }
    }

    async fn widen_query(&self, query: &str) -> Option<String> {
        let system = "You expand search queries for a keyword index. Answer with 5 to 12 words only: synonyms and near-synonyms of the query, in the same language as the query plus their English equivalents. Separate them with spaces. No punctuation, no explanation, no quotes.";

        let llm = self.llm.read().await.clone();
        let target = RequestTarget::global(&*self.config.read().await);
        let widened = llm.complete(system, query, &target).await.ok()?;
        let cleaned = clean_expansion(&widened);

        if cleaned.is_empty() {
            None
        } else {
            Some(cleaned)
        }
    }

    async fn refuse_by_mode(&self, task: &TaskObject, action: &ActionType) -> Option<String> {
        let declared = match action {
            ActionType::ExecuteModule { module, method, .. } => {
                self.method_is_read_only(module, method).await
            }
            _ => None,
        };

        if let Some(told) = work_mode::refusal(task.mode, action, declared) {
            return Some(told);
        }

        roles::refusal(&self.role_of(task).await, action, declared)
    }

    async fn method_is_read_only(&self, module: &str, method: &str) -> Option<bool> {
        let registry = self.registry.read().await;
        let skill = registry.get(module)?;

        Some(
            skill
                .available_methods()
                .iter()
                .any(|m| m.method == method && m.read_only),
        )
    }

    async fn confirm_command(
        &self,
        ui: &mut dyn UserInterface,
        task: &TaskObject,
        module: &str,
        method: &str,
        args: &str,
    ) -> JumabekResult<bool> {
        self.agents.waiting(&task.agent_id, true).await;
        let allowed = if self.asks_the_user(task).await {
            let reply = self
                .ask_the_user(
                    task,
                    crate::core::asking::Ask::Permission {
                        action: format!("run {}::{}", module, method),
                        description: args.to_string(),
                        risk_level: "low".to_string(),
                    },
                )
                .await;
            Ok(crate::core::asking::granted(reply.as_ref()))
        } else {
            ui.ask_permission(&format!("{}::{}", module, method), args, "low")
                .await
        };
        self.agents.waiting(&task.agent_id, false).await;
        let allowed = allowed?;

        self.memory
            .log(
                NewMessage::new(
                    Role::System,
                    format!(
                        "command {}::{} {} by the user",
                        module,
                        method,
                        if allowed { "allowed" } else { "declined" }
                    ),
                )
                .task(&task.task_id),
            )
            .await?;

        Ok(allowed)
    }

    async fn check_safety(
        &self,
        ui: &mut dyn UserInterface,
        task: &TaskObject,
        module: &str,
        method: &str,
        args: &str,
    ) -> JumabekResult<Option<StepOutcome>> {
        let Some(verdict) = safety::classify(args) else {
            return Ok(None);
        };

        let description = format!(
            "{}

Blocked by a safety rule: {}.",
            args, verdict.reason
        );
        let asks_the_user = self.asks_the_user(task).await;

        if task.grant.is_some() && !asks_the_user {
            return Ok(Some(StepOutcome::Aborted(format!(
                "[NOT GRANTED] a safety rule stops this ({}), and nobody is there to \
                 override one for this run: {}",
                verdict.reason, args
            ))));
        }

        let allowed = if asks_the_user {
            self.agents.waiting(&task.agent_id, true).await;
            let reply = self
                .ask_the_user(
                    task,
                    crate::core::asking::Ask::Permission {
                        action: format!("run {}::{}", module, method),
                        description,
                        risk_level: verdict.risk.as_str().to_string(),
                    },
                )
                .await;
            self.agents.waiting(&task.agent_id, false).await;
            crate::core::asking::granted(reply.as_ref())
        } else {
            ui.ask_permission(
                &format!("{}::{}", module, method),
                &description,
                verdict.risk.as_str(),
            )
            .await?
        };

        self.memory
            .log(
                NewMessage::new(
                    Role::System,
                    format!(
                        "safety gate ({}) {} for: {}",
                        verdict.reason,
                        if allowed { "granted" } else { "denied" },
                        args
                    ),
                )
                .task(&task.task_id),
            )
            .await?;

        if allowed {
            return Ok(None);
        }

        Ok(Some(StepOutcome::Aborted(format!(
            "[PERMISSION ERROR] denied: {} ({}). The task cannot continue without it.",
            args, verdict.reason
        ))))
    }

    async fn run_parallel(
        &self,
        ui: &mut dyn UserInterface,
        task: &TaskObject,
        actions: &[ActionType],
    ) -> JumabekResult<Result<Vec<String>, StepOutcome>> {
        let names: Vec<String> = actions
            .iter()
            .map(|a| match a {
                ActionType::ExecuteModule { module, method, .. } => {
                    format!("{}::{}", module, method)
                }
                other => format!("{:?}", other),
            })
            .collect();

        ui.show_status(&format!("running {} in parallel", names.join(", ")))
            .await?;

        let started = std::time::Instant::now();

        let calls = actions.iter().map(|action| async move {
            let ActionType::ExecuteModule {
                module,
                method,
                args,
                ..
            } = action
            else {
                return (
                    String::new(),
                    String::new(),
                    Err(SkillError::ExecutionFailed(
                        "only module calls can run in parallel".to_string(),
                    )),
                );
            };

            let registry = self.registry.read().await;
            let Some(skill) = registry.get(module) else {
                return (
                    module.clone(),
                    method.clone(),
                    Err(SkillError::NotFound(format!("unknown skill '{}'", module))),
                );
            };

            if let Some(needed) = self.setup_needed(skill.get_metadata()).await {
                return (
                    module.clone(),
                    method.clone(),
                    Err(SkillError::Recoverable(needed)),
                );
            }

            let outcome = run_stoppably(skill.execute(method, args)).await;
            (module.clone(), method.clone(), outcome)
        });

        let finished = futures::future::join_all(calls).await;

        ui.show_status(&format!(
            "parallel group done in {:.1}s",
            started.elapsed().as_secs_f64()
        ))
        .await?;

        let mut results = Vec::with_capacity(finished.len());

        for (module, method, outcome) in finished {
            match outcome {
                Ok(output) => {
                    let text = render_output(output);
                    self.memory
                        .log(call_row(task, &module, &method, &text))
                        .await?;
                    results.push(format!("[{}::{}] {}", module, method, text));
                }
                Err(err) => {
                    let wrapped = JumabekError::SkillError(err);
                    self.memory
                        .log(call_row(task, &module, &method, &wrapped.to_string()))
                        .await?;

                    if !wrapped.is_recoverable() {
                        return Ok(Err(StepOutcome::Aborted(wrapped.to_string())));
                    }
                    results.push(format!("[{}::{}] {}", module, method, wrapped));
                }
            }
        }

        Ok(Ok(results))
    }

    async fn finish_build(
        &self,
        ui: &mut dyn UserInterface,
        task: &TaskObject,
        module: &str,
        outcome: Outcome,
    ) -> JumabekResult<String> {
        let budget = self.config.read().await.agent.max_fix_iterations;
        let used = self.engine.attempts_for(module).await;
        let left = budget.saturating_sub(used);

        match outcome {
            Outcome::GaveUp {
                attempts,
                last_error,
            } => {
                ui.show_error(&format!(
                    "{}: giving up after {} failed attempt(s)",
                    module, attempts
                ))
                .await?;

                self.memory
                    .log(
                        NewMessage::new(
                            Role::System,
                            format!(
                                "gave up building {} after {} attempts: {}",
                                module, attempts, last_error
                            ),
                        )
                        .task(&task.task_id),
                    )
                    .await?;

                Ok(format!(
                    "[GAVE UP] {} failed {} time(s), which is the limit. Do NOT send more chunks \
                     for it. Solve the task with the skills you already have, or tell the user \
                     what is missing. Last error:
{}",
                    module, attempts, last_error
                ))
            }

            Outcome::CompileFailed(stderr) => {
                ui.show_status(&format!("{}: does not compile", module))
                    .await?;
                self.memory
                    .log(
                        NewMessage::new(Role::System, format!("build failed for {}", module))
                            .task(&task.task_id),
                    )
                    .await?;
                Ok(format!(
                    "[BUILD FAILED] {} did not compile ({} attempt(s) left). Fix the code and \
                     resend every chunk.
{}",
                    module, left, stderr
                ))
            }

            Outcome::ValidationFailed(report) => {
                ui.show_status(&format!("{}: rejected by the validator", module))
                    .await?;
                self.memory
                    .log(
                        NewMessage::new(Role::System, format!("validator rejected {}", module))
                            .task(&task.task_id),
                    )
                    .await?;
                Ok(format!(
                    "[VALIDATOR REJECTED] {} compiled but failed its checks ({} attempt(s) left). \
                     Fix and resend.
{}",
                    module, left, report
                ))
            }

            Outcome::ToolchainMissing { language, detail } => {
                ui.show_error(&format!(
                    "{}: cannot build {} here — {}",
                    module, language, detail
                ))
                .await?;
                Ok(format!(
                    "[TOOLCHAIN MISSING] {} was not built: {}. Rewriting the code will not help \
                     and this did not cost an attempt. Either write the skill in a language this \
                     machine already has, or tell the user what to install.",
                    module, detail
                ))
            }

            Outcome::PreflightUnavailable(detail) => {
                ui.show_error(&format!(
                    "{}: cannot build without a preflight container — {}",
                    module, detail
                ))
                .await?;
                Ok(format!(
                    "[PREFLIGHT UNAVAILABLE] {} was not built: {}. Start Docker Desktop, or set \
                     allow_without_docker = true in [preflight] to build without the check.",
                    module, detail
                ))
            }

            Outcome::Deployed {
                path,
                report,
                preflight,
            } => {
                ui.show_status(&format!("{}: preflight {}", module, preflight))
                    .await?;
                ui.show_status(&format!("{}: built and validated", module))
                    .await?;

                let settings = self.config.read().await.settings_for_skill(module);
                let mut setup_hint = String::new();
                let loaded = match SkillRpcClient::spawn_with_settings(&path, settings.clone())
                    .await
                {
                    Ok(client) => {
                        let methods: Vec<String> = client
                            .methods_cached()
                            .iter()
                            .map(|m| m.method.clone())
                            .collect();
                        let missing = setup::missing_settings(
                            &client.get_metadata_cached().settings,
                            &settings,
                        );
                        if !missing.is_empty() {
                            setup_hint =
                                format!("\n{}", setup::setup_needed_text(module, &missing));
                        }
                        self.applied
                            .write()
                            .await
                            .insert(module.to_string(), settings);
                        self.registry
                            .write()
                            .await
                            .register(Box::new(client) as Box<dyn SkillModule>);
                        ui.show_status(&format!("{} is live: {}", module, methods.join(", ")))
                            .await?;
                        Some(methods)
                    }
                    Err(e) => {
                        ui.show_error(&format!("{} built but could not be loaded: {}", module, e))
                            .await?;
                        None
                    }
                };

                self.memory
                    .log(
                        NewMessage::new(
                            Role::System,
                            format!("deployed skill {} to {}", module, path.display()),
                        )
                        .task(&task.task_id),
                    )
                    .await?;

                Ok(match loaded {
                    Some(methods) => format!(
                        "[BUILT] {} passed every check and is loaded right now. \
                         Methods: {}. You can call it immediately.
{}{}",
                        module,
                        methods.join(", "),
                        report,
                        setup_hint
                    ),
                    None => format!(
                        "[BUILT] {} passed validation and was saved, but could not be loaded into \
                         this session. It will be available after a restart.",
                        module
                    ),
                })
            }
        }
    }

    async fn available_names(&self) -> String {
        let registry = self.registry.read().await;
        let names: Vec<String> = registry
            .list()
            .into_iter()
            .map(|m| m.name.clone())
            .collect();

        if names.is_empty() {
            "<none>".to_string()
        } else {
            names.join(", ")
        }
    }
}

fn stage_actions(stage: &planner::Stage) -> Vec<&ActionType> {
    match stage {
        planner::Stage::Single(action) => vec![action],
        planner::Stage::Parallel(list) => list.iter().collect(),
    }
}

fn nobody_to_ask(task: &TaskObject) -> bool {
    task.grant.is_some() || task.depth > 0
}

fn refuse_outside_grant(task: &TaskObject, action: &ActionType) -> Option<String> {
    let grant = task.grant.as_ref()?;

    match action {
        ActionType::ExecuteModule { module, .. } if !grant.allows(module) => Some(format!(
            "[NOT GRANTED] this job may use {} and nothing else, but it tried to call '{}'. \
             Finish with what you have, or report that the job needs wider rights.",
            if grant.skills.is_empty() {
                "no skills".to_string()
            } else {
                grant.skills.join(", ")
            },
            module
        )),

        ActionType::GenerateChunk { module_name, .. } if !grant.new_skills => Some(format!(
            "[NOT GRANTED] this job was not allowed to write new skills, so '{}' cannot be \
             built here. Report what is missing instead.",
            module_name
        )),

        _ => None,
    }
}

fn thread_key(origin: &Origin) -> String {
    format!(
        "inbox:{}:{}",
        origin.source.trim().to_lowercase(),
        origin.who.trim().to_lowercase()
    )
}

fn reads_the_whole_session(task: &TaskObject) -> bool {
    task.parent_task_id.is_none() && task.grant.is_none()
}

fn own_messages(
    history: Vec<crate::memory::StoredMessage>,
    task_id: &str,
) -> Vec<crate::memory::StoredMessage> {
    history
        .into_iter()
        .filter(|m| m.task_id.as_deref() == Some(task_id))
        .collect()
}

fn widen(current: &Grant, extra: &Grant) -> Grant {
    let mut skills = current.skills.clone();
    for skill in &extra.skills {
        if !skills.iter().any(|have| have == skill) {
            skills.push(skill.clone());
        }
    }

    Grant {
        skills,
        new_skills: current.new_skills || extra.new_skills,
    }
}

fn join_reports(existing: Option<String>, delivered: Vec<String>) -> String {
    let arrived = delivered.join("\n");
    match existing {
        Some(text) if !text.trim().is_empty() => format!("{}\n{}", text, arrived),
        _ => arrived,
    }
}

fn child_report(errand: &str, took: std::time::Duration, outcome: &JumabekResult<Ended>) -> String {
    let seconds = took.as_secs_f64();

    match outcome {
        Ok(ended) if ended.finished => format!(
            "the agent you spawned for '{}' finished in {:.0}s and reported: {}",
            errand,
            seconds,
            ended.text.trim()
        ),

        Ok(ended) => format!(
            "the agent you spawned for '{}' gave up after {:.0}s and did NOT finish. It said: \
             {}. Decide whether to do the rest yourself, spawn another one with what it was \
             missing, or tell the user what is blocked.",
            errand,
            seconds,
            ended.text.trim()
        ),

        Err(e) => format!(
            "the agent you spawned for '{}' died after {:.0}s without finishing: {}. Nothing it \
             was doing was saved. This is a fault on our side, not something it did wrong.",
            errand, seconds, e
        ),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    NotUnderGrant,
    NothingAsked,
    AboveCeiling,
    PutToTheUser,
    SentUpward,
    GrantedByMainAgent,
}

impl Verdict {
    fn recorded(self) -> Option<(&'static str, &'static str)> {
        match self {
            Verdict::NotUnderGrant | Verdict::NothingAsked => None,
            Verdict::AboveCeiling => Some(("refused above the ceiling", "config")),
            Verdict::SentUpward => Some(("left for the user", "queued")),
            Verdict::GrantedByMainAgent => Some(("granted", "main agent")),
            Verdict::PutToTheUser => None,
        }
    }

    #[cfg(test)]
    fn decides_anything(self) -> bool {
        !matches!(self, Verdict::NotUnderGrant | Verdict::NothingAsked)
    }
}

fn decide_grant(
    under: Option<&Grant>,
    wanted: &Grant,
    ceiling: &Grant,
    critical: bool,
    someone_present: bool,
) -> Verdict {
    if under.is_none() {
        return Verdict::NotUnderGrant;
    }

    if wanted.skills.is_empty() && !wanted.new_skills {
        return Verdict::NothingAsked;
    }

    if !wanted.within(ceiling) {
        return Verdict::AboveCeiling;
    }

    match (critical, someone_present) {
        (true, true) => Verdict::PutToTheUser,
        (true, false) => Verdict::SentUpward,
        (false, _) => Verdict::GrantedByMainAgent,
    }
}

#[derive(Debug, Clone)]
pub struct Ended {
    pub text: String,
    pub finished: bool,
}

impl Ended {
    fn done(text: String) -> Ended {
        Ended {
            text,
            finished: true,
        }
    }

    fn stopped(text: String) -> Ended {
        Ended {
            text,
            finished: false,
        }
    }
}

struct Keeping<'a> {
    subject: &'a str,
    key: &'a str,
    value: &'a str,
    note: &'a str,
    owner: &'a str,
    scope: &'a str,
    scope_ref: &'a str,
    pinned: bool,
    also: bool,
}

fn short_id(id: &str) -> String {
    id.chars().take(8).collect()
}

fn closing_note(outcome: &JumabekResult<Ended>, stopped: bool) -> String {
    match (outcome, stopped) {
        (_, true) => "stopped".to_string(),
        (Ok(ended), _) if ended.finished => "finished".to_string(),
        (Ok(ended), _) => match ended.text.trim() {
            "" => "gave up".to_string(),
            why => format!("gave up · {}", why),
        },
        (Err(e), _) => format!("failed · {}", e.to_string().trim()),
    }
}

fn first_line(text: &str) -> String {
    text.lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(120)
        .collect()
}

fn clean_expansion(raw: &str) -> String {
    raw.split_whitespace()
        .map(|word| word.trim_matches(|c: char| !c.is_alphanumeric()))
        .filter(|word| word.chars().count() >= 2)
        .take(16)
        .collect::<Vec<_>>()
        .join(" ")
}

fn truncate_for_index(text: &str) -> String {
    match text.char_indices().nth(INDEXED_CONTENT_LIMIT) {
        Some((idx, _)) => format!(
            "{}… [{} more characters kept in raw_json]",
            &text[..idx],
            text.chars().count() - INDEXED_CONTENT_LIMIT
        ),
        None => text.to_string(),
    }
}

fn render_output(output: SkillOutput) -> String {
    match output {
        SkillOutput::Text(text) => text,
        SkillOutput::Json(value) => value.to_string(),
        SkillOutput::Binary(bytes) => format!("<{} bytes of binary data>", bytes.len()),
        SkillOutput::Empty => "<no output>".to_string(),
    }
}

fn system_info() -> SystemInfo {
    SystemInfo {
        os: format!("{} ({})", std::env::consts::OS, std::env::consts::ARCH),
        shell: if cfg!(windows) {
            "powershell".to_string()
        } else {
            std::env::var("SHELL").unwrap_or_else(|_| "sh".to_string())
        },
        current_time: Local::now().to_rfc3339(),
        cwd: std::env::current_dir()
            .map(|p| p.display().to_string())
            .unwrap_or_default(),
        jumabek_home: crate::configs::jumabek_dir()
            .map(|p| p.display().to_string())
            .unwrap_or_default(),
    }
}

#[cfg(test)]
mod subagent_tests {
    use super::*;

    fn took() -> std::time::Duration {
        std::time::Duration::from_secs(3)
    }

    #[test]
    fn a_child_that_finished_reports_its_summary_and_nothing_else() {
        let report = child_report(
            "count the log files",
            took(),
            &Ok(Ended::done(
                "  there are 41, of which 3 are empty  ".to_string(),
            )),
        );

        assert!(report.contains("count the log files"), "{report}");
        assert!(
            report.contains("there are 41, of which 3 are empty"),
            "{report}"
        );
        assert!(report.contains("3s"), "{report}");
        assert!(report.contains("finished"), "{report}");
    }

    #[test]
    fn a_child_that_gave_up_is_not_reported_as_having_finished() {
        let report = child_report(
            "count the log files",
            took(),
            &Ok(Ended::stopped(
                "[NO ONE TO ASK] you are a copy working on your own".to_string(),
            )),
        );

        assert!(report.contains("did NOT finish"), "{report}");
        assert!(report.contains("NO ONE TO ASK"), "{report}");
        assert!(
            !report.contains("died"),
            "giving up was dressed up as a crash: {report}"
        );
    }

    #[test]
    fn the_three_ways_a_child_can_end_read_differently() {
        let finished = child_report("x", took(), &Ok(Ended::done("done".to_string())));
        let gave_up = child_report("x", took(), &Ok(Ended::stopped("blocked".to_string())));
        let died = child_report(
            "x",
            took(),
            &Err(JumabekError::InternalError("boom".to_string())),
        );

        for (a, b) in [(&finished, &gave_up), (&gave_up, &died), (&finished, &died)] {
            assert_ne!(a, b, "two different endings read the same");
        }
    }

    #[test]
    fn a_child_that_died_says_so_instead_of_leaving_the_parent_waiting() {
        let report = child_report(
            "count the log files",
            took(),
            &Err(JumabekError::InternalError(
                "the skill went away".to_string(),
            )),
        );

        assert!(report.contains("died"), "{report}");
        assert!(report.contains("the skill went away"), "{report}");
        assert!(
            !report.contains("reported:"),
            "a death was dressed up as a result: {report}"
        );
    }

    #[test]
    fn a_report_is_added_to_whatever_the_turn_already_had_to_say() {
        let joined = join_reports(
            Some("[SHELL] 41 files".to_string()),
            vec!["[SUBAGENT] the other one finished".to_string()],
        );

        assert_eq!(
            joined,
            "[SHELL] 41 files\n[SUBAGENT] the other one finished"
        );
    }

    #[test]
    fn a_report_arriving_into_an_empty_turn_stands_on_its_own() {
        assert_eq!(
            join_reports(None, vec!["[SUBAGENT] done".to_string()]),
            "[SUBAGENT] done"
        );
        assert_eq!(
            join_reports(Some("   ".to_string()), vec!["[SUBAGENT] done".to_string()]),
            "[SUBAGENT] done"
        );
    }

    #[test]
    fn several_children_finishing_at_once_all_get_through() {
        let joined = join_reports(
            None,
            vec!["[SUBAGENT] one".to_string(), "[SUBAGENT] two".to_string()],
        );

        assert_eq!(
            joined.lines().count(),
            2,
            "a report was swallowed: {joined}"
        );
    }

    fn grant(skills: &[&str], new_skills: bool) -> Grant {
        Grant {
            skills: skills.iter().map(|s| s.to_string()).collect(),
            new_skills,
        }
    }

    fn task_with(grant: Option<Grant>) -> TaskObject {
        TaskObject {
            task_id: "t".to_string(),
            agent_id: "a".to_string(),
            parent_task_id: None,
            message: String::new(),
            system_info: system_info(),
            system_response: None,
            skills: Vec::new(),
            capabilities: Vec::new(),
            constraints: Constraints {
                max_fix_iterations: 5,
            },
            iteration: 0,
            fix_iteration: 0,
            depth: 0,
            role: None,
            group: None,
            grant,
            origin: None,
            intelligence: None,
            interface_mode: InterfaceMode::Cli,
            mode: WorkMode::Manual,
            unattended: false,
            knowledge: None,
            speaker: None,
        }
    }

    #[test]
    fn a_skill_call_of_the_users_own_turn_is_listed_in_the_chat() {
        let row = call_row(&task_with(None), "shell", "run", "out");

        assert_eq!(row.kind, Some(ChatKind::Call));
    }

    #[test]
    fn a_skill_call_of_an_unattended_job_is_not_listed_in_the_chat() {
        let mut task = task_with(None);
        task.unattended = true;

        let row = call_row(&task, "shell", "run", "out");

        assert_eq!(row.kind, None);
    }

    #[test]
    fn an_unattended_turn_is_not_a_chat_turn() {
        let mut task = task_with(None);
        task.unattended = true;

        assert!(!in_the_chat(&task));
    }

    fn mail_with(narrow: Option<Grant>, widen: Option<Grant>) -> crate::core::mailbox::Mail {
        crate::core::mailbox::Mail {
            id: 1,
            from: "b".to_string(),
            kind: MailKind::Notify,
            priority: crate::core::mailbox::Priority::Normal,
            text: "something".to_string(),
            narrow,
            widen,
            may_wake: false,
            confined: false,
        }
    }

    #[test]
    fn a_sideways_request_narrows_the_agent_that_answers_it() {
        let mut task = task_with(Some(grant(&["shell_executor", "telegram"], true)));

        control::apply_mail(
            &mut task,
            &[mail_with(Some(grant(&["telegram"], false)), None)],
        );

        let now = task.grant.expect("the grant went missing");
        assert_eq!(now.skills, vec!["telegram"]);
        assert!(!now.new_skills, "the asker's answer kept a right it lacked");
    }

    #[test]
    fn a_granted_right_arrives_on_the_next_turn_and_adds_to_what_was_there() {
        let mut task = task_with(Some(grant(&["telegram"], false)));

        control::apply_mail(
            &mut task,
            &[mail_with(None, Some(grant(&["shell_executor"], false)))],
        );

        let now = task.grant.expect("the grant went missing");
        assert!(now.allows("telegram"), "the old right was thrown away");
        assert!(now.allows("shell_executor"), "the new right never landed");
    }

    #[test]
    fn a_narrowing_that_lands_after_a_widening_still_wins() {
        let mut task = task_with(Some(grant(&["telegram"], false)));

        control::apply_mail(
            &mut task,
            &[
                mail_with(None, Some(grant(&["shell_executor"], true))),
                mail_with(Some(grant(&["telegram"], false)), None),
            ],
        );

        let now = task.grant.expect("the grant went missing");
        assert_eq!(now.skills, vec!["telegram"]);
    }

    fn ceiling() -> Grant {
        grant(&["*"], false)
    }

    #[test]
    fn an_agent_under_no_grant_is_told_there_is_nothing_to_widen() {
        let verdict = decide_grant(None, &grant(&["x"], false), &ceiling(), false, true);
        assert_eq!(verdict, Verdict::NotUnderGrant);
        assert!(!verdict.decides_anything());
    }

    #[test]
    fn asking_for_nothing_in_particular_decides_nothing() {
        let verdict = decide_grant(
            Some(&grant(&["a"], false)),
            &grant(&[], false),
            &ceiling(),
            false,
            true,
        );
        assert_eq!(verdict, Verdict::NothingAsked);
    }

    #[test]
    fn an_ordinary_request_inside_the_ceiling_is_settled_by_the_main_agent() {
        assert_eq!(
            decide_grant(
                Some(&grant(&["a"], false)),
                &grant(&["searxng_search"], false),
                &ceiling(),
                false,
                true,
            ),
            Verdict::GrantedByMainAgent
        );
    }

    #[test]
    fn a_critical_request_waits_for_the_user_when_the_user_is_there() {
        assert_eq!(
            decide_grant(
                Some(&grant(&["a"], false)),
                &grant(&["searxng_search"], false),
                &ceiling(),
                true,
                true,
            ),
            Verdict::PutToTheUser
        );
    }

    #[test]
    fn a_critical_request_with_nobody_at_the_keyboard_goes_up_instead_of_waiting() {
        assert_eq!(
            decide_grant(
                Some(&grant(&["a"], false)),
                &grant(&["searxng_search"], false),
                &ceiling(),
                true,
                false,
            ),
            Verdict::SentUpward
        );
    }

    #[test]
    fn the_ceiling_refuses_whoever_is_asking_and_whoever_would_answer() {
        for (critical, present) in [(false, true), (true, true), (true, false)] {
            assert_eq!(
                decide_grant(
                    Some(&grant(&["a"], false)),
                    &grant(&[], true),
                    &ceiling(),
                    critical,
                    present,
                ),
                Verdict::AboveCeiling,
                "the ceiling was got round with critical={critical} present={present}"
            );
        }
    }

    #[test]
    fn every_decision_leaves_a_record_of_who_made_it() {
        for verdict in [
            Verdict::NotUnderGrant,
            Verdict::NothingAsked,
            Verdict::AboveCeiling,
            Verdict::PutToTheUser,
            Verdict::SentUpward,
            Verdict::GrantedByMainAgent,
        ] {
            if !verdict.decides_anything() {
                assert!(verdict.recorded().is_none(), "{verdict:?}");
                continue;
            }

            if verdict == Verdict::PutToTheUser {
                continue;
            }

            let (outcome, by) = verdict
                .recorded()
                .unwrap_or_else(|| panic!("{verdict:?} decided something and wrote nothing down"));
            assert!(!outcome.is_empty() && !by.is_empty(), "{verdict:?}");
        }
    }

    fn detached(depth: u32, grant: Option<Grant>) -> TaskObject {
        let mut task = task_with(grant);
        task.depth = depth;
        task
    }

    #[tokio::test]
    async fn an_answer_that_comes_in_time_is_taken_without_a_reminder() {
        use crate::core::asking::Reply;

        let waiting = crate::core::asking::Waiting::new();
        let rx = waiting
            .open(crate::core::asking::Wanted {
                id: "1".to_string(),
                asked_by: "a".to_string(),
                role: None,
                ask: crate::core::asking::Ask::Question {
                    message: "which?".to_string(),
                    options: Vec::new(),
                },
                user_only: false,
            })
            .await;

        waiting
            .answer("1", Reply::Said("that one".to_string()))
            .await;

        assert_eq!(rx.await.unwrap(), Reply::Said("that one".to_string()));
    }

    #[test]
    fn the_reminder_lands_before_the_request_dies_rather_than_after() {
        assert!(
            REMIND_BEFORE_GIVING_UP < std::time::Duration::from_secs(300),
            "the reminder would fire after the shortest sensible patience had already run out"
        );
        assert!(
            REMIND_BEFORE_GIVING_UP >= std::time::Duration::from_secs(30),
            "a reminder that lands seconds before the end is no use to somebody who stepped away"
        );
    }

    #[test]
    fn something_that_wants_an_answer_rings_the_terminal() {
        assert_eq!(
            BELL, "\x07",
            "the bell is what reaches somebody not looking"
        );
    }

    #[test]
    fn a_copy_asking_permission_is_never_turned_away_at_the_door() {
        let asking = ActionType::PermissionRequest {
            action: "delete the old build".to_string(),
            description: String::new(),
            risk_level: "medium".to_string(),
        };

        for task in [detached(1, None), detached(0, Some(Grant::default()))] {
            assert!(
                refuse_outside_grant(&task, &asking).is_none(),
                "a request for permission was refused instead of being passed up"
            );
        }
    }

    #[test]
    fn the_person_at_the_terminal_is_still_asked() {
        let asking = ActionType::PermissionRequest {
            action: "delete the old build".to_string(),
            description: String::new(),
            risk_level: "medium".to_string(),
        };

        assert!(
            refuse_outside_grant(&detached(0, None), &asking).is_none(),
            "a question meant for the user in front of the terminal was swallowed"
        );
    }

    #[test]
    fn a_copy_asking_a_question_is_not_turned_away_at_the_door_either() {
        let asking = ActionType::PromptToUser {
            message: "which folder did you mean?".to_string(),
            options: Vec::new(),
        };

        for task in [detached(2, None), detached(0, Some(Grant::default()))] {
            assert!(
                refuse_outside_grant(&task, &asking).is_none(),
                "a question was refused instead of being put to somebody"
            );
        }
    }

    #[test]
    fn nobody_is_there_for_a_job_or_a_copy_but_is_for_the_user() {
        assert!(nobody_to_ask(&detached(0, Some(Grant::default()))));
        assert!(nobody_to_ask(&detached(1, None)));
        assert!(!nobody_to_ask(&detached(0, None)));
    }

    #[test]
    fn the_depth_limit_still_refuses_a_third_level() {
        assert_eq!(
            MAX_DEPTH, 2,
            "the nesting limit moved without being decided"
        );
    }

    #[test]
    fn a_spawned_agent_is_told_it_may_not_ask_a_question() {
        let mut ui = crate::core::scheduler::detached_ui();

        let allowed = tokio_test_block(ui.ask_permission("rm -rf /", "", "high"));
        assert!(!allowed, "a detached child granted itself permission");
    }

    fn tokio_test_block<F: std::future::Future<Output = JumabekResult<bool>>>(future: F) -> bool {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("runtime")
            .block_on(future)
            .expect("the detached ui should refuse, not fail")
    }
}

mod cockpit;
mod control;
mod knowledge;
mod notes;
mod sessions;
mod setup;

pub use cockpit::Glance;

#[cfg(test)]
mod mode_tests;

#[cfg(test)]
mod structured_tests;

#[cfg(test)]
mod control_tests;

#[cfg(test)]
mod session_tests;

#[cfg(test)]
mod setup_tests;

#[cfg(test)]
mod notes_tests;

#[cfg(test)]
mod knowledge_tests;

#[cfg(test)]
mod expansion_tests {
    use super::*;
    use jumabek_sdk::{MethodInfo, ModuleMetadata, SkillError, SkillOutput};

    struct Stub {
        metadata: ModuleMetadata,
        bulk: usize,
    }

    impl Stub {
        fn new(name: &str) -> Self {
            Stub::sized(name, 0)
        }

        fn sized(name: &str, bulk: usize) -> Self {
            Stub {
                metadata: ModuleMetadata {
                    name: name.to_string(),
                    version: "1.0.0".to_string(),
                    description: "a stub".to_string(),
                    settings: Vec::new(),
                },
                bulk,
            }
        }
    }

    #[async_trait::async_trait]
    impl SkillModule for Stub {
        fn get_metadata(&self) -> &ModuleMetadata {
            &self.metadata
        }
        fn health_check(&self) -> bool {
            true
        }
        fn available_methods(&self) -> Vec<MethodInfo> {
            vec![MethodInfo {
                method: "run".to_string(),
                description: "runs".to_string(),
                args_description: "a".repeat(self.bulk.max(4)),
                read_only: false,
            }]
        }
        async fn execute(&self, _: &str, _: &str) -> Result<SkillOutput, SkillError> {
            Ok(SkillOutput::Empty)
        }
    }

    fn registry_of(count: usize) -> SkillRegistry {
        let mut registry = SkillRegistry::new();
        for i in 0..count {
            registry.register(Box::new(Stub::new(&format!("skill{}", i))) as Box<dyn SkillModule>);
        }
        registry
    }

    fn describe(registry: SkillRegistry, expanded: &[&str]) -> Vec<TaskObjectSkill> {
        let asked: std::collections::HashSet<String> =
            expanded.iter().map(|s| s.to_string()).collect();
        let affordable = within_budget(&registry, roles::Calls::Any);

        registry
            .all()
            .map(|skill| {
                let metadata = skill.get_metadata();
                let show = affordable.contains(&metadata.name) || asked.contains(&metadata.name);
                TaskObjectSkill {
                    name: metadata.name.clone(),
                    description: metadata.description.clone(),
                    available_methods: if show {
                        skill
                            .available_methods()
                            .into_iter()
                            .map(|m| TaskObjectSkillMethod {
                                method: m.method,
                                description: m.description,
                                args_description: m.args_description,
                                read_only: m.read_only,
                            })
                            .collect()
                    } else {
                        Vec::new()
                    },
                    for_you: None,
                }
            })
            .collect()
    }

    struct Mixed {
        metadata: ModuleMetadata,
    }

    #[async_trait::async_trait]
    impl SkillModule for Mixed {
        fn get_metadata(&self) -> &ModuleMetadata {
            &self.metadata
        }
        fn health_check(&self) -> bool {
            true
        }
        fn available_methods(&self) -> Vec<MethodInfo> {
            [("look", true), ("change", false)]
                .into_iter()
                .map(|(method, read_only)| MethodInfo {
                    method: method.to_string(),
                    description: format!("{method} something"),
                    args_description: "a path".to_string(),
                    read_only,
                })
                .collect()
        }
        async fn execute(&self, _: &str, _: &str) -> Result<SkillOutput, SkillError> {
            Ok(SkillOutput::Empty)
        }
    }

    fn mixed_registry() -> SkillRegistry {
        let mut registry = SkillRegistry::new();
        registry.register(Box::new(Mixed {
            metadata: ModuleMetadata {
                name: "files".to_string(),
                version: "1.0.0".to_string(),
                description: "files".to_string(),
                settings: Vec::new(),
            },
        }) as Box<dyn SkillModule>);
        registry.register(Box::new(Stub::new("mutator")) as Box<dyn SkillModule>);
        registry
    }

    fn nothing_expanded() -> std::collections::HashSet<String> {
        std::collections::HashSet::new()
    }

    #[test]
    fn the_skill_catalog_for_a_reader_lists_only_read_only_methods() {
        let seen = catalog(
            &mixed_registry(),
            &nothing_expanded(),
            roles::Calls::ReadOnly,
            None,
        );

        let files = seen
            .iter()
            .find(|skill| skill.name == "files")
            .expect("the skill with a read-only method was not listed");
        let methods: Vec<&str> = files
            .available_methods
            .iter()
            .map(|m| m.method.as_str())
            .collect();
        assert_eq!(methods, vec!["look"]);
    }

    #[test]
    fn the_orchestrator_still_sees_the_name_of_a_skill_with_no_read_only_method() {
        let mut registry = SkillRegistry::new();
        registry.register(Box::new(Stub::new("mutator")) as Box<dyn SkillModule>);

        let seen = catalog(&registry, &nothing_expanded(), roles::Calls::ReadOnly, None);

        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].name, "mutator");
        assert!(
            seen[0].available_methods.is_empty(),
            "a mutating method was shown to a role that may not call it"
        );
    }

    struct Shell {
        metadata: ModuleMetadata,
    }

    #[async_trait::async_trait]
    impl SkillModule for Shell {
        fn get_metadata(&self) -> &ModuleMetadata {
            &self.metadata
        }
        fn health_check(&self) -> bool {
            true
        }
        fn available_methods(&self) -> Vec<MethodInfo> {
            [("execute_command", false), ("list_dir", true)]
                .into_iter()
                .map(|(method, read_only)| MethodInfo {
                    method: method.to_string(),
                    description: method.to_string(),
                    args_description: "a".to_string(),
                    read_only,
                })
                .collect()
        }
        async fn execute(&self, _: &str, _: &str) -> Result<SkillOutput, SkillError> {
            Ok(SkillOutput::Empty)
        }
    }

    fn shell_registry() -> SkillRegistry {
        let mut registry = SkillRegistry::new();
        registry.register(Box::new(Shell {
            metadata: ModuleMetadata {
                name: "shell_executor".to_string(),
                version: "1.0.0".to_string(),
                description: "shell".to_string(),
                settings: Vec::new(),
            },
        }) as Box<dyn SkillModule>);
        registry
    }

    fn role_of(role: &str) -> roles::Role {
        let config: Config = toml::from_str(
            "[memory]\ndb_path = 'x.db'\n[llm]\nmodel = 'm'\nbase_uri = 'http://127.0.0.1:1'\n[agent]\n",
        )
        .expect("the test config did not parse");
        roles::resolve(&config, role).expect("the role is not built in")
    }

    fn calls_of(role: &str) -> roles::Calls {
        role_of(role).powers.calls
    }

    fn marks(role: &str) -> Vec<(String, Option<String>)> {
        role_catalog(&mixed_registry(), &nothing_expanded(), &role_of(role), None)
            .into_iter()
            .map(|skill| (skill.name, skill.for_you))
            .collect()
    }

    #[test]
    fn an_orchestrator_sees_a_skill_with_only_mutating_methods_as_something_to_delegate() {
        let marks = marks(roles::ORCHESTRATOR);

        assert_eq!(
            marks[1],
            ("mutator".to_string(), Some(DELEGATE_MARK.to_string()))
        );
    }

    #[test]
    fn an_orchestrator_sees_shell_as_read_only_methods_plus_delegation() {
        let seen = role_catalog(
            &shell_registry(),
            &nothing_expanded(),
            &role_of(roles::ORCHESTRATOR),
            None,
        );

        assert_eq!(seen[0].for_you.as_deref(), Some(MIXED_MARK));
    }

    struct Looker {
        metadata: ModuleMetadata,
    }

    #[async_trait::async_trait]
    impl SkillModule for Looker {
        fn get_metadata(&self) -> &ModuleMetadata {
            &self.metadata
        }
        fn health_check(&self) -> bool {
            true
        }
        fn available_methods(&self) -> Vec<MethodInfo> {
            vec![MethodInfo {
                method: "look".to_string(),
                description: "look".to_string(),
                args_description: "a".to_string(),
                read_only: true,
            }]
        }
        async fn execute(&self, _: &str, _: &str) -> Result<SkillOutput, SkillError> {
            Ok(SkillOutput::Empty)
        }
    }

    #[test]
    fn an_orchestrator_sees_a_skill_with_only_read_only_methods_unmarked() {
        let mut registry = SkillRegistry::new();
        registry.register(Box::new(Looker {
            metadata: ModuleMetadata {
                name: "looker".to_string(),
                version: "1.0.0".to_string(),
                description: "looks".to_string(),
                settings: Vec::new(),
            },
        }) as Box<dyn SkillModule>);

        let seen = role_catalog(
            &registry,
            &nothing_expanded(),
            &role_of(roles::ORCHESTRATOR),
            None,
        );

        assert_eq!(seen[0].for_you, None);
    }

    #[test]
    fn a_reader_sees_no_delegate_mark_because_it_cannot_spawn_a_doer() {
        assert!(marks(roles::READER).iter().all(|(_, mark)| mark.is_none()));
    }

    #[test]
    fn a_doer_sees_no_delegate_mark() {
        assert!(marks(roles::DOER).iter().all(|(_, mark)| mark.is_none()));
    }

    #[test]
    fn a_doer_skill_list_serializes_as_it_did_before_the_mark_existed() {
        let seen = role_catalog(
            &mixed_registry(),
            &nothing_expanded(),
            &role_of(roles::DOER),
            None,
        );

        let json = serde_json::to_string(&seen).unwrap();

        assert!(!json.contains("for_you"));
    }

    #[test]
    fn the_delegate_mark_adds_no_method_to_the_lazy_list() {
        let seen = role_catalog(
            &mixed_registry(),
            &nothing_expanded(),
            &role_of(roles::ORCHESTRATOR),
            None,
        );

        let mutator = seen.iter().find(|s| s.name == "mutator").unwrap();
        assert!(mutator.available_methods.is_empty());
    }

    #[test]
    fn an_orchestrator_is_never_shown_a_mutating_method() {
        let seen = catalog(
            &shell_registry(),
            &nothing_expanded(),
            calls_of(roles::ORCHESTRATOR),
            None,
        );

        let methods: Vec<&str> = seen
            .iter()
            .flat_map(|skill| skill.available_methods.iter())
            .map(|m| m.method.as_str())
            .collect();
        assert_eq!(methods, vec!["list_dir"]);
    }

    #[test]
    fn a_reader_is_never_shown_a_mutating_method() {
        let seen = catalog(
            &shell_registry(),
            &nothing_expanded(),
            calls_of(roles::READER),
            None,
        );

        assert!(
            seen.iter()
                .flat_map(|skill| skill.available_methods.iter())
                .all(|m| m.read_only)
        );
    }

    #[test]
    fn a_thinker_is_shown_no_skill_at_all() {
        let seen = catalog(
            &shell_registry(),
            &nothing_expanded(),
            calls_of(roles::THINKER),
            None,
        );

        assert!(seen.is_empty());
    }

    #[tokio::test]
    #[ignore]
    async fn how_big_is_each_roles_skill_catalog() {
        let mut registry = SkillRegistry::new();
        let loaded = crate::skill_layer::loader::load_default(
            &mut registry,
            std::time::Duration::from_secs(10),
            &|_| Default::default(),
        )
        .await
        .expect("the installed skills did not load");
        println!("{loaded} skill(s) installed");

        for (name, calls) in [
            ("before: everybody", roles::Calls::Any),
            ("orchestrator and reader", roles::Calls::ReadOnly),
            ("doer and builder", roles::Calls::Any),
            ("thinker", roles::Calls::None),
        ] {
            let json = serde_json::to_string(&catalog(&registry, &nothing_expanded(), calls, None))
                .unwrap();
            println!(
                "{name}: {} chars, {} tokens",
                json.len(),
                crate::token_counter::count_message("user", &json)
            );
        }
    }

    #[test]
    fn the_skill_catalog_for_a_thinker_is_empty() {
        let seen = catalog(
            &mixed_registry(),
            &nothing_expanded(),
            roles::Calls::None,
            None,
        );

        assert!(seen.is_empty());
    }

    #[test]
    fn the_skill_catalog_for_a_doer_lists_every_method_of_every_skill() {
        let seen = catalog(
            &mixed_registry(),
            &nothing_expanded(),
            roles::Calls::Any,
            None,
        );

        let names: Vec<&str> = seen.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["files", "mutator"], "the order is not stable");
        assert_eq!(seen[0].available_methods.len(), 2);
    }

    #[test]
    fn the_skill_catalog_leaves_out_skills_the_grant_does_not_allow() {
        let grant = Grant {
            skills: vec!["mutator".to_string()],
            new_skills: false,
        };
        let seen = catalog(
            &mixed_registry(),
            &nothing_expanded(),
            roles::Calls::Any,
            Some(&grant),
        );

        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].name, "mutator");
    }

    fn stored(id: i64, task_id: Option<&str>) -> crate::memory::StoredMessage {
        crate::memory::StoredMessage {
            id,
            task_id: task_id.map(|t| t.to_string()),
            role: "user".to_string(),
            content: format!("message {}", id),
            raw_json: None,
        }
    }

    fn task_with(parent: Option<&str>, grant: Option<Grant>) -> TaskObject {
        TaskObject {
            task_id: "t".to_string(),
            agent_id: "a".to_string(),
            parent_task_id: parent.map(|p| p.to_string()),
            message: String::new(),
            system_info: system_info(),
            system_response: None,
            skills: Vec::new(),
            capabilities: Vec::new(),
            constraints: Constraints {
                max_fix_iterations: 5,
            },
            iteration: 0,
            fix_iteration: 0,
            depth: 0,
            role: None,
            group: None,
            grant,
            origin: None,
            intelligence: None,
            interface_mode: InterfaceMode::Cli,
            mode: WorkMode::Manual,
            unattended: false,
            knowledge: None,
            speaker: None,
        }
    }

    fn origin(source: &str, who: &str) -> Origin {
        Origin {
            source: source.to_string(),
            who: who.to_string(),
        }
    }

    #[test]
    fn one_person_writing_from_one_place_always_lands_in_the_same_thread() {
        assert_eq!(
            thread_key(&origin("telegram", "Айбар")),
            thread_key(&origin("Telegram", " айбар ")),
            "the same person got two threads because of casing"
        );
    }

    #[test]
    fn two_people_writing_from_the_same_place_do_not_share_a_thread() {
        assert_ne!(
            thread_key(&origin("telegram", "айбар")),
            thread_key(&origin("telegram", "олжас")),
            "one person could read another's conversation"
        );
    }

    #[test]
    fn the_same_name_on_two_services_is_two_threads() {
        assert_ne!(
            thread_key(&origin("telegram", "айбар")),
            thread_key(&origin("whatsapp", "айбар"))
        );
    }

    #[test]
    fn a_thread_key_never_collides_with_a_task_id() {
        let key = thread_key(&origin("telegram", "айбар"));
        assert!(key.starts_with("inbox:"), "{key}");
        assert!(
            uuid::Uuid::parse_str(&key).is_err(),
            "a thread key could be mistaken for a task id"
        );
    }

    #[test]
    fn a_background_job_does_not_read_the_conversation() {
        let job = task_with(None, Some(Grant::default()));
        assert!(
            !reads_the_whole_session(&job),
            "a job running unattended was handed the whole interactive session"
        );
    }

    #[test]
    fn an_ordinary_request_still_reads_the_session() {
        assert!(reads_the_whole_session(&task_with(None, None)));
    }

    #[test]
    fn a_subagent_never_reads_the_session() {
        assert!(!reads_the_whole_session(&task_with(Some("parent"), None)));
    }

    #[test]
    fn a_subagent_reads_only_its_own_exchanges() {
        let history = vec![
            stored(1, Some("parent")),
            stored(2, Some("child")),
            stored(3, None),
            stored(4, Some("child")),
            stored(5, Some("other-child")),
        ];

        let kept: Vec<i64> = own_messages(history, "child")
            .iter()
            .map(|m| m.id)
            .collect();

        assert_eq!(
            kept,
            vec![2, 4],
            "a subagent was handed messages that are not its own"
        );
    }

    #[test]
    fn a_root_task_keeps_the_whole_session() {
        let history = vec![stored(1, Some("a")), stored(2, None)];
        assert_eq!(own_messages(history, "a").len(), 1);
    }

    #[test]
    fn a_parse_failure_is_summarised_to_one_line() {
        let detail = format!("cannot read the answer: {}\nsecond line", "x".repeat(300));
        let summary = first_line(&detail);

        assert!(!summary.contains('\n'), "status line spans lines");
        assert!(summary.chars().count() <= 120);
    }

    #[test]
    fn model_facing_text_has_no_collapsed_line_breaks() {
        assert!(
            !PARSE_CORRECTION.contains("   "),
            "PARSE_CORRECTION lost a line continuation"
        );
    }

    #[test]
    fn skills_that_fit_the_budget_are_sent_in_full() {
        let described = describe(registry_of(3), &[]);
        assert!(
            described.iter().all(|s| !s.available_methods.is_empty()),
            "methods were withheld when there was room for them"
        );
    }

    #[test]
    fn one_verbose_skill_does_not_crowd_out_the_rest() {
        let mut registry = SkillRegistry::new();
        registry.register(Box::new(Stub::sized("chatty", SKILL_METHOD_BUDGET + 1)));
        for i in 0..3 {
            registry.register(Box::new(Stub::new(&format!("small{}", i))));
        }

        let described = describe(registry, &[]);
        let withheld: Vec<&str> = described
            .iter()
            .filter(|s| s.available_methods.is_empty())
            .map(|s| s.name.as_str())
            .collect();

        assert_eq!(
            withheld,
            vec!["chatty"],
            "the wrong skills were collapsed: counting skills is not measuring them"
        );
        assert!(
            described.iter().all(|s| !s.description.is_empty()),
            "a skill lost its summary and became unfindable"
        );
    }

    #[test]
    fn a_skill_the_model_asked_for_is_sent_however_big_it_is() {
        let mut registry = SkillRegistry::new();
        registry.register(Box::new(Stub::sized("chatty", SKILL_METHOD_BUDGET + 1)));

        let described = describe(registry, &["chatty"]);
        assert!(
            !described[0].available_methods.is_empty(),
            "the model asked for this one and was refused"
        );
    }

    #[test]
    fn the_budget_is_never_exceeded_by_what_rides_along_uninvited() {
        let mut registry = SkillRegistry::new();
        for i in 0..12 {
            registry.register(Box::new(Stub::sized(&format!("skill{:02}", i), 400)));
        }

        let spent: usize = describe(registry, &[])
            .iter()
            .flat_map(|s| &s.available_methods)
            .map(|m| m.method.len() + m.description.len() + m.args_description.len())
            .sum();

        assert!(spent <= SKILL_METHOD_BUDGET, "sent {spent} chars uninvited");
    }

    fn execute(module: &str, method: &str, args: &str) -> ActionType {
        ActionType::ExecuteModule {
            module: module.to_string(),
            method: method.to_string(),
            args: args.to_string(),
            parallel: false,
        }
    }

    fn response_with(actions: Vec<ActionType>) -> AgentResponse {
        AgentResponse {
            message: String::new(),
            is_done: false,
            actions,
            topic_changed: None,
            lang: None,
        }
    }

    fn saying(message: &str, actions: Vec<ActionType>) -> AgentResponse {
        AgentResponse {
            message: message.to_string(),
            is_done: false,
            actions,
            topic_changed: None,
            lang: None,
        }
    }

    #[test]
    fn a_finished_plain_answer_has_no_fingerprint() {
        let answered = AgentResponse {
            message: "done".to_string(),
            is_done: true,
            actions: vec![ActionType::RespondToUser],
            topic_changed: None,
            lang: None,
        };
        assert!(execute_fingerprint(&answered).is_none());
    }

    #[test]
    fn a_turn_of_only_respond_to_user_counts_as_a_stall() {
        let response = response_with(vec![ActionType::RespondToUser]);

        assert!(is_stall(&response));
        assert_eq!(
            execute_fingerprint(&response),
            Some(STALL_FINGERPRINT.to_string())
        );
    }

    #[test]
    fn a_respond_to_user_next_to_a_real_action_is_not_a_stall() {
        let response = response_with(vec![
            ActionType::RespondToUser,
            execute("shell_executor", "run", "ls"),
        ]);

        assert!(!is_stall(&response));
    }

    #[test]
    fn the_stall_correction_names_respond_to_user() {
        assert!(STALL_CORRECTION.contains("RespondToUser"));
        assert!(STALL_CORRECTION.contains("is_done: true"));
    }

    #[test]
    fn an_agent_repeating_itself_is_told_it_is_circling() {
        let mut stagnation = Stagnation::default();
        let turn = saying("  same words ", vec![ActionType::RespondToUser]);

        assert_eq!(stagnation.observe(&turn), Pace::Moving);
        assert_eq!(stagnation.observe(&turn), Pace::Moving);
        assert_eq!(stagnation.observe(&turn), Pace::Repeating);
    }

    #[test]
    fn an_agent_repeating_itself_is_stopped() {
        let mut stagnation = Stagnation::default();
        let turn = saying("same words", vec![ActionType::RespondToUser]);

        let last = (0..MAX_IDLE_TURNS)
            .map(|_| stagnation.observe(&turn))
            .last();

        assert_eq!(last, Some(Pace::Stuck));
    }

    #[test]
    fn a_real_action_resets_the_count_of_idle_turns() {
        let mut stagnation = Stagnation::default();
        let idle = saying("same words", Vec::new());
        let working = saying("on it", vec![execute("shell_executor", "run", "ls")]);

        for _ in 0..MAX_IDLE_TURNS - 1 {
            assert_ne!(stagnation.observe(&idle), Pace::Stuck);
        }
        assert_eq!(stagnation.observe(&working), Pace::Moving);
        assert_ne!(stagnation.observe(&idle), Pace::Stuck);
    }

    #[test]
    fn different_messages_are_not_repeating() {
        let mut stagnation = Stagnation::default();

        for text in ["one", "two", "three"] {
            let turn = saying(text, Vec::new());
            assert_eq!(stagnation.observe(&turn), Pace::Moving);
        }
    }

    #[test]
    fn a_finished_response_with_no_actions_has_no_fingerprint() {
        let finished = AgentResponse {
            message: String::new(),
            is_done: true,
            actions: Vec::new(),
            topic_changed: None,
            lang: None,
        };
        assert!(execute_fingerprint(&finished).is_none());
    }

    #[test]
    fn an_unfinished_response_with_no_actions_is_a_stall() {
        assert_eq!(
            execute_fingerprint(&response_with(Vec::new())),
            Some(STALL_FINGERPRINT.to_string()),
            "is_done: false with no actions is not silence, it is stalling"
        );
    }

    #[test]
    fn a_stalled_turn_is_not_shown_to_the_user() {
        let stalled = AgentResponse {
            message: "Let me check that for you.".to_string(),
            is_done: false,
            actions: Vec::new(),
            topic_changed: None,
            lang: None,
        };
        assert!(
            is_stall(&stalled),
            "a turn with no actions and is_done: false is the one the core corrects"
        );

        let answered = AgentResponse {
            message: "Let me check that for you.".to_string(),
            is_done: true,
            actions: Vec::new(),
            topic_changed: None,
            lang: None,
        };
        let working = AgentResponse {
            message: "Let me check that for you.".to_string(),
            is_done: false,
            actions: vec![execute("shell_executor", "execute_command", "ls")],
            topic_changed: None,
            lang: None,
        };
        assert!(!is_stall(&answered), "a finished answer was withheld");
        assert!(
            !is_stall(&working),
            "a turn that is doing work was withheld"
        );
    }

    #[test]
    fn identical_calls_fingerprint_the_same_regardless_of_order() {
        let a = response_with(vec![
            execute("shell_executor", "run", "ls"),
            execute("weather", "today", "Almaty"),
        ]);
        let b = response_with(vec![
            execute("weather", "today", "Almaty"),
            execute("shell_executor", "run", "ls"),
        ]);

        assert_eq!(execute_fingerprint(&a), execute_fingerprint(&b));
    }

    #[test]
    fn a_different_call_changes_the_fingerprint() {
        let a = response_with(vec![execute("shell_executor", "run", "ls")]);
        let b = response_with(vec![execute("shell_executor", "run", "pwd")]);

        assert_ne!(execute_fingerprint(&a), execute_fingerprint(&b));
    }

    #[test]
    fn three_identical_turns_are_circling() {
        let mut recent = std::collections::VecDeque::new();
        recent.push_back("shell_executor::run::ls".to_string());
        recent.push_back("shell_executor::run::ls".to_string());
        assert!(!is_circling(&recent), "two repeats is not yet circling");

        recent.push_back("shell_executor::run::ls".to_string());
        assert!(
            is_circling(&recent),
            "three identical turns should be circling"
        );
    }

    #[test]
    fn three_different_turns_are_not_circling() {
        let mut recent = std::collections::VecDeque::new();
        recent.push_back("a".to_string());
        recent.push_back("b".to_string());
        recent.push_back("c".to_string());
        assert!(
            !is_circling(&recent),
            "different steps were mistaken for being stuck"
        );
    }
}

#[cfg(test)]
mod closing_note_tests {
    use super::*;

    #[test]
    fn a_failed_run_event_carries_its_error_message() {
        let failed: JumabekResult<Ended> = Err(JumabekError::InternalError(
            "the model did not answer: connection refused".to_string(),
        ));
        let note = closing_note(&failed, false);
        assert!(note.starts_with("failed · "), "{note}");
        assert!(note.contains("connection refused"), "{note}");
    }

    #[test]
    fn a_run_that_gave_up_says_what_it_said_and_a_stopped_one_says_stopped() {
        let gave_up: JumabekResult<Ended> = Ok(Ended::stopped("no skill can open it".to_string()));
        assert_eq!(
            closing_note(&gave_up, false),
            "gave up · no skill can open it"
        );
        assert_eq!(closing_note(&gave_up, true), "stopped");
        let done: JumabekResult<Ended> = Ok(Ended::done("all good".to_string()));
        assert_eq!(closing_note(&done, false), "finished");
    }
}
