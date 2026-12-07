pub mod protocol;
pub mod runtime;

tokio::task_local! {
    pub(crate) static CALLER: Option<String>;
}

pub fn caller() -> Option<String> {
    CALLER.try_with(|id| id.clone()).ok().flatten()
}

use core::fmt;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModuleMetadata {
    pub name: String,
    pub version: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MethodInfo {
    pub method: String,
    pub description: String,
    pub args_description: String,
    /// True when calling the method changes nothing outside the skill's own
    /// process: it only looks. Absent on the wire means false, so a skill
    /// written before the flag existed is treated as one that may change things.
    #[serde(default)]
    pub read_only: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_method_without_the_read_only_field_is_not_read_only() {
        let old: MethodInfo = serde_json::from_str(
            r#"{"method":"run","description":"runs","args_description":"nothing"}"#,
        )
        .unwrap();

        assert!(!old.read_only);
    }

    #[test]
    fn a_method_that_declares_itself_read_only_is_read_back_that_way() {
        let declared: MethodInfo = serde_json::from_str(
            r#"{"method":"look","description":"looks","args_description":"-","read_only":true}"#,
        )
        .unwrap();

        assert!(declared.read_only);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum SkillOutput {
    Text(String),
    Json(serde_json::Value),
    Binary(Vec<u8>),
    Empty,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum SkillError {
    NotFound(String),
    ExecutionFailed(String),
    InvalidArgs(String),
    Recoverable(String),
    Fatal(String),
}

impl fmt::Display for SkillError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SkillError::NotFound(msg) => write!(f, "Skill not found: {}", msg),
            SkillError::ExecutionFailed(msg) => write!(f, "Execution failed: {}", msg),
            SkillError::InvalidArgs(msg) => write!(f, "Invalid arguments provided: {}", msg),
            SkillError::Recoverable(msg) => write!(f, "Recoverable error: {}", msg),
            SkillError::Fatal(msg) => write!(f, "Fatal error: {}", msg),
        }
    }
}

impl std::error::Error for SkillError {}

impl From<std::io::Error> for SkillError {
    fn from(value: std::io::Error) -> Self {
        SkillError::ExecutionFailed(value.to_string())
    }
}

#[async_trait::async_trait]
pub trait SkillModule: Send + Sync {
    fn get_metadata(&self) -> &ModuleMetadata;
    fn health_check(&self) -> bool;
    async fn execute(&self, method: &str, args: &str) -> Result<SkillOutput, SkillError>;
    fn available_methods(&self) -> Vec<MethodInfo>;
}
