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
    /// Goes back to a snapshot of the install: config, prompt and skills.
    ///
    /// Refused while anything is working (the root's turn, a sub-agent, a job,
    /// an inbox run): they use skills, and a skill that is running cannot be
    /// replaced. Otherwise every skill process is stopped first, the files are
    /// put back, and the config and the skills are loaded again, as at
    /// startup. Returns what was done, line by line; on failure the message
    /// says what was already put back and what was not.
    pub async fn restore_snapshot(&self, id: &str) -> Result<Vec<String>, String> {
        // Taken without queueing: a run that holds the gate (and may be about
        // to start another inside itself) is never waited on, only refused.
        let Ok(_gate) = Arc::clone(&self.restoring).try_write_owned() else {
            return Err(
                "not restored: a turn, job, inbox request or agent is still working. \
                 Stop them first, then restore."
                    .to_string(),
            );
        };

        // Held from here until after the skills are loaded again: whatever
        // starts meanwhile waits for it and then sees the restored install.
        let busy = self.agents.running().await;
        if !busy.is_empty() {
            return Err(format!(
                "not restored: {} agent(s), job(s) or run(s) are still working ({}). \
                 Stop them first, then restore.",
                busy.len(),
                busy.iter()
                    .map(|entry| entry.short_id().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }

        // Dropping the skills stops their processes and everything they started.
        let old = std::mem::replace(
            &mut *self.registry.write().await,
            crate::skill_layer::SkillRegistry::new(),
        );
        drop(old);
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;

        let wanted = id.to_string();
        let restored =
            tokio::task::spawn_blocking(move || match crate::supervisor::Supervisor::open() {
                Ok(watchdog) => watchdog
                    .restore_steps(&wanted)
                    .map_err(|failure| failure.to_string()),
                Err(e) => Err(format!("nothing was restored: {}", e)),
            })
            .await
            .map_err(|e| format!("the restore did not run: {}", e))
            .and_then(|outcome| outcome);

        // Whatever happened to the files, the agent must not be left without
        // the skills that are on disk now.
        let reloaded = self.reload().await;
        let loaded = self.load_installed_skills().await;

        let snapshot = match restored {
            Ok(snapshot) => snapshot,
            Err(said) => {
                return Err(match &loaded {
                    Ok(count) => format!("{} {} skill(s) are loaded.", said, count),
                    Err(e) => format!("{} Skills could not be loaded again: {}", said, e),
                });
            }
        };
        let mut lines = vec![format!(
            "restored {} ({} file(s)); the previous state was saved first",
            snapshot.id,
            snapshot.files.len()
        )];
        match reloaded {
            Ok(changed) if changed.is_empty() => lines.push("settings reloaded".to_string()),
            Ok(changed) => lines.push(format!("settings reloaded: {}", changed.join("; "))),
            Err(e) => lines.push(format!("settings could not be reloaded: {}", e)),
        }
        match loaded {
            Ok(count) => lines.push(format!("{} skill(s) loaded again", count)),
            Err(e) => lines.push(format!("skills could not be loaded again: {}", e)),
        }
        Ok(lines)
    }

    async fn load_installed_skills(&self) -> JumabekResult<usize> {
        let config = self.config.read().await.clone();
        let timeout = std::time::Duration::from_secs(config.agent.skill_timeout_sec);
        let mut fresh = crate::skill_layer::SkillRegistry::new();
        let count = crate::skill_layer::loader::load_default(&mut fresh, timeout, &|name| {
            config.settings_for_skill(name)
        })
        .await?;
        *self.registry.write().await = fresh;
        Ok(count)
    }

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
