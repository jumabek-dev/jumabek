//! One mailbox per agent, kept in the database. Nothing here drops a message:
//! the box grows until its owner reads it, and a restart finds it as it was.

use std::path::Path;

use chrono::Utc;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::core::task::Grant;
use crate::error::JumabekResult;

const BUSY_TIMEOUT_MS: u64 = 5_000;

/// Who the mail is from when no agent sent it: the core itself.
pub const SYSTEM: &str = "system";

/// Who the mail is from when the person at the keyboard wrote it.
pub const USER: &str = "user";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MailKind {
    /// More to do, from whoever started this agent or from the user.
    Instruction,
    /// Something to know, added to the agent's own context.
    Context,
    /// Somebody wants to know how far this agent has got.
    StatusRequest,
    /// What a sub-agent ended with.
    ChildReport,
    /// A note from a child (or the core), normal or urgent.
    Notify,
    Stop,
    Pause,
    Resume,
}

impl MailKind {
    pub fn id(self) -> &'static str {
        match self {
            MailKind::Instruction => "instruction",
            MailKind::Context => "context",
            MailKind::StatusRequest => "status_request",
            MailKind::ChildReport => "child_report",
            MailKind::Notify => "notify",
            MailKind::Stop => "stop",
            MailKind::Pause => "pause",
            MailKind::Resume => "resume",
        }
    }

    pub fn parse(raw: &str) -> Option<MailKind> {
        Some(match raw {
            "instruction" => MailKind::Instruction,
            "context" => MailKind::Context,
            "status_request" => MailKind::StatusRequest,
            "child_report" => MailKind::ChildReport,
            "notify" => MailKind::Notify,
            "stop" => MailKind::Stop,
            "pause" => MailKind::Pause,
            "resume" => MailKind::Resume,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Priority {
    #[default]
    Normal,
    Urgent,
}

impl Priority {
    pub fn id(self) -> &'static str {
        match self {
            Priority::Normal => "normal",
            Priority::Urgent => "urgent",
        }
    }

    pub fn parse(raw: &str) -> Priority {
        if raw.trim().eq_ignore_ascii_case("urgent") {
            Priority::Urgent
        } else {
            Priority::Normal
        }
    }
}

#[derive(Debug, Clone)]
pub struct Mail {
    pub id: i64,
    pub from: String,
    pub kind: MailKind,
    pub priority: Priority,
    pub text: String,
    /// Rights the reader is cut down to while it answers this.
    pub narrow: Option<Grant>,
    /// Rights the reader is given by this.
    pub widen: Option<Grant>,
    /// The sender is unconfined, so an idle reader may start a turn for it.
    pub may_wake: bool,
    /// The sender acts under a grant, so what it wrote is no reason for the
    /// root to start a turn of its own.
    pub confined: bool,
}

#[derive(Debug, Clone)]
pub struct NewMail {
    pub to: String,
    pub from: String,
    pub kind: MailKind,
    pub priority: Priority,
    pub text: String,
    pub narrow: Option<Grant>,
    pub widen: Option<Grant>,
    pub may_wake: bool,
    pub confined: bool,
}

impl NewMail {
    pub fn new(
        to: impl Into<String>,
        from: impl Into<String>,
        kind: MailKind,
        text: impl Into<String>,
    ) -> Self {
        NewMail {
            to: to.into(),
            from: from.into(),
            kind,
            priority: Priority::Normal,
            text: text.into(),
            narrow: None,
            widen: None,
            may_wake: false,
            confined: false,
        }
    }

    pub fn confined(mut self, yes: bool) -> Self {
        self.confined = yes;
        self
    }

    pub fn waking(mut self, may: bool) -> Self {
        self.may_wake = may;
        self
    }

    pub fn priority(mut self, priority: Priority) -> Self {
        self.priority = priority;
        self
    }

    pub fn narrowing(mut self, to: Option<Grant>) -> Self {
        self.narrow = to;
        self
    }

    pub fn widening(mut self, by: Grant) -> Self {
        self.widen = Some(by);
        self
    }
}

#[derive(Serialize, Deserialize, Default)]
struct Extra {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    narrow: Option<Grant>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    widen: Option<Grant>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    may_wake: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    confined: bool,
}

pub struct Mailbox {
    conn: Mutex<Connection>,
}

const COLUMNS: &str = "id, from_agent, kind, priority, text, extra";

fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Mail> {
    let kind: String = row.get(2)?;
    let priority: String = row.get(3)?;
    let extra: Option<String> = row.get(5)?;
    let extra: Extra = extra
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();

    Ok(Mail {
        id: row.get(0)?,
        from: row.get(1)?,
        kind: MailKind::parse(&kind).unwrap_or(MailKind::Notify),
        priority: Priority::parse(&priority),
        text: row.get(4)?,
        narrow: extra.narrow,
        widen: extra.widen,
        may_wake: extra.may_wake,
        confined: extra.confined,
    })
}

impl Mailbox {
    pub fn open(path: &Path) -> JumabekResult<Self> {
        let conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_millis(BUSY_TIMEOUT_MS))?;
        Ok(Mailbox {
            conn: Mutex::new(conn),
        })
    }

    pub async fn post(&self, mail: NewMail) -> JumabekResult<i64> {
        let extra =
            if mail.narrow.is_some() || mail.widen.is_some() || mail.may_wake || mail.confined {
                serde_json::to_string(&Extra {
                    narrow: mail.narrow,
                    widen: mail.widen,
                    may_wake: mail.may_wake,
                    confined: mail.confined,
                })
                .ok()
            } else {
                None
            };

        let conn = self.conn.lock().await;
        conn.execute(
            "INSERT INTO agent_mail (to_agent, from_agent, kind, priority, text, extra, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                mail.to,
                mail.from,
                mail.kind.id(),
                mail.priority.id(),
                mail.text,
                extra,
                Utc::now().to_rfc3339(),
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// What is waiting, urgent first and oldest first within that. Nothing is
    /// marked read.
    pub async fn pending(&self, to: &str) -> JumabekResult<Vec<Mail>> {
        let conn = self.conn.lock().await;
        let mut stmt = conn.prepare(&format!(
            "SELECT {COLUMNS} FROM agent_mail
              WHERE to_agent = ?1 AND delivered_at IS NULL
              ORDER BY (priority = 'urgent') DESC, id"
        ))?;
        let rows = stmt
            .query_map(params![to], read)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Everything waiting, marked read.
    #[cfg(test)]
    pub async fn take(&self, to: &str) -> JumabekResult<Vec<Mail>> {
        self.take_where(to, None).await
    }

    /// Only mail of these kinds, marked read; the rest stays where it is.
    pub async fn take_kinds(&self, to: &str, kinds: &[MailKind]) -> JumabekResult<Vec<Mail>> {
        self.take_where(to, Some(kinds)).await
    }

    async fn take_where(&self, to: &str, kinds: Option<&[MailKind]>) -> JumabekResult<Vec<Mail>> {
        let conn = self.conn.lock().await;
        let mut stmt = conn.prepare(&format!(
            "SELECT {COLUMNS} FROM agent_mail
              WHERE to_agent = ?1 AND delivered_at IS NULL
              ORDER BY (priority = 'urgent') DESC, id"
        ))?;
        let mut taken: Vec<Mail> = stmt
            .query_map(params![to], read)?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);

        if let Some(kinds) = kinds {
            taken.retain(|mail| kinds.contains(&mail.kind));
        }

        let now = Utc::now().to_rfc3339();
        for mail in &taken {
            conn.execute(
                "UPDATE agent_mail SET delivered_at = ?1 WHERE id = ?2",
                params![now, mail.id],
            )?;
        }

        Ok(taken)
    }

    #[cfg(test)]
    pub async fn waiting(&self, to: &str) -> JumabekResult<usize> {
        let conn = self.conn.lock().await;
        let count: i64 = conn.query_row(
            "SELECT count(*) FROM agent_mail WHERE to_agent = ?1 AND delivered_at IS NULL",
            params![to],
            |row| row.get(0),
        )?;
        Ok(count as usize)
    }

    /// Mail still unread for an agent that will never read it, handed to
    /// someone else — used when children of a dead root are adopted by the new
    /// one.
    pub async fn redirect(&self, from_agent: &str, to_agent: &str) -> JumabekResult<usize> {
        let conn = self.conn.lock().await;
        Ok(conn.execute(
            "UPDATE agent_mail SET to_agent = ?2 WHERE to_agent = ?1 AND delivered_at IS NULL",
            params![from_agent, to_agent],
        )?)
    }

    /// A note left for a job or an inbox thread, read by every run after it.
    pub async fn leave_note(&self, target: &str, text: &str) -> JumabekResult<()> {
        let conn = self.conn.lock().await;
        conn.execute(
            "INSERT INTO agent_notes (target, text, created_at) VALUES (?1, ?2, ?3)",
            params![target, text, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    /// Forgets mail that was read before `cutoff`. Unread mail is never touched.
    pub async fn prune(&self, cutoff: &str) -> JumabekResult<usize> {
        let conn = self.conn.lock().await;
        Ok(conn.execute(
            "DELETE FROM agent_mail WHERE delivered_at IS NOT NULL AND delivered_at < ?1",
            params![cutoff],
        )?)
    }

    /// Takes back every note left for a job or an inbox thread.
    pub async fn clear_notes(&self, target: &str) -> JumabekResult<usize> {
        let conn = self.conn.lock().await;
        Ok(conn.execute("DELETE FROM agent_notes WHERE target = ?1", params![target])?)
    }

    pub async fn notes_for(&self, target: &str) -> JumabekResult<Vec<String>> {
        let conn = self.conn.lock().await;
        let mut stmt =
            conn.prepare("SELECT text FROM agent_notes WHERE target = ?1 ORDER BY id")?;
        let rows = stmt
            .query_map(params![target], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn mailbox() -> Mailbox {
        let file = std::env::temp_dir().join(format!("mailbox-{}.db", uuid::Uuid::new_v4()));
        let conn = Connection::open(&file).expect("open");
        conn.execute_batch(crate::memory::schema::SCHEMA)
            .expect("schema");
        drop(conn);
        Mailbox::open(&file).expect("mailbox")
    }

    fn note(to: &str, text: &str) -> NewMail {
        NewMail::new(to, "child", MailKind::Notify, text)
    }

    #[tokio::test]
    async fn more_mail_than_any_old_cap_all_arrives() {
        let mailbox = mailbox().await;
        for n in 0..40 {
            mailbox
                .post(NewMail::new(
                    "parent",
                    "child",
                    MailKind::ChildReport,
                    format!("report {n}"),
                ))
                .await
                .unwrap();
        }

        let taken = mailbox.take("parent").await.unwrap();
        assert_eq!(taken.len(), 40, "a report was dropped");
        assert_eq!(taken[0].text, "report 0", "the oldest was dropped first");
        assert_eq!(taken[39].text, "report 39");
    }

    #[tokio::test]
    async fn mail_is_read_once_and_only_by_the_agent_it_was_for() {
        let mailbox = mailbox().await;
        mailbox.post(note("parent", "mine")).await.unwrap();
        mailbox.post(note("stranger", "not yours")).await.unwrap();

        let mine = mailbox.take("parent").await.unwrap();
        assert_eq!(mine.len(), 1);
        assert!(mailbox.take("parent").await.unwrap().is_empty());
        assert_eq!(
            mailbox.waiting("stranger").await.unwrap(),
            1,
            "another agent's mail was taken along with it"
        );
    }

    #[tokio::test]
    async fn an_urgent_note_comes_out_before_everything_else() {
        let mailbox = mailbox().await;
        mailbox.post(note("parent", "first, normal")).await.unwrap();
        mailbox
            .post(NewMail::new(
                "parent",
                "child",
                MailKind::ChildReport,
                "second, a report",
            ))
            .await
            .unwrap();
        mailbox
            .post(note("parent", "third, urgent").priority(Priority::Urgent))
            .await
            .unwrap();

        let order: Vec<String> = mailbox
            .take("parent")
            .await
            .unwrap()
            .into_iter()
            .map(|mail| mail.text)
            .collect();
        assert_eq!(
            order,
            vec!["third, urgent", "first, normal", "second, a report"]
        );
    }

    #[tokio::test]
    async fn taking_one_kind_leaves_the_rest_waiting() {
        let mailbox = mailbox().await;
        mailbox.post(note("a", "a note")).await.unwrap();
        mailbox
            .post(NewMail::new("a", "x", MailKind::Stop, ""))
            .await
            .unwrap();

        let control = mailbox.take_kinds("a", &[MailKind::Stop]).await.unwrap();
        assert_eq!(control.len(), 1);
        assert_eq!(mailbox.waiting("a").await.unwrap(), 1);
    }

    #[tokio::test]
    async fn rights_carried_by_a_message_survive_the_trip_through_the_database() {
        let mailbox = mailbox().await;
        let narrower = Grant {
            skills: vec!["telegram".to_string()],
            new_skills: false,
            risky: false,
        };
        mailbox
            .post(note("a", "ask").narrowing(Some(narrower.clone())))
            .await
            .unwrap();

        let read = mailbox.take("a").await.unwrap();
        assert_eq!(read[0].narrow.as_ref(), Some(&narrower));
        assert!(read[0].widen.is_none());
    }

    #[tokio::test]
    async fn mail_waiting_for_a_dead_agent_can_be_handed_to_its_successor() {
        let mailbox = mailbox().await;
        mailbox.post(note("old", "still unread")).await.unwrap();

        assert_eq!(mailbox.redirect("old", "new").await.unwrap(), 1);
        assert_eq!(mailbox.take("new").await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn notes_for_a_job_stay_and_come_back_in_the_order_they_were_left() {
        let mailbox = mailbox().await;
        mailbox
            .leave_note("job:3", "use the new feed")
            .await
            .unwrap();
        mailbox.leave_note("job:3", "skip weekends").await.unwrap();
        mailbox.leave_note("job:4", "other").await.unwrap();

        assert_eq!(
            mailbox.notes_for("job:3").await.unwrap(),
            vec!["use the new feed", "skip weekends"]
        );
        assert_eq!(
            mailbox.notes_for("job:3").await.unwrap().len(),
            2,
            "reading the notes used them up"
        );
    }

    #[test]
    fn every_kind_survives_being_written_down_and_read_back() {
        for kind in [
            MailKind::Instruction,
            MailKind::Context,
            MailKind::StatusRequest,
            MailKind::ChildReport,
            MailKind::Notify,
            MailKind::Stop,
            MailKind::Pause,
            MailKind::Resume,
        ] {
            assert_eq!(MailKind::parse(kind.id()), Some(kind));
        }
    }
}
