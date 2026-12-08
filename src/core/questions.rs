//! Questions one agent puts to another. Each has an id, so the answer finds
//! its way back to whoever asked, and a state, so the asker can tell an
//! unanswered question from one that can never be answered.

use std::collections::HashSet;
use std::path::Path;
use std::sync::Mutex as StdMutex;

use chrono::Utc;
use rusqlite::{Connection, params};
use tokio::sync::{Mutex, Notify};

use crate::error::JumabekResult;

const BUSY_TIMEOUT_MS: u64 = 5_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuestionState {
    Pending,
    Answered,
    /// The one asked ended without answering.
    Undeliverable,
}

impl QuestionState {
    pub fn as_str(self) -> &'static str {
        match self {
            QuestionState::Pending => "pending",
            QuestionState::Answered => "answered",
            QuestionState::Undeliverable => "undeliverable",
        }
    }

    fn parse(raw: &str) -> QuestionState {
        match raw {
            "answered" => QuestionState::Answered,
            "undeliverable" => QuestionState::Undeliverable,
            _ => QuestionState::Pending,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Question {
    pub id: String,
    pub from: String,
    pub to: String,
    pub text: String,
    pub answer: Option<String>,
    pub state: QuestionState,
}

pub struct Questions {
    conn: Mutex<Connection>,
    changed: Notify,
    awaited: StdMutex<HashSet<String>>,
}

const COLUMNS: &str = "id, from_agent, to_agent, text, answer, state";

fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Question> {
    Ok(Question {
        id: row.get(0)?,
        from: row.get(1)?,
        to: row.get(2)?,
        text: row.get(3)?,
        answer: row.get(4)?,
        state: QuestionState::parse(&row.get::<_, String>(5)?),
    })
}

impl Questions {
    pub fn open(path: &Path) -> JumabekResult<Self> {
        let conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_millis(BUSY_TIMEOUT_MS))?;
        Ok(Questions {
            conn: Mutex::new(conn),
            changed: Notify::new(),
            awaited: StdMutex::new(HashSet::new()),
        })
    }

    pub async fn ask(&self, id: &str, from: &str, to: &str, text: &str) -> JumabekResult<()> {
        let conn = self.conn.lock().await;
        conn.execute(
            "INSERT INTO agent_questions (id, from_agent, to_agent, text, state, created_at)
             VALUES (?1, ?2, ?3, ?4, 'pending', ?5)",
            params![id, from, to, text, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    pub async fn get(&self, id: &str) -> JumabekResult<Option<Question>> {
        let conn = self.conn.lock().await;
        Ok(conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM agent_questions WHERE id = ?1"),
                params![id],
                read,
            )
            .ok())
    }

    /// Settles a pending question as answered. None if there is no such
    /// question, it was not put to `by`, or it is not pending any more.
    pub async fn answer(&self, id: &str, by: &str, text: &str) -> JumabekResult<Option<Question>> {
        let settled = {
            let conn = self.conn.lock().await;
            let changed = conn.execute(
                "UPDATE agent_questions SET state = 'answered', answer = ?1, settled_at = ?2
                  WHERE id = ?3 AND to_agent = ?4 AND state = 'pending'",
                params![text, Utc::now().to_rfc3339(), id, by],
            )?;
            changed > 0
        };
        if !settled {
            return Ok(None);
        }
        self.changed.notify_waiters();
        self.get(id).await
    }

    /// Marks one pending question undeliverable.
    pub async fn give_up(&self, id: &str) -> JumabekResult<()> {
        {
            let conn = self.conn.lock().await;
            conn.execute(
                "UPDATE agent_questions SET state = 'undeliverable', settled_at = ?1
                  WHERE id = ?2 AND state = 'pending'",
                params![Utc::now().to_rfc3339(), id],
            )?;
        }
        self.changed.notify_waiters();
        Ok(())
    }

    /// Everything still unanswered that was put to an agent that is now gone.
    pub async fn abandon(&self, to: &str) -> JumabekResult<Vec<Question>> {
        let lost = {
            let conn = self.conn.lock().await;
            let mut stmt = conn.prepare(&format!(
                "SELECT {COLUMNS} FROM agent_questions WHERE to_agent = ?1 AND state = 'pending'"
            ))?;
            let rows = stmt
                .query_map(params![to], read)?
                .collect::<Result<Vec<_>, _>>()?;
            drop(stmt);
            conn.execute(
                "UPDATE agent_questions SET state = 'undeliverable', settled_at = ?1
                  WHERE to_agent = ?2 AND state = 'pending'",
                params![Utc::now().to_rfc3339(), to],
            )?;
            rows
        };
        if !lost.is_empty() {
            self.changed.notify_waiters();
        }
        Ok(lost)
    }

    /// Questions this agent asked or was asked, oldest first.
    pub async fn involving(&self, agent: &str) -> JumabekResult<Vec<Question>> {
        let conn = self.conn.lock().await;
        let mut stmt = conn.prepare(&format!(
            "SELECT {COLUMNS} FROM agent_questions
              WHERE from_agent = ?1 OR to_agent = ?1 ORDER BY created_at, rowid"
        ))?;
        let rows = stmt
            .query_map(params![agent], read)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Whether the asker is standing by for this answer right now, in which
    /// case it is handed over directly and not mailed as well.
    pub fn is_awaited(&self, id: &str) -> bool {
        self.awaited
            .lock()
            .map(|set| set.contains(id))
            .unwrap_or(false)
    }

    /// Waits up to `patience` for the question to be settled one way or the
    /// other, returning it as it stands then.
    pub async fn wait_for(&self, id: &str, patience: std::time::Duration) -> Option<Question> {
        if let Ok(mut set) = self.awaited.lock() {
            set.insert(id.to_string());
        }

        let deadline = tokio::time::Instant::now() + patience;
        let found = loop {
            let woken = self.changed.notified();
            tokio::pin!(woken);
            woken.as_mut().enable();

            match self.get(id).await {
                Ok(Some(q)) if q.state != QuestionState::Pending => break Some(q),
                Ok(Some(_)) => {}
                _ => break None,
            }

            tokio::select! {
                _ = &mut woken => {}
                _ = tokio::time::sleep_until(deadline) => break None,
                _ = crate::core::control::cancelled_here() => break None,
            }
        };

        if let Ok(mut set) = self.awaited.lock() {
            set.remove(id);
        }
        if found.is_some() {
            return found;
        }

        // An answer may have been committed after the last look but before
        // the flag came down; the answerer then skipped the mail on the
        // strength of the flag, so this look is the only place it is found.
        match self.get(id).await {
            Ok(Some(q)) if q.state != QuestionState::Pending => Some(q),
            _ => None,
        }
    }

    /// Forgets settled questions from before `cutoff`.
    pub async fn prune(&self, cutoff: &str) -> JumabekResult<usize> {
        let conn = self.conn.lock().await;
        Ok(conn.execute(
            "DELETE FROM agent_questions WHERE state != 'pending' AND settled_at < ?1",
            params![cutoff],
        )?)
    }
}

pub fn as_text(questions: &[Question], me: &str) -> String {
    if questions.is_empty() {
        return "no questions".to_string();
    }

    questions
        .iter()
        .map(|q| {
            let who = if q.from == me {
                format!("you asked {}", short(&q.to))
            } else {
                format!("{} asked you", short(&q.from))
            };
            let tail = match (&q.state, &q.answer) {
                (QuestionState::Answered, Some(answer)) => format!(" -> {}", answer),
                (QuestionState::Undeliverable, _) => {
                    " -> never answered: it ended first".to_string()
                }
                _ => String::new(),
            };
            format!(
                "#{} {} · {}: {}{}",
                q.id,
                q.state.as_str(),
                who,
                q.text,
                tail
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn short(id: &str) -> String {
    id.chars().take(8).collect()
}
