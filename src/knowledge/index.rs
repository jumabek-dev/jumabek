use std::collections::BTreeMap;
use std::path::Path;

use rusqlite::{Connection, OpenFlags, params};

use super::library::Library;
use super::store::Loaded;
use super::vectors::{self, StoredVector};
use crate::embedding::{from_blob, to_blob};
use crate::memory::query::{build_match_query, to_search_text};
use crate::memory::schema::KB_SCHEMA;

const FINGERPRINT_KEY: &str = "fingerprint";

pub struct Index {
    conn: Connection,
}

fn failed(e: rusqlite::Error) -> String {
    format!("the knowledge index failed: {}", e)
}

impl Index {
    pub fn open(db: &Path) -> Result<Index, String> {
        if let Some(parent) = db.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create {}: {}", parent.display(), e))?;
        }
        let conn = Connection::open(db)
            .map_err(|e| format!("cannot open the database {}: {}", db.display(), e))?;
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(failed)?;
        conn.execute_batch(KB_SCHEMA).map_err(failed)?;
        Ok(Index { conn })
    }

    fn stored_fingerprint(&self) -> Option<String> {
        self.conn
            .query_row(
                "SELECT value FROM kb_meta WHERE key = ?1",
                params![FINGERPRINT_KEY],
                |row| row.get(0),
            )
            .ok()
    }

    pub fn sync(&mut self, loaded: &Loaded) -> Result<bool, String> {
        if self.stored_fingerprint().as_deref() == Some(loaded.fingerprint.as_str()) {
            return Ok(false);
        }
        self.rebuild(&loaded.library, &loaded.fingerprint)?;
        Ok(true)
    }

    pub fn rebuild(&mut self, library: &Library, fingerprint: &str) -> Result<(), String> {
        let tx = self.conn.transaction().map_err(failed)?;
        for table in [
            "kb_scopes",
            "kb_scope_parents",
            "kb_entries",
            "kb_entry_scopes",
            "kb_fts",
            "kb_meta",
        ] {
            tx.execute(&format!("DELETE FROM {}", table), [])
                .map_err(failed)?;
        }

        for scope in library.graph.scopes() {
            tx.execute(
                "INSERT INTO kb_scopes (id, name, description, path, depth) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    scope.id,
                    scope.name,
                    scope.description,
                    library.graph.path(&scope.id),
                    library.graph.depth(&scope.id) as i64
                ],
            )
            .map_err(failed)?;
            for parent in &scope.parents {
                tx.execute(
                    "INSERT INTO kb_scope_parents (scope_id, parent_id) VALUES (?1, ?2)",
                    params![scope.id, parent],
                )
                .map_err(failed)?;
            }
        }

        for entry in library.entries.values() {
            tx.execute(
                "INSERT INTO kb_entries (id, kind, title, provenance, created, updated) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    entry.id,
                    entry.kind,
                    entry.title,
                    entry.provenance,
                    entry.created,
                    entry.updated
                ],
            )
            .map_err(failed)?;
            for scope in &entry.scopes {
                tx.execute(
                    "INSERT OR IGNORE INTO kb_entry_scopes (entry_id, scope_id) VALUES (?1, ?2)",
                    params![entry.id, scope],
                )
                .map_err(failed)?;
            }
            tx.execute(
                "INSERT INTO kb_fts (entry_id, content) VALUES (?1, ?2)",
                params![
                    entry.id,
                    to_search_text(&format!("{} {} {}", entry.title, entry.kind, entry.body))
                ],
            )
            .map_err(failed)?;
        }

        tx.execute(
            "DELETE FROM kb_vectors WHERE kind = ?1 AND id NOT IN (SELECT id FROM kb_entries)",
            params![vectors::ENTRY],
        )
        .map_err(failed)?;
        tx.execute(
            "DELETE FROM kb_vectors WHERE kind = ?1 AND id NOT IN (SELECT id FROM kb_scopes)",
            params![vectors::SCOPE],
        )
        .map_err(failed)?;

        tx.execute(
            "INSERT INTO kb_meta (key, value) VALUES (?1, ?2)",
            params![FINGERPRINT_KEY, fingerprint],
        )
        .map_err(failed)?;
        tx.commit().map_err(failed)
    }

    pub fn open_read(db: &Path) -> Option<Index> {
        if !db.exists() {
            return None;
        }
        Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .ok()
            .map(|conn| Index { conn })
    }

    pub fn vector_tags(&self, kind: &str) -> Result<BTreeMap<String, String>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, tag FROM kb_vectors WHERE kind = ?1")
            .map_err(failed)?;
        let rows = stmt
            .query_map(params![kind], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(failed)?;
        rows.collect::<Result<BTreeMap<_, _>, _>>().map_err(failed)
    }

    pub fn store_vectors(&mut self, rows: &[StoredVector]) -> Result<(), String> {
        let tx = self.conn.transaction().map_err(failed)?;
        for row in rows {
            tx.execute(
                "INSERT OR REPLACE INTO kb_vectors (kind, id, tag, vector) \
                 VALUES (?1, ?2, ?3, ?4)",
                params![row.kind, row.id, row.tag, to_blob(&row.vector)],
            )
            .map_err(failed)?;
        }
        tx.commit().map_err(failed)
    }

    pub fn read_vectors(
        &self,
        kind: &str,
        wanted: &BTreeMap<String, String>,
    ) -> Result<Vec<(String, Vec<f32>)>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, tag, vector FROM kb_vectors WHERE kind = ?1")
            .map_err(failed)?;
        let rows = stmt
            .query_map(params![kind], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Vec<u8>>(2)?,
                ))
            })
            .map_err(failed)?;
        let mut found = Vec::new();
        for row in rows {
            let (id, tag, blob) = row.map_err(failed)?;
            if wanted.get(&id) == Some(&tag) {
                found.push((id, from_blob(&blob)));
            }
        }
        Ok(found)
    }

    pub fn record_usage(&self, entry: &str, scope: &str, outcome: &str) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO kb_usage (entry_id, scope_id, outcome, created_at) \
                 VALUES (?1, ?2, ?3, ?4)",
                params![entry, scope, outcome, chrono::Utc::now().to_rfc3339()],
            )
            .map_err(failed)?;
        Ok(())
    }

    pub fn usage(&self, entry: &str) -> Result<Vec<(String, String, usize)>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT scope_id, outcome, count(*) FROM kb_usage WHERE entry_id = ?1 \
                 GROUP BY scope_id, outcome ORDER BY scope_id, outcome",
            )
            .map_err(failed)?;
        let rows = stmt
            .query_map(params![entry], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get::<_, i64>(2)? as usize))
            })
            .map_err(failed)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(failed)
    }

    pub fn all_usage(&self) -> Result<Vec<(String, String, String, usize)>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT entry_id, scope_id, outcome, count(*) FROM kb_usage \
                 GROUP BY entry_id, scope_id, outcome ORDER BY entry_id, scope_id, outcome",
            )
            .map_err(failed)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get::<_, i64>(3)? as usize,
                ))
            })
            .map_err(failed)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(failed)
    }

    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<String>, String> {
        let Some(matching) = build_match_query(query) else {
            return Ok(Vec::new());
        };
        let mut stmt = self
            .conn
            .prepare(
                "SELECT e.id FROM kb_fts \
                 JOIN kb_entries e ON e.id = kb_fts.entry_id \
                 WHERE kb_fts MATCH ?1 ORDER BY rank LIMIT ?2",
            )
            .map_err(failed)?;
        let rows = stmt
            .query_map(params![matching, limit as i64], |row| row.get(0))
            .map_err(failed)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(failed)
    }

    #[cfg(test)]
    pub fn dump(&self) -> Vec<String> {
        let queries = [
            "SELECT id || '|' || name || '|' || description || '|' || path || '|' || depth FROM kb_scopes",
            "SELECT scope_id || '>' || parent_id FROM kb_scope_parents",
            "SELECT id || '|' || kind || '|' || title || '|' || provenance || '|' || created || '|' || updated FROM kb_entries",
            "SELECT entry_id || '@' || scope_id FROM kb_entry_scopes",
            "SELECT entry_id || '~' || content FROM kb_fts",
        ];
        let mut rows = Vec::new();
        for query in queries {
            let mut stmt = self.conn.prepare(query).unwrap();
            let found = stmt
                .query_map([], |row| row.get::<_, String>(0))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            rows.extend(found);
        }
        rows.sort();
        rows
    }
}
