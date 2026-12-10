use crate::configs::Config;
use crate::core::intelligence::Level;
use crate::core::task::{ActionType, Grant};

pub const ORCHESTRATOR: &str = "orchestrator";
pub const READER: &str = "reader";
pub const THINKER: &str = "thinker";
pub const DOER: &str = "doer";
pub const BUILDER: &str = "builder";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Calls {
    None,
    ReadOnly,
    Any,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Powers {
    pub calls: Calls,
    pub may_build: bool,
}

impl Powers {
    pub const DOER: Powers = Powers {
        calls: Calls::Any,
        may_build: false,
    };
}

impl Powers {
    pub fn within(self, other: Powers) -> bool {
        let rank = |calls: Calls| match calls {
            Calls::None => 0,
            Calls::ReadOnly => 1,
            Calls::Any => 2,
        };
        rank(self.calls) <= rank(other.calls) && (!self.may_build || other.may_build)
    }
}

type Group = &'static [&'static str];

const BASICS: Group = &[
    "RespondToUser",
    "RequestData",
    "PromptToUser",
    "AnswerAgent",
];
const REPORTING: Group = &["NotifyParent"];
const MEMORY: Group = &["Remember", "Forget", "ProjectNote"];
const KNOWLEDGE_READ: Group = &["KnowledgeSearch", "KnowledgeRead"];
const KNOWLEDGE_USE: Group = &["KnowledgeUsage"];
const KNOWLEDGE_WRITE: Group = &[
    "KnowledgeWrite",
    "KnowledgeUpdate",
    "KnowledgeDelete",
    "KnowledgeScope",
    "KnowledgePlaybook",
    "KnowledgeRefactor",
];
const ACTING: Group = &["PermissionRequest", "RequestSecret", "SetSetting"];
const GRANTED: Group = &["RequestGrant"];
const SPAWNING: Group = &[
    "SpawnAgent",
    "MessageAgent",
    "AgentStatus",
    "StopAgent",
    "PauseAgent",
    "ResumeAgent",
    "AttachContext",
    "Decide",
];
const BOARD: Group = &["PostToBoard", "AskAgent"];
const SCHEDULING: Group = &["ScheduleJob", "ManageJobs", "RequestInboxKey"];
const TOPICS: Group = &["SearchSessions", "ResumeSession", "UpdateSessionSummary"];

struct BuiltIn {
    name: &'static str,
    level: Level,
    powers: Powers,
    prompt: &'static str,
    groups: &'static [Group],
}

const BUILT_INS: [BuiltIn; 5] = [
    BuiltIn {
        name: ORCHESTRATOR,
        level: Level::High,
        powers: Powers {
            calls: Calls::ReadOnly,
            may_build: false,
        },
        groups: &[
            BASICS,
            MEMORY,
            KNOWLEDGE_READ,
            KNOWLEDGE_USE,
            ACTING,
            SPAWNING,
            BOARD,
            SCHEDULING,
            TOPICS,
        ],
        prompt: "You plan, talk to the user and delegate. You may look things up with read-only \
                 methods, but anything that changes something goes to a doer, and a new skill \
                 goes to a builder. Pass each helper everything it needs: it knows nothing else.",
    },
    BuiltIn {
        name: READER,
        level: Level::Low,
        powers: Powers {
            calls: Calls::ReadOnly,
            may_build: false,
        },
        groups: &[BASICS, REPORTING, KNOWLEDGE_READ, BOARD],
        prompt: "You only read and watch: fetch, list, search, look. You change nothing. \
                 Report what you found, briefly and exactly.",
    },
    BuiltIn {
        name: THINKER,
        level: Level::High,
        powers: Powers {
            calls: Calls::None,
            may_build: false,
        },
        groups: &[BASICS, REPORTING, BOARD],
        prompt: "You only think and write: draft, summarise, compare, review. You run no skills. \
                 Answer with the finished text, or with a review that lists concrete fixes.",
    },
    BuiltIn {
        name: DOER,
        level: Level::Medium,
        powers: Powers::DOER,
        groups: &[
            BASICS,
            REPORTING,
            MEMORY,
            KNOWLEDGE_READ,
            KNOWLEDGE_USE,
            KNOWLEDGE_WRITE,
            ACTING,
            GRANTED,
            SPAWNING,
            BOARD,
            TOPICS,
        ],
        prompt: "You carry out one concrete task with the skills you have, then report what you \
                 did and what came of it. If a review sends you fixes, apply them.",
    },
    BuiltIn {
        name: BUILDER,
        level: Level::High,
        powers: Powers {
            calls: Calls::Any,
            may_build: true,
        },
        groups: &[
            BASICS,
            REPORTING,
            KNOWLEDGE_READ,
            KNOWLEDGE_USE,
            KNOWLEDGE_WRITE,
            ACTING,
            GRANTED,
            SPAWNING,
            BOARD,
            TOPICS,
        ],
        prompt: "You write a new skill (GenerateChunk), get it built and checked, and report its \
                 name and methods. Nobody else may write skills.",
    },
];

fn built_in(name: &str) -> Option<&'static BuiltIn> {
    BUILT_INS.iter().find(|role| role.name == name)
}

#[derive(Debug, Clone)]
pub struct Role {
    pub name: String,
    pub level: Level,
    pub model: Option<String>,
    pub prompt: String,
    pub powers: Powers,
    pub grant: Option<Grant>,
    pub built_in: bool,
}

impl Role {
    pub fn actions(&self) -> Vec<&'static str> {
        let Some(base) = built_in(&self.name).filter(|_| self.built_in) else {
            return crate::core::agent::CAPABILITIES.to_vec();
        };

        crate::core::agent::CAPABILITIES
            .iter()
            .copied()
            .filter(|action| match *action {
                "ExecuteModule" => self.powers.calls != Calls::None,
                "GenerateChunk" => self.powers.may_build,
                other => base.groups.iter().any(|group| group.contains(&other)),
            })
            .collect()
    }
}

pub fn resolve(config: &Config, name: &str) -> Option<Role> {
    let name = name.trim();
    let section = config.roles.get(name);
    let base = built_in(name);

    if section.is_none() && base.is_none() {
        return None;
    }

    let own_prompt = section.map(|s| s.prompt.trim()).unwrap_or_default();
    let prompt = if own_prompt.is_empty() {
        base.map(|b| b.prompt).unwrap_or_default().to_string()
    } else {
        own_prompt.to_string()
    };

    let grant = section
        .filter(|s| base.is_none() || !s.skills.is_empty() || s.new_skills)
        .map(|s| s.grant());

    Some(Role {
        name: name.to_string(),
        level: section
            .and_then(|s| s.level)
            .or(base.map(|b| b.level))
            .unwrap_or_default(),
        model: section
            .and_then(|s| s.model.as_deref())
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .map(str::to_string),
        prompt,
        powers: base.map(|b| b.powers).unwrap_or(Powers::DOER),
        grant,
        built_in: base.is_some(),
    })
}

pub fn names(config: &Config) -> Vec<String> {
    let mut all: Vec<String> = BUILT_INS.iter().map(|r| r.name.to_string()).collect();
    for name in config.roles.keys() {
        if !all.contains(name) {
            all.push(name.clone());
        }
    }
    all
}

pub fn for_unattended(grant: &Grant) -> &'static str {
    if grant.new_skills { BUILDER } else { DOER }
}

pub fn refusal(role: &Role, action: &ActionType, method_read_only: Option<bool>) -> Option<String> {
    let name = &role.name;

    match action {
        ActionType::ExecuteModule { module, method, .. } => match role.powers.calls {
            Calls::Any => None,
            Calls::None => Some(format!(
                "[ROLE {}] '{}::{}' is not allowed: a {} runs no skills. Answer with your own \
                 reasoning, or say what you would need a doer to run.",
                name.to_uppercase(),
                module,
                method,
                name
            )),
            Calls::ReadOnly if method_read_only == Some(false) => Some(format!(
                "[ROLE {}] '{}::{}' is not allowed: it is not declared read-only, and a {} may \
                 only call read-only methods. {}",
                name.to_uppercase(),
                module,
                method,
                name,
                if name == ORCHESTRATOR {
                    "Delegate it: SpawnAgent with role doer (or builder, to write a new skill)."
                } else {
                    "Report what needs doing instead of doing it."
                }
            )),
            Calls::ReadOnly => None,
        },

        ActionType::GenerateChunk { module_name, .. } if !role.powers.may_build => Some(format!(
            "[ROLE {}] writing the new skill '{}' is not allowed: only a builder writes \
             skills. {}",
            name.to_uppercase(),
            module_name,
            if name == ORCHESTRATOR {
                "Delegate it: SpawnAgent with role builder."
            } else {
                "Report that a skill is missing instead."
            }
        )),

        other => {
            let kind = other.type_name();
            if role.actions().contains(&kind.as_str()) {
                None
            } else {
                Some(format!(
                    "[ROLE {}] {} is not allowed: a {} has no such action. Use one of the \
                     actions you were shown, or report what needs doing instead.",
                    name.to_uppercase(),
                    kind,
                    name
                ))
            }
        }
    }
}

#[cfg(test)]
pub(crate) fn sample_action(kind: &str) -> ActionType {
    serde_json::from_value(serde_json::json!({
        "type": kind,
        "module": "tool",
        "method": "m",
        "module_name": "x",
        "chunk_index": 1,
        "total_chunks": 1,
    }))
    .expect("the sample action did not parse")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::agent::CAPABILITIES;

    fn config(extra: &str) -> Config {
        let text = format!(
            "[memory]\n[llm]\nmodel = 'm'\nbase_uri = 'http://x'\n[agent]\n{}",
            extra
        );
        toml::from_str(&text).expect("the test config did not parse")
    }

    fn call() -> ActionType {
        ActionType::ExecuteModule {
            module: "tool".to_string(),
            method: "m".to_string(),
            args: String::new(),
            parallel: false,
        }
    }

    fn chunk() -> ActionType {
        ActionType::GenerateChunk {
            module_name: "x".to_string(),
            chunk_index: 1,
            total_chunks: 1,
            code_chunk: String::new(),
            dependencies: Vec::new(),
            language: "rust".to_string(),
        }
    }

    #[test]
    fn the_built_in_roles_have_the_levels_they_were_given() {
        let config = config("");
        for (name, level) in [
            (ORCHESTRATOR, Level::High),
            (READER, Level::Low),
            (THINKER, Level::High),
            (DOER, Level::Medium),
            (BUILDER, Level::High),
        ] {
            assert_eq!(resolve(&config, name).unwrap().level, level, "{name}");
        }
    }

    #[test]
    fn a_role_nobody_defined_is_not_found() {
        assert!(resolve(&config(""), "wizard").is_none());
    }

    #[test]
    fn a_role_of_the_users_own_is_medium_and_acts_like_a_doer() {
        let config = config("\n[roles.cook]\nprompt = 'cook'\n");
        let cook = resolve(&config, "cook").unwrap();

        assert_eq!(cook.level, Level::Medium);
        assert_eq!(cook.powers, Powers::DOER);
        assert!(names(&config).contains(&"cook".to_string()));
    }

    #[test]
    fn the_config_can_move_a_built_in_role_to_another_level_and_model() {
        let config = config("\n[roles.reader]\nlevel = 'high'\nmodel = 'special'\n");
        let reader = resolve(&config, READER).unwrap();

        assert_eq!(reader.level, Level::High);
        assert_eq!(reader.model.as_deref(), Some("special"));
        assert_eq!(reader.powers.calls, Calls::ReadOnly, "its limits moved too");
        assert!(reader.grant.is_none(), "a level change dropped its skills");
    }

    #[test]
    fn only_a_builder_may_write_a_skill() {
        let config = config("");
        for name in [ORCHESTRATOR, READER, THINKER, DOER] {
            let role = resolve(&config, name).unwrap();
            assert!(refusal(&role, &chunk(), None).is_some(), "{name} wrote one");
        }
        assert!(refusal(&resolve(&config, BUILDER).unwrap(), &chunk(), None).is_none());
    }

    #[test]
    fn a_reader_and_the_orchestrator_may_search_and_read_knowledge_but_not_write_it() {
        let config = config("");
        for name in [READER, ORCHESTRATOR] {
            let role = resolve(&config, name).unwrap();
            for kind in ["KnowledgeSearch", "KnowledgeRead"] {
                assert!(
                    refusal(&role, &sample_action(kind), None).is_none(),
                    "{name} {kind}"
                );
            }
            for kind in [
                "KnowledgeWrite",
                "KnowledgeUpdate",
                "KnowledgeDelete",
                "KnowledgeScope",
                "KnowledgePlaybook",
                "KnowledgeRefactor",
            ] {
                let told = refusal(&role, &sample_action(kind), None);
                assert!(
                    told.is_some_and(|text| text.contains("[ROLE")),
                    "{name} {kind}"
                );
            }
        }
    }

    #[test]
    fn a_doer_a_builder_and_a_role_of_the_users_own_may_write_knowledge() {
        let config = config("\n[roles.cook]\nprompt = 'cook'\n");
        for name in [DOER, BUILDER, "cook"] {
            let role = resolve(&config, name).unwrap();
            for kind in [
                "KnowledgeSearch",
                "KnowledgeRead",
                "KnowledgeWrite",
                "KnowledgeUpdate",
                "KnowledgeDelete",
                "KnowledgeScope",
                "KnowledgePlaybook",
                "KnowledgeRefactor",
            ] {
                assert!(
                    refusal(&role, &sample_action(kind), None).is_none(),
                    "{name} {kind}"
                );
            }
        }
    }

    #[test]
    fn a_thinker_has_no_knowledge_actions_at_all() {
        let thinker = resolve(&config(""), THINKER).unwrap();
        assert!(
            thinker
                .actions()
                .iter()
                .all(|action| !action.starts_with("Knowledge"))
        );
    }

    #[test]
    fn every_capability_has_an_action_that_names_itself() {
        for kind in CAPABILITIES {
            assert_eq!(sample_action(kind).type_name(), kind);
        }
    }

    #[test]
    fn a_built_in_role_refuses_exactly_the_actions_it_was_not_given() {
        let config = config("");
        for name in [ORCHESTRATOR, READER, THINKER, DOER, BUILDER] {
            let role = resolve(&config, name).unwrap();
            let allowed = role.actions();

            for kind in CAPABILITIES {
                let told = refusal(&role, &sample_action(kind), Some(true));
                assert_eq!(
                    told.is_none(),
                    allowed.contains(&kind),
                    "the {name} and {kind} disagree: {told:?}"
                );
                if let Some(told) = told {
                    assert!(told.starts_with(&format!("[ROLE {}]", name.to_uppercase())));
                }
            }
        }
    }

    #[test]
    fn a_reader_may_not_spawn_and_a_doer_may_report_to_the_board() {
        let config = config("");
        let spawn = sample_action("SpawnAgent");
        let post = sample_action("PostToBoard");

        let reader = resolve(&config, READER).unwrap();
        assert!(refusal(&reader, &spawn, None).is_some());
        assert!(refusal(&reader, &post, None).is_none());

        let doer = resolve(&config, DOER).unwrap();
        assert!(refusal(&doer, &spawn, None).is_none());
    }

    #[test]
    fn a_role_of_the_users_own_is_refused_no_action_but_writing_a_skill() {
        let config = config("\n[roles.cook]\nprompt = 'cook'\n");
        let cook = resolve(&config, "cook").unwrap();

        for kind in CAPABILITIES.iter().filter(|kind| **kind != "GenerateChunk") {
            assert!(refusal(&cook, &sample_action(kind), Some(true)).is_none());
        }
    }

    #[test]
    fn only_the_orchestrator_and_the_doer_may_remember() {
        let config = config("");
        let remember = sample_action("Remember");

        for name in [ORCHESTRATOR, DOER] {
            let role = resolve(&config, name).unwrap();
            assert!(refusal(&role, &remember, None).is_none(), "{name}");
        }
        for name in [READER, THINKER, BUILDER] {
            let role = resolve(&config, name).unwrap();
            assert!(refusal(&role, &remember, None).is_some(), "{name}");
        }
    }

    #[test]
    fn a_thinker_may_not_call_even_a_read_only_method() {
        let thinker = resolve(&config(""), THINKER).unwrap();
        assert!(refusal(&thinker, &call(), Some(true)).is_some());
    }

    #[test]
    fn an_orchestrator_told_no_is_told_to_delegate_to_a_doer() {
        let orchestrator = resolve(&config(""), ORCHESTRATOR).unwrap();
        let said = refusal(&orchestrator, &call(), Some(false)).unwrap();
        assert!(
            said.contains("SpawnAgent") && said.contains("doer"),
            "{said}"
        );
        assert!(refusal(&orchestrator, &call(), Some(true)).is_none());
    }

    #[test]
    fn an_unattended_run_writes_skills_only_when_its_grant_says_so() {
        let plain = Grant::default();
        let builds = Grant {
            new_skills: true,
            ..Grant::default()
        };

        assert_eq!(for_unattended(&plain), DOER);
        assert_eq!(for_unattended(&builds), BUILDER);
    }
}
