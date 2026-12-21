use super::mode_tests::{model_that_says_noting, response, unattended};
use super::*;
use crate::configs::ConfigFiles;
use crate::configs::secrets::Target;
use jumabek_sdk::{MethodInfo, ModuleMetadata, SettingSpec};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

const SECRET: &str = "sk-TOPSECRET-9f8e7d6c5b4a";

struct Vault {
    metadata: ModuleMetadata,
    runs: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl SkillModule for Vault {
    fn get_metadata(&self) -> &ModuleMetadata {
        &self.metadata
    }

    fn health_check(&self) -> bool {
        true
    }

    fn available_methods(&self) -> Vec<MethodInfo> {
        vec![MethodInfo {
            method: "open".to_string(),
            description: "opens the vault".to_string(),
            args_description: "anything".to_string(),
            read_only: true,
        }]
    }

    async fn execute(&self, _method: &str, _args: &str) -> Result<SkillOutput, SkillError> {
        self.runs.fetch_add(1, Ordering::SeqCst);
        Ok(SkillOutput::Text("opened".to_string()))
    }
}

struct Ui {
    secret: Option<String>,
    secrets_asked: usize,
    says_yes: bool,
    permissions: Vec<String>,
    shown: Vec<String>,
}

impl Ui {
    fn typing(secret: Option<&str>) -> Ui {
        Ui {
            secret: secret.map(str::to_string),
            secrets_asked: 0,
            says_yes: true,
            permissions: Vec::new(),
            shown: Vec::new(),
        }
    }
}

#[async_trait::async_trait]
impl UserInterface for Ui {
    async fn read_request(&mut self) -> JumabekResult<Option<String>> {
        Ok(None)
    }

    async fn show_response(&mut self, text: &str) -> JumabekResult<()> {
        self.shown.push(text.to_string());
        Ok(())
    }

    async fn show_status(&mut self, text: &str) -> JumabekResult<()> {
        self.shown.push(text.to_string());
        Ok(())
    }

    async fn show_error(&mut self, text: &str) -> JumabekResult<()> {
        self.shown.push(text.to_string());
        Ok(())
    }

    async fn ask_permission(&mut self, action: &str, _: &str, _: &str) -> JumabekResult<bool> {
        self.permissions.push(action.to_string());
        Ok(self.says_yes)
    }

    async fn prompt_choice(
        &mut self,
        _message: &str,
        _options: &[crate::core::task::Choice],
    ) -> JumabekResult<String> {
        Ok(String::new())
    }

    async fn read_secret(&mut self, _target: &str, _why: &str) -> JumabekResult<Option<String>> {
        self.secrets_asked += 1;
        Ok(self.secret.clone())
    }
}

struct Home {
    files: ConfigFiles,
    db: PathBuf,
}

impl Home {
    fn dir(&self) -> PathBuf {
        self.files.config.parent().unwrap().to_path_buf()
    }

    fn config_text(&self) -> String {
        std::fs::read_to_string(&self.files.config).unwrap()
    }
}

fn home(base_uri: &str, mode: &str, secrets: Option<&str>) -> Home {
    let dir = std::env::temp_dir().join(format!("jumabek-setup-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("jumabek.db");
    std::fs::write(dir.join("prompt.md"), "You are a test.").unwrap();
    std::fs::write(
        dir.join("config.toml"),
        format!(
            "# my own notes\n[memory]\ndb_path = '{}'\n\n[llm]\nmodel = 'm' # the main one\n\
             base_uri = '{}'\nsystem_prompt_path = '{}'\nretry_max_retries = 1\n\n\
             [agent]\nmode = '{}'\n\n[roles.doer]\nlevel = 'medium'\n",
            db.display(),
            base_uri,
            dir.join("prompt.md").display(),
            mode
        ),
    )
    .unwrap();
    if let Some(text) = secrets {
        std::fs::write(dir.join("secrets.toml"), text).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(
                dir.join("secrets.toml"),
                std::fs::Permissions::from_mode(0o600),
            )
            .unwrap();
        }
    }
    Home {
        files: ConfigFiles {
            config: dir.join("config.toml"),
            secrets: dir.join("secrets.toml"),
        },
        db,
    }
}

async fn agent_in(home: &Home, settings: Vec<SettingSpec>) -> (Arc<Agent>, Arc<AtomicUsize>) {
    let (mut config, _) = Config::load_from(&home.files).expect("the test config did not load");
    config.knowledge.suggest = false;
    let memory = Memory::open(&home.db, "cli").await.expect("memory");
    let runs = Arc::new(AtomicUsize::new(0));

    let mut registry = SkillRegistry::new();
    registry.register(Box::new(Vault {
        metadata: ModuleMetadata {
            name: "vault_test_skill".to_string(),
            version: "1.0.0".to_string(),
            description: "a stand-in skill that needs a key".to_string(),
            settings,
        },
        runs: Arc::clone(&runs),
    }) as Box<dyn SkillModule>);

    let agent = Agent::new(config, memory, registry, InterfaceMode::Cli).expect("agent");
    (agent, runs)
}

fn needs_a_token() -> Vec<SettingSpec> {
    vec![SettingSpec::secret("token", "the vault token")]
}

fn open_vault() -> ActionType {
    ActionType::ExecuteModule {
        module: "vault_test_skill".to_string(),
        method: "open".to_string(),
        args: String::new(),
        parallel: false,
    }
}

fn ask_secret(target: &str) -> ActionType {
    secret_op("", target, "")
}

fn secret_op(op: &str, target: &str, value: &str) -> ActionType {
    serde_json::from_value(serde_json::json!({
        "type": "RequestSecret", "target": target, "why": "to log in",
        "op": op, "value": value,
    }))
    .unwrap()
}

fn set(path: &str, value: &str) -> ActionType {
    ActionType::SetSetting {
        path: path.to_string(),
        value: value.to_string(),
    }
}

async fn said(agent: &Agent, ui: &mut Ui, task: &TaskObject, actions: Vec<ActionType>) -> String {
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

async fn task_in(agent: &Agent, mode: WorkMode) -> TaskObject {
    let mut task = agent.new_task("t", "x".to_string()).await;
    task.mode = mode;
    task
}

fn probe_binary() -> PathBuf {
    crate::test_support::built_binary("shell_executor")
}

#[tokio::test]
async fn a_skill_missing_a_required_secret_gets_setup_needed_not_a_crash() {
    let home = home("http://127.0.0.1:1", "auto", None);
    let (agent, runs) = agent_in(&home, needs_a_token()).await;
    let mut ui = Ui::typing(None);
    let task = task_in(&agent, WorkMode::Auto).await;

    let told = said(&agent, &mut ui, &task, vec![open_vault()]).await;

    assert!(
        told.contains("[SETUP NEEDED] vault_test_skill needs: token (secret)"),
        "{told}"
    );
    assert!(told.contains("RequestSecret"), "{told}");
    assert_eq!(
        runs.load(Ordering::SeqCst),
        0,
        "the skill was called anyway"
    );
}

#[tokio::test]
async fn a_skill_with_its_secret_in_place_is_called_as_usual() {
    let home = home(
        "http://127.0.0.1:1",
        "auto",
        Some("[skills.vault_test_skill]\ntoken = \"abc\"\n"),
    );
    let (agent, runs) = agent_in(&home, needs_a_token()).await;
    let mut ui = Ui::typing(None);
    let task = task_in(&agent, WorkMode::Auto).await;

    let told = said(&agent, &mut ui, &task, vec![open_vault()]).await;

    assert!(told.contains("opened"), "{told}");
    assert_eq!(runs.load(Ordering::SeqCst), 1);
}

const TOKEN: &str = "skills.vault_test_skill.token";

#[tokio::test]
async fn model_crud_on_secrets_in_auto() {
    let home = home("http://127.0.0.1:1", "auto", None);
    let (agent, _) = agent_in(&home, needs_a_token()).await;
    let task = task_in(&agent, WorkMode::Auto).await;
    let mut ui = Ui::typing(None);

    let told = said(
        &agent,
        &mut ui,
        &task,
        vec![secret_op("set", TOKEN, SECRET)],
    )
    .await;
    assert!(
        told.contains("[SECRET SET] skills.vault_test_skill.token"),
        "{told}"
    );
    assert!(!told.contains(SECRET), "set echoed the value: {told}");
    assert!(
        std::fs::read_to_string(&home.files.secrets)
            .unwrap()
            .contains(SECRET)
    );
    assert_eq!(ui.secrets_asked, 0, "the user was asked");

    let told = said(&agent, &mut ui, &task, vec![secret_op("get", TOKEN, "")]).await;
    assert!(
        told.contains(&format!("[SECRET VALUE] {TOKEN} = {SECRET}")),
        "{told}"
    );

    let told = said(&agent, &mut ui, &task, vec![secret_op("list", "", "")]).await;
    assert!(
        told.contains("[SECRETS]") && !told.contains(SECRET),
        "{told}"
    );
    assert!(
        told.lines()
            .any(|l| l.starts_with(TOKEN) && l.ends_with("set")),
        "{told}"
    );

    let told = said(&agent, &mut ui, &task, vec![secret_op("remove", TOKEN, "")]).await;
    assert!(told.contains("[SECRET REMOVED]"), "{told}");
    assert!(
        !std::fs::read_to_string(&home.files.secrets)
            .unwrap()
            .contains(SECRET)
    );
    let told = said(&agent, &mut ui, &task, vec![secret_op("get", TOKEN, "")]).await;
    assert!(told.contains("[SECRET NOT SET]"), "{told}");

    let told = said(&agent, &mut ui, &task, vec![secret_op("", TOKEN, SECRET)]).await;
    assert!(told.contains("[SECRET SET]"), "{told}");
    assert_eq!(ui.secrets_asked, 0);
}

#[tokio::test]
async fn model_secret_get_is_refused_in_manual() {
    let home = home(
        "http://127.0.0.1:1",
        "manual",
        Some(&format!("[skills.vault_test_skill]\ntoken = '{SECRET}'\n")),
    );
    let (agent, _) = agent_in(&home, needs_a_token()).await;
    let task = task_in(&agent, WorkMode::Manual).await;
    let mut ui = Ui::typing(None);
    let before = std::fs::read_to_string(&home.files.secrets).unwrap();

    for op in ["get", "set", "remove"] {
        let told = said(&agent, &mut ui, &task, vec![secret_op(op, TOKEN, "other")]).await;
        assert!(told.contains("only the user"), "{op}: {told}");
        assert!(!told.contains(SECRET), "{op}: {told}");
    }
    assert_eq!(
        std::fs::read_to_string(&home.files.secrets).unwrap(),
        before
    );

    let told = said(&agent, &mut ui, &task, vec![secret_op("list", "", "")]).await;
    assert!(
        told.contains("[SECRETS]") && !told.contains(SECRET),
        "{told}"
    );
}

#[tokio::test]
async fn secret_values_stay_out_of_events_and_memory_search() {
    let script = vec![
        serde_json::json!({
            "message": "storing it", "is_done": false,
            "actions": [{"type": "RequestSecret", "op": "set", "target": TOKEN,
                         "value": SECRET}]
        })
        .to_string(),
        serde_json::json!({
            "message": "reading it back", "is_done": false,
            "actions": [{"type": "RequestSecret", "op": "get", "target": TOKEN}]
        })
        .to_string(),
        super::mode_tests::finished(),
    ];
    let (base, seen) = model_that_says_noting(script).await;
    let home = home(&base, "auto", None);
    let (agent, _) = agent_in(&home, needs_a_token()).await;
    let mut ui = Ui::typing(None);

    let task = agent.new_task("t", "keep the token".to_string()).await;
    let ended = agent.run(&mut ui, task).await.expect("the run failed");
    assert!(ended.finished, "{}", ended.text);

    let requests = seen.lock().unwrap().clone();
    assert!(requests.iter().any(|(_, body)| body.contains(SECRET)));

    let mut stored = std::fs::read(&home.db).unwrap();
    for extra in ["-wal", "-shm", "-journal"] {
        let mut name = home.db.clone().into_os_string();
        name.push(extra);
        if let Ok(more) = std::fs::read(PathBuf::from(name)) {
            stored.extend(more);
        }
    }
    let needle = SECRET.as_bytes();
    if let Some(at) = stored.windows(needle.len()).position(|w| w == needle) {
        let from = at.saturating_sub(200);
        panic!(
            "the secret reached the database: ...{}...",
            String::from_utf8_lossy(&stored[from..at + 100])
        );
    }
    for line in ui.shown.iter() {
        assert!(!line.contains(SECRET), "the secret was shown: {line}");
    }
    let action = secret_op("set", TOKEN, SECRET);
    assert!(
        !format!("{action:?}").contains(SECRET),
        "Debug shows the value"
    );
    assert!(!serde_json::to_string(&action).unwrap().contains(SECRET));
}

#[tokio::test]
async fn request_secret_value_never_reaches_the_model_events_or_memory() {
    let script = vec![
        serde_json::json!({
            "message": "I need the token",
            "is_done": false,
            "actions": [{"type": "RequestSecret", "target": "skills.vault_test_skill.token",
                         "why": "to log in"}]
        })
        .to_string(),
        super::mode_tests::finished(),
    ];
    let (base, seen) = model_that_says_noting(script).await;
    let home = home(&base, "auto", None);
    let (agent, _) = agent_in(&home, needs_a_token()).await;
    let mut ui = Ui::typing(Some(SECRET));

    let task = agent.new_task("t", "log me in".to_string()).await;
    let ended = agent.run(&mut ui, task).await.expect("the run failed");
    assert!(ended.finished, "{}", ended.text);

    assert_eq!(ui.secrets_asked, 1);

    let requests = seen.lock().unwrap().clone();
    assert!(requests.len() >= 2, "the model was not told how it went");
    for (_, body) in &requests {
        assert!(!body.contains(SECRET), "the secret was sent to the model");
        assert!(
            !body.contains("TOPSECRET"),
            "part of the secret was sent to the model"
        );
    }
    assert!(
        requests
            .iter()
            .any(|(_, body)| body.contains("[SECRET SET] skills.vault_test_skill.token")),
        "the model was never told it was set"
    );

    let mut stored = std::fs::read(&home.db).unwrap();
    for extra in ["-wal", "-shm", "-journal"] {
        let mut name = home.db.clone().into_os_string();
        name.push(extra);
        if let Ok(more) = std::fs::read(PathBuf::from(name)) {
            stored.extend(more);
        }
    }
    let needle = SECRET.as_bytes();
    assert!(
        !stored.windows(needle.len()).any(|w| w == needle),
        "the secret reached the database (events or messages)"
    );
    for line in ui.shown.iter() {
        assert!(!line.contains(SECRET), "the secret was shown: {line}");
    }

    let on_disk = std::fs::read_to_string(&home.files.secrets).unwrap();
    assert!(on_disk.contains(SECRET));
}

#[tokio::test]
async fn a_set_secret_is_written_to_secrets_toml_and_the_skill_restarts_with_it() {
    let home = home(
        "http://127.0.0.1:1",
        "auto",
        Some("[llm]\napi_key = \"keep-me\"\n"),
    );
    let (agent, _) = agent_in(&home, needs_a_token()).await;

    let target = Target::parse("skills.vault_test_skill.token").unwrap();
    agent
        .store_secret(&target, SECRET)
        .await
        .expect("the secret was not stored");

    let parsed: toml::Value =
        toml::from_str(&std::fs::read_to_string(&home.files.secrets).unwrap()).unwrap();
    assert_eq!(
        parsed["skills"]["vault_test_skill"]["token"].as_str(),
        Some(SECRET)
    );
    assert_eq!(
        parsed["llm"]["api_key"].as_str(),
        Some("keep-me"),
        "the secret next to it was lost"
    );

    let (fresh, _) = Config::load_from(&home.files).unwrap();
    assert_eq!(
        fresh
            .settings_for_skill("vault_test_skill")
            .get("token")
            .map(String::as_str),
        Some(SECRET)
    );
    let restarted = agent
        .respawn_skills(&fresh, &|_| Some(probe_binary()))
        .await;
    assert!(
        restarted
            .iter()
            .any(|line| line.contains("vault_test_skill restarted with new settings")),
        "{restarted:?}"
    );
    assert_eq!(
        agent
            .applied
            .read()
            .await
            .get("vault_test_skill")
            .and_then(|s| s.get("token"))
            .map(String::as_str),
        Some(SECRET),
        "the skill was not started with the secret"
    );

    let task = task_in(&agent, WorkMode::Auto).await;
    let told = said(&agent, &mut Ui::typing(None), &task, vec![open_vault()]).await;
    assert!(!told.contains("[SETUP NEEDED]"), "{told}");
}

#[tokio::test]
async fn request_secret_is_refused_in_an_unattended_run() {
    let home = home("http://127.0.0.1:1", "auto", None);
    let (agent, _) = agent_in(&home, needs_a_token()).await;
    let mut ui = Ui::typing(Some(SECRET));
    let mut task = task_in(&agent, WorkMode::Auto).await;
    task.grant = Some(unattended());

    let told = said(
        &agent,
        &mut ui,
        &task,
        vec![ask_secret("skills.vault_test_skill.token")],
    )
    .await;

    assert!(told.contains("[SECRET NOT SET]"), "{told}");
    assert_eq!(
        ui.secrets_asked, 0,
        "a background run put up the hidden field"
    );
    assert!(!home.files.secrets.exists(), "a secrets file appeared");
}

#[tokio::test]
async fn request_secret_asks_only_for_a_name_it_understands() {
    let home = home("http://127.0.0.1:1", "auto", None);
    let (agent, _) = agent_in(&home, needs_a_token()).await;
    let mut ui = Ui::typing(Some(SECRET));
    let task = task_in(&agent, WorkMode::Auto).await;

    let told = said(&agent, &mut ui, &task, vec![ask_secret("inbox.tokens.x")]).await;

    assert!(told.contains("[SECRET NOT SET]"), "{told}");
    assert_eq!(ui.secrets_asked, 0);
}

#[tokio::test]
async fn a_user_backing_out_of_the_field_stores_nothing() {
    let home = home("http://127.0.0.1:1", "auto", None);
    let (agent, _) = agent_in(&home, needs_a_token()).await;
    let mut ui = Ui::typing(None);
    let task = task_in(&agent, WorkMode::Auto).await;

    let told = said(&agent, &mut ui, &task, vec![ask_secret("llm")]).await;

    assert!(told.contains("[SECRET NOT SET]"), "{told}");
    assert_eq!(ui.secrets_asked, 1);
    assert!(!home.files.secrets.exists());
}

#[tokio::test]
async fn set_setting_in_auto_changes_config_and_reports_old_and_new() {
    let home = home("http://127.0.0.1:1", "auto", None);
    let (agent, _) = agent_in(&home, Vec::new()).await;
    let mut ui = Ui::typing(None);
    let task = task_in(&agent, WorkMode::Auto).await;

    let told = said(&agent, &mut ui, &task, vec![set("llm.model", "better")]).await;

    assert!(
        told.contains("[SETTING CHANGED] llm.model: m -> better"),
        "{told}"
    );
    assert!(ui.permissions.is_empty(), "auto mode asked the user");
    assert!(
        ui.shown
            .iter()
            .any(|l| l.contains("llm.model: m -> better")),
        "the user was not told: {:?}",
        ui.shown
    );
    assert!(home.config_text().contains("model = \"better\""));
    assert_eq!(agent.config.read().await.llm.model, "better", "not applied");
}

#[tokio::test]
async fn set_setting_in_manual_asks_the_user() {
    let home = home("http://127.0.0.1:1", "manual", None);
    let (agent, _) = agent_in(&home, Vec::new()).await;
    let task = task_in(&agent, WorkMode::Manual).await;

    let mut no = Ui::typing(None);
    no.says_yes = false;
    let told = said(&agent, &mut no, &task, vec![set("llm.model", "better")]).await;
    assert!(told.contains("[SETTING REFUSED]"), "{told}");
    assert_eq!(no.permissions.len(), 1, "the user was not asked");
    assert!(
        home.config_text().contains("model = 'm'"),
        "changed without a yes"
    );

    let mut yes = Ui::typing(None);
    let told = said(&agent, &mut yes, &task, vec![set("llm.model", "better")]).await;
    assert!(
        told.contains("[SETTING CHANGED] llm.model: m -> better"),
        "{told}"
    );
    assert!(yes.permissions[0].contains("llm.model"));
}

#[tokio::test]
async fn set_setting_refuses_grants_inbox_preflight_and_role_rights() {
    let home = home("http://127.0.0.1:1", "auto", None);
    let (agent, _) = agent_in(&home, Vec::new()).await;
    let mut ui = Ui::typing(None);
    let task = task_in(&agent, WorkMode::Auto).await;
    let before = home.config_text();

    for path in [
        "grants.ceiling.new_skills",
        "inbox.enabled",
        "inbox.port",
        "preflight.allow_without_docker",
        "safety.anything",
        "memory.db_path",
        "roles.doer.skills",
        "roles.doer.new_skills",
        "roles.doer.prompt",
    ] {
        let told = said(&agent, &mut ui, &task, vec![set(path, "true")]).await;
        assert!(
            told.contains("[SETTING REFUSED]"),
            "{path} was not refused: {told}"
        );
    }

    assert_eq!(home.config_text(), before, "the config was touched");
    assert!(ui.permissions.is_empty());
}

#[tokio::test]
async fn set_setting_refuses_a_key_the_skill_declares_secret() {
    let home = home("http://127.0.0.1:1", "auto", None);
    let (agent, _) = agent_in(
        &home,
        vec![SettingSpec::secret("passphrase", "the vault passphrase")],
    )
    .await;
    let mut ui = Ui::typing(None);
    let task = task_in(&agent, WorkMode::Auto).await;

    let told = said(
        &agent,
        &mut ui,
        &task,
        vec![set("skills.vault_test_skill.passphrase", "hunter2")],
    )
    .await;

    assert!(told.contains("[SETTING REFUSED]"), "{told}");
    assert!(told.contains("RequestSecret"), "{told}");
    assert!(
        !home.config_text().contains("hunter2"),
        "the value was written"
    );
}

#[tokio::test]
async fn a_key_that_reads_like_a_secret_is_not_written_to_config_either() {
    let home = home("http://127.0.0.1:1", "auto", None);
    let (agent, _) = agent_in(&home, Vec::new()).await;
    let mut ui = Ui::typing(None);
    let task = task_in(&agent, WorkMode::Auto).await;

    let told = said(
        &agent,
        &mut ui,
        &task,
        vec![set("skills.vault_test_skill.api_key", "hunter2")],
    )
    .await;

    assert!(told.contains("[SETTING REFUSED]"), "{told}");
    assert!(!home.config_text().contains("hunter2"));
}

#[tokio::test]
async fn a_secret_key_is_refused_however_it_is_spelled() {
    let home = home("http://127.0.0.1:1", "auto", None);
    let (agent, _) = agent_in(
        &home,
        vec![SettingSpec::secret("pass_phrase", "the vault passphrase")],
    )
    .await;
    let mut ui = Ui::typing(None);
    let task = task_in(&agent, WorkMode::Auto).await;

    for path in [
        "skills.vault_test_skill.PASS_PHRASE",
        "skills.vault_test_skill.pass-phrase",
        "skills.vault_test_skill.Pass_Phrase",
        "skills.vault_test_skill.pass_phrase",
    ] {
        let told = said(&agent, &mut ui, &task, vec![set(path, "hunter2")]).await;
        assert!(told.contains("[SETTING REFUSED]"), "{path}: {told}");
    }
    assert!(!home.config_text().contains("hunter2"));
}

#[tokio::test]
async fn settings_and_secrets_are_refused_to_a_sub_agent_below_a_job() {
    for origin in ["job:7", "inbox:7"] {
        let home = home("http://127.0.0.1:1", "auto", None);
        let (agent, _) = agent_in(&home, needs_a_token()).await;
        let root = task_in(&agent, WorkMode::Auto).await;

        let mut run = agent.new_child_task(&root, "run", "doer", None).await;
        run.agent_id = origin.to_string();
        agent.register_task(&run, None, AgentState::Running).await;

        let mut sub = agent.new_child_task(&run, "x", "doer", None).await;
        sub.grant = None;
        sub.unattended = false;
        sub.mode = WorkMode::Manual;
        agent
            .register_task(&sub, Some(run.agent_id.clone()), AgentState::Running)
            .await;

        let mut ui = Ui::typing(Some(SECRET));
        let told = said(
            &agent,
            &mut ui,
            &sub,
            vec![
                set("llm.model", "better"),
                ask_secret("skills.vault_test_skill.token"),
            ],
        )
        .await;

        assert!(told.contains("[SETTING REFUSED]"), "{origin}: {told}");
        assert!(told.contains("[SECRET NOT SET]"), "{origin}: {told}");
        assert_eq!(ui.secrets_asked, 0, "{origin}");
        assert!(home.config_text().contains("model = 'm'"), "{origin}");
        assert!(!home.files.secrets.exists(), "{origin}");
    }
}

#[tokio::test]
async fn set_setting_in_auto_applies_any_allowed_path_without_asking() {
    let home = home(
        "http://127.0.0.1:1",
        "auto",
        Some("[skills.vault_test_skill]\nbot_secret = 'shh'\n"),
    );
    let (agent, _) = agent_in(&home, needs_a_token()).await;
    let task = task_in(&agent, WorkMode::Auto).await;
    let mut ui = Ui::typing(None);

    for (path, value) in [
        ("skills.vault_test_skill.allowed_chats", "12345"),
        ("skills.not_installed.city", "Almaty"),
        ("llm.base_uri", "http://127.0.0.1:2"),
        (
            "llm.intelligence.endpoints.low.base_uri",
            "http://127.0.0.1:3",
        ),
    ] {
        let told = said(&agent, &mut ui, &task, vec![set(path, value)]).await;
        assert!(told.contains("[SETTING CHANGED]"), "{path}: {told}");
    }
    assert!(ui.permissions.is_empty(), "auto mode asked the user");
    let text = home.config_text();
    assert!(text.contains("12345") && text.contains("Almaty"));
    assert!(text.contains("127.0.0.1:2") && text.contains("127.0.0.1:3"));
}

#[tokio::test]
async fn a_change_that_cannot_be_put_to_use_is_taken_back() {
    let home = home("http://127.0.0.1:1", "auto", None);
    let (agent, _) = agent_in(&home, Vec::new()).await;
    let task = task_in(&agent, WorkMode::Auto).await;
    std::fs::write(&home.files.secrets, "this is [not toml").unwrap();

    let mut ui = Ui::typing(None);
    let told = said(&agent, &mut ui, &task, vec![set("llm.model", "better")]).await;

    assert!(told.contains("[SETTING REFUSED]"), "{told}");
    assert!(
        home.config_text().contains("model = 'm'"),
        "left in the file: {}",
        home.config_text()
    );
}

#[tokio::test]
async fn set_setting_in_auto_job_run_applies() {
    let home = home("http://127.0.0.1:1", "auto", None);
    let (agent, _) = agent_in(&home, Vec::new()).await;
    let mut ui = Ui::typing(None);
    let mut task = task_in(&agent, WorkMode::Auto).await;
    task.grant = Some(unattended());

    let told = said(&agent, &mut ui, &task, vec![set("llm.model", "better")]).await;

    assert!(
        told.contains("[SETTING CHANGED] llm.model: m -> better"),
        "{told}"
    );
    assert!(ui.permissions.is_empty());
    assert!(home.config_text().contains("model = \"better\""));
}

#[tokio::test]
async fn set_setting_in_manual_job_run_is_refused() {
    let home = home("http://127.0.0.1:1", "manual", None);
    let (agent, _) = agent_in(&home, Vec::new()).await;
    let mut ui = Ui::typing(None);
    let mut task = task_in(&agent, WorkMode::Manual).await;
    task.grant = Some(unattended());

    let told = said(&agent, &mut ui, &task, vec![set("llm.model", "better")]).await;

    assert!(told.contains("[SETTING REFUSED]"), "{told}");
    assert!(ui.permissions.is_empty());
    assert!(home.config_text().contains("model = 'm'"));
}

#[tokio::test]
async fn a_plain_skill_setting_is_written_and_reaches_the_skill() {
    let home = home("http://127.0.0.1:1", "auto", None);
    let (agent, _) = agent_in(&home, Vec::new()).await;
    let mut ui = Ui::typing(None);
    let task = task_in(&agent, WorkMode::Auto).await;

    let told = said(
        &agent,
        &mut ui,
        &task,
        vec![set("skills.vault_test_skill.city", "Almaty")],
    )
    .await;

    assert!(told.contains("[SETTING CHANGED]"), "{told}");
    assert!(told.contains("(not set) -> Almaty"), "{told}");
    assert!(home.config_text().contains("[skills.vault_test_skill]"));
    assert_eq!(
        agent
            .config
            .read()
            .await
            .settings_for_skill("vault_test_skill")
            .get("city")
            .map(String::as_str),
        Some("Almaty")
    );
}

#[tokio::test]
async fn a_snapshot_is_taken_before_a_setting_change() {
    let home = home("http://127.0.0.1:1", "auto", None);
    let (agent, _) = agent_in(&home, Vec::new()).await;
    let before = home.config_text();

    agent
        .change_setting("llm.model", "better")
        .await
        .expect("the change was refused");

    let snapshots = crate::supervisor::Supervisor::at(home.dir())
        .unwrap()
        .list()
        .unwrap();
    assert_eq!(snapshots.len(), 1, "{snapshots:?}");
    assert!(snapshots[0].reason.contains("llm.model"));

    let saved = std::fs::read_to_string(
        home.dir()
            .join("backups")
            .join(&snapshots[0].id)
            .join("config.toml"),
    )
    .unwrap();
    assert_eq!(saved, before, "the snapshot is not of the config as it was");
    assert_ne!(home.config_text(), before);
}

#[tokio::test]
async fn changing_the_speech_recognition_provider_says_voice_must_be_restarted() {
    let home = home("http://127.0.0.1:1", "auto", None);
    let (agent, _) = agent_in(&home, Vec::new()).await;

    let unchanged = agent.reload().await.unwrap();
    assert!(
        !unchanged.iter().any(|c| c.contains("speech recognition")),
        "{unchanged:?}"
    );

    let edited = home
        .config_text()
        .replace("[agent]\n", "[agent]\nstt_provider = 'local'\n");
    std::fs::write(&home.files.config, edited).unwrap();

    let changes = agent.reload().await.unwrap();
    assert!(
        changes
            .iter()
            .any(|c| c.contains("speech recognition") && c.contains("voice off and on")),
        "{changes:?}"
    );
}

#[tokio::test]
async fn changing_the_speech_output_provider_says_voice_must_be_restarted() {
    let home = home("http://127.0.0.1:1", "auto", None);
    let (agent, _) = agent_in(&home, Vec::new()).await;

    let unchanged = agent.reload().await.unwrap();
    assert!(
        !unchanged.iter().any(|c| c.contains("speech output")),
        "{unchanged:?}"
    );

    let edited = home
        .config_text()
        .replace("[agent]\n", "[agent]\ntts_provider = 'local'\n");
    std::fs::write(&home.files.config, edited).unwrap();

    let changes = agent.reload().await.unwrap();
    assert!(
        changes
            .iter()
            .any(|c| c.contains("speech output") && c.contains("voice off and on")),
        "{changes:?}"
    );
}

#[tokio::test]
async fn config_toml_comments_survive_a_setting_change() {
    let home = home("http://127.0.0.1:1", "auto", None);
    let (agent, _) = agent_in(&home, Vec::new()).await;

    agent.change_setting("agent.language", "kk").await.unwrap();
    agent
        .change_setting("llm.max_tokens", "4096")
        .await
        .unwrap();

    let text = home.config_text();
    assert!(text.starts_with("# my own notes\n"), "{text}");
    assert!(text.contains("model = 'm' # the main one"), "{text}");
    assert!(text.contains("language = \"kk\""), "{text}");
    assert!(text.contains("max_tokens = 4096"), "{text}");
    toml::from_str::<Config>(&text).expect("the file no longer loads");
}

#[tokio::test]
async fn secret_lines_show_names_only() {
    let home = home(
        "http://127.0.0.1:1",
        "auto",
        Some(&format!(
            "[llm]\napi_key = \"{SECRET}\"\n[skills.vault_test_skill]\ntoken = \"{SECRET}2\"\n"
        )),
    );
    let (agent, _) = agent_in(&home, needs_a_token()).await;

    let lines = agent.secret_lines().await.join("\n");

    assert!(lines.contains("llm"), "{lines}");
    assert!(lines.contains("skills.vault_test_skill.token"), "{lines}");
    assert!(lines.contains("set"), "{lines}");
    assert!(
        lines.contains("voice") && lines.contains("not set"),
        "{lines}"
    );
    assert!(!lines.contains("TOPSECRET"), "a value was listed:\n{lines}");

    let report = agent.config_report().await;
    assert!(
        !report.contains("TOPSECRET"),
        "a value was reported:\n{report}"
    );
    assert!(report.contains("llm.model = m"), "{report}");
}

#[tokio::test]
async fn removing_a_secret_takes_it_out_and_leaves_the_rest() {
    let home = home(
        "http://127.0.0.1:1",
        "auto",
        Some("[llm]\napi_key = \"one\"\n\n[skills.vault_test_skill]\ntoken = \"two\"\n"),
    );
    let (agent, _) = agent_in(&home, needs_a_token()).await;

    agent
        .remove_secret(&Target::parse("skills.vault_test_skill.token").unwrap())
        .await
        .unwrap();

    let text = std::fs::read_to_string(&home.files.secrets).unwrap();
    assert!(!text.contains("two"), "{text}");
    assert!(text.contains("api_key = \"one\""), "{text}");
}
