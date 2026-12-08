//! What a full-screen interface shows about the agent at a glance, read in one
//! go: skills, who is working below the root, scheduled jobs, how many facts
//! are remembered, and which model each role answers with.

use super::*;
use crate::core::agents::Kind;

#[derive(Debug, Clone, Default)]
pub struct TeamMember {
    pub id: String,
    pub role: String,
    pub state: String,
    pub doing: String,
}

#[derive(Debug, Clone, Default)]
pub struct RoleSummary {
    pub name: String,
    pub level: String,
    pub model: String,
}

#[derive(Debug, Clone, Default)]
pub struct Glance {
    pub skills: Vec<String>,
    pub team: Vec<TeamMember>,
    pub jobs: Vec<String>,
    pub facts: Option<usize>,
    pub roles: Vec<RoleSummary>,
    pub work_mode: WorkMode,
}

impl Agent {
    pub async fn glance(&self) -> Glance {
        let skills = self
            .registry
            .read()
            .await
            .list()
            .iter()
            .map(|m| m.name.clone())
            .collect();

        let team = self
            .agents
            .running()
            .await
            .into_iter()
            .filter(|entry| entry.kind == Kind::Sub)
            .map(|entry| TeamMember {
                id: entry.short_id().to_string(),
                role: entry.role.clone().unwrap_or_else(|| "agent".to_string()),
                state: entry.state.id().to_string(),
                doing: entry.doing.clone(),
            })
            .collect();

        let jobs = self
            .jobs
            .all()
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|job| format!("{} · {}", job.name, job.schedule.describe()))
            .collect();

        let facts = self.memory.known_facts().await.ok().map(|f| f.len());

        let roles = {
            let config = self.config.read().await;
            roles::names(&config)
                .into_iter()
                .filter_map(|name| roles::resolve(&config, &name))
                .map(|role| {
                    let model = match role.model {
                        Some(model) => model,
                        None if config.llm.intelligence.enabled() => {
                            config.llm.intelligence.model(role.level).to_string()
                        }
                        None => config.llm.model.clone(),
                    };
                    RoleSummary {
                        name: role.name,
                        level: role.level.id().to_string(),
                        model,
                    }
                })
                .collect()
        };

        Glance {
            skills,
            team,
            jobs,
            facts,
            roles,
            work_mode: self.work_mode().await,
        }
    }
}
