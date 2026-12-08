use std::path::Path;

use chrono::Utc;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

const BUSY_TIMEOUT_MS: u64 = 5_000;

pub const EVERYONE: &str = "everyone";

use crate::error::JumabekResult;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Task,
    Finding,
    Decision,
    Question,
}

impl Kind {
    pub fn parse(raw: &str) -> Option<Kind> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "task" | "todo" => Some(Kind::Task),
            "finding" | "result" => Some(Kind::Finding),
            "decision" | "conclusion" => Some(Kind::Decision),
            "question" | "ask" => Some(Kind::Question),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Task => "task",
            Kind::Finding => "finding",
            Kind::Decision => "decision",
            Kind::Question => "question",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EntryState {
    Open,
    Claimed,
    Done,
}

impl EntryState {
    pub fn parse(raw: &str) -> Option<EntryState> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "open" => Some(EntryState::Open),
            "claimed" | "claim" | "mine" => Some(EntryState::Claimed),
            "done" | "closed" | "finished" => Some(EntryState::Done),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            EntryState::Open => "open",
            EntryState::Claimed => "claimed",
            EntryState::Done => "done",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    pub id: i64,
    pub group_id: String,
    pub author: String,
    pub addressee: String,
    pub kind: Kind,
    pub body: String,
    pub state: EntryState,
    pub created_at: String,
    /// Whoever claimed it; empty while nobody has.
    #[serde(default)]
    pub owner: String,
}

/// What came of asking to move an entry to another state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Moved {
    Done,
    NoSuchEntry,
    /// Somebody else holds it, and only they or the group's creator may move it.
    HeldBy {
        owner: String,
        state: EntryState,
    },
}

impl Entry {
    pub fn line(&self) -> String {
        let held = if self.owner.is_empty() {
            String::new()
        } else {
            format!(" by {}", short(&self.owner))
        };
        format!(
            "#{} {} · {}{} · from {} to {}\n  {}",
            self.id,
            self.kind.as_str(),
            self.state.as_str(),
            held,
            short(&self.author),
            short(&self.addressee),
            self.body
        )
    }

    pub fn meant_for(&self, agent_id: &str, role: Option<&str>) -> bool {
        self.addressee == EVERYONE
            || self.addressee == agent_id
            || role.is_some_and(|name| self.addressee == name)
    }
}

fn short(id: &str) -> String {
    if id == EVERYONE || id.len() <= 8 {
        return id.to_string();
    }
    id.chars().take(8).collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Group {
    pub id: String,
    pub goal: String,
    /// Iterations the group has taken so far, counted for the panel. Nothing
    /// stops a group at any number.
    pub spent: u32,
    /// The agent that opened it, who may move any entry on its board.
    #[serde(default)]
    pub creator: String,
}

pub struct Board {
    conn: Mutex<Connection>,
}

impl Board {
    pub fn open(path: &Path) -> JumabekResult<Self> {
        let conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_millis(BUSY_TIMEOUT_MS))?;
        Ok(Board {
            conn: Mutex::new(conn),
        })
    }

    pub async fn open_group(&self, id: &str, goal: &str, creator: &str) -> JumabekResult<()> {
        let conn = self.conn.lock().await;
        // The column stays for databases written before groups stopped having a
        // budget; it is always zero now and nothing reads it.
        conn.execute(
            "INSERT OR IGNORE INTO agent_groups (id, goal, budget, spent, state, created_at, creator)
             VALUES (?1, ?2, 0, 0, 'open', ?3, ?4)",
            params![id, goal, Utc::now().to_rfc3339(), creator],
        )?;
        Ok(())
    }

    pub async fn group(&self, id: &str) -> JumabekResult<Option<Group>> {
        let conn = self.conn.lock().await;
        let mut stmt =
            conn.prepare("SELECT id, goal, spent, creator FROM agent_groups WHERE id = ?1")?;

        let mut rows = stmt.query_map(params![id], |row| {
            Ok(Group {
                id: row.get(0)?,
                goal: row.get(1)?,
                spent: row.get::<_, i64>(2)? as u32,
                creator: row.get(3)?,
            })
        })?;

        match rows.next() {
            Some(group) => Ok(Some(group?)),
            None => Ok(None),
        }
    }

    pub async fn spend(&self, id: &str) -> JumabekResult<Option<Group>> {
        {
            let conn = self.conn.lock().await;
            conn.execute(
                "UPDATE agent_groups SET spent = spent + 1 WHERE id = ?1",
                params![id],
            )?;
        }
        self.group(id).await
    }

    pub async fn post(
        &self,
        group_id: &str,
        author: &str,
        addressee: &str,
        kind: Kind,
        body: &str,
    ) -> JumabekResult<i64> {
        let conn = self.conn.lock().await;
        conn.execute(
            "INSERT INTO board (group_id, author, addressee, kind, body, state, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 'open', ?6)",
            params![
                group_id,
                author,
                addressee,
                kind.as_str(),
                body,
                Utc::now().to_rfc3339()
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub async fn entries(&self, group_id: &str) -> JumabekResult<Vec<Entry>> {
        let conn = self.conn.lock().await;
        let mut stmt = conn.prepare(
            "SELECT id, group_id, author, addressee, kind, body, state, created_at, owner
               FROM board
              WHERE group_id = ?1
              ORDER BY id",
        )?;

        let rows = stmt
            .query_map(params![group_id], |row| {
                Ok(Entry {
                    id: row.get(0)?,
                    group_id: row.get(1)?,
                    author: row.get(2)?,
                    addressee: row.get(3)?,
                    kind: Kind::parse(&row.get::<_, String>(4)?).unwrap_or(Kind::Finding),
                    body: row.get(5)?,
                    state: EntryState::parse(&row.get::<_, String>(6)?).unwrap_or(EntryState::Open),
                    created_at: row.get(7)?,
                    owner: row.get(8)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        Ok(rows)
    }

    pub async fn tail(&self, group_id: &str, limit: usize) -> JumabekResult<Vec<Entry>> {
        let mut all = self.entries(group_id).await?;
        if all.len() > limit {
            all.drain(..all.len() - limit);
        }
        Ok(all)
    }

    /// Entries after `after`, oldest first, at most `limit`.
    pub async fn entries_after(
        &self,
        group_id: &str,
        after: i64,
        limit: usize,
    ) -> JumabekResult<Vec<Entry>> {
        let mut rows = self.entries(group_id).await?;
        rows.retain(|entry| entry.id > after);
        rows.truncate(limit);
        Ok(rows)
    }

    /// One page of the whole history, newest page first (`page` 0), each page
    /// read oldest first. Also says how many entries there are in all.
    pub async fn history_page(
        &self,
        group_id: &str,
        page: usize,
        size: usize,
    ) -> JumabekResult<(Vec<Entry>, usize)> {
        let all = self.entries(group_id).await?;
        let total = all.len();
        let end = total.saturating_sub(page * size);
        let start = end.saturating_sub(size);
        Ok((all[start..end].to_vec(), total))
    }

    /// The newest entry this agent has been shown for the group, 0 if none.
    pub async fn cursor(&self, agent_id: &str, group_id: &str) -> JumabekResult<i64> {
        let conn = self.conn.lock().await;
        let found = conn
            .query_row(
                "SELECT last_id FROM board_cursors WHERE agent_id = ?1 AND group_id = ?2",
                params![agent_id, group_id],
                |row| row.get::<_, i64>(0),
            )
            .ok();
        Ok(found.unwrap_or(0))
    }

    pub async fn set_cursor(&self, agent_id: &str, group_id: &str, last: i64) -> JumabekResult<()> {
        let conn = self.conn.lock().await;
        conn.execute(
            "INSERT INTO board_cursors (agent_id, group_id, last_id) VALUES (?1, ?2, ?3)
             ON CONFLICT(agent_id, group_id) DO UPDATE SET last_id = MAX(last_id, excluded.last_id)",
            params![agent_id, group_id, last],
        )?;
        Ok(())
    }

    /// Moves an entry to `wanted` on behalf of `agent`. An open entry may be
    /// taken by anybody, and exactly one of several that try at once wins. Once
    /// it is claimed (or done) only its owner, or the group's creator, may move
    /// it again.
    pub async fn move_entry(
        &self,
        group_id: &str,
        id: i64,
        agent: &str,
        wanted: EntryState,
    ) -> JumabekResult<Moved> {
        let creator = self
            .group(group_id)
            .await?
            .map(|group| group.creator)
            .unwrap_or_default();

        let conn = self.conn.lock().await;
        let seen = conn
            .query_row(
                "SELECT state, owner FROM board WHERE id = ?1 AND group_id = ?2",
                params![id, group_id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .ok();
        let Some((state, owner)) = seen else {
            return Ok(Moved::NoSuchEntry);
        };
        let state = EntryState::parse(&state).unwrap_or(EntryState::Open);

        let may = match state {
            EntryState::Open => true,
            _ => owner == agent || (!creator.is_empty() && creator == agent),
        };
        if !may {
            return Ok(Moved::HeldBy { owner, state });
        }

        let new_owner = match wanted {
            EntryState::Open => "",
            _ if !owner.is_empty() => owner.as_str(),
            _ => agent,
        };

        // Conditional on what was just seen, so a second mover that got in
        // between changes nothing.
        let changed = conn.execute(
            "UPDATE board SET state = ?1, owner = ?2
              WHERE id = ?3 AND group_id = ?4 AND state = ?5 AND owner = ?6",
            params![
                wanted.as_str(),
                new_owner,
                id,
                group_id,
                state.as_str(),
                owner
            ],
        )?;
        if changed > 0 {
            Ok(Moved::Done)
        } else {
            Ok(Moved::HeldBy {
                owner,
                state: EntryState::Claimed,
            })
        }
    }

    /// Forgets entries written before `cutoff`, and the read marks of boards
    /// that are left empty.
    pub async fn prune(&self, cutoff: &str) -> JumabekResult<usize> {
        let conn = self.conn.lock().await;
        // Work still open or claimed in a group that is still open is live,
        // however old; everything else past the cutoff is history.
        let gone = conn.execute(
            "DELETE FROM board WHERE created_at < ?1
               AND (state = 'done'
                    OR group_id NOT IN (SELECT id FROM agent_groups WHERE state = 'open'))",
            params![cutoff],
        )?;
        conn.execute(
            "DELETE FROM board_cursors WHERE group_id NOT IN (SELECT DISTINCT group_id FROM board)",
            [],
        )?;
        Ok(gone)
    }

    pub async fn audit(
        &self,
        asked_by: &str,
        wanted: &str,
        why: &str,
        verdict: &str,
        decided_by: &str,
    ) -> JumabekResult<()> {
        let conn = self.conn.lock().await;
        conn.execute(
            "INSERT INTO grant_audit (asked_by, wanted, why, verdict, decided_by, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                asked_by,
                wanted,
                why,
                verdict,
                decided_by,
                Utc::now().to_rfc3339()
            ],
        )?;
        Ok(())
    }

    pub async fn expansions(&self) -> JumabekResult<Vec<String>> {
        let conn = self.conn.lock().await;
        let mut stmt = conn.prepare(
            "SELECT created_at, asked_by, wanted, verdict, decided_by, why
               FROM grant_audit ORDER BY id",
        )?;

        let rows = stmt
            .query_map([], |row| {
                Ok(format!(
                    "{} · {} wanted {} · {} by {} · {}",
                    row.get::<_, String>(0)?,
                    short(&row.get::<_, String>(1)?),
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        Ok(rows)
    }
}

pub fn as_text(entries: &[Entry], reader: &str, role: Option<&str>) -> String {
    if entries.is_empty() {
        return "the board is empty".to_string();
    }

    entries
        .iter()
        .map(|entry| {
            if entry.meant_for(reader, role) {
                format!("-> {}", entry.line())
            } else {
                format!("   {}", entry.line())
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn board() -> Board {
        let file = std::env::temp_dir().join(format!("board-{}.db", uuid::Uuid::new_v4()));
        let conn = Connection::open(&file).expect("open");
        conn.execute_batch(crate::memory::schema::SCHEMA)
            .expect("schema");
        drop(conn);
        Board::open(&file).expect("board")
    }

    #[tokio::test]
    async fn an_entry_is_only_visible_inside_its_own_group() {
        let board = board().await;
        board
            .open_group("g1", "find the leak", "boss")
            .await
            .unwrap();
        board
            .open_group("g2", "write the report", "boss")
            .await
            .unwrap();

        board
            .post("g1", "a", EVERYONE, Kind::Finding, "the leak is in parse()")
            .await
            .unwrap();

        assert_eq!(board.entries("g1").await.unwrap().len(), 1);
        assert!(
            board.entries("g2").await.unwrap().is_empty(),
            "another group could read the board"
        );
    }

    #[tokio::test]
    async fn a_group_keeps_counting_iterations_past_any_old_budget() {
        let board = board().await;
        board.open_group("g", "goal", "boss").await.unwrap();

        for _ in 0..50 {
            board.spend("g").await.unwrap();
        }

        assert_eq!(board.group("g").await.unwrap().unwrap().spent, 50);
    }

    #[tokio::test]
    async fn opening_a_group_twice_does_not_reset_what_it_has_spent() {
        let board = board().await;
        board.open_group("g", "goal", "boss").await.unwrap();
        board.spend("g").await.unwrap();
        board.open_group("g", "goal", "boss").await.unwrap();

        assert_eq!(board.group("g").await.unwrap().unwrap().spent, 1);
    }

    #[tokio::test]
    async fn an_entry_can_be_claimed_so_two_agents_do_not_do_it_twice() {
        let board = board().await;
        board.open_group("g", "goal", "boss").await.unwrap();
        let id = board
            .post("g", "a", EVERYONE, Kind::Task, "read the logs")
            .await
            .unwrap();

        assert_eq!(
            board
                .move_entry("g", id, "a", EntryState::Claimed)
                .await
                .unwrap(),
            Moved::Done
        );
        assert_eq!(
            board.entries("g").await.unwrap()[0].state,
            EntryState::Claimed
        );
    }

    #[tokio::test]
    async fn pruning_keeps_old_unfinished_work_of_an_open_group() {
        let board = board().await;
        board.open_group("g", "goal", "boss").await.unwrap();
        let open = board
            .post("g", "a", EVERYONE, Kind::Task, "still to do")
            .await
            .unwrap();
        let done = board
            .post("g", "a", EVERYONE, Kind::Task, "finished long ago")
            .await
            .unwrap();
        board
            .move_entry("g", done, "a", EntryState::Done)
            .await
            .unwrap();

        board.prune("9999-01-01").await.unwrap();

        let left = board.entries("g").await.unwrap();
        assert_eq!(left.iter().map(|e| e.id).collect::<Vec<_>>(), vec![open]);
    }

    #[tokio::test]
    async fn an_entry_cannot_be_touched_from_another_group() {
        let board = board().await;
        board.open_group("g", "goal", "boss").await.unwrap();
        board.open_group("other", "goal", "boss").await.unwrap();
        let id = board
            .post("g", "a", EVERYONE, Kind::Task, "read the logs")
            .await
            .unwrap();

        assert!(
            board
                .move_entry("other", id, "boss", EntryState::Done)
                .await
                .unwrap()
                == Moved::NoSuchEntry,
            "a stranger closed another group's entry"
        );
    }

    #[tokio::test]
    async fn every_expansion_leaves_a_record_naming_who_decided() {
        let board = board().await;
        board
            .audit(
                "agent-a",
                "shell_executor",
                "needs to read a log",
                "granted",
                "user",
            )
            .await
            .unwrap();

        let written = board.expansions().await.unwrap();
        assert_eq!(written.len(), 1);
        assert!(written[0].contains("granted by user"), "{:?}", written);
        assert!(written[0].contains("shell_executor"));
    }

    #[test]
    fn an_entry_addressed_to_everyone_reaches_everyone() {
        let entry = Entry {
            id: 1,
            group_id: "g".to_string(),
            author: "a".to_string(),
            addressee: EVERYONE.to_string(),
            kind: Kind::Task,
            body: "x".to_string(),
            state: EntryState::Open,
            created_at: String::new(),
            owner: String::new(),
        };

        assert!(entry.meant_for("anyone", None));
    }

    #[test]
    fn an_entry_addressed_to_a_role_reaches_whoever_holds_it() {
        let entry = Entry {
            id: 1,
            group_id: "g".to_string(),
            author: "a".to_string(),
            addressee: "researcher".to_string(),
            kind: Kind::Task,
            body: "x".to_string(),
            state: EntryState::Open,
            created_at: String::new(),
            owner: String::new(),
        };

        assert!(entry.meant_for("someone", Some("researcher")));
        assert!(!entry.meant_for("someone", Some("writer")));
        assert!(!entry.meant_for("someone", None));
    }

    #[test]
    fn a_kind_the_model_invented_is_refused_rather_than_guessed() {
        assert_eq!(Kind::parse("finding"), Some(Kind::Finding));
        assert_eq!(Kind::parse("  DECISION "), Some(Kind::Decision));
        assert_eq!(Kind::parse("gossip"), None);
    }

    #[test]
    fn an_empty_board_says_so() {
        assert_eq!(as_text(&[], "me", None), "the board is empty");
    }
}
