use std::path::Path;

use rusqlite::{Connection, params};

use super::library::Library;
use super::store::Loaded;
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
            "INSERT INTO kb_meta (key, value) VALUES (?1, ?2)",
            params![FINGERPRINT_KEY, fingerprint],
        )
        .map_err(failed)?;
        tx.commit().map_err(failed)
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
