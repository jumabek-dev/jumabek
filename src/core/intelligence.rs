use serde::{Deserialize, Serialize};

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Low,
    #[default]
    Medium,
    High,
}

impl Level {
    pub const ALL: [Level; 3] = [Level::Low, Level::Medium, Level::High];

    pub fn id(self) -> &'static str {
        match self {
            Level::Low => "low",
            Level::Medium => "medium",
            Level::High => "high",
        }
    }
}

impl std::fmt::Display for Level {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.id())
    }
}

/// Which level and model are answering a task. It is fixed by the agent's role
/// when the task starts and never moves.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Standing {
    pub level: Level,
    pub model: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_compare_in_the_order_they_cost() {
        assert!(Level::Low < Level::Medium);
        assert!(Level::Medium < Level::High);
    }

    #[test]
    fn the_default_is_the_middle_one() {
        assert_eq!(Level::default(), Level::Medium);
    }

    #[test]
    fn a_level_is_read_from_its_lowercase_name() {
        for level in Level::ALL {
            let read: Level = serde_json::from_str(&format!("\"{}\"", level.id())).unwrap();
            assert_eq!(read, level);
        }
    }
}
