use serde::{Deserialize, Serialize};

use crate::core::task::ActionType;

/// How much the agent may do on its own, and who has to say yes first. It is
/// not the same thing as `InterfaceMode`, which is only about how the agent is
/// shown to the user (terminal or voice).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkMode {
    /// Read-only: look, think and write a plan. Nothing is changed.
    Plan,
    /// Acts without asking. A command a safety rule matches is refused outright.
    Auto,
    /// The user confirms every command.
    #[default]
    Manual,
    /// Passive observation: read-only, and it never interrupts the user.
    Watch,
}

impl WorkMode {
    pub const ALL: [WorkMode; 4] = [
        WorkMode::Plan,
        WorkMode::Auto,
        WorkMode::Manual,
        WorkMode::Watch,
    ];

    pub fn parse(raw: &str) -> Option<WorkMode> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "plan" => Some(WorkMode::Plan),
            "auto" => Some(WorkMode::Auto),
            "manual" => Some(WorkMode::Manual),
            "watch" => Some(WorkMode::Watch),
            _ => None,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            WorkMode::Plan => "plan",
            WorkMode::Auto => "auto",
            WorkMode::Manual => "manual",
            WorkMode::Watch => "watch",
        }
    }

    pub fn names() -> String {
        WorkMode::ALL
            .iter()
            .map(|mode| mode.id())
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// Only methods that declare themselves read-only may run.
    pub fn is_read_only(self) -> bool {
        matches!(self, WorkMode::Plan | WorkMode::Watch)
    }

    /// A `PermissionRequest` is answered yes without bothering anybody.
    pub fn grants_permission_requests(self) -> bool {
        self == WorkMode::Auto
    }

    /// A command a safety rule matches is refused, and nobody is asked.
    pub fn refuses_safety_matches(self) -> bool {
        self != WorkMode::Manual
    }

    /// Every command is put to the user before it runs.
    pub fn confirms_every_command(self) -> bool {
        self == WorkMode::Manual
    }

    /// Nothing may be put to the user at all.
    pub fn never_prompts(self) -> bool {
        self == WorkMode::Watch
    }
}

impl std::fmt::Display for WorkMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.id())
    }
}

/// Why `action` may not run in `mode`, as the text the model reads back, or
/// `None` when it may. `method_read_only` is what the skill declared about the
/// method being called: `None` when there is no such skill, which is left to
/// the call itself to report, and `Some(false)` for a method that did not say.
pub fn refusal(
    mode: WorkMode,
    action: &ActionType,
    method_read_only: Option<bool>,
) -> Option<String> {
    if !mode.is_read_only() {
        return None;
    }

    let name = mode.id();
    let plan_hint = if mode.never_prompts() {
        "Write down what you saw with Remember, or finish with what you have."
    } else {
        "Do not try to do it: finish with a plan the user can approve, saying which \
         steps would change something."
    };

    let refused = |what: &str| {
        Some(format!(
            "[{} MODE] {} is not allowed: this agent is in {} mode, which is read-only. {}",
            name.to_uppercase(),
            what,
            name,
            plan_hint
        ))
    };

    match action {
        ActionType::ExecuteModule { module, method, .. } => match method_read_only {
            Some(false) => refused(&format!(
                "'{}::{}', which is not declared read-only,",
                module, method
            )),
            _ => None,
        },

        ActionType::GenerateChunk { module_name, .. } => {
            refused(&format!("writing the new skill '{}'", module_name))
        }

        ActionType::ScheduleJob { name: job, .. } => {
            refused(&format!("scheduling the job '{}'", job))
        }

        ActionType::ManageJobs { operation, .. } => {
            let op = operation.trim().to_lowercase();
            if op.is_empty() || op == "list" {
                None
            } else {
                refused(&format!("'{}' on a job", op))
            }
        }

        ActionType::RequestInboxKey { module, .. } => {
            refused(&format!("issuing an inbox key for '{}'", module))
        }

        ActionType::SetSetting { path, .. } => refused(&format!("changing the setting '{}'", path)),

        // Listing names is harmless; everything else about a secret is not.
        ActionType::RequestSecret { op, .. } if op.trim().eq_ignore_ascii_case("list") => None,
        ActionType::RequestSecret { target, .. } => {
            refused(&format!("working with the secret '{}'", target))
        }

        ActionType::PermissionRequest { action, .. } if mode.never_prompts() => {
            refused(&format!("asking permission for '{}'", action))
        }

        ActionType::PromptToUser { .. } if mode.never_prompts() => {
            refused("asking the user a question")
        }

        ActionType::RequestGrant { .. } if mode.never_prompts() => {
            refused("asking for wider rights")
        }

        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(module: &str, method: &str) -> ActionType {
        ActionType::ExecuteModule {
            module: module.to_string(),
            method: method.to_string(),
            args: String::new(),
            parallel: false,
        }
    }

    #[test]
    fn a_mode_nobody_chose_is_manual() {
        assert_eq!(WorkMode::default(), WorkMode::Manual);
    }

    #[test]
    fn every_mode_is_found_again_by_its_own_name() {
        for mode in WorkMode::ALL {
            assert_eq!(WorkMode::parse(mode.id()), Some(mode));
            assert_eq!(WorkMode::parse(&mode.id().to_uppercase()), Some(mode));
        }
        assert_eq!(WorkMode::parse("yolo"), None);
    }

    #[test]
    fn a_method_that_is_not_read_only_is_refused_in_plan() {
        let told = refusal(WorkMode::Plan, &call("shell", "run"), Some(false));
        assert!(told.is_some_and(|text| text.contains("PLAN MODE")));
    }

    #[test]
    fn a_read_only_method_is_allowed_in_plan() {
        assert!(refusal(WorkMode::Plan, &call("search", "look"), Some(true)).is_none());
    }

    #[test]
    fn writing_a_skill_and_scheduling_are_refused_in_plan() {
        let chunk = ActionType::GenerateChunk {
            module_name: "x".to_string(),
            chunk_index: 1,
            total_chunks: 1,
            code_chunk: String::new(),
            dependencies: Vec::new(),
            language: "rust".to_string(),
        };
        let job = ActionType::ScheduleJob {
            name: "j".to_string(),
            task: "t".to_string(),
            schedule: "in 1h".to_string(),
            grant: Default::default(),
        };

        assert!(refusal(WorkMode::Plan, &chunk, None).is_some());
        assert!(refusal(WorkMode::Plan, &job, None).is_some());
    }

    #[test]
    fn listing_jobs_is_allowed_in_plan_but_stopping_one_is_not() {
        let list = ActionType::ManageJobs {
            operation: "list".to_string(),
            id: 0,
        };
        let stop = ActionType::ManageJobs {
            operation: "stop".to_string(),
            id: 1,
        };

        assert!(refusal(WorkMode::Plan, &list, None).is_none());
        assert!(refusal(WorkMode::Plan, &stop, None).is_some());
    }

    #[test]
    fn plan_may_still_ask_the_user_but_watch_may_not() {
        let question = ActionType::PromptToUser {
            message: "which one?".to_string(),
            options: Vec::new(),
        };

        assert!(refusal(WorkMode::Plan, &question, None).is_none());
        assert!(refusal(WorkMode::Watch, &question, None).is_some());
    }

    #[test]
    fn auto_and_manual_refuse_nothing_by_mode() {
        for mode in [WorkMode::Auto, WorkMode::Manual] {
            assert!(refusal(mode, &call("shell", "run"), Some(false)).is_none());
        }
    }

    #[test]
    fn a_call_to_a_skill_that_does_not_exist_is_left_for_the_call_to_report() {
        assert!(refusal(WorkMode::Plan, &call("nope", "run"), None).is_none());
    }
}
