use std::sync::atomic::Ordering;

use chrono::Utc;
use rusqlite::params;

use super::Memory;
use crate::error::JumabekResult;

impl Memory {
    pub async fn kb_attach(&self, scope_id: &str) -> JumabekResult<bool> {
        let conn = self.conn.lock().await;
        let added = conn.execute(
            "INSERT OR IGNORE INTO session_kb (session_id, scope_id, attached_at)
             VALUES (?1, ?2, ?3)",
            params![
                self.session_id.load(Ordering::SeqCst),
                scope_id,
                Utc::now().to_rfc3339()
            ],
        )?;
        Ok(added > 0)
    }

    pub async fn kb_detach(&self, scope_id: &str) -> JumabekResult<bool> {
        let conn = self.conn.lock().await;
        let removed = conn.execute(
            "DELETE FROM session_kb WHERE session_id = ?1 AND scope_id = ?2",
            params![self.session_id.load(Ordering::SeqCst), scope_id],
        )?;
        Ok(removed > 0)
    }

    pub async fn kb_attached(&self) -> JumabekResult<Vec<String>> {
        let conn = self.conn.lock().await;
        let mut stmt = conn
            .prepare("SELECT scope_id FROM session_kb WHERE session_id = ?1 ORDER BY scope_id")?;
        let ids = stmt
            .query_map(params![self.session_id.load(Ordering::SeqCst)], |row| {
                row.get::<_, String>(0)
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(ids)
    }
}
