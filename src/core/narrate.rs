//! What the agents did, told the way a person reads it.
//!
//! The record says `status · failed`; the log a person looks at says
//! "orchestrator: task failed (0.7 s): the model did not answer", with the time
//! of day, and the whole reason behind it a keystroke away.

use std::collections::HashMap;

use chrono::{DateTime, Local, Utc};
use juma_tui::app::{ActivityLine, Tone};

use crate::core::agent::Seen;
use crate::core::events::EventKind;

/// Remembers when each agent started, so that its end can say how long it took.
#[derive(Default)]
pub struct Narrator {
    started: HashMap<String, DateTime<Utc>>,
}

fn after<'a>(text: &'a str, word: &str) -> Option<&'a str> {
    let rest = text.strip_prefix(word)?;
    Some(rest.trim_start_matches([' ', '·']).trim())
}

fn took(span: chrono::Duration) -> String {
    let seconds = span.num_milliseconds().max(0) as f64 / 1000.0;
    if seconds < 60.0 {
        format!("{seconds:.1} s")
    } else {
        format!("{} min {} s", seconds as u64 / 60, seconds as u64 % 60)
    }
}

impl Narrator {
    pub fn line(&mut self, seen: &Seen) -> ActivityLine {
        let event = &seen.event;
        let at = DateTime::parse_from_rfc3339(&event.at)
            .map(|t| t.with_timezone(&Utc))
            .unwrap_or_else(|_| Utc::now());
        let who = seen
            .role
            .clone()
            .unwrap_or_else(|| seen.kind.id().to_string());
        let full = event.text.trim();
        let first = full.lines().next().unwrap_or("").trim();
        let id: String = event.agent_id.chars().take(4).collect();

        let (text, detail, tone) = match event.kind {
            EventKind::Status => self.status(&event.agent_id, at, full, first),
            EventKind::Llm => (format!("thinks: {first}"), full.to_string(), Tone::Plain),
            EventKind::Action => (format!("does: {first}"), full.to_string(), Tone::Running),
            EventKind::Result => (format!("got: {first}"), full.to_string(), Tone::Plain),
            EventKind::Inbound => (
                format!("was told: {first}"),
                full.to_string(),
                Tone::Waiting,
            ),
        };
        ActivityLine {
            time: at.with_timezone(&Local).format("%H:%M:%S").to_string(),
            who,
            id,
            text,
            detail,
            tone,
        }
    }

    fn status(
        &mut self,
        agent: &str,
        at: DateTime<Utc>,
        full: &str,
        first: &str,
    ) -> (String, String, Tone) {
        let lasted = |me: &mut Narrator| {
            me.started
                .remove(agent)
                .map(|from| format!(" ({})", took(at - from)))
                .unwrap_or_default()
        };
        if let Some(task) = after(full, "started") {
            self.started.insert(agent.to_string(), at);
            let head = task.lines().next().unwrap_or("").trim();
            return (format!("started: {head}"), task.to_string(), Tone::Running);
        }
        if after(full, "finished").is_some_and(str::is_empty) {
            return (
                format!("task finished{}", lasted(self)),
                String::new(),
                Tone::Ok,
            );
        }
        if after(full, "stopped").is_some_and(str::is_empty) {
            return (
                format!("was stopped{}", lasted(self)),
                String::new(),
                Tone::Waiting,
            );
        }
        if let Some(why) = after(full, "failed") {
            let head = format!("task failed{}", lasted(self));
            let text = match why.lines().next() {
                Some(line) if !line.is_empty() => format!("{head}: {line}"),
                _ => head,
            };
            return (text, why.to_string(), Tone::Failed);
        }
        if let Some(why) = after(full, "gave up") {
            let head = format!("gave up{}", lasted(self));
            let text = match why.lines().next() {
                Some(line) if !line.is_empty() => format!("{head}: {line}"),
                _ => head,
            };
            return (text, why.to_string(), Tone::Failed);
        }
        (first.to_string(), full.to_string(), Tone::Plain)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::agents::Kind;
    use crate::core::events::Event;

    fn seen(kind: EventKind, text: &str, at: &str) -> Seen {
        Seen {
            event: Event {
                id: 1,
                agent_id: "5e25aaaa".to_string(),
                kind,
                text: text.to_string(),
                at: at.to_string(),
            },
            kind: Kind::Main,
            role: Some("orchestrator".to_string()),
        }
    }

    #[test]
    fn a_failure_is_told_with_its_duration_and_its_reason() {
        let mut narrator = Narrator::default();
        narrator.line(&seen(
            EventKind::Status,
            "started · tidy the downloads",
            "2026-01-05T10:00:00Z",
        ));
        let line = narrator.line(&seen(
            EventKind::Status,
            "failed · the model did not answer: connection refused\nwhile reaching localhost",
            "2026-01-05T10:00:00.700Z",
        ));

        assert_eq!(line.who, "orchestrator");
        assert_eq!(line.id, "5e25");
        assert_eq!(line.tone, Tone::Failed);
        assert_eq!(
            line.text,
            "task failed (0.7 s): the model did not answer: connection refused"
        );
        assert!(
            line.detail.contains("while reaching localhost"),
            "the rest was cut"
        );
        assert_eq!(line.time.len(), 8, "{}", line.time);
        assert!(!line.plain().contains("status"));
    }

    #[test]
    fn a_started_task_keeps_all_its_lines_for_when_it_is_selected() {
        let mut narrator = Narrator::default();
        let line = narrator.line(&seen(
            EventKind::Status,
            "started · tidy the downloads
and then the desktop",
            "2026-01-05T10:00:00Z",
        ));
        assert_eq!(line.text, "started: tidy the downloads");
        assert!(
            line.detail.contains("and then the desktop"),
            "{}",
            line.detail
        );
    }

    #[test]
    fn a_finished_run_is_green_and_says_how_long_it_took() {
        let mut narrator = Narrator::default();
        narrator.line(&seen(
            EventKind::Status,
            "started · a long errand",
            "2026-01-05T10:00:00Z",
        ));
        let line = narrator.line(&seen(EventKind::Status, "finished", "2026-01-05T10:02:05Z"));
        assert_eq!(line.tone, Tone::Ok);
        assert_eq!(line.text, "task finished (2 min 5 s)");
    }

    #[test]
    fn steps_are_told_by_what_they_are_and_keep_their_whole_text() {
        let mut narrator = Narrator::default();
        let line = narrator.line(&seen(
            EventKind::Action,
            "read the logs\nin /var/log",
            "2026-01-05T10:00:00Z",
        ));
        assert_eq!(line.text, "does: read the logs");
        assert!(line.detail.contains("/var/log"));
    }
}
