//! What each agent does, written down as it happens and also announced to
//! whoever is watching. The written part lets a watcher arrive late and still
//! see everything; the announcing part lets it see the rest as it comes.

use std::path::Path;

use chrono::Utc;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, broadcast};

use crate::error::JumabekResult;

const BUSY_TIMEOUT_MS: u64 = 5_000;
const LIVE_BUFFER: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    /// What the model said in a turn.
    Llm,
    /// What the agent started doing.
    Action,
    /// What came back from it.
    Result,
    /// The agent started, paused, resumed, finished, was stopped.
    Status,
    /// Something reached the agent from outside: an instruction, a report.
    Inbound,
}

impl EventKind {
    pub fn id(self) -> &'static str {
        match self {
            EventKind::Llm => "llm",
            EventKind::Action => "action",
            EventKind::Result => "result",
            EventKind::Status => "status",
            EventKind::Inbound => "inbound",
        }
    }

    pub fn parse(raw: &str) -> EventKind {
        match raw {
            "llm" => EventKind::Llm,
            "action" => EventKind::Action,
            "result" => EventKind::Result,
            "inbound" => EventKind::Inbound,
            _ => EventKind::Status,
        }
    }

    /// The steps an agent took, as opposed to what happened around it.
    pub fn is_a_step(self) -> bool {
        matches!(self, EventKind::Llm | EventKind::Action | EventKind::Result)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    pub id: i64,
    pub agent_id: String,
    pub kind: EventKind,
    pub text: String,
    pub at: String,
}

impl Event {
    pub fn line(&self) -> String {
        format!("#{} {} · {}", self.id, self.kind.id(), self.text)
    }
}

pub struct EventLog {
    conn: Mutex<Connection>,
    live: broadcast::Sender<Event>,
}

/// Everything one agent has done so far, then what it does next.
pub struct Subscription {
    pub history: Vec<Event>,
    agent_id: String,
    seen_up_to: i64,
    live: broadcast::Receiver<Event>,
}

impl Subscription {
    /// The next event for this agent, waiting for it. `None` once the log
    /// itself is gone.
    pub async fn next(&mut self) -> Option<Event> {
        loop {
            match self.live.recv().await {
                Ok(event) if event.agent_id == self.agent_id && event.id > self.seen_up_to => {
                    self.seen_up_to = event.id;
                    return Some(event);
                }
                Ok(_) => continue,
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    }
}

/// Every agent's events at once.
pub struct AllSubscription {
    pub history: Vec<Event>,
    seen_up_to: i64,
    live: broadcast::Receiver<Event>,
}

impl AllSubscription {
    pub async fn next(&mut self) -> Option<Event> {
        loop {
            match self.live.recv().await {
                Ok(event) if event.id > self.seen_up_to => {
                    self.seen_up_to = event.id;
                    return Some(event);
                }
                Ok(_) => continue,
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    }
}

impl EventLog {
    pub fn open(path: &Path) -> JumabekResult<Self> {
        let conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_millis(BUSY_TIMEOUT_MS))?;
        let (live, _) = broadcast::channel(LIVE_BUFFER);
        Ok(EventLog {
            conn: Mutex::new(conn),
            live,
        })
    }

    pub async fn record(&self, agent_id: &str, kind: EventKind, text: &str) -> Option<Event> {
        let at = Utc::now().to_rfc3339();
        let id = {
            let conn = self.conn.lock().await;
            conn.execute(
                "INSERT INTO agent_events (agent_id, kind, text, created_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![agent_id, kind.id(), text, at],
            )
            .ok()?;
            conn.last_insert_rowid()
        };

        let event = Event {
            id,
            agent_id: agent_id.to_string(),
            kind,
            text: text.to_string(),
            at,
        };
        // Nobody watching is not a failure.
        let _ = self.live.send(event.clone());
        Some(event)
    }

    pub async fn history(&self, agent_id: &str) -> JumabekResult<Vec<Event>> {
        self.after(agent_id, 0).await
    }

    pub async fn after(&self, agent_id: &str, after: i64) -> JumabekResult<Vec<Event>> {
        let conn = self.conn.lock().await;
        let mut stmt = conn.prepare(
            "SELECT id, agent_id, kind, text, created_at FROM agent_events
              WHERE agent_id = ?1 AND id > ?2 ORDER BY id",
        )?;
        let rows = stmt
            .query_map(params![agent_id, after], |row| {
                let kind: String = row.get(2)?;
                Ok(Event {
                    id: row.get(0)?,
                    agent_id: row.get(1)?,
                    kind: EventKind::parse(&kind),
                    text: row.get(3)?,
                    at: row.get(4)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// The last `count` events of every agent, oldest first, then what happens
    /// next anywhere. Opened before it is read, like `subscribe`.
    pub async fn subscribe_all(&self, count: usize) -> JumabekResult<AllSubscription> {
        let live = self.live.subscribe();
        let conn = self.conn.lock().await;
        let mut stmt = conn.prepare(
            "SELECT id, agent_id, kind, text, created_at FROM agent_events
              ORDER BY id DESC LIMIT ?1",
        )?;
        let mut history = stmt
            .query_map(params![count as i64], |row| {
                let kind: String = row.get(2)?;
                Ok(Event {
                    id: row.get(0)?,
                    agent_id: row.get(1)?,
                    kind: EventKind::parse(&kind),
                    text: row.get(3)?,
                    at: row.get(4)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        history.reverse();
        let seen_up_to = history.last().map(|event| event.id).unwrap_or(0);

        Ok(AllSubscription {
            history,
            seen_up_to,
            live,
        })
    }

    /// Forgets events of agents long over, and all but the newest `keep` of
    /// any one agent. Returns how many went.
    pub async fn prune(&self, older_than: &str, keep: usize) -> JumabekResult<usize> {
        let conn = self.conn.lock().await;
        let old = conn.execute(
            "DELETE FROM agent_events WHERE created_at < ?1
               AND agent_id IN (SELECT agent_id FROM agents WHERE ended_at IS NOT NULL)",
            params![older_than],
        )?;
        let surplus = conn.execute(
            "DELETE FROM agent_events WHERE id IN (
                 SELECT e.id FROM agent_events e
                  WHERE (SELECT count(*) FROM agent_events x
                          WHERE x.agent_id = e.agent_id AND x.id > e.id) >= ?1)",
            params![keep as i64],
        )?;
        Ok(old + surplus)
    }

    /// The history first, then the live events. The live end is opened before
    /// the history is read, so nothing falls in the gap between them, and an
    /// event that is in both is only given once.
    pub async fn subscribe(&self, agent_id: &str) -> JumabekResult<Subscription> {
        let live = self.live.subscribe();
        let history = self.history(agent_id).await?;
        let seen_up_to = history.last().map(|event| event.id).unwrap_or(0);

        Ok(Subscription {
            history,
            agent_id: agent_id.to_string(),
            seen_up_to,
            live,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn log() -> EventLog {
        let file = std::env::temp_dir().join(format!("events-{}.db", uuid::Uuid::new_v4()));
        let conn = Connection::open(&file).expect("open");
        conn.execute_batch(crate::memory::schema::SCHEMA)
            .expect("schema");
        drop(conn);
        EventLog::open(&file).expect("log")
    }

    #[tokio::test]
    async fn a_watcher_gets_what_already_happened_and_then_what_happens_next() {
        let log = log().await;
        log.record("a", EventKind::Action, "read the logs").await;
        log.record("a", EventKind::Result, "41 files").await;

        let mut watching = log.subscribe("a").await.unwrap();
        assert_eq!(watching.history.len(), 2, "the past was not replayed");

        log.record("a", EventKind::Llm, "now summarising").await;
        let next = tokio::time::timeout(std::time::Duration::from_secs(2), watching.next())
            .await
            .expect("the live event never arrived")
            .expect("the log went away");
        assert_eq!(next.text, "now summarising");
        assert!(
            next.id > watching.history[1].id,
            "the live event repeated an old one"
        );
    }

    #[tokio::test]
    async fn a_watcher_only_hears_the_agent_it_asked_about() {
        let log = log().await;
        let mut watching = log.subscribe("a").await.unwrap();

        log.record("b", EventKind::Action, "somebody else").await;
        log.record("a", EventKind::Action, "mine").await;

        let next = tokio::time::timeout(std::time::Duration::from_secs(2), watching.next())
            .await
            .expect("nothing arrived")
            .unwrap();
        assert_eq!(next.text, "mine");
    }

    #[tokio::test]
    async fn events_are_still_there_when_the_log_is_opened_again() {
        let file = std::env::temp_dir().join(format!("events-{}.db", uuid::Uuid::new_v4()));
        let conn = Connection::open(&file).unwrap();
        conn.execute_batch(crate::memory::schema::SCHEMA).unwrap();
        drop(conn);

        EventLog::open(&file)
            .unwrap()
            .record("a", EventKind::Status, "started")
            .await;

        let reopened = EventLog::open(&file).unwrap();
        assert_eq!(reopened.history("a").await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn only_the_steps_after_a_point_are_asked_for_when_a_point_is_given() {
        let log = log().await;
        let first = log
            .record("a", EventKind::Action, "one")
            .await
            .expect("recorded");
        log.record("a", EventKind::Result, "two").await;

        let later = log.after("a", first.id).await.unwrap();
        assert_eq!(later.len(), 1);
        assert_eq!(later[0].text, "two");
    }

    #[test]
    fn what_an_agent_did_is_told_apart_from_what_happened_around_it() {
        assert!(EventKind::Action.is_a_step());
        assert!(EventKind::Result.is_a_step());
        assert!(EventKind::Llm.is_a_step());
        assert!(!EventKind::Status.is_a_step());
        assert!(!EventKind::Inbound.is_a_step());
    }
}

#[cfg(test)]
mod pruning_tests {
    use super::*;

    #[tokio::test]
    async fn an_agent_never_keeps_more_than_the_newest_of_its_events() {
        let file = std::env::temp_dir().join(format!("events-{}.db", uuid::Uuid::new_v4()));
        let conn = Connection::open(&file).unwrap();
        conn.execute_batch(crate::memory::schema::SCHEMA).unwrap();
        drop(conn);
        let log = EventLog::open(&file).unwrap();

        for n in 0..10 {
            log.record("busy", EventKind::Action, &format!("step {n}"))
                .await;
        }
        log.record("quiet", EventKind::Action, "one").await;

        let gone = log.prune("0000", 3).await.unwrap();

        assert_eq!(gone, 7);
        let kept = log.history("busy").await.unwrap();
        assert_eq!(kept.len(), 3);
        assert_eq!(
            kept[0].text, "step 7",
            "the oldest were not the ones dropped"
        );
        assert_eq!(log.history("quiet").await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_watcher_of_everybody_gets_the_tail_then_what_comes_next() {
        let file = std::env::temp_dir().join(format!("events-{}.db", uuid::Uuid::new_v4()));
        let conn = Connection::open(&file).unwrap();
        conn.execute_batch(crate::memory::schema::SCHEMA).unwrap();
        drop(conn);
        let log = EventLog::open(&file).unwrap();

        for n in 0..5 {
            log.record("a", EventKind::Action, &format!("old {n}"))
                .await;
        }
        let mut all = log.subscribe_all(2).await.unwrap();
        assert_eq!(all.history.len(), 2);
        assert_eq!(all.history[1].text, "old 4");

        log.record("b", EventKind::Result, "fresh").await;
        let next = tokio::time::timeout(std::time::Duration::from_secs(2), all.next())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(next.text, "fresh");
    }
}
