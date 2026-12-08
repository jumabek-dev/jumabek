//! What the arguments of commands can be right now, read from the core's own
//! queries, for the Tab key and the hint after a command name. Each read is
//! small (a table, a folder listing, a cache file), so the lists are made fresh
//! before each prompt.

use juma_tui::commands::{Candidate, Hints};

use crate::core::agent::Agent;
use crate::skill_layer::{loader, metadata_cache};

/// Snapshots, newest first, each with when it was taken and why. `None` when
/// they cannot be read.
pub fn backups() -> Option<Vec<Candidate>> {
    let all = crate::supervisor::Supervisor::open()
        .and_then(|s| s.list())
        .ok()?;
    Some(
        all.into_iter()
            .map(|s| {
                let day: String = s.created_at.chars().take(10).collect();
                Candidate::new(s.id, format!("{day} · {}", s.reason))
            })
            .collect(),
    )
}

/// The settings `/set` can change, by path.
pub fn settings() -> Vec<Candidate> {
    crate::configs::settings::SHOWN
        .iter()
        .map(|path| Candidate::new(*path, ""))
        .collect()
}

/// The secrets that can be typed: the fixed ones, and the keys installed skills
/// declare secret.
pub fn secrets() -> Vec<Candidate> {
    let mut out = vec![
        Candidate::new("llm", "the language model's API key"),
        Candidate::new("llm.low", "key for the low level model"),
        Candidate::new("llm.medium", "key for the medium level model"),
        Candidate::new("llm.high", "key for the high level model"),
        Candidate::new("voice", "the Groq key for voice"),
    ];
    if let Some(dir) = loader::skills_dir() {
        for binary in loader::discover(&dir).unwrap_or_default() {
            if let Some(cached) = metadata_cache::load(&binary) {
                for spec in cached.metadata.settings.iter().filter(|s| s.secret) {
                    out.push(Candidate::new(
                        format!("skills.{}.{}", cached.metadata.name, spec.key),
                        spec.description.clone(),
                    ));
                }
            }
        }
    }
    out
}

/// Everything, for the plain terminal's prompt.
pub async fn gather(agent: &Agent) -> Hints {
    let agents = agent
        .agent_tree()
        .await
        .into_iter()
        .map(|entry| {
            let what = entry
                .role
                .clone()
                .unwrap_or_else(|| entry.kind.id().to_string());
            Candidate::new(
                entry.short_id().to_string(),
                format!("{what} · {}", entry.state.id()),
            )
        })
        .collect();
    let sessions = agent
        .list_sessions(20)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|row| {
            let day: String = row.started_at.chars().take(10).collect();
            Candidate::new(row.id.to_string(), format!("{} · {day}", row.title))
        })
        .collect();
    let waiting = agent
        .outstanding()
        .await
        .into_iter()
        .map(|w| Candidate::new(w.id.clone(), w.asked_by.chars().take(8).collect::<String>()))
        .collect();
    Hints {
        agents,
        sessions,
        backups: backups().unwrap_or_default(),
        waiting,
        skills: agent
            .glance()
            .await
            .skills
            .into_iter()
            .map(|name| Candidate::new(name, ""))
            .collect(),
        settings: settings(),
        secrets: secrets(),
    }
}
