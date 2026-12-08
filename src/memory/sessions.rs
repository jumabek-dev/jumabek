//! Sessions as topics: each has a title, a summary and keywords the model (or the
//! user) can read, search and correct, and the running summaries that stand in
//! for the oldest part of a context that outgrew its window.

use std::sync::atomic::Ordering;

use chrono::Utc;
use rusqlite::{Connection, OptionalExtension, params};

use super::{Memory, StoredMessage, query};
use crate::error::JumabekResult;

#[derive(Debug, Clone)]
pub struct SessionRow {
    pub id: i64,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub title: String,
    pub summary: String,
    pub keywords: String,
}

#[derive(Debug, Clone)]
pub struct SessionHit {
    pub id: i64,
    pub title: String,
    pub started_at: String,
    pub excerpt: String,
}

#[derive(Debug, Clone)]
pub struct TopicLine {
    pub id: i64,
    pub title: String,
    pub line: String,
}

#[derive(Debug, Clone)]
pub struct SummaryVersion {
    pub title: String,
    pub summary: String,
    pub keywords: String,
    pub replaced_by: String,
}

#[derive(Debug, Clone)]
pub struct RunningSummary {
    pub text: String,
    /// The last message the summary covers; everything after it is still raw.
    pub upto_id: i64,
}

const TITLE_FROM_MESSAGE_CHARS: usize = 60;

pub fn excerpt(text: &str, limit: usize) -> String {
    let first = text.lines().map(str::trim).find(|l| !l.is_empty());
    let line = first.unwrap_or("");
    if line.chars().count() <= limit {
        return line.to_string();
    }
    let cut: String = line.chars().take(limit).collect();
    format!("{}...", cut.trim_end())
}

fn row_to_session(row: &rusqlite::Row<'_>) -> rusqlite::Result<SessionRow> {
    Ok(SessionRow {
        id: row.get(0)?,
        started_at: row.get(1)?,
        ended_at: row.get(2)?,
        title: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
        summary: row.get::<_, Option<String>>(4)?.unwrap_or_default(),
        keywords: row.get::<_, Option<String>>(5)?.unwrap_or_default(),
    })
}

const SESSION_COLUMNS: &str = "id, started_at, ended_at, title, summary, keywords";

fn first_user_words(conn: &Connection, session_id: i64) -> Option<String> {
    conn.query_row(
        "SELECT content FROM messages WHERE session_id = ?1 AND role = 'user' ORDER BY id LIMIT 1",
        params![session_id],
        |row| row.get::<_, String>(0),
    )
    .optional()
    .ok()
    .flatten()
    .map(|text| excerpt(&text, TITLE_FROM_MESSAGE_CHARS))
    .filter(|text| !text.is_empty())
}

fn index_session(conn: &Connection, id: i64) -> JumabekResult<()> {
    conn.execute("DELETE FROM sessions_fts WHERE rowid = ?1", params![id])?;

    let (title, summary, keywords): (Option<String>, Option<String>, Option<String>) = conn
        .query_row(
            "SELECT title, summary, keywords FROM sessions WHERE id = ?1",
            params![id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;

    let searchable = query::to_search_text(&format!(
        "{} {} {}",
        title.unwrap_or_default(),
        summary.unwrap_or_default(),
        keywords.unwrap_or_default()
    ));

    if !searchable.is_empty() {
        conn.execute(
            "INSERT INTO sessions_fts(rowid, content) VALUES (?1, ?2)",
            params![id, searchable],
        )?;
    }

    Ok(())
}

pub(super) fn reindex(conn: &Connection) -> JumabekResult<()> {
    conn.execute("DELETE FROM sessions_fts", [])?;

    let mut stmt = conn.prepare("SELECT id FROM sessions WHERE summary IS NOT NULL")?;
    let ids: Vec<i64> = stmt
        .query_map([], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()?;
    drop(stmt);

    for id in ids {
        index_session(conn, id)?;
    }

    Ok(())
}

/// Keeps what is about to be overwritten, so a correction can be audited.
fn keep_version(conn: &Connection, id: i64, by: &str) -> JumabekResult<()> {
    conn.execute(
        "INSERT INTO session_summary_versions
             (session_id, title, summary, keywords, replaced_at, replaced_by)
         SELECT id, title, summary, keywords, ?2, ?3 FROM sessions
          WHERE id = ?1 AND summary IS NOT NULL AND summary <> ''",
        params![id, Utc::now().to_rfc3339(), by],
    )?;
    Ok(())
}

impl Memory {
    /// Starts a new session and makes it the one messages are written to.
    pub async fn open_session(&self, interface: &str, title: Option<&str>) -> JumabekResult<i64> {
        let conn = self.conn.lock().await;
        conn.execute(
            "INSERT INTO sessions (started_at, interface, title) VALUES (?1, ?2, ?3)",
            params![Utc::now().to_rfc3339(), interface, title],
        )?;
        let id = conn.last_insert_rowid();
        self.session_id.store(id, Ordering::SeqCst);
        Ok(id)
    }

    /// Makes an old session the live one again.
    pub async fn reopen_session(&self, id: i64) -> JumabekResult<()> {
        let conn = self.conn.lock().await;
        conn.execute(
            "UPDATE sessions SET ended_at = NULL WHERE id = ?1",
            params![id],
        )?;
        self.session_id.store(id, Ordering::SeqCst);
        Ok(())
    }

    pub async fn session(&self, id: i64) -> JumabekResult<Option<SessionRow>> {
        let conn = self.conn.lock().await;
        Ok(conn
            .query_row(
                &format!("SELECT {SESSION_COLUMNS} FROM sessions WHERE id = ?1"),
                params![id],
                row_to_session,
            )
            .optional()?)
    }

    /// Newest first, the live one included; a session nobody titled is named by
    /// the first thing said in it. Sessions with nothing in them are left out.
    pub async fn sessions(&self, limit: u32) -> JumabekResult<Vec<SessionRow>> {
        let conn = self.conn.lock().await;
        let mut stmt = conn.prepare(&format!(
            "SELECT {SESSION_COLUMNS} FROM sessions s
              WHERE (summary IS NOT NULL AND summary <> '')
                 OR EXISTS (SELECT 1 FROM messages m WHERE m.session_id = s.id AND m.role = 'user')
              ORDER BY id DESC
              LIMIT ?1"
        ))?;
        let mut rows = stmt
            .query_map(params![limit], row_to_session)?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);

        for row in &mut rows {
            if row.title.trim().is_empty() {
                row.title = first_user_words(&conn, row.id).unwrap_or_default();
            }
        }

        Ok(rows)
    }

    /// The last few topics other than this one, one line each.
    pub async fn recent_topics(&self, limit: u32) -> JumabekResult<Vec<TopicLine>> {
        if limit == 0 {
            return Ok(Vec::new());
        }

        let current = self.session_id();
        let found = self.sessions(limit + 1).await?;

        Ok(found
            .into_iter()
            .filter(|row| row.id != current)
            .take(limit as usize)
            .map(|row| TopicLine {
                id: row.id,
                title: row.title,
                line: excerpt(&row.summary, 140),
            })
            .collect())
    }

    /// Writes down what a finished topic was about, and ends the session.
    pub async fn finish_session(
        &self,
        id: i64,
        title: &str,
        summary: &str,
        keywords: &str,
    ) -> JumabekResult<()> {
        let conn = self.conn.lock().await;
        keep_version(&conn, id, "summariser")?;
        conn.execute(
            "UPDATE sessions
                SET title = ?2, summary = ?3, keywords = ?4,
                    ended_at = ?5
              WHERE id = ?1",
            params![id, title, summary, keywords, Utc::now().to_rfc3339()],
        )?;
        index_session(&conn, id)
    }

    /// Replaces the title and/or the summary of a session. `false` when there is
    /// no such session. What was there goes to the version table first.
    pub async fn edit_session_summary(
        &self,
        id: i64,
        title: Option<&str>,
        summary: Option<&str>,
        by: &str,
    ) -> JumabekResult<bool> {
        let conn = self.conn.lock().await;

        let exists: bool = conn
            .query_row("SELECT 1 FROM sessions WHERE id = ?1", params![id], |_| {
                Ok(true)
            })
            .optional()?
            .unwrap_or(false);
        if !exists {
            return Ok(false);
        }

        keep_version(&conn, id, by)?;

        if let Some(title) = title {
            conn.execute(
                "UPDATE sessions SET title = ?2 WHERE id = ?1",
                params![id, title],
            )?;
        }
        if let Some(summary) = summary {
            conn.execute(
                "UPDATE sessions SET summary = ?2 WHERE id = ?1",
                params![id, summary],
            )?;
        }

        index_session(&conn, id)?;
        Ok(true)
    }

    /// Oldest first.
    pub async fn summary_versions(&self, id: i64) -> JumabekResult<Vec<SummaryVersion>> {
        let conn = self.conn.lock().await;
        let mut stmt = conn.prepare(
            "SELECT title, summary, keywords, replaced_by
               FROM session_summary_versions
              WHERE session_id = ?1
              ORDER BY id",
        )?;
        let rows = stmt
            .query_map(params![id], |row| {
                Ok(SummaryVersion {
                    title: row.get::<_, Option<String>>(0)?.unwrap_or_default(),
                    summary: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    keywords: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    replaced_by: row.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Full-text search over titles, summaries and keywords.
    pub async fn search_sessions(
        &self,
        raw_query: &str,
        limit: u32,
    ) -> JumabekResult<Vec<SessionHit>> {
        let Some(match_query) = query::build_match_query(raw_query) else {
            return Ok(Vec::new());
        };

        let conn = self.conn.lock().await;
        let mut stmt = conn.prepare(
            "SELECT s.id, s.title, s.summary, s.started_at
               FROM sessions_fts f
               JOIN sessions s ON s.id = f.rowid
              WHERE sessions_fts MATCH ?1
              ORDER BY bm25(sessions_fts)
              LIMIT ?2",
        )?;

        let rows = stmt
            .query_map(params![match_query, limit], |row| {
                Ok(SessionHit {
                    id: row.get(0)?,
                    title: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    excerpt: excerpt(&row.get::<_, Option<String>>(2)?.unwrap_or_default(), 240),
                    started_at: row.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        Ok(rows)
    }

    pub async fn running_summary(
        &self,
        scope: &str,
        key: &str,
    ) -> JumabekResult<Option<RunningSummary>> {
        let conn = self.conn.lock().await;
        Ok(conn
            .query_row(
                "SELECT summary, upto_id FROM running_summaries WHERE scope = ?1 AND key = ?2",
                params![scope, key],
                |row| {
                    Ok(RunningSummary {
                        text: row.get(0)?,
                        upto_id: row.get(1)?,
                    })
                },
            )
            .optional()?)
    }

    pub async fn set_running_summary(
        &self,
        scope: &str,
        key: &str,
        text: &str,
        upto_id: i64,
    ) -> JumabekResult<()> {
        let conn = self.conn.lock().await;
        conn.execute(
            "INSERT INTO running_summaries (scope, key, summary, upto_id, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(scope, key) DO UPDATE
                SET summary = excluded.summary,
                    upto_id = excluded.upto_id,
                    updated_at = excluded.updated_at",
            params![scope, key, text, upto_id, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    /// Before the rows that say who an agent was are forgotten (`cutoff` is what
    /// they are forgotten by): mark that agent's messages as not the root's, and
    /// let go of the running summaries of work that is over — an agent's, or an
    /// inbox thread that has been quiet since. A session's summary is never let go.
    pub async fn retire_old_agents(&self, cutoff: &str) -> JumabekResult<usize> {
        let conn = self.conn.lock().await;

        let marked = conn.execute(
            "UPDATE messages SET hidden = 1
              WHERE hidden = 0
                AND task_id IN (SELECT task_id FROM agents
                                 WHERE kind <> 'main' AND ended_at IS NOT NULL AND ended_at < ?1)",
            params![cutoff],
        )?;

        let tasks = conn.execute(
            "DELETE FROM running_summaries
              WHERE scope = 'task'
                AND (key IN (SELECT task_id FROM agents
                              WHERE ended_at IS NOT NULL AND ended_at < ?1)
                     OR (key NOT IN (SELECT task_id FROM agents) AND updated_at < ?1))",
            params![cutoff],
        )?;

        let threads = conn.execute(
            "DELETE FROM running_summaries
              WHERE scope = 'thread' AND updated_at < ?1
                AND NOT EXISTS (SELECT 1 FROM messages m
                                 WHERE m.parent_task_id = running_summaries.key
                                   AND m.created_at >= ?1)",
            params![cutoff],
        )?;

        Ok(marked + tasks + threads)
    }

    /// What the root agent itself said and heard in one session, as it would
    /// read it back: nothing an agent working on its own wrote.
    pub async fn root_messages_of(&self, session: i64) -> JumabekResult<Vec<StoredMessage>> {
        let conn = self.conn.lock().await;
        let mut stmt = conn.prepare(
            "SELECT id, task_id, role, content, raw_json
               FROM messages
              WHERE session_id = ?1
                AND hidden = 0
                AND (task_id IS NULL
                     OR task_id NOT IN (SELECT task_id FROM agents WHERE kind <> 'main'))
              ORDER BY id",
        )?;

        let rows = stmt
            .query_map(params![session], |row| {
                Ok(StoredMessage {
                    id: row.get(0)?,
                    task_id: row.get(1)?,
                    role: row.get(2)?,
                    content: row.get(3)?,
                    raw_json: row.get(4)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        Ok(rows)
    }
}
