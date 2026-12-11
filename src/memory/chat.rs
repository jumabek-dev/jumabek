use rusqlite::params;

use super::Memory;
use crate::error::JumabekResult;

pub const INDEX: &str = "CREATE INDEX IF NOT EXISTS idx_messages_chat
     ON messages(id) WHERE kind IN ('said', 'reply');";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Said,
    Reply,
    Call,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Said => "said",
            Kind::Reply => "reply",
            Kind::Call => "call",
        }
    }

    fn parse(text: &str) -> Option<Kind> {
        match text {
            "said" => Some(Kind::Said),
            "reply" => Some(Kind::Reply),
            "call" => Some(Kind::Call),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatRow {
    pub id: i64,
    pub kind: Kind,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatPage {
    pub rows: Vec<ChatRow>,
    pub has_more: bool,
}

impl Memory {
    pub async fn chat_before(&self, before: Option<i64>, limit: usize) -> JumabekResult<ChatPage> {
        let conn = self.conn.lock().await;
        let bound = before.unwrap_or(i64::MAX);

        let mut stmt = conn.prepare(
            "SELECT id, kind, content
               FROM messages
              WHERE kind IN ('said', 'reply')
                AND hidden = 0
                AND parent_task_id IS NULL
                AND id < ?1
              ORDER BY id DESC
              LIMIT ?2",
        )?;
        let mut replies = stmt
            .query_map(params![bound, limit as i64 + 1], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let has_more = replies.len() > limit;
        replies.truncate(limit);
        replies.reverse();

        let Some(oldest) = replies.first().map(|(id, _, _)| *id) else {
            return Ok(ChatPage {
                rows: vec![],
                has_more: false,
            });
        };

        let mut stmt = conn.prepare(
            "SELECT id, label
               FROM messages
              WHERE kind = 'call'
                AND hidden = 0
                AND label IS NOT NULL
                AND id > ?1
                AND id < ?2",
        )?;
        let calls = stmt
            .query_map(params![oldest, bound], |row| {
                Ok(ChatRow {
                    id: row.get(0)?,
                    kind: Kind::Call,
                    text: row.get(1)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut rows: Vec<ChatRow> = replies
            .into_iter()
            .filter_map(|(id, kind, text)| {
                Some(ChatRow {
                    id,
                    kind: Kind::parse(&kind)?,
                    text,
                })
            })
            .chain(calls)
            .collect();
        rows.sort_by_key(|row| row.id);

        Ok(ChatPage { rows, has_more })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::{NewMessage, Role};

    async fn opened() -> Memory {
        let path = std::env::temp_dir().join(format!("jumabek-chat-{}.db", uuid::Uuid::new_v4()));
        Memory::open(&path, "cli").await.expect("memory")
    }

    async fn said(memory: &Memory, text: &str) -> i64 {
        memory
            .log(NewMessage::new(Role::User, text).shown_as(Some(Kind::Said)))
            .await
            .unwrap()
    }

    async fn replied(memory: &Memory, text: &str) -> i64 {
        memory
            .log(NewMessage::new(Role::Assistant, text).shown_as(Some(Kind::Reply)))
            .await
            .unwrap()
    }

    async fn called(memory: &Memory, label: &str) -> i64 {
        memory
            .log(NewMessage::new(Role::Skill, "output").call(label))
            .await
            .unwrap()
    }

    fn texts(page: &ChatPage) -> Vec<&str> {
        page.rows.iter().map(|row| row.text.as_str()).collect()
    }

    #[tokio::test]
    async fn the_first_page_is_the_newest_replies_in_chronological_order() {
        let memory = opened().await;
        for n in 1..=5 {
            said(&memory, &format!("q{n}")).await;
        }

        let page = memory.chat_before(None, 3).await.unwrap();

        assert_eq!(texts(&page), vec!["q3", "q4", "q5"]);
        assert!(page.has_more);
    }

    #[tokio::test]
    async fn a_page_before_an_id_holds_only_older_replies() {
        let memory = opened().await;
        let mut ids = vec![];
        for n in 1..=5 {
            ids.push(said(&memory, &format!("q{n}")).await);
        }

        let page = memory.chat_before(Some(ids[3]), 2).await.unwrap();

        assert_eq!(texts(&page), vec!["q2", "q3"]);
        assert!(page.has_more);
    }

    #[tokio::test]
    async fn the_last_page_says_there_is_nothing_older() {
        let memory = opened().await;
        let first = said(&memory, "q1").await;
        said(&memory, "q2").await;

        let page = memory.chat_before(Some(first + 1), 5).await.unwrap();

        assert_eq!(texts(&page), vec!["q1"]);
        assert!(!page.has_more);
    }

    #[tokio::test]
    async fn a_page_exactly_as_long_as_the_history_has_nothing_older() {
        let memory = opened().await;
        for n in 1..=3 {
            said(&memory, &format!("q{n}")).await;
        }

        let page = memory.chat_before(None, 3).await.unwrap();

        assert_eq!(page.rows.len(), 3);
        assert!(!page.has_more);
    }

    #[tokio::test]
    async fn skill_calls_do_not_count_toward_the_page_size() {
        let memory = opened().await;
        for n in 1..=4 {
            said(&memory, &format!("q{n}")).await;
            replied(&memory, &format!("a{n}")).await;
            for call in 0..6 {
                called(&memory, &format!("shell · run {call}")).await;
            }
        }

        let page = memory.chat_before(None, 4).await.unwrap();

        let replies = page
            .rows
            .iter()
            .filter(|row| row.kind != Kind::Call)
            .count();
        assert_eq!(replies, 4);
        assert_eq!(page.rows.len(), 4 + 12);
        assert!(page.has_more);
    }

    #[tokio::test]
    async fn a_skill_call_is_listed_under_the_reply_it_followed() {
        let memory = opened().await;
        said(&memory, "q1").await;
        replied(&memory, "a1").await;
        called(&memory, "shell · first").await;
        said(&memory, "q2").await;
        replied(&memory, "a2").await;
        called(&memory, "shell · second").await;

        let page = memory.chat_before(None, 10).await.unwrap();

        assert_eq!(
            texts(&page),
            vec!["q1", "a1", "shell · first", "q2", "a2", "shell · second"]
        );
    }

    #[tokio::test]
    async fn calls_of_an_older_reply_are_not_pulled_into_a_newer_page() {
        let memory = opened().await;
        replied(&memory, "old").await;
        called(&memory, "shell · old").await;
        let newest = replied(&memory, "new").await;
        called(&memory, "shell · new").await;

        let page = memory.chat_before(None, 1).await.unwrap();
        let older = memory.chat_before(Some(newest), 1).await.unwrap();

        assert_eq!(texts(&page), vec!["new", "shell · new"]);
        assert_eq!(texts(&older), vec!["old", "shell · old"]);
    }

    #[tokio::test]
    async fn a_page_taken_after_a_new_live_message_does_not_repeat_it() {
        let memory = opened().await;
        for n in 1..=4 {
            said(&memory, &format!("q{n}")).await;
        }
        let first = memory.chat_before(None, 2).await.unwrap();
        let oldest = first.rows.first().unwrap().id;
        said(&memory, "live").await;

        let second = memory.chat_before(Some(oldest), 2).await.unwrap();

        assert_eq!(texts(&first), vec!["q3", "q4"]);
        assert_eq!(texts(&second), vec!["q1", "q2"]);
    }

    #[tokio::test]
    async fn messages_of_sub_agents_and_unmarked_rows_are_absent() {
        let memory = opened().await;
        said(&memory, "mine").await;
        memory
            .log(
                NewMessage::new(Role::Assistant, "from a helper")
                    .shown_as(Some(Kind::Reply))
                    .parent(Some("parent".to_string())),
            )
            .await
            .unwrap();
        memory
            .log(NewMessage::new(Role::User, "tool result, not typed"))
            .await
            .unwrap();

        let page = memory.chat_before(None, 10).await.unwrap();

        assert_eq!(texts(&page), vec!["mine"]);
    }

    #[tokio::test]
    async fn replies_from_every_session_are_included() {
        let path = std::env::temp_dir().join(format!("jumabek-chat-{}.db", uuid::Uuid::new_v4()));
        {
            let earlier = Memory::open(&path, "cli").await.unwrap();
            said(&earlier, "yesterday").await;
        }
        let memory = Memory::open(&path, "cli").await.unwrap();
        said(&memory, "today").await;

        let page = memory.chat_before(None, 10).await.unwrap();

        assert_eq!(texts(&page), vec!["yesterday", "today"]);
    }

    #[tokio::test]
    async fn an_empty_history_gives_an_empty_final_page() {
        let memory = opened().await;

        let page = memory.chat_before(None, 20).await.unwrap();

        assert!(page.rows.is_empty());
        assert!(!page.has_more);
    }
}
