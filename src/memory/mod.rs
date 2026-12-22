pub mod attached;
pub mod chat;
pub mod facts;
pub mod query;
pub mod retrieval;
pub mod schema;
pub mod sessions;

use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering};

use chrono::Utc;
use rusqlite::{Connection, params};
use tokio::sync::Mutex;

use crate::core::usage::{Composition, Usage};
use crate::embedding::{Embedder, Kind, to_blob};
use crate::error::{JumabekError, JumabekResult};

const EMBED_BATCH: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
    Skill,
    System,
}

impl Role {
    pub fn as_str(&self) -> &'static str {
        match self {
            Role::User => "user",
            Role::Assistant => "assistant",
            Role::Skill => "skill",
            Role::System => "system",
        }
    }
}

#[derive(Debug, Clone)]
pub struct NewMessage {
    pub role: Role,
    pub content: String,
    pub task_id: Option<String>,
    pub parent_task_id: Option<String>,
    pub raw_json: Option<String>,
    pub level: Option<String>,
    pub level_change: Option<String>,
    pub kind: Option<chat::Kind>,
    pub label: Option<String>,
}

impl NewMessage {
    pub fn new(role: Role, content: impl Into<String>) -> Self {
        NewMessage {
            role,
            content: content.into(),
            task_id: None,
            parent_task_id: None,
            raw_json: None,
            level: None,
            level_change: None,
            kind: None,
            label: None,
        }
    }

    pub fn shown_as(mut self, kind: Option<chat::Kind>) -> Self {
        self.kind = kind;
        self
    }

    pub fn call(mut self, label: impl Into<String>) -> Self {
        self.kind = Some(chat::Kind::Call);
        self.label = Some(label.into());
        self
    }

    pub fn task(mut self, task_id: impl Into<String>) -> Self {
        self.task_id = Some(task_id.into());
        self
    }

    pub fn parent(mut self, parent_task_id: Option<String>) -> Self {
        self.parent_task_id = parent_task_id;
        self
    }

    pub fn raw(mut self, raw_json: impl Into<String>) -> Self {
        self.raw_json = Some(raw_json.into());
        self
    }

    pub fn level(mut self, level: Option<impl Into<String>>) -> Self {
        self.level = level.map(Into::into);
        self
    }
}

#[derive(Debug, Clone)]
pub struct StoredMessage {
    pub id: i64,
    pub task_id: Option<String>,
    pub role: String,
    pub content: String,
    pub raw_json: Option<String>,
}

impl StoredMessage {
    pub fn llm_content(&self) -> &str {
        self.raw_json.as_deref().unwrap_or(&self.content)
    }
}

#[derive(Debug, Clone)]
pub struct MemoryHit {
    pub session_id: i64,
    pub created_at: String,
    pub role: String,
    pub content: String,
}

#[derive(Debug, Clone)]
pub struct Spending {
    pub model: String,
    pub protocol: String,
    pub turns: u32,
    pub counted_in: u32,
    pub counted_out: u32,
    pub cache_read: u32,
    pub cache_write: u32,
    pub turns_that_reported_caching: u32,
    pub guessed_in: u32,
    pub estimated_turns: u32,
}

pub struct TurnUsage<'a> {
    pub agent_id: &'a str,
    pub task_id: &'a str,
    pub role: &'a str,
    pub model: &'a str,
    pub protocol: &'a str,
    pub reported: Option<&'a Usage>,
    pub estimated_in: u32,
    pub estimated_out: u32,
    pub composition: Composition,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RoleUsage {
    pub role: String,
    pub turns: u32,
    pub input: u32,
    pub output: u32,
    pub cache_read: u32,
    pub cache_input: u32,
    pub estimated_turns: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentUsage {
    pub agent_id: String,
    pub role: String,
    pub turns: u32,
    pub input: u32,
    pub output: u32,
    pub estimated_turns: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UsageReport {
    pub turns: u32,
    pub input: u32,
    pub output: u32,
    pub cache_read: u32,
    pub cache_input: u32,
    pub estimated_turns: u32,
    pub roles: Vec<RoleUsage>,
    pub last: Option<Composition>,
    pub average: Option<Composition>,
}

pub struct Memory {
    conn: Mutex<Connection>,
    session_id: AtomicI64,
    embedder: Option<std::sync::Arc<dyn Embedder>>,
}

impl Memory {
    pub async fn open(path: &Path, interface: &str) -> JumabekResult<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let conn = Connection::open(path)?;
        migrate(&conn)?;
        conn.execute_batch(schema::SCHEMA)?;
        conn.execute_batch(schema::SPEAKER_SCHEMA)?;

        let started_at = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO sessions (started_at, interface) VALUES (?1, ?2)",
            params![started_at, interface],
        )?;
        let session_id = conn.last_insert_rowid();

        Ok(Memory {
            conn: Mutex::new(conn),
            session_id: AtomicI64::new(session_id),
            embedder: None,
        })
    }

    pub async fn start_retrieval(&mut self) -> JumabekResult<Option<usize>> {
        let Ok(engine) = crate::embedding::engine::E5Engine::open() else {
            return Ok(None);
        };
        self.use_embedder(std::sync::Arc::new(engine))
            .await
            .map(Some)
    }

    pub fn embedder(&self) -> Option<std::sync::Arc<dyn Embedder>> {
        self.embedder.clone()
    }

    pub async fn use_embedder(
        &mut self,
        embedder: std::sync::Arc<dyn Embedder>,
    ) -> JumabekResult<usize> {
        self.embedder = Some(std::sync::Arc::clone(&embedder));
        self.catch_up(&embedder).await
    }

    async fn catch_up(&self, embedder: &std::sync::Arc<dyn Embedder>) -> JumabekResult<usize> {
        let model_tag = embedder.model_tag();
        let mut done = 0;

        loop {
            let waiting = {
                let conn = self.conn.lock().await;
                facts::awaiting_vectors(&conn, &model_tag, EMBED_BATCH)?
            };

            if waiting.is_empty() {
                return Ok(done);
            }

            let texts: Vec<String> = waiting.iter().map(|(_, text)| text.clone()).collect();
            let vectors = crate::embedding::embed(embedder, texts, Kind::Passage).await?;

            if vectors.len() != waiting.len() {
                return Err(JumabekError::InternalError(format!(
                    "asked for {} vectors and got {}",
                    waiting.len(),
                    vectors.len()
                )));
            }

            let conn = self.conn.lock().await;
            for ((id, text), vector) in waiting.iter().zip(vectors) {
                facts::set_vector(
                    &conn,
                    *id,
                    &to_blob(&vector),
                    &crate::embedding::text_tag(&model_tag, text),
                )?;
            }

            done += waiting.len();
        }
    }

    pub async fn facts_for(
        &self,
        about: &str,
        project: Option<&str>,
    ) -> JumabekResult<Vec<facts::Fact>> {
        let Some(embedder) = &self.embedder else {
            return self.known_facts().await;
        };

        if about.trim().is_empty() {
            return self.known_facts().await;
        }

        let mut query =
            crate::embedding::embed(embedder, vec![about.to_string()], Kind::Query).await?;
        let Some(query) = query.pop() else {
            return self.known_facts().await;
        };

        let candidates = {
            let conn = self.conn.lock().await;
            facts::with_vectors(&conn, facts::LOCAL, &embedder.model_tag())?
        };

        Ok(retrieval::choose(
            candidates,
            &query,
            project,
            retrieval::KEPT,
        ))
    }

    pub fn session_id(&self) -> i64 {
        self.session_id.load(Ordering::SeqCst)
    }

    pub async fn log(&self, message: NewMessage) -> JumabekResult<i64> {
        let conn = self.conn.lock().await;
        conn.execute(
            "INSERT INTO messages
                 (session_id, task_id, parent_task_id, role, content, raw_json, level,
                  level_change, created_at, kind, label)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                self.session_id(),
                message.task_id,
                message.parent_task_id,
                message.role.as_str(),
                message.content,
                message.raw_json,
                message.level,
                message.level_change,
                Utc::now().to_rfc3339(),
                message.kind.map(chat::Kind::as_str),
                message.label,
            ],
        )?;

        let id = conn.last_insert_rowid();

        if matches!(message.role, Role::User | Role::Assistant) {
            let searchable = query::to_search_text(&message.content);
            if !searchable.is_empty() {
                conn.execute(
                    "INSERT INTO messages_fts(rowid, content) VALUES (?1, ?2)",
                    params![id, searchable],
                )?;
            }
        }

        Ok(id)
    }

    pub async fn thread(&self, key: &str, limit: u32) -> JumabekResult<Vec<StoredMessage>> {
        let conn = self.conn.lock().await;
        let mut stmt = conn.prepare(
            "SELECT id, task_id, role, content, raw_json
               FROM messages
              WHERE parent_task_id = ?1
              ORDER BY id DESC
              LIMIT ?2",
        )?;

        let mut rows = stmt
            .query_map(params![key, limit], |row| {
                Ok(StoredMessage {
                    id: row.get(0)?,
                    task_id: row.get(1)?,
                    role: row.get(2)?,
                    content: row.get(3)?,
                    raw_json: row.get(4)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        rows.reverse();
        Ok(rows)
    }

    pub async fn session_without_agents(&self) -> JumabekResult<Vec<StoredMessage>> {
        self.root_messages_of(self.session_id()).await
    }

    pub async fn task_messages(&self, task_id: &str) -> JumabekResult<Vec<StoredMessage>> {
        let conn = self.conn.lock().await;
        let mut stmt = conn.prepare(
            "SELECT id, task_id, role, content, raw_json
               FROM messages
              WHERE task_id = ?1
              ORDER BY id",
        )?;

        let rows = stmt
            .query_map(params![task_id], |row| {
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

    pub async fn log_usage(&self, turn: &TurnUsage<'_>) -> JumabekResult<()> {
        let (input, output, cache_read, cache_write, reported) = match turn.reported {
            Some(usage) => (
                usage.billed_input(),
                usage.output,
                usage.cache_read,
                usage.cache_write,
                1,
            ),
            None => (turn.estimated_in, turn.estimated_out, None, None, 0),
        };

        let conn = self.conn.lock().await;
        conn.execute(
            "INSERT INTO token_usage (session_id, task_id, agent_id, role, model, protocol,
                                      counted_in, counted_out, cache_read, cache_write,
                                      guessed_in, reported, c_prompt, c_skills, c_context,
                                      c_other, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
            params![
                self.session_id(),
                turn.task_id,
                turn.agent_id,
                turn.role,
                turn.model,
                turn.protocol,
                input,
                output,
                cache_read,
                cache_write,
                turn.estimated_in,
                reported,
                turn.composition.prompt,
                turn.composition.skills,
                turn.composition.context,
                turn.composition.other,
                Utc::now().to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub async fn usage_report(&self, since: &str) -> JumabekResult<UsageReport> {
        let conn = self.conn.lock().await;

        let columns = "count(*), coalesce(sum(counted_in), 0), coalesce(sum(counted_out), 0),
                       coalesce(sum(coalesce(cache_read, 0)), 0),
                       coalesce(sum(CASE WHEN cache_read IS NOT NULL THEN counted_in ELSE 0 END), 0),
                       coalesce(sum(reported = 0), 0)";
        let read = |row: &rusqlite::Row<'_>, from: usize| -> rusqlite::Result<[u32; 6]> {
            let mut figures = [0u32; 6];
            for (at, figure) in figures.iter_mut().enumerate() {
                *figure = row.get::<_, i64>(from + at)? as u32;
            }
            Ok(figures)
        };

        let [
            turns,
            input,
            output,
            cache_read,
            cache_input,
            estimated_turns,
        ] = conn.query_row(
            &format!("SELECT {columns} FROM token_usage WHERE created_at >= ?1"),
            params![since],
            |row| read(row, 0),
        )?;

        let mut stmt = conn.prepare(&format!(
            "SELECT role, {columns} FROM token_usage WHERE created_at >= ?1
              GROUP BY role ORDER BY sum(counted_in) DESC, role"
        ))?;
        let roles = stmt
            .query_map(params![since], |row| {
                let [
                    turns,
                    input,
                    output,
                    cache_read,
                    cache_input,
                    estimated_turns,
                ] = read(row, 1)?;
                Ok(RoleUsage {
                    role: row.get(0)?,
                    turns,
                    input,
                    output,
                    cache_read,
                    cache_input,
                    estimated_turns,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);

        let composition = |row: &rusqlite::Row<'_>| -> rusqlite::Result<Composition> {
            Ok(Composition {
                prompt: row.get::<_, f64>(0)? as u32,
                skills: row.get::<_, f64>(1)? as u32,
                context: row.get::<_, f64>(2)? as u32,
                other: row.get::<_, f64>(3)? as u32,
            })
        };
        let measured = "c_prompt + c_skills + c_context + c_other > 0";

        let last = conn
            .query_row(
                &format!(
                    "SELECT c_prompt, c_skills, c_context, c_other FROM token_usage
                      WHERE created_at >= ?1 AND {measured} ORDER BY id DESC LIMIT 1"
                ),
                params![since],
                composition,
            )
            .ok();
        let average = conn
            .query_row(
                &format!(
                    "SELECT avg(c_prompt), avg(c_skills), avg(c_context), avg(c_other)
                       FROM token_usage WHERE created_at >= ?1 AND {measured}"
                ),
                params![since],
                composition,
            )
            .ok();

        Ok(UsageReport {
            turns,
            input,
            output,
            cache_read,
            cache_input,
            estimated_turns,
            roles,
            last,
            average,
        })
    }

    pub async fn agent_spending(&self, limit: u32) -> JumabekResult<Vec<AgentUsage>> {
        let conn = self.conn.lock().await;
        let mut stmt = conn.prepare(
            "SELECT agent_id, role, count(*), sum(counted_in), sum(counted_out), sum(reported = 0)
               FROM token_usage
              WHERE agent_id != ''
              GROUP BY agent_id, role
              ORDER BY sum(counted_in) DESC
              LIMIT ?1",
        )?;

        let rows = stmt
            .query_map(params![limit], |row| {
                Ok(AgentUsage {
                    agent_id: row.get(0)?,
                    role: row.get(1)?,
                    turns: row.get::<_, i64>(2)? as u32,
                    input: row.get::<_, i64>(3)? as u32,
                    output: row.get::<_, i64>(4)? as u32,
                    estimated_turns: row.get::<_, i64>(5)? as u32,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        Ok(rows)
    }

    pub async fn spending(&self) -> JumabekResult<Vec<Spending>> {
        let conn = self.conn.lock().await;
        let mut stmt = conn.prepare(
            "SELECT model, protocol, count(*),
                    sum(CASE WHEN reported = 1 THEN counted_in ELSE 0 END),
                    sum(CASE WHEN reported = 1 THEN counted_out ELSE 0 END),
                    sum(coalesce(cache_read, 0)), sum(coalesce(cache_write, 0)),
                    sum(cache_read IS NOT NULL), sum(guessed_in), sum(reported = 0)
               FROM token_usage
              GROUP BY model, protocol
              ORDER BY sum(counted_in) DESC",
        )?;

        let rows = stmt
            .query_map([], |row| {
                Ok(Spending {
                    model: row.get(0)?,
                    protocol: row.get(1)?,
                    turns: row.get::<_, i64>(2)? as u32,
                    counted_in: row.get::<_, i64>(3)? as u32,
                    counted_out: row.get::<_, i64>(4)? as u32,
                    cache_read: row.get::<_, i64>(5)? as u32,
                    cache_write: row.get::<_, i64>(6)? as u32,
                    turns_that_reported_caching: row.get::<_, i64>(7)? as u32,
                    guessed_in: row.get::<_, i64>(8)? as u32,
                    estimated_turns: row.get::<_, i64>(9)? as u32,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        Ok(rows)
    }

    pub async fn remember(&self, fact: &facts::Fact, also: bool) -> JumabekResult<facts::Written> {
        let conn = self.conn.lock().await;
        facts::remember(&conn, fact, also)
    }

    pub async fn forget(&self, subject: &str, key: Option<&str>) -> JumabekResult<usize> {
        let conn = self.conn.lock().await;
        facts::forget(&conn, subject, key)
    }

    pub async fn known_facts(&self) -> JumabekResult<Vec<facts::Fact>> {
        let conn = self.conn.lock().await;
        facts::all(&conn)
    }

    pub async fn search(&self, raw_query: &str, limit: u32) -> JumabekResult<Vec<MemoryHit>> {
        let Some(match_query) = query::build_match_query(raw_query) else {
            return Ok(Vec::new());
        };

        let conn = self.conn.lock().await;
        let mut stmt = conn.prepare(
            "SELECT m.session_id, m.created_at, m.role, m.content
               FROM messages_fts f
               JOIN messages m ON m.id = f.rowid
              WHERE messages_fts MATCH ?1
                AND m.session_id != ?2
              ORDER BY bm25(messages_fts)
              LIMIT ?3",
        )?;

        let rows = stmt
            .query_map(params![match_query, self.session_id(), limit], |row| {
                Ok(MemoryHit {
                    session_id: row.get(0)?,
                    created_at: row.get(1)?,
                    role: row.get(2)?,
                    content: row.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        Ok(rows)
    }

    pub async fn close(&self) -> JumabekResult<()> {
        let conn = self.conn.lock().await;
        conn.execute(
            "UPDATE sessions SET ended_at = ?1 WHERE id = ?2",
            params![Utc::now().to_rfc3339(), self.session_id()],
        )?;
        Ok(())
    }
}

fn migrate(conn: &Connection) -> JumabekResult<()> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;

    if version < schema::SCHEMA_VERSION {
        conn.execute_batch(schema::DROP_LEGACY_INDEX)?;
        rebuild_facts(conn)?;
        conn.execute_batch(schema::SCHEMA)?;
        conn.execute_batch(schema::KB_SCHEMA)?;
        conn.execute_batch(schema::SPEAKER_SCHEMA)?;
        add_missing_columns(conn)?;
        reindex(conn)?;
        sessions::reindex(conn)?;
        let trimmed = trim_stored_json(conn)?;
        if trimmed > 0 {
            eprintln!(
                "[memory] cleaned {} stored answer(s) that carried prose around the JSON",
                trimmed
            );
        }
        conn.execute_batch(&format!("PRAGMA user_version = {}", schema::SCHEMA_VERSION))?;
    }

    Ok(())
}

fn rebuild_facts(conn: &Connection) -> JumabekResult<()> {
    let mut stmt = conn.prepare("PRAGMA table_info(facts)")?;
    let existing: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<Vec<_>, _>>()?;

    if existing.is_empty() || existing.iter().any(|name| name == "owner") {
        return Ok(());
    }

    let before: i64 = conn.query_row("SELECT count(*) FROM facts", [], |row| row.get(0))?;
    drop(stmt);

    conn.execute_batch(schema::REBUILD_FACTS)?;

    let after: i64 = conn.query_row("SELECT count(*) FROM facts", [], |row| row.get(0))?;
    if after < before {
        eprintln!(
            "[memory] warning: {} fact(s) went missing while widening the table",
            before - after
        );
    } else if before > 0 {
        eprintln!("[memory] {} fact(s) carried over to the wider table", after);
    }

    Ok(())
}

fn add_missing_columns(conn: &Connection) -> JumabekResult<()> {
    let mut stmt = conn.prepare("PRAGMA table_info(messages)")?;
    let existing: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<Vec<_>, _>>()?;

    for column in ["level", "level_change"] {
        if !existing.iter().any(|name| name == column) {
            conn.execute_batch(&format!("ALTER TABLE messages ADD COLUMN {} TEXT", column))?;
        }
    }

    if !existing.iter().any(|name| name == "hidden") {
        conn.execute_batch(
            "ALTER TABLE messages ADD COLUMN hidden INTEGER NOT NULL DEFAULT 0;
             UPDATE messages SET hidden = 1 WHERE parent_task_id IS NOT NULL;",
        )?;
    }

    if !existing.iter().any(|name| name == "kind") {
        conn.execute_batch(
            "ALTER TABLE messages ADD COLUMN kind TEXT;
             ALTER TABLE messages ADD COLUMN label TEXT;
             UPDATE messages SET kind = 'said'
              WHERE role = 'user' AND hidden = 0 AND parent_task_id IS NULL
                AND raw_json LIKE '%\"system_response\":null%'
                AND raw_json NOT LIKE '%\"unattended\":true%';
             UPDATE messages SET kind = 'reply'
              WHERE role = 'assistant' AND hidden = 0 AND parent_task_id IS NULL
                AND trim(content) <> ''
                AND task_id IN (SELECT task_id FROM messages WHERE kind = 'said');",
        )?;
    }
    conn.execute_batch(chat::INDEX)?;

    let mut stmt = conn.prepare("PRAGMA table_info(sessions)")?;
    let have: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<Vec<_>, _>>()?;
    drop(stmt);
    if !have.is_empty() {
        for column in ["title", "summary", "keywords"] {
            if !have.iter().any(|name| name == column) {
                conn.execute_batch(&format!("ALTER TABLE sessions ADD COLUMN {} TEXT", column))?;
            }
        }
    }

    let mut stmt = conn.prepare("PRAGMA table_info(token_usage)")?;
    let have: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<Vec<_>, _>>()?;
    drop(stmt);
    if !have.is_empty() {
        for (column, definition) in [
            ("agent_id", "TEXT NOT NULL DEFAULT ''"),
            ("role", "TEXT NOT NULL DEFAULT ''"),
            ("reported", "INTEGER NOT NULL DEFAULT 1"),
            ("c_prompt", "INTEGER NOT NULL DEFAULT 0"),
            ("c_skills", "INTEGER NOT NULL DEFAULT 0"),
            ("c_context", "INTEGER NOT NULL DEFAULT 0"),
            ("c_other", "INTEGER NOT NULL DEFAULT 0"),
        ] {
            if !have.iter().any(|name| name == column) {
                conn.execute_batch(&format!(
                    "ALTER TABLE token_usage ADD COLUMN {} {}",
                    column, definition
                ))?;
            }
        }
    }

    let mut stmt = conn.prepare("PRAGMA table_info(facts)")?;
    let have: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<Vec<_>, _>>()?;
    drop(stmt);
    if !have.is_empty() && !have.iter().any(|name| name == "vector_tag") {
        conn.execute_batch("ALTER TABLE facts ADD COLUMN vector_tag TEXT")?;
    }

    for (table, column) in [("board", "owner"), ("agent_groups", "creator")] {
        let mut stmt = conn.prepare(&format!("PRAGMA table_info({})", table))?;
        let have: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        if !have.is_empty() && !have.iter().any(|name| name == column) {
            conn.execute_batch(&format!(
                "ALTER TABLE {} ADD COLUMN {} TEXT NOT NULL DEFAULT ''",
                table, column
            ))?;
        }
    }

    Ok(())
}

fn trim_stored_json(conn: &Connection) -> JumabekResult<usize> {
    let rows: Vec<(i64, String)> = {
        let mut stmt =
            conn.prepare("SELECT id, raw_json FROM messages WHERE raw_json IS NOT NULL")?;
        let found = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        found.collect::<Result<Vec<_>, _>>()?
    };

    let mut changed = 0;

    for (id, stored) in rows {
        let payload = crate::core::json_repair::extract_json_payload(&stored);

        if payload == stored || serde_json::from_str::<serde_json::Value>(&payload).is_err() {
            continue;
        }

        conn.execute(
            "UPDATE messages SET raw_json = ?1 WHERE id = ?2",
            params![payload, id],
        )?;
        changed += 1;
    }

    Ok(changed)
}

fn reindex(conn: &Connection) -> JumabekResult<usize> {
    let mut stmt = conn.prepare(
        "SELECT id, content FROM messages WHERE role IN ('user', 'assistant') ORDER BY id",
    )?;

    let rows: Vec<(i64, String)> = stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;

    let mut indexed = 0;
    for (id, content) in rows {
        let searchable = query::to_search_text(&content);
        if searchable.is_empty() {
            continue;
        }
        conn.execute(
            "INSERT INTO messages_fts(rowid, content) VALUES (?1, ?2)",
            params![id, searchable],
        )?;
        indexed += 1;
    }

    Ok(indexed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seeded(rows: &[&str]) -> Connection {
        let conn = Connection::open_in_memory().expect("in-memory db");
        conn.execute_batch(schema::SCHEMA).expect("schema");
        conn.execute(
            "INSERT INTO sessions (started_at, interface) VALUES ('now', 'cli')",
            [],
        )
        .expect("session");

        for raw in rows {
            conn.execute(
                "INSERT INTO messages (session_id, role, content, raw_json, created_at)
                 VALUES (1, 'assistant', 'content', ?1, 'now')",
                params![raw],
            )
            .expect("row");
        }

        conn
    }

    fn stored(conn: &Connection) -> Vec<Option<String>> {
        let mut stmt = conn
            .prepare("SELECT raw_json FROM messages ORDER BY id")
            .unwrap();
        let rows = stmt.query_map([], |row| row.get(0)).unwrap();
        rows.collect::<Result<Vec<_>, _>>().unwrap()
    }

    const ANSWER: &str = r#"{"message":"ok","is_done":false,"actions":[]}"#;

    #[test]
    fn prose_in_front_of_a_stored_answer_is_cut_away() {
        let conn = seeded(&[&format!("Отвечаю с новым шагом.\n\n{}", ANSWER)]);

        assert_eq!(trim_stored_json(&conn).unwrap(), 1);
        assert_eq!(stored(&conn)[0].as_deref(), Some(ANSWER));
    }

    #[test]
    fn an_answer_that_was_already_clean_is_not_rewritten() {
        let conn = seeded(&[ANSWER]);

        assert_eq!(
            trim_stored_json(&conn).unwrap(),
            0,
            "a clean row was rewritten for no reason"
        );
        assert_eq!(stored(&conn)[0].as_deref(), Some(ANSWER));
    }

    #[test]
    fn a_row_with_no_json_in_it_is_left_alone() {
        let conn = seeded(&["the model wrote only prose this time"]);

        assert_eq!(trim_stored_json(&conn).unwrap(), 0);
        assert_eq!(
            stored(&conn)[0].as_deref(),
            Some("the model wrote only prose this time"),
            "a row that could not be improved was damaged instead"
        );
    }

    #[test]
    fn a_fence_and_a_thought_are_both_removed() {
        let conn = seeded(&[
            &format!("<think>planning</think>\n```json\n{}\n```", ANSWER),
            &format!("Sure! Here you go:\n{}\nHope that helps.", ANSWER),
        ]);

        assert_eq!(trim_stored_json(&conn).unwrap(), 2);
        for row in stored(&conn) {
            let text = row.expect("row kept");
            serde_json::from_str::<serde_json::Value>(&text).expect("not JSON");
            assert!(text.starts_with('{'), "got: {text}");
        }
    }

    #[test]
    fn cleaning_the_same_database_twice_changes_nothing_the_second_time() {
        let conn = seeded(&[&format!("preamble\n{}", ANSWER)]);

        assert_eq!(trim_stored_json(&conn).unwrap(), 1);
        assert_eq!(trim_stored_json(&conn).unwrap(), 0);
    }

    #[test]
    fn a_database_without_the_level_column_gets_one() {
        let conn = Connection::open_in_memory().expect("in-memory db");
        conn.execute_batch(
            "CREATE TABLE messages (
                 id             INTEGER PRIMARY KEY AUTOINCREMENT,
                 session_id     INTEGER NOT NULL,
                 task_id        TEXT,
                 parent_task_id TEXT,
                 role           TEXT NOT NULL,
                 content        TEXT NOT NULL,
                 raw_json       TEXT,
                 created_at     TEXT NOT NULL
             )",
        )
        .expect("old table");

        add_missing_columns(&conn).expect("migration");

        let mut stmt = conn.prepare("PRAGMA table_info(messages)").unwrap();
        let names: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();

        assert!(names.iter().any(|n| n == "level"), "{names:?}");
        assert!(names.iter().any(|n| n == "level_change"), "{names:?}");
    }

    #[test]
    fn adding_the_column_twice_is_not_an_error() {
        let conn = seeded(&[]);
        add_missing_columns(&conn).expect("first");
        add_missing_columns(&conn).expect("second");
    }

    #[test]
    fn the_migration_runs_the_cleanup_on_an_old_database() {
        let conn = seeded(&[&format!("Отвечаю с новым шагом.\n\n{}", ANSWER)]);
        conn.execute_batch("PRAGMA user_version = 2").unwrap();

        migrate(&conn).unwrap();

        assert_eq!(stored(&conn)[0].as_deref(), Some(ANSWER));
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, schema::SCHEMA_VERSION);
    }

    #[test]
    fn a_database_from_before_the_usage_table_gets_it_on_migration() {
        let conn = seeded(&[]);
        conn.execute_batch("DROP TABLE IF EXISTS kb_usage; PRAGMA user_version = 15;")
            .unwrap();

        migrate(&conn).unwrap();

        assert!(table_exists(&conn, "kb_usage"));
    }

    fn table_exists(conn: &Connection, name: &str) -> bool {
        conn.query_row(
            "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
            params![name],
            |row| row.get::<_, i64>(0),
        )
        .unwrap()
            > 0
    }

    #[test]
    fn a_version_eight_database_gains_the_agent_tables_and_keeps_what_it_had() {
        let conn = seeded(&[ANSWER]);
        conn.execute_batch(
            "DROP TABLE agents; DROP TABLE agent_mail; DROP TABLE agent_events;
             DROP TABLE agent_notes; PRAGMA user_version = 8;",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO jobs (name, task, schedule, grant_json, state, created_at)
             VALUES ('digest', 'summarise', 'every 1h', '{}', 'active', 'now')",
            [],
        )
        .unwrap();

        migrate(&conn).unwrap();

        for table in ["agents", "agent_mail", "agent_events", "agent_notes"] {
            assert!(table_exists(&conn, table), "{table} was not created");
        }
        assert_eq!(stored(&conn)[0].as_deref(), Some(ANSWER));
        let jobs: i64 = conn
            .query_row("SELECT count(*) FROM jobs", [], |row| row.get(0))
            .unwrap();
        assert_eq!(jobs, 1, "the migration lost a job");
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, schema::SCHEMA_VERSION);
    }

    #[test]
    fn a_version_nine_database_gains_the_question_table_and_keeps_what_it_had() {
        let conn = seeded(&[ANSWER]);
        conn.execute_batch(
            "DROP TABLE agent_questions; DROP TABLE board_cursors;
             ALTER TABLE board DROP COLUMN owner;
             ALTER TABLE agent_groups DROP COLUMN creator;
             PRAGMA user_version = 9;",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO agent_groups (id, goal, budget, state, created_at)
             VALUES ('g', 'goal', 0, 'open', 'now')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO board (group_id, author, addressee, kind, body, state, created_at)
             VALUES ('g', 'a', 'everyone', 'task', 'read the logs', 'open', 'now')",
            [],
        )
        .unwrap();

        migrate(&conn).unwrap();

        assert!(table_exists(&conn, "agent_questions"));
        assert!(table_exists(&conn, "board_cursors"));
        let (body, owner): (String, String) = conn
            .query_row("SELECT body, owner FROM board", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .unwrap();
        assert_eq!(body, "read the logs", "the migration lost a board entry");
        assert_eq!(owner, "");
        let creator: String = conn
            .query_row("SELECT creator FROM agent_groups", [], |row| row.get(0))
            .unwrap();
        assert_eq!(creator, "");
        assert_eq!(stored(&conn)[0].as_deref(), Some(ANSWER));
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, schema::SCHEMA_VERSION);
    }

    #[test]
    fn a_version_ten_database_gains_session_summaries_and_keeps_what_it_had() {
        let conn = seeded(&[ANSWER]);
        conn.execute_batch(
            "DROP TABLE session_summary_versions; DROP TABLE running_summaries;
             DROP TABLE sessions_fts;
             ALTER TABLE sessions DROP COLUMN title;
             ALTER TABLE sessions DROP COLUMN summary;
             ALTER TABLE sessions DROP COLUMN keywords;
             PRAGMA user_version = 10;",
        )
        .unwrap();

        migrate(&conn).unwrap();

        for table in [
            "session_summary_versions",
            "running_summaries",
            "sessions_fts",
        ] {
            assert!(table_exists(&conn, table), "{table} was not created");
        }
        let (title, summary): (Option<String>, Option<String>) = conn
            .query_row(
                "SELECT title, summary FROM sessions WHERE id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("the summary columns were not added");
        assert_eq!((title, summary), (None, None));
        assert_eq!(stored(&conn)[0].as_deref(), Some(ANSWER));
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, schema::SCHEMA_VERSION);
    }

    #[test]
    fn a_version_eleven_database_marks_the_messages_of_other_agents_as_hidden() {
        let conn = seeded(&[ANSWER]);
        conn.execute(
            "INSERT INTO messages (session_id, task_id, parent_task_id, role, content, created_at)
             VALUES (1, 'child', 'parent', 'user', 'from an agent', 'now')",
            [],
        )
        .unwrap();
        conn.execute_batch("ALTER TABLE messages DROP COLUMN hidden; PRAGMA user_version = 11;")
            .unwrap();

        migrate(&conn).unwrap();

        let hidden: Vec<i64> = conn
            .prepare("SELECT hidden FROM messages ORDER BY id")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(hidden, vec![0, 1]);
    }

    #[test]
    fn a_version_seventeen_database_gains_the_chat_columns_and_keeps_its_old_replies_visible() {
        let conn = seeded(&[]);
        conn.execute(
            "INSERT INTO messages (session_id, task_id, role, content, raw_json, created_at)
             VALUES (1, 'typed', 'user', 'typed words', '{\"system_response\":null}', 'now'),
                    (1, 'typed', 'assistant', 'content', 'x', 'now'),
                    (1, 'typed', 'user', 'a tool result', '{\"system_response\":\"[x] y\"}', 'now'),
                    (1, 'job', 'user', 'a job', '{\"system_response\":null,\"unattended\":true}', 'now'),
                    (1, 'job', 'assistant', 'job answer', 'x', 'now')",
            [],
        )
        .unwrap();
        conn.execute_batch(
            "ALTER TABLE messages DROP COLUMN kind;
             ALTER TABLE messages DROP COLUMN label;
             PRAGMA user_version = 17;",
        )
        .unwrap();

        migrate(&conn).unwrap();

        let kinds: Vec<Option<String>> = conn
            .prepare("SELECT kind FROM messages ORDER BY id")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            kinds,
            vec![
                Some("said".to_string()),
                Some("reply".to_string()),
                None,
                None,
                None
            ]
        );
        assert!(
            conn.prepare("SELECT label FROM messages").is_ok(),
            "the label column is missing"
        );
    }

    async fn opened(name: &str) -> (Memory, std::path::PathBuf) {
        let path = std::env::temp_dir().join(format!(
            "jumabek-usage-{}-{}.db",
            name,
            uuid::Uuid::new_v4()
        ));
        (Memory::open(&path, "cli").await.expect("memory"), path)
    }

    fn turn<'a>(role: &'a str, reported: Option<&'a Usage>) -> TurnUsage<'a> {
        TurnUsage {
            agent_id: "agent-1",
            task_id: "task-1",
            role,
            model: "m",
            protocol: "openai",
            reported,
            estimated_in: 1_000,
            estimated_out: 40,
            composition: Composition {
                prompt: 600,
                skills: 100,
                context: 200,
                other: 100,
            },
        }
    }

    #[tokio::test]
    async fn cached_input_tokens_are_recorded_when_the_provider_reports_them() {
        let (memory, path) = opened("cached").await;
        let usage = crate::core::usage::parse(
            r#"{"usage":{"prompt_tokens":1024,"completion_tokens":8,
                         "prompt_tokens_details":{"cached_tokens":900}}}"#,
        )
        .unwrap();

        memory
            .log_usage(&turn("reader", Some(&usage)))
            .await
            .unwrap();
        let report = memory.usage_report("").await.unwrap();

        assert_eq!(report.cache_read, 900);
        assert_eq!(report.input, 1024);
        assert_eq!(
            report.cache_input, 1024,
            "the share cached needs what was sent"
        );
        assert_eq!(report.roles[0].cache_read, 900);
        assert_eq!(report.estimated_turns, 0);
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn a_turn_the_provider_did_not_count_is_kept_as_an_estimate_and_says_so() {
        let (memory, path) = opened("estimated").await;

        memory.log_usage(&turn("doer", None)).await.unwrap();
        let report = memory.usage_report("").await.unwrap();

        assert_eq!((report.turns, report.input, report.output), (1, 1_000, 40));
        assert_eq!(report.estimated_turns, 1);
        assert_eq!(report.roles[0].estimated_turns, 1);
        assert_eq!(
            report.cache_input, 0,
            "a guess was offered as a cache figure"
        );
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn the_report_splits_tokens_by_role_and_keeps_the_last_turns_composition() {
        let (memory, path) = opened("roles").await;
        let usage = Usage {
            input: 500,
            output: 20,
            cache_read: None,
            cache_write: None,
        };

        memory
            .log_usage(&turn("reader", Some(&usage)))
            .await
            .unwrap();
        memory.log_usage(&turn("doer", Some(&usage))).await.unwrap();
        memory.log_usage(&turn("doer", Some(&usage))).await.unwrap();
        let report = memory.usage_report("").await.unwrap();

        let doer = report.roles.iter().find(|r| r.role == "doer").unwrap();
        assert_eq!((doer.turns, doer.input, doer.output), (2, 1_000, 40));
        assert_eq!(report.roles.len(), 2);
        assert_eq!(report.last.unwrap().prompt, 600);
        assert_eq!(report.average.unwrap().context, 200);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_database_from_before_roles_were_tracked_keeps_its_rows_and_gains_the_columns() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE token_usage (
                 id INTEGER PRIMARY KEY AUTOINCREMENT, session_id INTEGER NOT NULL,
                 task_id TEXT, model TEXT NOT NULL, protocol TEXT NOT NULL,
                 counted_in INTEGER NOT NULL, counted_out INTEGER NOT NULL,
                 cache_read INTEGER, cache_write INTEGER, guessed_in INTEGER NOT NULL,
                 created_at TEXT NOT NULL);
             INSERT INTO token_usage (session_id, model, protocol, counted_in, counted_out,
                                      guessed_in, created_at)
                 VALUES (1, 'm', 'openai', 700, 30, 650, 'then');
             PRAGMA user_version = 12;",
        )
        .unwrap();

        migrate(&conn).unwrap();

        let (role, reported, counted): (String, i64, i64) = conn
            .query_row(
                "SELECT role, reported, counted_in FROM token_usage",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!((role.as_str(), reported, counted), ("", 1, 700));
    }

    struct Fake {
        tag: &'static str,
        calls: std::sync::atomic::AtomicUsize,
    }

    impl Fake {
        fn new(tag: &'static str) -> std::sync::Arc<Fake> {
            std::sync::Arc::new(Fake {
                tag,
                calls: std::sync::atomic::AtomicUsize::new(0),
            })
        }
    }

    impl Embedder for Fake {
        fn model_tag(&self) -> String {
            self.tag.to_string()
        }

        fn embed(&self, texts: &[String], _kind: Kind) -> JumabekResult<Vec<Vec<f32>>> {
            self.calls.fetch_add(texts.len(), Ordering::SeqCst);
            Ok(texts
                .iter()
                .map(|t| {
                    if t.contains("tea") {
                        vec![1.0, 0.0]
                    } else {
                        vec![0.0, 1.0]
                    }
                })
                .collect())
        }
    }

    #[tokio::test]
    async fn facts_without_a_vector_are_embedded_once_and_not_again() {
        let (mut memory, _) = opened("embed-once").await;
        memory
            .remember(&facts::Fact::new("me", "drink", "tea"), false)
            .await
            .unwrap();
        let fake = Fake::new("fake@1");

        assert_eq!(memory.use_embedder(fake.clone()).await.unwrap(), 1);
        assert_eq!(memory.use_embedder(fake.clone()).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn a_fact_whose_text_changed_is_embedded_again() {
        let (mut memory, _) = opened("embed-changed").await;
        memory
            .remember(&facts::Fact::new("me", "drink", "tea"), false)
            .await
            .unwrap();
        let fake = Fake::new("fake@1");
        memory.use_embedder(fake.clone()).await.unwrap();

        memory
            .conn
            .lock()
            .await
            .execute("UPDATE facts SET value = 'coffee'", [])
            .unwrap();

        assert_eq!(memory.use_embedder(fake.clone()).await.unwrap(), 1);
    }

    #[tokio::test]
    async fn a_new_model_version_embeds_every_fact_again() {
        let (mut memory, _) = opened("embed-model").await;
        for key in ["a", "b"] {
            memory
                .remember(&facts::Fact::new("me", key, "tea"), false)
                .await
                .unwrap();
        }
        memory.use_embedder(Fake::new("fake@1")).await.unwrap();

        assert_eq!(memory.use_embedder(Fake::new("fake@2")).await.unwrap(), 2);
    }

    #[tokio::test]
    async fn without_an_embedder_every_known_fact_is_returned() {
        let (memory, _) = opened("no-embedder").await;
        for key in ["a", "b", "c"] {
            memory
                .remember(&facts::Fact::new("me", key, "tea"), false)
                .await
                .unwrap();
        }

        assert_eq!(memory.facts_for("tea", None).await.unwrap().len(), 3);
    }

    #[tokio::test]
    async fn with_an_embedder_the_facts_that_match_the_question_survive_the_cut() {
        let (mut memory, _) = opened("by-meaning").await;
        for i in 0..25 {
            memory
                .remember(&facts::Fact::new(&format!("tea{i}"), "likes", "tea"), false)
                .await
                .unwrap();
        }
        for i in 0..20 {
            memory
                .remember(
                    &facts::Fact::new(&format!("chess{i}"), "plays", "chess"),
                    false,
                )
                .await
                .unwrap();
        }
        memory.use_embedder(Fake::new("fake@1")).await.unwrap();

        let chosen = memory.facts_for("some tea please", None).await.unwrap();

        assert_eq!(chosen.len(), retrieval::KEPT);
        assert_eq!(
            chosen
                .iter()
                .filter(|f| f.subject.starts_with("tea"))
                .count(),
            25,
            "a matching fact was cut"
        );
    }

    struct Recording {
        seen: std::sync::Mutex<Vec<String>>,
    }

    impl Embedder for Recording {
        fn model_tag(&self) -> String {
            "recording@1".to_string()
        }

        fn embed(&self, texts: &[String], _kind: Kind) -> JumabekResult<Vec<Vec<f32>>> {
            self.seen.lock().unwrap().extend(texts.iter().cloned());
            Ok(texts.iter().map(|_| vec![1.0, 0.0]).collect())
        }
    }

    #[tokio::test]
    async fn text_in_any_script_reaches_the_embedder_untouched_and_comes_back_chosen() {
        let (mut memory, _) = opened("scripts").await;
        let values = [
            "東京に住んでいる",
            "يحب القهوة العربية",
            "Қазақстанда тұрады",
        ];
        for (i, value) in values.iter().enumerate() {
            memory
                .remember(&facts::Fact::new("me", &format!("k{i}"), value), false)
                .await
                .unwrap();
        }
        let recording = std::sync::Arc::new(Recording {
            seen: std::sync::Mutex::new(Vec::new()),
        });

        assert_eq!(memory.use_embedder(recording.clone()).await.unwrap(), 3);

        let seen = recording.seen.lock().unwrap().clone();
        for value in values {
            assert!(
                seen.iter().any(|text| text.ends_with(value)),
                "{value} was altered before embedding: {seen:?}"
            );
        }
        let chosen = memory.facts_for("東京", None).await.unwrap();
        for value in values {
            assert!(chosen.iter().any(|f| f.value == value), "{value} was lost");
        }
    }

    #[test]
    fn a_database_from_before_vector_tags_gains_the_column_on_migration() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(schema::SCHEMA).unwrap();
        conn.execute_batch("ALTER TABLE facts DROP COLUMN vector_tag; PRAGMA user_version = 16;")
            .unwrap();

        migrate(&conn).unwrap();

        conn.execute_batch("SELECT vector_tag FROM facts").unwrap();
    }
}
