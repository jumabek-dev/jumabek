use serde::{Deserialize, Deserializer, Serialize};

use crate::voice::sentences::Lang;

fn flexible_string_vec<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(match value {
        serde_json::Value::Array(items) => items
            .into_iter()
            .map(|item| match item {
                serde_json::Value::String(text) => text,
                other => other.to_string(),
            })
            .collect(),
        serde_json::Value::String(text) => vec![text],
        serde_json::Value::Null => Vec::new(),
        other => vec![other.to_string()],
    })
}

fn flexible_string<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(match value {
        serde_json::Value::String(text) => text,
        serde_json::Value::Null => String::new(),
        other => other.to_string(),
    })
}

#[derive(Clone, PartialEq, Default)]
pub struct Hidden(String);

impl Hidden {
    pub fn reveal(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Hidden {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Hidden(..)")
    }
}

impl Serialize for Hidden {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str("")
    }
}

fn hidden_string<'de, D>(deserializer: D) -> Result<Hidden, D::Error>
where
    D: Deserializer<'de>,
{
    flexible_string(deserializer).map(Hidden)
}

fn flexible_i64<'de, D>(deserializer: D) -> Result<i64, D::Error>
where
    D: Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(match value {
        serde_json::Value::Number(number) => number.as_i64().unwrap_or(0),
        serde_json::Value::String(text) => text.trim().parse().unwrap_or(0),
        _ => 0,
    })
}

fn flexible_topic<'de, D>(deserializer: D) -> Result<Option<TopicChange>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    let title = match value {
        serde_json::Value::String(text) => text,
        serde_json::Value::Object(fields) => match fields.get("title") {
            Some(serde_json::Value::String(text)) => text.clone(),
            _ => String::new(),
        },
        _ => return Ok(None),
    };

    Ok(Some(TopicChange {
        title: title.trim().to_string(),
    }))
}

fn flexible_lang<'de, D>(deserializer: D) -> Result<Option<Lang>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(match value {
        serde_json::Value::String(code) => Lang::from_model(&code),
        _ => None,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemInfo {
    pub os: String,
    pub shell: String,
    pub current_time: String,
    pub cwd: String,
    pub jumabek_home: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskObjectSkillMethod {
    pub method: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub args_description: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub read_only: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskObjectSkill {
    pub name: String,
    pub description: String,
    pub available_methods: Vec<TaskObjectSkillMethod>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub for_you: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Constraints {
    pub max_fix_iterations: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Grant {
    #[serde(default, deserialize_with = "flexible_string_vec")]
    pub skills: Vec<String>,
    #[serde(default)]
    pub new_skills: bool,
}

impl Grant {
    pub fn allows(&self, skill: &str) -> bool {
        self.skills.iter().any(|s| s == skill || s == "*")
    }

    pub fn narrow(&self, other: &Grant) -> Grant {
        let mine = self.skills.iter().any(|s| s == "*");
        let theirs = other.skills.iter().any(|s| s == "*");

        let skills = if mine {
            other.skills.clone()
        } else if theirs {
            self.skills.clone()
        } else {
            self.skills
                .iter()
                .filter(|skill| other.allows(skill))
                .cloned()
                .collect()
        };

        Grant {
            skills,
            new_skills: self.new_skills && other.new_skills,
        }
    }

    pub fn within(&self, ceiling: &Grant) -> bool {
        self.narrow(ceiling) == *self
    }

    pub fn describe(&self) -> String {
        let skills = if self.skills.is_empty() {
            "no skills".to_string()
        } else {
            self.skills.join(", ")
        };

        let mut extras: Vec<&str> = Vec::new();
        if self.new_skills {
            extras.push("may write new skills");
        }

        if extras.is_empty() {
            skills
        } else {
            format!("{}; {}", skills, extras.join("; "))
        }
    }
}

#[cfg(test)]
mod grant_tests {
    use super::*;

    fn grant(skills: &[&str], new_skills: bool) -> Grant {
        Grant {
            skills: skills.iter().map(|s| s.to_string()).collect(),
            new_skills,
        }
    }

    #[test]
    fn a_grant_written_with_the_old_risky_flag_still_loads() {
        let old: Grant =
            serde_json::from_str(r#"{"skills":["telegram"],"new_skills":true,"risky":true}"#)
                .expect("an old grant with the dead flag did not load");

        assert_eq!(old, grant(&["telegram"], true));

        let ceiling: Grant = toml::from_str("skills = [\"*\"]\nnew_skills = false\nrisky = true\n")
            .expect("an old config with the dead flag did not load");
        assert_eq!(ceiling, grant(&["*"], false));
    }

    #[test]
    fn asking_a_peer_cannot_reach_past_what_the_asker_already_had() {
        let asker = grant(&["searxng_search"], false);
        let peer = grant(&["shell_executor", "searxng_search"], true);

        let effective = peer.narrow(&asker);

        assert_eq!(effective.skills, vec!["searxng_search"]);
        assert!(
            !effective.skills.iter().any(|s| s == "shell_executor"),
            "an agent laundered its way to the shell through a peer"
        );
        assert!(!effective.new_skills, "writing skills leaked sideways");
    }

    #[test]
    fn two_agents_that_share_nothing_end_up_able_to_do_nothing() {
        let a = grant(&["telegram"], false);
        let b = grant(&["shell_executor"], false);

        assert!(a.narrow(&b).skills.is_empty());
    }

    #[test]
    fn a_wildcard_gives_way_to_the_narrower_side() {
        let open = grant(&["*"], true);
        let tight = grant(&["telegram"], false);

        assert_eq!(open.narrow(&tight).skills, vec!["telegram"]);
        assert_eq!(tight.narrow(&open).skills, vec!["telegram"]);
    }

    #[test]
    fn narrowing_never_hands_out_a_flag_neither_side_had() {
        let a = grant(&["*"], true);
        let b = grant(&["*"], false);

        let effective = a.narrow(&b);
        assert!(!effective.new_skills);
    }

    #[test]
    fn a_request_above_the_ceiling_is_seen_as_above_it() {
        let ceiling = grant(&["*"], false);

        assert!(grant(&["shell_executor"], false).within(&ceiling));
        assert!(
            !grant(&["shell_executor"], true).within(&ceiling),
            "writing new skills slipped past a ceiling that forbids it"
        );
    }

    #[test]
    fn a_ceiling_that_names_skills_refuses_one_it_does_not_name() {
        let ceiling = grant(&["telegram", "searxng_search"], false);

        assert!(grant(&["telegram"], false).within(&ceiling));
        assert!(!grant(&["shell_executor"], false).within(&ceiling));
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GroupView {
    pub id: String,
    pub goal: String,
    pub members: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Origin {
    pub source: String,
    pub who: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskObject {
    pub task_id: String,
    #[serde(skip)]
    pub agent_id: String,
    pub parent_task_id: Option<String>,
    pub message: String,
    pub system_info: SystemInfo,
    pub system_response: Option<String>,
    pub skills: Vec<TaskObjectSkill>,
    pub capabilities: Vec<String>,
    pub constraints: Constraints,
    pub iteration: u32,
    pub fix_iteration: u32,
    pub depth: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grant: Option<Grant>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<Origin>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub intelligence: Option<crate::core::intelligence::Standing>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<GroupView>,
    pub interface_mode: InterfaceMode,
    #[serde(default)]
    pub mode: crate::core::work_mode::WorkMode,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unattended: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub knowledge: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InterfaceMode {
    Cli,
    Tui,
    Voice,
}

impl InterfaceMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            InterfaceMode::Cli => "cli",
            InterfaceMode::Tui => "tui",
            InterfaceMode::Voice => "voice",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Choice {
    #[serde(default, deserialize_with = "flexible_string")]
    pub label: String,
    #[serde(default, deserialize_with = "flexible_string")]
    pub value: String,
}

impl Choice {
    #[cfg(test)]
    pub fn new(label: impl Into<String>, value: impl Into<String>) -> Self {
        Choice {
            label: label.into(),
            value: value.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum ActionType {
    ExecuteModule {
        module: String,
        method: String,
        #[serde(default, deserialize_with = "flexible_string")]
        args: String,
        #[serde(default)]
        parallel: bool,
    },
    #[serde(alias = "Respond", alias = "Answer")]
    RespondToUser,
    #[serde(alias = "RequestPermission", alias = "AskPermission")]
    PermissionRequest {
        #[serde(default, deserialize_with = "flexible_string")]
        action: String,
        #[serde(default, deserialize_with = "flexible_string")]
        description: String,
        #[serde(default, deserialize_with = "flexible_string")]
        risk_level: String,
    },
    #[serde(alias = "PromptUser", alias = "AskUser")]
    PromptToUser {
        #[serde(default, deserialize_with = "flexible_string")]
        message: String,
        #[serde(default)]
        options: Vec<Choice>,
    },
    RequestData {
        #[serde(default, deserialize_with = "flexible_string")]
        source: String,
        #[serde(default, deserialize_with = "flexible_string")]
        query: String,
        #[serde(default = "default_request_limit")]
        limit: u32,
    },
    #[serde(alias = "RequestInboxAccess", alias = "AskForInboxKey")]
    RequestInboxKey {
        #[serde(default, deserialize_with = "flexible_string")]
        module: String,
        #[serde(default, deserialize_with = "flexible_string")]
        why: String,
        #[serde(default, deserialize_with = "flexible_string_vec")]
        skills: Vec<String>,
    },
    #[serde(alias = "AskForSecret", alias = "RequestKey", alias = "RequestApiKey")]
    RequestSecret {
        #[serde(default, deserialize_with = "flexible_string")]
        target: String,
        #[serde(default, deserialize_with = "flexible_string")]
        why: String,
        #[serde(default, deserialize_with = "flexible_string")]
        op: String,
        #[serde(default, deserialize_with = "hidden_string")]
        value: Hidden,
    },
    #[serde(alias = "ChangeSetting", alias = "UpdateSetting", alias = "SetConfig")]
    SetSetting {
        #[serde(default, deserialize_with = "flexible_string")]
        path: String,
        #[serde(default, deserialize_with = "flexible_string")]
        value: String,
    },
    #[serde(alias = "Memorise", alias = "Memorize", alias = "SaveFact")]
    Remember {
        #[serde(default, deserialize_with = "flexible_string")]
        subject: String,
        #[serde(default, deserialize_with = "flexible_string")]
        key: String,
        #[serde(default, deserialize_with = "flexible_string")]
        value: String,
        #[serde(default, deserialize_with = "flexible_string")]
        note: String,
        #[serde(default, deserialize_with = "flexible_string")]
        owner: String,
        #[serde(default, deserialize_with = "flexible_string")]
        scope: String,
        #[serde(default, deserialize_with = "flexible_string")]
        scope_ref: String,
        #[serde(default)]
        pinned: bool,
        #[serde(default)]
        also: bool,
    },
    #[serde(alias = "Note", alias = "ProjectKnowledge")]
    ProjectNote {
        #[serde(default, deserialize_with = "flexible_string")]
        op: String,
        #[serde(default, deserialize_with = "flexible_string")]
        id: String,
        #[serde(default, deserialize_with = "flexible_string")]
        title: String,
        #[serde(default, deserialize_with = "flexible_string")]
        kind: String,
        #[serde(default, deserialize_with = "flexible_string_vec")]
        tags: Vec<String>,
        #[serde(default, deserialize_with = "flexible_string")]
        body: String,
        #[serde(default, deserialize_with = "flexible_string")]
        expires: String,
        #[serde(default)]
        pinned: Option<bool>,
        #[serde(default, deserialize_with = "flexible_string")]
        query: String,
    },
    #[serde(alias = "KbSearch", alias = "SearchKnowledge")]
    KnowledgeSearch {
        #[serde(default, deserialize_with = "flexible_string")]
        query: String,
        #[serde(default, deserialize_with = "flexible_string")]
        scope: String,
    },
    #[serde(alias = "KbRead", alias = "ReadKnowledge")]
    KnowledgeRead {
        #[serde(default, deserialize_with = "flexible_string")]
        id: String,
    },
    #[serde(alias = "KbWrite", alias = "WriteKnowledge", alias = "KnowledgeAdd")]
    KnowledgeWrite {
        #[serde(default, deserialize_with = "flexible_string")]
        title: String,
        #[serde(default, deserialize_with = "flexible_string")]
        kind: String,
        #[serde(default, deserialize_with = "flexible_string")]
        body: String,
        #[serde(default, deserialize_with = "flexible_string_vec")]
        scopes: Vec<String>,
        #[serde(default, deserialize_with = "flexible_string_vec")]
        sources: Vec<String>,
        #[serde(default, deserialize_with = "flexible_string")]
        provenance: String,
    },
    #[serde(alias = "KbUpdate", alias = "UpdateKnowledge")]
    KnowledgeUpdate {
        #[serde(default, deserialize_with = "flexible_string")]
        id: String,
        #[serde(default, deserialize_with = "flexible_string")]
        title: String,
        #[serde(default, deserialize_with = "flexible_string")]
        kind: String,
        #[serde(default, deserialize_with = "flexible_string")]
        body: String,
        #[serde(default, deserialize_with = "flexible_string_vec")]
        scopes: Vec<String>,
        #[serde(default, deserialize_with = "flexible_string_vec")]
        sources: Vec<String>,
    },
    #[serde(alias = "KbDelete", alias = "DeleteKnowledge")]
    KnowledgeDelete {
        #[serde(default, deserialize_with = "flexible_string")]
        id: String,
    },
    #[serde(
        alias = "KbUsage",
        alias = "KnowledgeOutcome",
        alias = "ReportKnowledgeUse"
    )]
    KnowledgeUsage {
        #[serde(default, deserialize_with = "flexible_string")]
        id: String,
        #[serde(default, deserialize_with = "flexible_string")]
        outcome: String,
        #[serde(default, deserialize_with = "flexible_string")]
        scope: String,
    },
    #[serde(alias = "KbScope", alias = "KnowledgeTaxonomy")]
    KnowledgeScope {
        #[serde(default, deserialize_with = "flexible_string")]
        op: String,
        #[serde(default, deserialize_with = "flexible_string")]
        scope: String,
        #[serde(default, deserialize_with = "flexible_string")]
        name: String,
        #[serde(default, deserialize_with = "flexible_string")]
        description: String,
        #[serde(default, deserialize_with = "flexible_string_vec")]
        parents: Vec<String>,
        #[serde(default, deserialize_with = "flexible_string_vec")]
        children: Vec<String>,
        #[serde(default, deserialize_with = "flexible_string_vec")]
        entries: Vec<String>,
        #[serde(default, deserialize_with = "flexible_string_vec")]
        from: Vec<String>,
    },
    #[serde(alias = "KbPlaybook", alias = "EditPlaybook")]
    KnowledgePlaybook {
        #[serde(default, deserialize_with = "flexible_string")]
        scope: String,
        #[serde(default, deserialize_with = "flexible_string")]
        body: String,
    },
    #[serde(alias = "KbRefactor", alias = "KnowledgeSuggest")]
    KnowledgeRefactor {
        #[serde(default)]
        apply: bool,
        #[serde(default, deserialize_with = "flexible_string_vec")]
        ids: Vec<String>,
    },
    #[serde(alias = "ForgetFact")]
    Forget {
        #[serde(default, deserialize_with = "flexible_string")]
        subject: String,
        #[serde(default, deserialize_with = "flexible_string")]
        key: String,
    },
    #[serde(alias = "CreateJob", alias = "Schedule", alias = "Remind")]
    ScheduleJob {
        #[serde(default, deserialize_with = "flexible_string")]
        name: String,
        #[serde(default, deserialize_with = "flexible_string")]
        task: String,
        #[serde(default, deserialize_with = "flexible_string")]
        schedule: String,
        #[serde(default)]
        grant: Grant,
    },
    #[serde(alias = "StopJob", alias = "ListJobs")]
    ManageJobs {
        #[serde(default, deserialize_with = "flexible_string")]
        operation: String,
        #[serde(default)]
        id: i64,
    },
    #[serde(alias = "Spawn", alias = "SubAgent", alias = "SpawnSubAgent")]
    SpawnAgent {
        #[serde(default, deserialize_with = "flexible_string")]
        task: String,
        #[serde(default, deserialize_with = "flexible_string")]
        reason: String,
        #[serde(default, deserialize_with = "flexible_string")]
        role: String,
    },
    #[serde(alias = "Board", alias = "WriteToBoard")]
    PostToBoard {
        #[serde(default, deserialize_with = "flexible_string")]
        kind: String,
        #[serde(default, deserialize_with = "flexible_string")]
        to: String,
        #[serde(default, deserialize_with = "flexible_string")]
        body: String,
        #[serde(default)]
        entry: i64,
        #[serde(default, deserialize_with = "flexible_string")]
        state: String,
    },
    #[serde(alias = "Ask", alias = "TalkTo")]
    AskAgent {
        #[serde(default, deserialize_with = "flexible_string")]
        to: String,
        #[serde(default, deserialize_with = "flexible_string")]
        message: String,
        #[serde(default)]
        wait_sec: u64,
    },
    #[serde(alias = "ReplyToAgent", alias = "AnswerQuestion")]
    AnswerAgent {
        #[serde(default, deserialize_with = "flexible_string")]
        question_id: String,
        #[serde(default, deserialize_with = "flexible_string")]
        text: String,
    },
    #[serde(alias = "Verdict", alias = "AllowOrRefuse")]
    Decide {
        #[serde(default, deserialize_with = "flexible_string")]
        id: String,
        #[serde(default)]
        allow: bool,
        #[serde(default, deserialize_with = "flexible_string")]
        answer: String,
        #[serde(default, deserialize_with = "flexible_string")]
        why: String,
    },
    #[serde(
        alias = "AskForGrant",
        alias = "ExpandGrant",
        alias = "RequestPermissionFor"
    )]
    RequestGrant {
        #[serde(default, deserialize_with = "flexible_string_vec")]
        skills: Vec<String>,
        #[serde(default)]
        new_skills: bool,
        #[serde(default, deserialize_with = "flexible_string")]
        why: String,
        #[serde(default)]
        critical: bool,
    },
    #[serde(alias = "SendInstruction", alias = "TellAgent")]
    MessageAgent {
        #[serde(
            default,
            alias = "id",
            alias = "to",
            deserialize_with = "flexible_string"
        )]
        agent_id: String,
        #[serde(default, alias = "message", deserialize_with = "flexible_string")]
        text: String,
    },
    #[serde(alias = "AgentProgress", alias = "CheckAgent")]
    AgentStatus {
        #[serde(
            default,
            alias = "id",
            alias = "to",
            deserialize_with = "flexible_string"
        )]
        agent_id: String,
    },
    #[serde(alias = "KillAgent", alias = "CancelAgent")]
    StopAgent {
        #[serde(
            default,
            alias = "id",
            alias = "to",
            deserialize_with = "flexible_string"
        )]
        agent_id: String,
    },
    PauseAgent {
        #[serde(
            default,
            alias = "id",
            alias = "to",
            deserialize_with = "flexible_string"
        )]
        agent_id: String,
    },
    #[serde(alias = "ContinueAgent")]
    ResumeAgent {
        #[serde(
            default,
            alias = "id",
            alias = "to",
            deserialize_with = "flexible_string"
        )]
        agent_id: String,
    },
    #[serde(alias = "AddContext")]
    AttachContext {
        #[serde(default, alias = "to", deserialize_with = "flexible_string")]
        target: String,
        #[serde(default, alias = "message", deserialize_with = "flexible_string")]
        text: String,
    },
    #[serde(alias = "TellParent", alias = "ReportToParent")]
    NotifyParent {
        #[serde(default, deserialize_with = "flexible_string")]
        priority: String,
        #[serde(default, alias = "message", deserialize_with = "flexible_string")]
        text: String,
    },
    GenerateChunk {
        module_name: String,
        chunk_index: u32,
        total_chunks: u32,
        #[serde(default, deserialize_with = "flexible_string")]
        code_chunk: String,
        #[serde(default, deserialize_with = "flexible_string_vec")]
        dependencies: Vec<String>,
        #[serde(default, deserialize_with = "flexible_string")]
        language: String,
    },
    #[serde(alias = "FindSession", alias = "FindTopic")]
    SearchSessions {
        #[serde(default, deserialize_with = "flexible_string")]
        query: String,
    },
    #[serde(alias = "ReturnToSession", alias = "OpenSession")]
    ResumeSession {
        #[serde(default, deserialize_with = "flexible_i64")]
        session_id: i64,
    },
    #[serde(alias = "EditSessionSummary", alias = "CorrectSession")]
    UpdateSessionSummary {
        #[serde(default, deserialize_with = "flexible_i64")]
        session_id: i64,
        #[serde(default, deserialize_with = "flexible_string")]
        title: String,
        #[serde(default, deserialize_with = "flexible_string")]
        summary: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TopicChange {
    #[serde(default, deserialize_with = "flexible_string")]
    pub title: String,
}

impl ActionType {
    pub fn type_name(&self) -> String {
        serde_json::to_value(self)
            .ok()
            .and_then(|value| value.get("type")?.as_str().map(str::to_string))
            .unwrap_or_default()
    }

    pub fn label(&self) -> String {
        match self {
            ActionType::ExecuteModule { module, method, .. } => {
                format!("skill · {}.{}", module, method)
            }
            ActionType::RespondToUser => "answering".to_string(),
            ActionType::PermissionRequest { action, .. } => {
                format!("asking permission · {}", action)
            }
            ActionType::PromptToUser { .. } => "asking the user".to_string(),
            ActionType::RequestData { source, query, .. } => {
                format!("{} · {}", source, query)
            }
            ActionType::RequestInboxKey { module, .. } => format!("inbox key · {}", module),
            ActionType::RequestSecret { target, op, .. } => {
                format!("secret {} · {}", op.trim().to_lowercase(), target)
            }
            ActionType::SetSetting { path, .. } => format!("setting · {}", path),
            ActionType::Remember { subject, key, .. } => {
                format!("remember · {} {}", subject, key)
            }
            ActionType::ProjectNote {
                op,
                id,
                title,
                query,
                ..
            } => {
                let about = [title, id, query]
                    .into_iter()
                    .find(|text| !text.trim().is_empty())
                    .map(String::as_str)
                    .unwrap_or_default();
                format!("project note · {} {}", op.trim().to_lowercase(), about)
            }
            ActionType::KnowledgeSearch { query, scope } => {
                format!("knowledge · search {} {}", scope, query)
            }
            ActionType::KnowledgeRead { id } => format!("knowledge · read {}", id),
            ActionType::KnowledgeWrite { title, .. } => format!("knowledge · write {}", title),
            ActionType::KnowledgeUpdate { id, title, .. } => {
                format!(
                    "knowledge · update {}",
                    if id.is_empty() { title } else { id }
                )
            }
            ActionType::KnowledgeDelete { id } => format!("knowledge · delete {}", id),
            ActionType::KnowledgeUsage { id, outcome, .. } => {
                format!("knowledge · {} {}", outcome.trim().to_lowercase(), id)
            }
            ActionType::KnowledgeScope {
                op, scope, name, ..
            } => format!(
                "knowledge · scope {} {}",
                op.trim().to_lowercase(),
                if scope.is_empty() { name } else { scope }
            ),
            ActionType::KnowledgePlaybook { scope, .. } => {
                format!("knowledge · playbook {}", scope.trim())
            }
            ActionType::KnowledgeRefactor { apply: true, .. } => {
                "knowledge · apply refactoring".to_string()
            }
            ActionType::KnowledgeRefactor { .. } => "knowledge · suggest refactoring".to_string(),
            ActionType::Forget { subject, .. } => format!("forget · {}", subject),
            ActionType::ScheduleJob { name, .. } => format!("schedule · {}", name),
            ActionType::ManageJobs { operation, .. } => format!("jobs · {}", operation),
            ActionType::SpawnAgent { role, .. } if !role.trim().is_empty() => {
                format!("spawning a {}", role)
            }
            ActionType::SpawnAgent { .. } => "spawning a sub-agent".to_string(),
            ActionType::PostToBoard { kind, entry, .. } if *entry > 0 => {
                format!("board · #{} {}", entry, kind)
            }
            ActionType::PostToBoard { kind, .. } => format!("board · {}", kind),
            ActionType::AskAgent { to, .. } => format!("asking {}", to),
            ActionType::AnswerAgent { question_id, .. } => {
                format!("answering question {}", question_id)
            }
            ActionType::RequestGrant { why, .. } => format!("asking for rights · {}", why),
            ActionType::Decide {
                id, allow, answer, ..
            } => {
                let what = if !answer.trim().is_empty() {
                    "answering"
                } else if *allow {
                    "allowing"
                } else {
                    "refusing"
                };
                format!("{} #{}", what, id)
            }
            ActionType::MessageAgent { agent_id, .. } => {
                format!("instructing {}", short(agent_id))
            }
            ActionType::AgentStatus { agent_id } => {
                format!("asking how {} is doing", short(agent_id))
            }
            ActionType::StopAgent { agent_id } => format!("stopping {}", short(agent_id)),
            ActionType::PauseAgent { agent_id } => format!("pausing {}", short(agent_id)),
            ActionType::ResumeAgent { agent_id } => format!("resuming {}", short(agent_id)),
            ActionType::AttachContext { target, .. } => {
                format!("adding context for {}", short(target))
            }
            ActionType::NotifyParent { priority, .. } if priority.trim() == "urgent" => {
                "notifying the parent · urgent".to_string()
            }
            ActionType::NotifyParent { .. } => "notifying the parent".to_string(),
            ActionType::GenerateChunk {
                module_name,
                chunk_index,
                total_chunks,
                ..
            } => format!(
                "writing {} · chunk {}/{}",
                module_name,
                chunk_index + 1,
                total_chunks
            ),
            ActionType::SearchSessions { query } => format!("sessions · {}", query),
            ActionType::ResumeSession { session_id } => {
                format!("returning to session {}", session_id)
            }
            ActionType::UpdateSessionSummary { session_id, .. } if *session_id > 0 => {
                format!("correcting the summary of session {}", session_id)
            }
            ActionType::UpdateSessionSummary { .. } => {
                "correcting this session's summary".to_string()
            }
        }
    }
}

fn short(id: &str) -> String {
    id.chars().take(8).collect()
}

fn default_request_limit() -> u32 {
    5
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentResponse {
    #[serde(default, deserialize_with = "flexible_string")]
    pub message: String,
    #[serde(default)]
    pub is_done: bool,
    #[serde(default)]
    pub actions: Vec<ActionType>,
    #[serde(
        default,
        deserialize_with = "flexible_topic",
        skip_serializing_if = "Option::is_none"
    )]
    pub topic_changed: Option<TopicChange>,
    #[serde(
        default,
        deserialize_with = "flexible_lang",
        skip_serializing_if = "Option::is_none"
    )]
    pub lang: Option<Lang>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LlmMessage {
    pub role: String,
    pub content: String,
    #[serde(default, skip)]
    pub stable: bool,
}

impl LlmMessage {
    pub fn new(role: &str, content: impl Into<String>) -> LlmMessage {
        LlmMessage {
            role: role.to_string(),
            content: content.into(),
            stable: false,
        }
    }

    pub fn unchanging(mut self) -> LlmMessage {
        self.stable = true;
        self
    }
}

pub fn agent_response_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "message": { "type": "string" },
            "lang": { "type": "string" },
            "is_done": { "type": "boolean" },
            "actions": { "type": "array", "items": { "oneOf": action_type_schemas() } },
            "topic_changed": {
                "type": "object",
                "properties": { "title": { "type": "string" } },
                "required": ["title"]
            }
        },
        "required": ["is_done", "actions"]
    })
}

fn action_type_schemas() -> Vec<serde_json::Value> {
    vec![
        serde_json::json!({
            "type": "object",
            "properties": {
                "type": { "const": "ExecuteModule" },
                "module": { "type": "string" },
                "method": { "type": "string" },
                "args": { "type": "string" },
                "parallel": { "type": "boolean" }
            },
            "required": ["type", "module", "method", "args"]
        }),
        serde_json::json!({
            "type": "object",
            "properties": { "type": { "const": "RespondToUser" } },
            "required": ["type"]
        }),
        serde_json::json!({
            "type": "object",
            "properties": {
                "type": { "const": "PermissionRequest" },
                "action": { "type": "string" },
                "description": { "type": "string" },
                "risk_level": { "type": "string" }
            },
            "required": ["type", "action", "description", "risk_level"]
        }),
        serde_json::json!({
            "type": "object",
            "properties": {
                "type": { "const": "PromptToUser" },
                "message": { "type": "string" },
                "options": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "label": { "type": "string" },
                            "value": { "type": "string" }
                        },
                        "required": ["label", "value"]
                    }
                }
            },
            "required": ["type", "message"]
        }),
        serde_json::json!({
            "type": "object",
            "properties": {
                "type": { "const": "RequestData" },
                "source": { "type": "string" },
                "query": { "type": "string" },
                "limit": { "type": "integer" }
            },
            "required": ["type", "source", "query"]
        }),
        serde_json::json!({
            "type": "object",
            "properties": {
                "type": { "const": "RequestInboxKey" },
                "module": { "type": "string" },
                "why": { "type": "string" },
                "skills": { "type": "array", "items": { "type": "string" } }
            },
            "required": ["type", "module", "why"]
        }),
        serde_json::json!({
            "type": "object",
            "properties": {
                "type": { "const": "Remember" },
                "subject": { "type": "string" },
                "key": { "type": "string" },
                "value": { "type": "string" },
                "note": { "type": "string" }
            },
            "required": ["type", "subject", "key", "value"]
        }),
        serde_json::json!({
            "type": "object",
            "properties": {
                "type": { "const": "ProjectNote" },
                "op": {
                    "type": "string",
                    "enum": ["add", "update", "supersede", "stale", "read", "search"]
                },
                "id": { "type": "string" },
                "title": { "type": "string" },
                "kind": {
                    "type": "string",
                    "enum": ["command", "convention", "gotcha", "decision", "log"]
                },
                "tags": { "type": "array", "items": { "type": "string" } },
                "body": { "type": "string" },
                "expires": { "type": "string" },
                "pinned": { "type": "boolean" },
                "query": { "type": "string" }
            },
            "required": ["type", "op"]
        }),
        serde_json::json!({
            "type": "object",
            "properties": {
                "type": { "const": "KnowledgeSearch" },
                "query": { "type": "string" },
                "scope": { "type": "string" }
            },
            "required": ["type"]
        }),
        serde_json::json!({
            "type": "object",
            "properties": { "type": { "const": "KnowledgeRead" }, "id": { "type": "string" } },
            "required": ["type", "id"]
        }),
        serde_json::json!({
            "type": "object",
            "properties": {
                "type": { "const": "KnowledgeWrite" },
                "title": { "type": "string" },
                "kind": { "type": "string" },
                "body": { "type": "string" },
                "scopes": { "type": "array", "items": { "type": "string" } },
                "sources": { "type": "array", "items": { "type": "string" } },
                "provenance": { "type": "string", "enum": ["agent-web", "agent-derived"] }
            },
            "required": ["type", "title", "scopes"]
        }),
        serde_json::json!({
            "type": "object",
            "properties": {
                "type": { "const": "KnowledgeUpdate" },
                "id": { "type": "string" },
                "title": { "type": "string" },
                "kind": { "type": "string" },
                "body": { "type": "string" },
                "scopes": { "type": "array", "items": { "type": "string" } },
                "sources": { "type": "array", "items": { "type": "string" } }
            },
            "required": ["type", "id"]
        }),
        serde_json::json!({
            "type": "object",
            "properties": { "type": { "const": "KnowledgeDelete" }, "id": { "type": "string" } },
            "required": ["type", "id"]
        }),
        serde_json::json!({
            "type": "object",
            "properties": {
                "type": { "const": "KnowledgeUsage" },
                "id": { "type": "string" },
                "outcome": { "type": "string", "enum": ["helped", "did-not-fit", "user-rejected"] },
                "scope": { "type": "string" }
            },
            "required": ["type", "id", "outcome"]
        }),
        serde_json::json!({
            "type": "object",
            "properties": {
                "type": { "const": "KnowledgeScope" },
                "op": {
                    "type": "string",
                    "enum": ["create", "rename", "reparent", "insert_between", "merge", "delete"]
                },
                "scope": { "type": "string" },
                "name": { "type": "string" },
                "description": { "type": "string" },
                "parents": { "type": "array", "items": { "type": "string" } },
                "children": { "type": "array", "items": { "type": "string" } },
                "entries": { "type": "array", "items": { "type": "string" } },
                "from": { "type": "array", "items": { "type": "string" } }
            },
            "required": ["type", "op"]
        }),
        serde_json::json!({
            "type": "object",
            "properties": {
                "type": { "const": "KnowledgePlaybook" },
                "scope": { "type": "string" },
                "body": { "type": "string" }
            },
            "required": ["type", "scope", "body"]
        }),
        serde_json::json!({
            "type": "object",
            "properties": {
                "type": { "const": "KnowledgeRefactor" },
                "apply": { "type": "boolean" },
                "ids": { "type": "array", "items": { "type": "string" } }
            },
            "required": ["type"]
        }),
        serde_json::json!({
            "type": "object",
            "properties": {
                "type": { "const": "Forget" },
                "subject": { "type": "string" },
                "key": { "type": "string" }
            },
            "required": ["type", "subject"]
        }),
        serde_json::json!({
            "type": "object",
            "properties": {
                "type": { "const": "ScheduleJob" },
                "name": { "type": "string" },
                "task": { "type": "string" },
                "schedule": { "type": "string" },
                "grant": {
                    "type": "object",
                    "properties": {
                        "skills": { "type": "array", "items": { "type": "string" } },
                        "new_skills": { "type": "boolean" }
                    }
                }
            },
            "required": ["type", "name", "task", "schedule"]
        }),
        serde_json::json!({
            "type": "object",
            "properties": {
                "type": { "const": "ManageJobs" },
                "operation": { "type": "string" },
                "id": { "type": "integer" }
            },
            "required": ["type", "operation"]
        }),
        serde_json::json!({
            "type": "object",
            "properties": {
                "type": { "const": "SpawnAgent" },
                "task": { "type": "string" },
                "reason": { "type": "string" },
                "role": { "type": "string" }
            },
            "required": ["type", "task"]
        }),
        serde_json::json!({
            "type": "object",
            "properties": {
                "type": { "const": "MessageAgent" },
                "agent_id": { "type": "string" },
                "text": { "type": "string" }
            },
            "required": ["type", "agent_id", "text"]
        }),
        serde_json::json!({
            "type": "object",
            "properties": { "type": { "const": "AgentStatus" }, "agent_id": { "type": "string" } },
            "required": ["type", "agent_id"]
        }),
        serde_json::json!({
            "type": "object",
            "properties": { "type": { "const": "StopAgent" }, "agent_id": { "type": "string" } },
            "required": ["type", "agent_id"]
        }),
        serde_json::json!({
            "type": "object",
            "properties": { "type": { "const": "PauseAgent" }, "agent_id": { "type": "string" } },
            "required": ["type", "agent_id"]
        }),
        serde_json::json!({
            "type": "object",
            "properties": { "type": { "const": "ResumeAgent" }, "agent_id": { "type": "string" } },
            "required": ["type", "agent_id"]
        }),
        serde_json::json!({
            "type": "object",
            "properties": {
                "type": { "const": "AttachContext" },
                "target": { "type": "string" },
                "text": { "type": "string" }
            },
            "required": ["type", "target", "text"]
        }),
        serde_json::json!({
            "type": "object",
            "properties": {
                "type": { "const": "NotifyParent" },
                "priority": { "type": "string", "enum": ["normal", "urgent"] },
                "text": { "type": "string" }
            },
            "required": ["type", "text"]
        }),
        serde_json::json!({
            "type": "object",
            "properties": {
                "type": { "const": "GenerateChunk" },
                "module_name": { "type": "string" },
                "chunk_index": { "type": "integer" },
                "total_chunks": { "type": "integer" },
                "code_chunk": { "type": "string" },
                "dependencies": { "type": "array", "items": { "type": "string" } },
                "language": { "type": "string" }
            },
            "required": ["type", "module_name", "chunk_index", "total_chunks"]
        }),
        serde_json::json!({
            "type": "object",
            "properties": { "type": { "const": "SearchSessions" }, "query": { "type": "string" } },
            "required": ["type", "query"]
        }),
        serde_json::json!({
            "type": "object",
            "properties": { "type": { "const": "ResumeSession" }, "session_id": { "type": "integer" } },
            "required": ["type", "session_id"]
        }),
        serde_json::json!({
            "type": "object",
            "properties": {
                "type": { "const": "UpdateSessionSummary" },
                "session_id": { "type": "integer" },
                "title": { "type": "string" },
                "summary": { "type": "string" }
            },
            "required": ["type", "summary"]
        }),
    ]
}

#[cfg(test)]
mod schema_tests {
    use super::*;

    const CANONICAL_TYPES: [&str; 32] = [
        "ExecuteModule",
        "RespondToUser",
        "PermissionRequest",
        "PromptToUser",
        "RequestData",
        "RequestInboxKey",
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
        "ScheduleJob",
        "ManageJobs",
        "SpawnAgent",
        "MessageAgent",
        "AgentStatus",
        "StopAgent",
        "PauseAgent",
        "ResumeAgent",
        "AttachContext",
        "NotifyParent",
        "GenerateChunk",
        "SearchSessions",
        "ResumeSession",
        "UpdateSessionSummary",
    ];

    #[test]
    fn every_canonical_action_type_has_exactly_one_schema_entry() {
        let schemas = action_type_schemas();
        assert_eq!(schemas.len(), CANONICAL_TYPES.len());

        let named: Vec<&str> = schemas
            .iter()
            .map(|schema| {
                schema["properties"]["type"]["const"]
                    .as_str()
                    .expect("every schema entry names its type")
            })
            .collect();

        for wanted in CANONICAL_TYPES {
            assert_eq!(
                named.iter().filter(|&&n| n == wanted).count(),
                1,
                "{wanted} should have exactly one schema entry"
            );
        }
    }

    #[test]
    fn every_schema_entry_requires_its_own_type_tag() {
        for schema in action_type_schemas() {
            let required = schema["required"]
                .as_array()
                .expect("every schema entry lists required fields");
            assert!(
                required.iter().any(|v| v == "type"),
                "{schema} does not require its own type tag"
            );
        }
    }

    #[test]
    fn sample_payloads_meeting_the_schemas_required_fields_parse() {
        let samples = [
            r#"{"type":"ExecuteModule","module":"shell_executor","method":"run","args":"ls"}"#,
            r#"{"type":"RespondToUser"}"#,
            r#"{"type":"SpawnAgent","task":"read the mail","role":"reader"}"#,
            r#"{"type":"Remember","subject":"asiya","key":"likes","value":"tea"}"#,
        ];

        for sample in samples {
            let action: ActionType =
                serde_json::from_str(sample).unwrap_or_else(|e| panic!("{sample}: {e}"));
            let tag = serde_json::to_value(&action).unwrap()["type"]
                .as_str()
                .unwrap()
                .to_string();
            assert!(
                CANONICAL_TYPES.contains(&tag.as_str()),
                "{sample} round-tripped to an unlisted type {tag}"
            );
        }
    }

    #[test]
    fn the_response_schema_requires_is_done_and_actions() {
        let schema = agent_response_schema();
        let required = schema["required"].as_array().unwrap();
        for field in ["is_done", "actions"] {
            assert!(required.iter().any(|v| v == field), "missing {field}");
        }
    }

    #[test]
    fn the_response_schema_does_not_require_a_message() {
        let schema = agent_response_schema();
        let required = schema["required"].as_array().unwrap();
        assert!(!required.iter().any(|v| v == "message"));
        assert!(schema["properties"]["message"].is_object());
    }
}

#[cfg(test)]
mod knowledge_action_tests {
    use super::*;

    fn parsed(text: &str) -> ActionType {
        serde_json::from_str(text).unwrap_or_else(|e| panic!("{text}: {e}"))
    }

    #[test]
    fn a_knowledge_search_with_a_scope_and_words_parses() {
        assert_eq!(
            parsed(r#"{"type":"KnowledgeSearch","query":"plutarch","scope":"learning.rust"}"#),
            ActionType::KnowledgeSearch {
                query: "plutarch".to_string(),
                scope: "learning.rust".to_string()
            }
        );
    }

    #[test]
    fn a_knowledge_read_parses_with_the_entry_id() {
        assert_eq!(
            parsed(r#"{"type":"KnowledgeRead","id":"e_1234abcd"}"#),
            ActionType::KnowledgeRead {
                id: "e_1234abcd".to_string()
            }
        );
    }

    #[test]
    fn a_knowledge_write_parses_with_scopes_sources_and_provenance() {
        let action = parsed(
            r#"{"type":"KnowledgeWrite","title":"Plutarch","kind":"method","body":"retell it",
                "scopes":["learning.rust"],"sources":["https://example.org"],
                "provenance":"agent-web"}"#,
        );
        let ActionType::KnowledgeWrite {
            title,
            scopes,
            sources,
            provenance,
            ..
        } = action
        else {
            panic!("not a KnowledgeWrite");
        };
        assert_eq!(title, "Plutarch");
        assert_eq!(scopes, vec!["learning.rust"]);
        assert_eq!(sources, vec!["https://example.org"]);
        assert_eq!(provenance, "agent-web");
    }

    #[test]
    fn a_knowledge_update_parses_and_leaves_the_fields_it_omits_empty() {
        let ActionType::KnowledgeUpdate {
            id, body, scopes, ..
        } = parsed(r#"{"type":"KnowledgeUpdate","id":"e_1","body":"new"}"#)
        else {
            panic!("not a KnowledgeUpdate");
        };
        assert_eq!((id.as_str(), body.as_str()), ("e_1", "new"));
        assert!(scopes.is_empty());
    }

    #[test]
    fn a_knowledge_delete_parses_with_the_entry_id() {
        assert_eq!(
            parsed(r#"{"type":"KnowledgeDelete","id":"e_1"}"#),
            ActionType::KnowledgeDelete {
                id: "e_1".to_string()
            }
        );
    }

    #[test]
    fn a_knowledge_usage_report_parses_with_its_outcome_and_scope() {
        assert_eq!(
            parsed(r#"{"type":"KnowledgeUsage","id":"e_1","outcome":"helped","scope":"a.b"}"#),
            ActionType::KnowledgeUsage {
                id: "e_1".to_string(),
                outcome: "helped".to_string(),
                scope: "a.b".to_string()
            }
        );
    }

    #[test]
    fn a_knowledge_scope_operation_parses_with_its_lists() {
        let ActionType::KnowledgeScope {
            op,
            scope,
            children,
            entries,
            ..
        } = parsed(
            r#"{"type":"KnowledgeScope","op":"insert_between","scope":"learning","name":"analytical",
                "description":"x","children":["rust","math"],"entries":"Plutarch"}"#,
        )
        else {
            panic!("not a KnowledgeScope");
        };
        assert_eq!(op, "insert_between");
        assert_eq!(scope, "learning");
        assert_eq!(children, vec!["rust", "math"]);
        assert_eq!(entries, vec!["Plutarch"]);
    }
}
