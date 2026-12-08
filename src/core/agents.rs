use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, Notify, RwLock, watch};

use crate::core::control::Cancel;
use crate::error::JumabekResult;

const KEPT_AFTER_END_SEC: i64 = 60;
const TASK_SHOWN: usize = 90;
const BUSY_TIMEOUT_MS: u64 = 5_000;

/// How far back the record reaches for anything that steers agents.
const RECENT_DAYS: i64 = 7;

/// What sort of agent this is, which decides who it reports to and how it is
/// resumed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// The root, the one the user talks to.
    Main,
    /// Something an agent spawned.
    #[default]
    Sub,
    /// One run of a scheduled job.
    Job,
    /// One run of something that came in through the inbox.
    Inbox,
}

impl Kind {
    pub fn id(self) -> &'static str {
        match self {
            Kind::Main => "main",
            Kind::Sub => "sub",
            Kind::Job => "job",
            Kind::Inbox => "inbox",
        }
    }

    pub fn parse(raw: &str) -> Kind {
        match raw {
            "main" => Kind::Main,
            "job" => Kind::Job,
            "inbox" => Kind::Inbox,
            _ => Kind::Sub,
        }
    }

    /// Jobs and inbox runs belong to the process, not to one turn of the
    /// conversation: interrupting a turn does not end them.
    pub fn outlives_a_turn(self) -> bool {
        matches!(self, Kind::Job | Kind::Inbox)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Running,
    /// Stopped on a question for the user or for the agent that spawned it.
    AwaitingPermission,
    /// Held at a checkpoint until somebody resumes it.
    Paused,
    /// Idle, ready to be given something: the root between two requests.
    Waiting,
    Finished,
    Failed,
    /// Ended because somebody said stop.
    Stopped,
}

impl State {
    pub fn id(self) -> &'static str {
        match self {
            State::Running => "running",
            State::AwaitingPermission => "awaiting_permission",
            State::Paused => "paused",
            State::Waiting => "waiting",
            State::Finished => "finished",
            State::Failed => "failed",
            State::Stopped => "stopped",
        }
    }

    pub fn parse(raw: &str) -> State {
        match raw {
            "awaiting_permission" => State::AwaitingPermission,
            "paused" => State::Paused,
            "waiting" => State::Waiting,
            "finished" | "done" => State::Finished,
            "failed" => State::Failed,
            "stopped" => State::Stopped,
            _ => State::Running,
        }
    }

    pub fn is_over(self) -> bool {
        matches!(self, State::Finished | State::Failed | State::Stopped)
    }
}

impl std::fmt::Display for State {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.id())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentEntry {
    pub agent_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    pub task: String,
    pub depth: u32,
    pub iteration: u32,
    pub doing: String,
    pub state: State,
    pub started_at: DateTime<Utc>,
    pub seconds: i64,
    #[serde(default)]
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub task_id: String,
    /// The task as it was when the agent started: what a restart rebuilds it from.
    #[serde(skip)]
    pub task_json: Option<String>,
    #[serde(skip)]
    ended_at: Option<DateTime<Utc>>,
}

impl AgentEntry {
    pub fn new(agent_id: impl Into<String>, task: impl Into<String>) -> Self {
        AgentEntry {
            agent_id: agent_id.into(),
            parent_id: None,
            group_id: None,
            role: None,
            task: task.into(),
            depth: 0,
            iteration: 0,
            doing: "starting".to_string(),
            state: State::Running,
            started_at: Utc::now(),
            seconds: 0,
            kind: Kind::default(),
            task_id: String::new(),
            task_json: None,
            ended_at: None,
        }
    }

    pub fn of_kind(mut self, kind: Kind) -> Self {
        self.kind = kind;
        self
    }

    pub fn working_on(mut self, task_id: &str, task_json: Option<String>) -> Self {
        self.task_id = task_id.to_string();
        self.task_json = task_json;
        self
    }

    pub fn starting_as(mut self, state: State) -> Self {
        self.state = state;
        self
    }

    pub fn under(mut self, parent_id: Option<String>, depth: u32) -> Self {
        self.parent_id = parent_id;
        self.depth = depth;
        self
    }

    pub fn belonging(mut self, group_id: Option<String>, role: Option<String>) -> Self {
        self.group_id = group_id;
        self.role = role;
        self
    }

    pub fn short_id(&self) -> &str {
        let cut = self
            .agent_id
            .char_indices()
            .nth(8)
            .map(|(at, _)| at)
            .unwrap_or(self.agent_id.len());
        &self.agent_id[..cut]
    }

    pub fn line(&self) -> String {
        format!(
            "agent {}{} · {} · iteration {} · {}s\n  task: {}\n  doing: {}",
            self.agent_id,
            match &self.role {
                Some(role) => format!(" the {}", role),
                None => String::new(),
            },
            self.state,
            self.iteration,
            self.seconds,
            shorten(&self.task, TASK_SHOWN),
            self.doing
        )
    }

    fn aged(&self, now: DateTime<Utc>) -> AgentEntry {
        let until = self.ended_at.unwrap_or(now);
        let mut copy = self.clone();
        copy.seconds = (until - self.started_at).num_seconds().max(0);
        copy
    }

    fn outstayed(&self, now: DateTime<Utc>) -> bool {
        match self.ended_at {
            Some(end) => (now - end).num_seconds() > KEPT_AFTER_END_SEC,
            None => false,
        }
    }
}

fn shorten(text: &str, limit: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match flat.char_indices().nth(limit) {
        Some((at, _)) => format!("{}…", &flat[..at]),
        None => flat,
    }
}

/// What an agent can be told to do from outside while it runs: stop, hold,
/// carry on, or look at its mailbox.
#[derive(Debug, Clone)]
pub struct Handle {
    pub cancel: Cancel,
    paused: Arc<watch::Sender<bool>>,
    wake: Arc<Notify>,
}

impl Handle {
    fn new(paused: bool) -> Self {
        Handle {
            cancel: Cancel::new(),
            paused: Arc::new(watch::channel(paused).0),
            wake: Arc::new(Notify::new()),
        }
    }

    pub fn is_paused(&self) -> bool {
        *self.paused.borrow()
    }

    pub fn set_paused(&self, paused: bool) {
        self.paused.send_replace(paused);
        self.wake.notify_one();
    }

    /// Wakes the agent if it is waiting at a checkpoint. A wake that arrives
    /// before the agent starts waiting is kept for it.
    pub fn wake(&self) {
        self.wake.notify_one();
    }

    pub async fn woken(&self) {
        self.wake.notified().await;
    }

    pub fn stop(&self) {
        self.cancel.cancel();
        self.wake.notify_one();
    }
}

#[derive(Debug, Default)]
pub struct AgentRegistry {
    entries: RwLock<HashMap<String, AgentEntry>>,
    handles: std::sync::Mutex<HashMap<String, Handle>>,
    store: Option<Mutex<Connection>>,
}

const COLUMNS: &str = "agent_id, kind, role, parent_id, group_id, task_id, task, depth, iteration, \
                       status, doing, created_at, ended_at";

fn read_entry(row: &rusqlite::Row<'_>) -> rusqlite::Result<AgentEntry> {
    let kind: String = row.get(1)?;
    let status: String = row.get(9)?;
    let created: String = row.get(11)?;
    let ended: Option<String> = row.get(12)?;
    let parse = |raw: &str| {
        DateTime::parse_from_rfc3339(raw)
            .map(|at| at.with_timezone(&Utc))
            .ok()
    };

    Ok(AgentEntry {
        agent_id: row.get(0)?,
        kind: Kind::parse(&kind),
        role: row.get(2)?,
        parent_id: row.get(3)?,
        group_id: row.get(4)?,
        task_id: row.get(5)?,
        task: row.get(6)?,
        depth: row.get::<_, i64>(7)? as u32,
        iteration: row.get::<_, i64>(8)? as u32,
        state: State::parse(&status),
        doing: row.get(10)?,
        started_at: parse(&created).unwrap_or_else(Utc::now),
        seconds: 0,
        task_json: None,
        ended_at: ended.as_deref().and_then(parse),
    })
}

impl AgentRegistry {
    /// A registry that forgets everything when the process ends.
    #[cfg(test)]
    pub fn new() -> Self {
        Self::default()
    }

    /// A registry that writes every change down, so a restart finds who was
    /// running and what they were doing.
    pub fn persistent(path: &Path) -> JumabekResult<Self> {
        let conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_millis(BUSY_TIMEOUT_MS))?;
        Ok(AgentRegistry {
            store: Some(Mutex::new(conn)),
            ..Self::default()
        })
    }

    pub async fn register(&self, entry: AgentEntry) -> Handle {
        let now = Utc::now();
        let handle = Handle::new(entry.state == State::Paused);

        if let Some(store) = &self.store {
            let conn = store.lock().await;
            let kept_cursor: i64 = conn
                .query_row(
                    "SELECT status_cursor FROM agents WHERE agent_id = ?1",
                    params![entry.agent_id],
                    |row| row.get(0),
                )
                .unwrap_or(0);

            let written = conn.execute(
                "INSERT OR REPLACE INTO agents
                   (agent_id, kind, role, parent_id, group_id, task_id, task, depth, iteration,
                    status, doing, task_json, status_cursor, created_at, updated_at, ended_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?14, NULL)",
                params![
                    entry.agent_id,
                    entry.kind.id(),
                    entry.role,
                    entry.parent_id,
                    entry.group_id,
                    entry.task_id,
                    entry.task,
                    entry.depth,
                    entry.iteration,
                    entry.state.id(),
                    entry.doing,
                    entry.task_json,
                    kept_cursor,
                    entry.started_at.to_rfc3339(),
                ],
            );
            if let Err(e) = written {
                crate::diag::report(format!(
                    "[agents] could not write {} down: {}",
                    entry.agent_id, e
                ));
            }
        }

        if let Ok(mut handles) = self.handles.lock() {
            handles.insert(entry.agent_id.clone(), handle.clone());
        }

        let mut entries = self.entries.write().await;
        let gone: Vec<String> = entries
            .iter()
            .filter(|(_, kept)| kept.outstayed(now))
            .map(|(id, _)| id.clone())
            .collect();
        for id in &gone {
            entries.remove(id);
        }
        if let Ok(mut handles) = self.handles.lock() {
            for id in &gone {
                handles.remove(id);
            }
        }
        entries.insert(entry.agent_id.clone(), entry);
        handle
    }

    pub fn handle(&self, agent_id: &str) -> Option<Handle> {
        self.handles.lock().ok()?.get(agent_id).cloned()
    }

    pub async fn doing(&self, agent_id: &str, what: &str) {
        self.amend(agent_id, |entry| what.clone_into(&mut entry.doing))
            .await;
    }

    pub async fn iteration(&self, agent_id: &str, reached: u32) {
        self.amend(agent_id, |entry| entry.iteration = reached)
            .await;
    }

    pub async fn waiting(&self, agent_id: &str, on_the_user: bool) {
        self.amend(agent_id, |entry| {
            if matches!(entry.state, State::Running | State::AwaitingPermission) {
                entry.state = if on_the_user {
                    State::AwaitingPermission
                } else {
                    State::Running
                };
            }
        })
        .await;
    }

    pub async fn finished(&self, agent_id: &str, state: State) {
        self.amend(agent_id, |entry| {
            entry.state = state;
            if state.is_over() {
                entry.ended_at = Some(Utc::now());
            }
        })
        .await;
    }

    /// Holds or releases an agent. Only one that is still going can be held.
    pub async fn hold(&self, agent_id: &str, held: bool) {
        self.amend(agent_id, |entry| {
            if held && matches!(entry.state, State::Running | State::AwaitingPermission) {
                entry.state = State::Paused;
            } else if !held && entry.state == State::Paused {
                entry.state = State::Running;
            }
        })
        .await;
    }

    pub async fn snapshot(&self) -> Vec<AgentEntry> {
        let now = Utc::now();
        let entries = self.entries.read().await;
        let mut all: Vec<AgentEntry> = entries
            .values()
            .filter(|entry| !entry.outstayed(now))
            .map(|entry| entry.aged(now))
            .collect();
        all.sort_by_key(|entry| entry.started_at);
        all
    }

    /// Working or held, not idle and not over.
    pub async fn running(&self) -> Vec<AgentEntry> {
        self.snapshot()
            .await
            .into_iter()
            .filter(|entry| !entry.state.is_over() && entry.state != State::Waiting)
            .collect()
    }

    pub async fn others(&self, than: &str) -> Vec<AgentEntry> {
        self.running()
            .await
            .into_iter()
            .filter(|entry| entry.agent_id != than)
            .collect()
    }

    /// One agent, living or long gone: this process's memory first, the
    /// database after.
    pub async fn get(&self, agent_id: &str) -> Option<AgentEntry> {
        if let Some(entry) = self.entries.read().await.get(agent_id) {
            return Some(entry.aged(Utc::now()));
        }
        let store = self.store.as_ref()?;
        let conn = store.lock().await;
        conn.query_row(
            &format!("SELECT {COLUMNS} FROM agents WHERE agent_id = ?1"),
            params![agent_id],
            read_entry,
        )
        .ok()
    }

    /// Every agent that is still going or ended in the last few days, oldest
    /// first — those of earlier runs included when the registry is persistent.
    /// Older records stay in the database until they are pruned, but nothing
    /// that steers agents looks at them.
    pub async fn all(&self) -> Vec<AgentEntry> {
        if self.store.is_none() {
            return self.snapshot().await;
        }

        let mut rows = self.stored().await;
        let now = Utc::now();
        for row in &mut rows {
            *row = row.aged(now);
        }
        rows
    }

    async fn stored(&self) -> Vec<AgentEntry> {
        let Some(store) = &self.store else {
            return Vec::new();
        };
        let conn = store.lock().await;
        let Ok(mut stmt) = conn.prepare(&format!(
            "SELECT {COLUMNS} FROM agents
              WHERE ended_at IS NULL OR ended_at > ?1
              ORDER BY created_at, rowid"
        )) else {
            return Vec::new();
        };
        let recent = (Utc::now() - chrono::Duration::days(RECENT_DAYS)).to_rfc3339();
        stmt.query_map(params![recent], read_entry)
            .map(|rows| rows.filter_map(Result::ok).collect())
            .unwrap_or_default()
    }

    /// Forgets agents that ended more than `days` ago. Returns the cutoff used,
    /// so what hangs off them can be forgotten with them.
    pub async fn prune(&self, days: u32) -> Option<String> {
        let store = self.store.as_ref()?;
        let cutoff = (Utc::now() - chrono::Duration::days(i64::from(days))).to_rfc3339();
        let _ = store.lock().await.execute(
            "DELETE FROM agents WHERE ended_at IS NOT NULL AND ended_at < ?1",
            params![cutoff],
        );
        Some(cutoff)
    }

    /// Everything below an agent, however deep.
    pub async fn descendants(&self, agent_id: &str) -> Vec<AgentEntry> {
        let all = self.all().await;
        let mut found: Vec<AgentEntry> = Vec::new();
        let mut frontier = vec![agent_id.to_string()];

        while let Some(parent) = frontier.pop() {
            for entry in all
                .iter()
                .filter(|entry| entry.parent_id.as_deref() == Some(parent.as_str()))
            {
                if entry.agent_id != agent_id && !found.iter().any(|f| f.agent_id == entry.agent_id)
                {
                    frontier.push(entry.agent_id.clone());
                    found.push(entry.clone());
                }
            }
        }

        found
    }

    /// Whether `below` sits anywhere under `above`.
    pub async fn is_below(&self, below: &str, above: &str) -> bool {
        self.descendants(above)
            .await
            .iter()
            .any(|entry| entry.agent_id == below)
    }

    /// A full id, or the start of one that only one agent has.
    pub async fn resolve(&self, wanted: &str) -> Option<String> {
        let wanted = wanted.trim();
        if wanted.is_empty() {
            return None;
        }

        let all = self.all().await;
        if let Some(exact) = all.iter().find(|entry| entry.agent_id == wanted) {
            return Some(exact.agent_id.clone());
        }

        let mut starting: Vec<&AgentEntry> = all
            .iter()
            .filter(|entry| entry.agent_id.starts_with(wanted))
            .collect();
        starting.dedup_by_key(|entry| entry.agent_id.clone());
        match starting.as_slice() {
            [only] => Some(only.agent_id.clone()),
            _ => None,
        }
    }

    pub async fn status_cursor(&self, agent_id: &str) -> i64 {
        let Some(store) = &self.store else {
            return 0;
        };
        store
            .lock()
            .await
            .query_row(
                "SELECT status_cursor FROM agents WHERE agent_id = ?1",
                params![agent_id],
                |row| row.get(0),
            )
            .unwrap_or(0)
    }

    pub async fn set_status_cursor(&self, agent_id: &str, cursor: i64) {
        if let Some(store) = &self.store {
            let _ = store.lock().await.execute(
                "UPDATE agents SET status_cursor = ?2 WHERE agent_id = ?1",
                params![agent_id, cursor],
            );
        }
    }

    pub async fn reparent(&self, agent_id: &str, parent_id: &str) {
        self.amend(agent_id, |entry| {
            entry.parent_id = Some(parent_id.to_string())
        })
        .await;
    }

    /// The agents a restart should pick up again, with what they were given.
    /// The root is never one of them: its conversation is over.
    pub async fn left_running(&self) -> Vec<(AgentEntry, Option<String>)> {
        let Some(store) = &self.store else {
            return Vec::new();
        };
        let conn = store.lock().await;
        let Ok(mut stmt) = conn.prepare(&format!(
            "SELECT {COLUMNS}, task_json FROM agents
              WHERE status IN ('running', 'awaiting_permission', 'paused', 'waiting')
                AND kind <> 'main'
              ORDER BY depth, created_at, rowid"
        )) else {
            return Vec::new();
        };

        stmt.query_map([], |row| {
            let json: Option<String> = row.get(13)?;
            Ok((read_entry(row)?, json))
        })
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
    }

    /// Roots of earlier runs that were still marked as going: they are not,
    /// whatever the record says.
    pub async fn close_old_roots(&self) {
        if let Some(store) = &self.store {
            let _ = store.lock().await.execute(
                "UPDATE agents SET status = 'stopped', ended_at = ?1
                  WHERE kind = 'main' AND status NOT IN ('finished', 'failed', 'stopped')",
                params![Utc::now().to_rfc3339()],
            );
        }
    }

    async fn amend(&self, agent_id: &str, change: impl FnOnce(&mut AgentEntry)) {
        let mut change = Some(change);
        let changed = {
            let mut entries = self.entries.write().await;
            match entries.get_mut(agent_id) {
                Some(entry) => {
                    if let Some(change) = change.take() {
                        change(entry);
                    }
                    Some(entry.clone())
                }
                None => None,
            }
        };

        let Some(store) = &self.store else {
            return;
        };

        // An agent this process never registered — one a restart could not pick
        // up again — is only in the database, and changes to it go there.
        let entry = match changed {
            Some(entry) => entry,
            None => {
                let row = store
                    .lock()
                    .await
                    .query_row(
                        &format!("SELECT {COLUMNS} FROM agents WHERE agent_id = ?1"),
                        params![agent_id],
                        read_entry,
                    )
                    .ok();
                let Some(mut entry) = row else {
                    return;
                };
                if let Some(change) = change.take() {
                    change(&mut entry);
                }
                entry
            }
        };

        let _ = store.lock().await.execute(
            "UPDATE agents SET parent_id = ?2, status = ?3, doing = ?4, iteration = ?5,
                               updated_at = ?6, ended_at = ?7
              WHERE agent_id = ?1",
            params![
                entry.agent_id,
                entry.parent_id,
                entry.state.id(),
                entry.doing,
                entry.iteration,
                Utc::now().to_rfc3339(),
                entry.ended_at.map(|at| at.to_rfc3339()),
            ],
        );
    }
}

pub fn as_json(
    agents: &[AgentEntry],
    groups: &[crate::core::board::Group],
    board: &[crate::core::board::Entry],
) -> String {
    serde_json::json!({
        "agents": agents,
        "groups": groups,
        "board": board,
    })
    .to_string()
}

pub fn as_text(entries: &[AgentEntry]) -> String {
    if entries.is_empty() {
        return "no agents are running".to_string();
    }

    entries
        .iter()
        .map(AgentEntry::line)
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str) -> AgentEntry {
        AgentEntry::new(id, "do the thing")
    }

    #[tokio::test]
    async fn an_agent_appears_while_it_runs_and_reports_what_it_is_doing() {
        let registry = AgentRegistry::new();
        registry.register(entry("a")).await;
        registry.doing("a", "skill · shell_executor.run").await;
        registry.iteration("a", 3).await;

        let running = registry.running().await;
        assert_eq!(running.len(), 1);
        assert_eq!(running[0].doing, "skill · shell_executor.run");
        assert_eq!(running[0].iteration, 3);
        assert_eq!(running[0].state, State::Running);
    }

    #[tokio::test]
    async fn a_finished_agent_drops_out_of_the_running_list() {
        let registry = AgentRegistry::new();
        registry.register(entry("a")).await;
        registry.register(entry("b")).await;
        registry.finished("a", State::Finished).await;

        let running = registry.running().await;
        assert_eq!(running.len(), 1, "a finished agent was still listed");
        assert_eq!(running[0].agent_id, "b");

        assert_eq!(
            registry.snapshot().await.len(),
            2,
            "the snapshot should still show what just ended"
        );
    }

    #[tokio::test]
    async fn a_failed_agent_says_so_rather_than_vanishing() {
        let registry = AgentRegistry::new();
        registry.register(entry("a")).await;
        registry.finished("a", State::Failed).await;

        let snapshot = registry.snapshot().await;
        assert_eq!(snapshot[0].state, State::Failed);
        assert!(registry.running().await.is_empty());
    }

    #[tokio::test]
    async fn waiting_on_the_user_is_visible_and_reversible() {
        let registry = AgentRegistry::new();
        registry.register(entry("a")).await;

        registry.waiting("a", true).await;
        assert_eq!(registry.running().await[0].state, State::AwaitingPermission);

        registry.waiting("a", false).await;
        assert_eq!(registry.running().await[0].state, State::Running);
    }

    #[tokio::test]
    async fn an_agent_that_is_over_is_not_dragged_back_to_running() {
        let registry = AgentRegistry::new();
        registry.register(entry("a")).await;
        registry.finished("a", State::Finished).await;
        registry.waiting("a", false).await;

        assert_eq!(registry.snapshot().await[0].state, State::Finished);
    }

    #[tokio::test]
    async fn an_agent_that_ended_long_enough_ago_stops_being_reported_at_all() {
        let registry = AgentRegistry::new();
        registry.register(entry("a")).await;
        registry.finished("a", State::Finished).await;

        registry
            .amend("a", |entry| {
                entry.ended_at =
                    Some(Utc::now() - chrono::Duration::seconds(KEPT_AFTER_END_SEC + 1))
            })
            .await;

        assert!(
            registry.snapshot().await.is_empty(),
            "a long-finished agent was still being reported"
        );
    }

    #[tokio::test]
    async fn the_clock_stops_when_an_agent_does() {
        let registry = AgentRegistry::new();
        registry.register(entry("a")).await;

        registry
            .amend("a", |entry| {
                entry.started_at = Utc::now() - chrono::Duration::seconds(30);
                entry.ended_at = Some(Utc::now() - chrono::Duration::seconds(10));
                entry.state = State::Finished;
            })
            .await;

        assert_eq!(
            registry.snapshot().await[0].seconds,
            20,
            "a finished agent should report how long it took, not how long ago it was"
        );
    }

    #[tokio::test]
    async fn a_running_agent_reports_how_long_it_has_been_going() {
        let registry = AgentRegistry::new();
        registry.register(entry("a")).await;
        registry
            .amend("a", |entry| {
                entry.started_at = Utc::now() - chrono::Duration::seconds(7)
            })
            .await;

        assert_eq!(registry.snapshot().await[0].seconds, 7);
    }

    #[tokio::test]
    async fn updates_to_an_agent_that_is_gone_are_ignored_rather_than_panicking() {
        let registry = AgentRegistry::new();
        registry.doing("nobody", "something").await;
        registry.iteration("nobody", 4).await;
        registry.finished("nobody", State::Failed).await;

        assert!(registry.snapshot().await.is_empty());
    }

    #[tokio::test]
    async fn many_agents_registering_and_leaving_at_once_all_land() {
        let registry = std::sync::Arc::new(AgentRegistry::new());
        let mut handles = Vec::new();

        for n in 0..50 {
            let registry = std::sync::Arc::clone(&registry);
            handles.push(tokio::spawn(async move {
                let id = format!("agent-{n}");
                registry.register(entry(&id)).await;
                registry.doing(&id, "working").await;
                if n % 2 == 0 {
                    registry.finished(&id, State::Finished).await;
                }
            }));
        }

        for handle in handles {
            handle.await.expect("a registry writer panicked");
        }

        assert_eq!(registry.snapshot().await.len(), 50);
        assert_eq!(registry.running().await.len(), 25);
    }

    #[tokio::test]
    async fn re_running_the_same_agent_replaces_its_old_entry() {
        let registry = AgentRegistry::new();
        registry.register(entry("a")).await;
        registry.finished("a", State::Finished).await;
        registry
            .register(AgentEntry::new("a", "the next thing"))
            .await;

        let running = registry.running().await;
        assert_eq!(running.len(), 1);
        assert_eq!(running[0].task, "the next thing");
    }

    #[tokio::test]
    async fn an_agent_asking_who_is_running_is_never_in_its_own_answer() {
        let registry = AgentRegistry::new();
        registry.register(entry("me")).await;
        registry.register(entry("child")).await;
        registry.register(entry("done")).await;
        registry.finished("done", State::Finished).await;

        let seen = registry.others("me").await;
        let ids: Vec<&str> = seen.iter().map(|e| e.agent_id.as_str()).collect();
        assert_eq!(ids, vec!["child"], "asked for others, got {ids:?}");
    }

    #[tokio::test]
    async fn a_child_records_who_spawned_it() {
        let registry = AgentRegistry::new();
        registry
            .register(entry("child").under(Some("parent".to_string()), 1))
            .await;

        let entry = &registry.running().await[0];
        assert_eq!(entry.parent_id.as_deref(), Some("parent"));
        assert_eq!(entry.depth, 1);
    }

    #[test]
    fn an_entry_reads_as_something_a_person_could_scan() {
        let mut entry = entry("1f2a3b4c-dead-beef");
        entry.iteration = 2;
        entry.doing = "thinking".to_string();

        let line = entry.line();
        assert!(line.contains("iteration 2 "), "{line}");
        assert!(line.contains("running"), "{line}");
        assert!(line.contains("do the thing"), "{line}");
    }

    #[test]
    fn a_long_task_is_cut_down_and_flattened_to_one_line() {
        let entry = AgentEntry::new("a", format!("first line\n{}", "x".repeat(200)));
        let line = entry.line();
        assert_eq!(line.lines().count(), 3, "{line}");
        assert!(line.contains('…'));
    }

    #[test]
    fn nothing_running_says_so_instead_of_returning_an_empty_string() {
        assert_eq!(as_text(&[]), "no agents are running");
    }

    #[tokio::test]
    async fn the_endpoint_answers_with_valid_json_when_nothing_is_running() {
        let registry = AgentRegistry::new();
        let body = as_json(&registry.snapshot().await, &[], &[]);

        assert_eq!(body, r#"{"agents":[],"board":[],"groups":[]}"#);
        serde_json::from_str::<serde_json::Value>(&body).expect("the body was not JSON");
    }

    #[test]
    fn an_entry_survives_the_trip_out_to_a_watcher_and_back() {
        let mut sent = entry("1f2a3b4c-dead-beef");
        sent.doing = "skill · shell_executor.run".to_string();
        sent.iteration = 4;
        sent.seconds = 12;
        sent.state = State::AwaitingPermission;
        sent.parent_id = Some("parent".to_string());

        let body = as_json(std::slice::from_ref(&sent), &[], &[]);
        let back: serde_json::Value = serde_json::from_str(&body).expect("not JSON");
        let one = &back["agents"][0];
        let read: AgentEntry = serde_json::from_value(one.clone()).expect("unreadable entry");

        assert_eq!(read.agent_id, sent.agent_id);
        assert_eq!(read.doing, sent.doing);
        assert_eq!(read.state, State::AwaitingPermission);
        assert_eq!(read.iteration, 4);
        assert_eq!(read.seconds, 12);
        assert_eq!(read.parent_id.as_deref(), Some("parent"));
        assert_eq!(read.started_at, sent.started_at);
    }

    #[test]
    fn a_watcher_can_read_an_entry_that_carries_none_of_the_optional_fields() {
        let read: AgentEntry = serde_json::from_str(
            r#"{"agent_id":"a","task":"t","depth":0,"iteration":0,
                "doing":"thinking","state":"running","started_at":"2026-08-30T10:00:00Z","seconds":0}"#,
        )
        .expect("a minimal entry should still read");

        assert!(read.parent_id.is_none());
        assert!(read.group_id.is_none());
        assert!(read.role.is_none());
    }

    fn file_with_schema() -> std::path::PathBuf {
        let file = std::env::temp_dir().join(format!("agents-{}.db", uuid::Uuid::new_v4()));
        let conn = Connection::open(&file).expect("open");
        conn.execute_batch(crate::memory::schema::SCHEMA)
            .expect("schema");
        file
    }

    fn child_of(id: &str, parent: &str, kind: Kind) -> AgentEntry {
        entry(id)
            .of_kind(kind)
            .under(Some(parent.to_string()), 1)
            .working_on(&format!("task-{id}"), Some("{}".to_string()))
    }

    #[tokio::test]
    async fn a_persistent_registry_remembers_who_was_running_after_a_restart() {
        let file = file_with_schema();
        {
            let registry = AgentRegistry::persistent(&file).unwrap();
            registry.register(child_of("kid", "root", Kind::Sub)).await;
            registry.doing("kid", "skill · shell_executor.run").await;
            registry.register(child_of("done", "root", Kind::Sub)).await;
            registry.finished("done", State::Finished).await;
        }

        let reopened = AgentRegistry::persistent(&file).unwrap();
        let left = reopened.left_running().await;

        assert_eq!(left.len(), 1, "only the unfinished one should come back");
        assert_eq!(left[0].0.agent_id, "kid");
        assert_eq!(left[0].0.doing, "skill · shell_executor.run");
        assert_eq!(left[0].0.parent_id.as_deref(), Some("root"));
        assert_eq!(left[0].0.task_id, "task-kid");
        assert_eq!(left[0].1.as_deref(), Some("{}"));
    }

    #[tokio::test]
    async fn the_root_of_an_earlier_run_is_never_picked_up_again() {
        let file = file_with_schema();
        {
            let registry = AgentRegistry::persistent(&file).unwrap();
            registry
                .register(
                    entry("root")
                        .of_kind(Kind::Main)
                        .starting_as(State::Waiting),
                )
                .await;
        }

        let reopened = AgentRegistry::persistent(&file).unwrap();
        assert!(reopened.left_running().await.is_empty());

        reopened.close_old_roots().await;
        assert_eq!(
            reopened.get("root").await.map(|entry| entry.state),
            Some(State::Stopped)
        );
    }

    #[tokio::test]
    async fn everything_below_an_agent_is_found_however_deep() {
        let registry = AgentRegistry::new();
        registry.register(entry("root").of_kind(Kind::Main)).await;
        registry.register(child_of("kid", "root", Kind::Sub)).await;
        registry
            .register(child_of("grandkid", "kid", Kind::Sub))
            .await;
        registry
            .register(child_of("other", "elsewhere", Kind::Sub))
            .await;

        let below: Vec<String> = registry
            .descendants("root")
            .await
            .into_iter()
            .map(|entry| entry.agent_id)
            .collect();

        assert!(below.contains(&"kid".to_string()), "{below:?}");
        assert!(below.contains(&"grandkid".to_string()), "{below:?}");
        assert!(!below.contains(&"other".to_string()), "{below:?}");
        assert!(registry.is_below("grandkid", "root").await);
        assert!(!registry.is_below("root", "kid").await);
    }

    #[tokio::test]
    async fn a_held_agent_is_shown_as_paused_and_released_back_to_running() {
        let registry = AgentRegistry::new();
        registry.register(entry("a")).await;

        registry.hold("a", true).await;
        assert_eq!(registry.running().await[0].state, State::Paused);

        registry.waiting("a", true).await;
        assert_eq!(
            registry.running().await[0].state,
            State::Paused,
            "a question un-paused an agent that was held"
        );

        registry.hold("a", false).await;
        assert_eq!(registry.running().await[0].state, State::Running);
    }

    #[tokio::test]
    async fn an_idle_root_is_not_counted_among_the_agents_that_are_running() {
        let registry = AgentRegistry::new();
        registry
            .register(
                entry("root")
                    .of_kind(Kind::Main)
                    .starting_as(State::Waiting),
            )
            .await;

        assert!(registry.running().await.is_empty());
        assert_eq!(registry.snapshot().await.len(), 1);
    }

    #[tokio::test]
    async fn a_short_start_of_an_id_finds_the_one_agent_that_has_it() {
        let registry = AgentRegistry::new();
        registry.register(entry("abcdef-1")).await;
        registry.register(entry("abcxyz-2")).await;

        assert_eq!(registry.resolve("abcd").await.as_deref(), Some("abcdef-1"));
        assert_eq!(registry.resolve("abc").await, None, "two agents share it");
        assert_eq!(registry.resolve("zzz").await, None);
    }

    #[tokio::test]
    async fn the_point_a_status_report_reached_survives_the_agent_registering_again() {
        let file = file_with_schema();
        let registry = AgentRegistry::persistent(&file).unwrap();
        registry.register(entry("a")).await;
        registry.set_status_cursor("a", 41).await;

        registry.register(entry("a")).await;
        assert_eq!(registry.status_cursor("a").await, 41);
    }

    #[tokio::test]
    async fn stopping_a_handle_wakes_and_marks_the_agent_that_holds_it() {
        let registry = AgentRegistry::new();
        let handle = registry.register(entry("a")).await;
        let seen = registry.handle("a").expect("the handle was not kept");

        handle.stop();
        assert!(seen.cancel.is_cancelled());
        tokio::time::timeout(std::time::Duration::from_secs(2), seen.woken())
            .await
            .expect("a stop left the agent asleep");
    }

    #[test]
    fn a_short_id_is_safe_on_an_id_shorter_than_the_cut() {
        assert_eq!(AgentEntry::new("abc", "t").short_id(), "abc");
        assert_eq!(
            AgentEntry::new("0123456789abcdef", "t").short_id(),
            "01234567"
        );
    }
}
