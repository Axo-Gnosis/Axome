// Small key/value store for app state such as window manifests and worktree
// root preferences and the project catalog. Callers own the value shapes.

use chrono::Utc;
use rusqlite::{Connection, OptionalExtension};

pub struct AppStateKvService;

impl AppStateKvService {
    pub fn get(conn: &Connection, key: &str) -> Result<Option<String>, String> {
        conn.query_row(
            "SELECT value_json FROM app_state WHERE key = ?1",
            rusqlite::params![key],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(|e| format!("app_state get failed: {}", e))
    }

    pub fn put(conn: &Connection, key: &str, value_json: &str) -> Result<(), String> {
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO app_state (key, value_json, updated_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET
               value_json = excluded.value_json,
               updated_at = excluded.updated_at",
            rusqlite::params![key, value_json, now],
        )
        .map_err(|e| format!("app_state put failed: {}", e))?;
        Ok(())
    }

    pub fn delete(conn: &Connection, key: &str) -> Result<(), String> {
        conn.execute(
            "DELETE FROM app_state WHERE key = ?1",
            rusqlite::params![key],
        )
        .map_err(|e| format!("app_state delete failed: {}", e))?;
        Ok(())
    }
}
