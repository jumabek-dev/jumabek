use juma_tui::commands::{Candidate, Hints};

use crate::core::agent::Agent;
use crate::skill_layer::{loader, metadata_cache};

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

pub fn settings() -> Vec<Candidate> {
    crate::configs::settings::SHOWN
        .iter()
        .map(|path| Candidate::new(*path, ""))
        .collect()
}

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

pub fn speakers() -> Vec<Candidate> {
    let Ok((config, _)) = crate::configs::Config::load() else {
        return Vec::new();
    };
    let path = config.db_path();
    if !path.exists() {
        return Vec::new();
    }
    crate::voice::speakers::Book::open(&path)
        .map(|book| {
            book.names()
                .into_iter()
                .map(|name| Candidate::new(name, "enrolled voice"))
                .collect()
        })
        .unwrap_or_default()
}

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
        speakers: speakers(),
    }
}
