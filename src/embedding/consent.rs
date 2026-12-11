use std::path::Path;

use crate::embedding::model::{ModelSpec, Status};

pub fn declined(state: &Path, spec: &ModelSpec) -> bool {
    let Ok(text) = std::fs::read_to_string(state) else {
        return false;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return false;
    };
    value.get("declined").and_then(|v| v.as_str()) == Some(spec.revision.as_str())
}

pub fn record_declined(state: &Path, spec: &ModelSpec) -> std::io::Result<()> {
    if let Some(parent) = state.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let body = serde_json::json!({ "declined": spec.revision });
    std::fs::write(state, body.to_string())
}

pub fn forget(state: &Path) {
    let _ = std::fs::remove_file(state);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Ask,
    AlreadyInstalled,
    Declined,
    NobodyToAsk,
}

pub fn decide(status: &Status, declined: bool, interactive: bool) -> Decision {
    if *status == Status::Installed {
        Decision::AlreadyInstalled
    } else if declined {
        Decision::Declined
    } else if !interactive {
        Decision::NobodyToAsk
    } else {
        Decision::Ask
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("jumabek-consent-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("consent.json")
    }

    #[test]
    fn nobody_has_declined_before_anything_was_answered() {
        assert!(!declined(&scratch(), &ModelSpec::e5_small()));
    }

    #[test]
    fn a_declined_answer_is_remembered_for_the_same_model_revision() {
        let state = scratch();
        let spec = ModelSpec::e5_small();
        record_declined(&state, &spec).unwrap();
        assert!(declined(&state, &spec));
    }

    #[test]
    fn a_declined_answer_is_forgotten_when_the_pinned_revision_changes() {
        let state = scratch();
        let spec = ModelSpec::e5_small();
        record_declined(&state, &spec).unwrap();

        let mut newer = spec.clone();
        newer.revision = "f".repeat(40);

        assert!(!declined(&state, &newer));
    }

    #[test]
    fn a_state_file_that_is_not_json_counts_as_no_answer() {
        let state = scratch();
        std::fs::write(&state, "not json").unwrap();
        assert!(!declined(&state, &ModelSpec::e5_small()));
    }

    #[test]
    fn forgetting_the_answer_lets_the_question_come_back() {
        let state = scratch();
        let spec = ModelSpec::e5_small();
        record_declined(&state, &spec).unwrap();
        forget(&state);
        assert!(!declined(&state, &spec));
    }

    #[test]
    fn an_installed_model_is_never_offered_again() {
        assert_eq!(
            decide(&Status::Installed, false, true),
            Decision::AlreadyInstalled
        );
    }

    #[test]
    fn a_missing_model_is_offered_to_someone_who_can_answer() {
        assert_eq!(decide(&Status::Missing, false, true), Decision::Ask);
    }

    #[test]
    fn a_declined_model_is_not_offered_again() {
        assert_eq!(decide(&Status::Missing, true, true), Decision::Declined);
    }

    #[test]
    fn nothing_is_asked_when_nobody_is_there_to_answer() {
        assert_eq!(
            decide(&Status::Missing, false, false),
            Decision::NobodyToAsk
        );
    }

    #[test]
    fn an_outdated_model_is_offered_like_a_missing_one() {
        let outdated = Status::Outdated {
            found: "old".to_string(),
        };
        assert_eq!(decide(&outdated, false, true), Decision::Ask);
    }
}
