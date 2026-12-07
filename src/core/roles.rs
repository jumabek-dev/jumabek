//! Roles: what an agent is for, which model level answers for it, and what it
//! is allowed to do. The root agent is the orchestrator; everything it spawns
//! has one of the other roles (or one the user defined under `[roles.<name>]`).
//!
//! A role's limits are enforced here, in code, whatever the model decides. They
//! combine with the work mode and with grants: the stricter of them wins.
//!
//! Background jobs and inbox runs have nobody to orchestrate, so they act as a
//! `doer`, or as a `builder` when their grant says they may write skills.

use crate::configs::Config;
use crate::core::intelligence::Level;
use crate::core::task::{ActionType, Grant};

pub const ORCHESTRATOR: &str = "orchestrator";
pub const READER: &str = "reader";
pub const THINKER: &str = "thinker";
pub const DOER: &str = "doer";
pub const BUILDER: &str = "builder";

/// Which skill methods a role may call.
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
    /// What a role of the user's own, and the doer, may do.
    pub const DOER: Powers = Powers {
        calls: Calls::Any,
        may_build: false,
    };
}

impl Powers {
    /// Whether everything `self` may do, `other` may do too.
    pub fn within(self, other: Powers) -> bool {
        let rank = |calls: Calls| match calls {
            Calls::None => 0,
            Calls::ReadOnly => 1,
            Calls::Any => 2,
        };
        rank(self.calls) <= rank(other.calls) && (!self.may_build || other.may_build)
    }
}

struct BuiltIn {
    name: &'static str,
    level: Level,
    powers: Powers,
    prompt: &'static str,
}

const BUILT_INS: [BuiltIn; 5] = [
    BuiltIn {
        name: ORCHESTRATOR,
        level: Level::High,
        powers: Powers {
            calls: Calls::ReadOnly,
            may_build: false,
        },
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
        prompt: "You only think and write: draft, summarise, compare, review. You run no skills. \
                 Answer with the finished text, or with a review that lists concrete fixes.",
    },
    BuiltIn {
        name: DOER,
        level: Level::Medium,
        powers: Powers::DOER,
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
        prompt: "You write a new skill (GenerateChunk), get it built and checked, and report its \
                 name and methods. Nobody else may write skills.",
    },
];

fn built_in(name: &str) -> Option<&'static BuiltIn> {
    BUILT_INS.iter().find(|role| role.name == name)
}

/// A role as it stands once the config has had its say.
#[derive(Debug, Clone)]
pub struct Role {
    pub name: String,
    pub level: Level,
    pub model: Option<String>,
    pub prompt: String,
    pub powers: Powers,
    /// Skills this role narrows its parent down to; `None` keeps the parent's.
    pub grant: Option<Grant>,
}

/// The role called `name`: a built-in, with whatever `[roles.<name>]` changes,
/// or a role of the user's own. `None` for a name that is neither.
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

    // A built-in that the config only touches for its level or model keeps the
    // parent's skills; naming any skill right is what narrows it.
    let grant = section
        .filter(|s| base.is_none() || !s.skills.is_empty() || s.new_skills || s.risky)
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
    })
}

/// Every role a task may be given, built-ins first.
pub fn names(config: &Config) -> Vec<String> {
    let mut all: Vec<String> = BUILT_INS.iter().map(|r| r.name.to_string()).collect();
    for name in config.roles.keys() {
        if !all.contains(name) {
            all.push(name.clone());
        }
    }
    all
}

/// The role a background job or an inbox run acts as.
pub fn for_unattended(grant: &Grant) -> &'static str {
    if grant.new_skills { BUILDER } else { DOER }
}

/// Why `role` may not take `action`, as the text the model reads back, or
/// `None` when it may. `method_read_only` is what the skill declared about the
/// method being called, `None` when there is no such skill.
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

        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
