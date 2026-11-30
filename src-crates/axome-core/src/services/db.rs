use parking_lot::{Mutex, MutexGuard};
use refinery::embed_migrations;
use rusqlite::Connection;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use tracing::{info, warn};

embed_migrations!("migrations");

/// Number of read-only connections in the pool. Four covers concurrent
/// UI fetches (app state + nix env + issue queries + git summary
/// writeback) without exhausting per-process file handles.
const READ_POOL_SIZE: usize = 4;

/// SQLite database service.
///
/// Owns one writer connection and a small pool of reader connections.
/// All connections target the same WAL-mode database file, so multiple
/// reads can run concurrently while the single writer remains
/// serialized. Refinery migrations run on the writer at startup.
///
/// API:
/// - [`Self::lock`] / [`Self::write`]; exclusive writer (use for any
///   `INSERT` / `UPDATE` / `DELETE` and any `SELECT` that must see
///   in-flight writes immediately).
/// - [`Self::read`]; least-busy reader from the pool. Use for
///   read-only queries on hot paths (app state, nix env records) so a
///   long-running write doesn't block them.
pub struct DatabaseService {
    writer: Mutex<Connection>,
    readers: Vec<Mutex<Connection>>,
    /// Round-robin starting index for the read pool; keeps read
    /// load spread across connections instead of always hammering
    /// the first one.
    read_cursor: AtomicUsize,
}

/// Open the writer connection, apply its PRAGMAs and run every pending
/// migration. Fails when the on-disk schema is incompatible with the
/// embedded migrations (refinery checksum mismatch, missing tables).
fn open_migrated(db_path: &Path) -> Result<Connection, anyhow::Error> {
    let mut writer = Connection::open(db_path)?;
    // WAL is per-database (the journal_mode pragma persists), but
    // we still issue it on every connection so a fresh file gets
    // upgraded on its first open.
    writer.execute_batch("PRAGMA journal_mode=WAL;")?;
    writer.execute_batch("PRAGMA foreign_keys=ON;")?;
    // 5s busy timeout so a concurrent writer (e.g. a second Axome
    // build sharing the file) waits briefly instead of SQLITE_BUSY.
    writer.execute_batch("PRAGMA busy_timeout=5000;")?;

    info!("Running database migrations from {:?}", db_path);
    migrations::runner().run(&mut writer)?;
    info!("Database migrations complete");
    Ok(writer)
}

impl DatabaseService {
    /// Open (or create) the database at the given path and run all
    /// pending migrations on the writer connection. An incompatible
    /// existing file is deleted and recreated: pre-release schema resets
    /// discard app state, Nix env cache, and completed-run transcripts.
    /// Project issue databases are separate and untouched here. Builds
    /// the read pool after migrations succeed.
    pub fn new(db_path: PathBuf) -> Result<Self, anyhow::Error> {
        // Ensure the parent directory exists
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let writer = match open_migrated(&db_path) {
            Ok(conn) => conn,
            Err(error) => {
                warn!(
                    "Database at {} is incompatible ({error}); recreating it",
                    db_path.display()
                );
                for suffix in ["", "-wal", "-shm"] {
                    let _ = std::fs::remove_file(format!("{}{suffix}", db_path.display()));
                }
                open_migrated(&db_path)?
            }
        };

        let mut readers = Vec::with_capacity(READ_POOL_SIZE);
        for _ in 0..READ_POOL_SIZE {
            let r = Connection::open(&db_path)?;
            r.execute_batch("PRAGMA foreign_keys=ON;")?;
            r.execute_batch("PRAGMA busy_timeout=5000;")?;
            // Reader-only hint: prevents accidental writes from a
            // misrouted query and lets SQLite skip a few WAL mode
            // checks on this connection.
            r.execute_batch("PRAGMA query_only=ON;")?;
            readers.push(Mutex::new(r));
        }

        Ok(Self {
            writer: Mutex::new(writer),
            readers,
            read_cursor: AtomicUsize::new(0),
        })
    }

    /// Acquire the writer guard. Holds the writer mutex for the
    /// guard's lifetime; keep the critical section short.
    pub fn write(&self) -> WriteGuard<'_> {
        WriteGuard {
            inner: self.writer.lock(),
        }
    }

    /// Acquire a reader guard. Round-robins through the pool, falling
    /// back to a blocking lock on the chosen connection if all are
    /// busy. Use only for read-only queries.
    pub fn read(&self) -> ReadGuard<'_> {
        let len = self.readers.len();
        let start = self.read_cursor.fetch_add(1, Ordering::Relaxed) % len;
        // Try-lock starting from the round-robin cursor; first
        // available reader wins.
        for offset in 0..len {
            let idx = (start + offset) % len;
            if let Some(g) = self.readers[idx].try_lock() {
                return ReadGuard { inner: g };
            }
        }
        // All contended; block on the cursor's pick.
        ReadGuard {
            inner: self.readers[start].lock(),
        }
    }
}

/// Writer guard. Wraps the writer mutex guard with a `.conn()`
/// accessor; pair every read-only path with [`DatabaseService::read`]
/// instead so a long writer doesn't block UI fetches.
pub struct WriteGuard<'a> {
    inner: MutexGuard<'a, Connection>,
}

impl<'a> WriteGuard<'a> {
    pub fn conn(&self) -> &Connection {
        &self.inner
    }
}

/// Reader guard; same shape as [`WriteGuard`], but the underlying
/// connection has `PRAGMA query_only=ON`. Attempting a write through
/// this guard will fail at the SQLite layer.
pub struct ReadGuard<'a> {
    inner: MutexGuard<'a, Connection>,
}

impl<'a> ReadGuard<'a> {
    pub fn conn(&self) -> &Connection {
        &self.inner
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::{
        activity_map, app_state_kv::AppStateKvService, axo::history::HistoryRow, session_index,
    };
    use axome_protocol::{folder::SavedProject, session::MessageRole};
    use chrono::{SecondsFormat, Utc};
    use serde_json::json;

    fn migrate_v8(
        catalog: Option<&str>,
        recents: Option<&str>,
    ) -> (tempfile::TempDir, DatabaseService) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db.sqlite");
        let mut conn = Connection::open(&path).unwrap();
        migrations::runner()
            .set_target(refinery::Target::Version(8))
            .run(&mut conn)
            .unwrap();
        for (key, value) in [
            ("saved_projects", catalog),
            ("recent_folders", recents),
            ("web_workbench_manifest", Some("{}")),
        ] {
            if let Some(value) = value {
                AppStateKvService::put(&conn, key, value).unwrap();
            }
        }
        conn.execute(
            "INSERT INTO completed_runs VALUES ('kept-run', 0, 0, ?1, '[]', '2025-01-02T00:00:00Z')",
            [b"transcript".as_slice()],
        )
        .unwrap();
        drop(conn);
        (dir, DatabaseService::new(path).unwrap())
    }

    fn state(db: &DatabaseService, key: &str) -> Option<String> {
        AppStateKvService::get(db.read().conn(), key).unwrap()
    }

    fn legacy_db(path: &Path, version: u32) -> Connection {
        let mut conn = Connection::open(path).unwrap();
        migrations::runner()
            .set_target(refinery::Target::Version(version))
            .run(&mut conn)
            .unwrap();
        AppStateKvService::put(&conn, "unrelated", "keep me").unwrap();
        conn
    }

    #[test]
    fn v10_keeps_axo_history_and_cacheless_archives_without_resetting_the_db() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v9.sqlite");
        let conn = legacy_db(&path, 9);
        let now = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
        conn.execute_batch(
            "PRAGMA foreign_keys=OFF;
             PRAGMA ignore_check_constraints=ON;
             INSERT INTO session_index_sources VALUES
               ('/work', 'axo', '', '2026-01-01T00:00:00Z', 'ready', 'skipped a journal'),
               ('/work', 'axo', 'duplicate', NULL, 'unexpected', x'AB'),
               ('', 'axo', '', NULL, 'ready', NULL),
               (x'01', 'axo', '', x'FF', 'error', x'FF'),
               ('/other', 'unexpected', '', NULL, 'ready', NULL);
             INSERT INTO archived_sessions VALUES
               ('axo', 'seen', '2026-01-01T00:00:00Z'),
               ('axo', 'cacheless', '2026-02-01T00:00:00Z'),
               ('unexpected', 'obsolete', '2026-03-01T00:00:00Z');",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO indexed_sessions
               (scope_folder, source_id, preset, session_id, folder_path, title, updated_at, model,
                git_branch, last_message, last_message_role, message_count)
             VALUES
               ('/work', 'axo', '', 'seen', '/work', 'kept', ?1, 'model', 'main', 'hello', 'agent', 2),
               ('/work', 'axo', 'duplicate', 'seen', '/work', 'duplicate', 'invalid', NULL, NULL, NULL, NULL, NULL),
               ('', 'axo', '', 'seen', '/work', 'unscoped duplicate', ?1, NULL, NULL, NULL, NULL, NULL),
               ('', 'axo', '', 'unscoped', '/work', 'kept too', ?1, NULL, NULL, NULL, NULL, NULL),
               ('/missing-parent', 'axo', '', 'orphaned', '/work', x'F0', 'invalid', CAST(x'FF' AS TEXT), NULL, 'bad', 'unknown', -1),
               ('/work', 'axo', '', '', '/work', NULL, ?1, NULL, NULL, NULL, NULL, NULL),
               ('/work', 'axo', '', x'AB', '/work', NULL, ?1, NULL, NULL, NULL, NULL, NULL),
               ('/work', 'axo', '', 'bad-folder', x'AB', NULL, ?1, NULL, NULL, NULL, NULL, NULL),
               ('/other', 'unexpected', '', 'obsolete', '/other', NULL, ?1, NULL, NULL, NULL, NULL, NULL)",
            [&now],
        ).unwrap();
        drop(conn);

        let db = DatabaseService::new(path).unwrap();
        assert_eq!(state(&db, "unrelated").as_deref(), Some("keep me"));
        let writer = db.write();
        let conn = writer.conn();
        let projects = activity_map::read(conn).unwrap();
        assert_eq!(projects.len(), 1);
        assert_eq!(projects[0].path, "/work");
        assert_eq!(projects[0].last_active, now);
        assert_eq!(projects[0].daily_counts.iter().sum::<u32>(), 2);

        let snapshot = session_index::load_snapshot(conn, "/work", false).unwrap();
        assert_eq!(snapshot.sessions.len(), 3);
        assert_eq!(
            snapshot.last_refreshed_at.as_deref(),
            Some("2026-01-01T00:00:00Z")
        );
        assert_eq!(snapshot.warning.as_deref(), Some("skipped a journal"));
        let seen = snapshot
            .sessions
            .iter()
            .find(|s| s.session_id == "seen")
            .unwrap();
        assert_eq!(seen.session_id, "seen");
        assert_eq!(seen.title.as_deref(), Some("kept"));
        assert_eq!(seen.model.as_deref(), Some("model"));
        assert_eq!(seen.message_count, Some(2));
        let message = seen.last_message.as_ref().unwrap();
        assert_eq!(message.text, "hello");
        assert_eq!(message.role, MessageRole::Agent);
        assert!(seen.archived);
        let orphan = snapshot
            .sessions
            .iter()
            .find(|s| s.session_id == "orphaned")
            .unwrap();
        assert_eq!(orphan.title, None);
        assert_eq!(orphan.model, None);
        assert_eq!(orphan.last_message, None);
        assert_eq!(orphan.message_count, None);

        let archive_count: i64 = conn
            .query_row("SELECT count(*) FROM archived_sessions", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(archive_count, 2);
        let archived_at: String = conn
            .query_row(
                "SELECT archived_at FROM archived_sessions WHERE session_id = 'cacheless'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(archived_at, "2026-02-01T00:00:00Z");
        session_index::commit_listing(
            conn,
            "/work",
            &now,
            &[HistoryRow {
                id: "cacheless".into(),
                ..Default::default()
            }],
            None,
        )
        .unwrap();
        let sessions = session_index::load_snapshot(conn, "/work", false)
            .unwrap()
            .sessions;
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].session_id, "cacheless");
        assert!(sessions[0].archived);

        let foreign_key_violations: i64 = conn
            .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(foreign_key_violations, 0);
        assert!(conn.execute("INSERT INTO indexed_sessions (folder_path, session_id) VALUES ('/no-parent', 'orphan')", []).is_err());
        let obsolete: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_schema AS s JOIN pragma_table_info(s.name) AS c
             WHERE s.type = 'table' AND (s.name = 'session_index_sources' OR
               c.name IN ('scope_folder', 'source_id', 'preset', 'git_branch'))",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(obsolete, 0);
    }

    #[test]
    fn v10_upgrades_an_installation_with_pre_v8_harness_data() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v7.sqlite");
        let conn = legacy_db(&path, 7);
        conn.execute_batch(
            "INSERT INTO session_index_sources VALUES
               ('/work', 'axo', '', NULL, 'ready', NULL),
               ('', 'harness:codex', '', NULL, 'ready', NULL);
             INSERT INTO indexed_sessions (scope_folder, source_id, preset, session_id, folder_path) VALUES
               ('/work', 'axo', '', 'survives', '/work'),
               ('', 'harness:codex', '', 'purged', '/work');
             INSERT INTO archived_sessions VALUES
               ('axo', 'survives', '2026-01-01T00:00:00Z'),
               ('harness:codex', 'purged', '2026-01-01T00:00:00Z');",
        ).unwrap();
        drop(conn);

        let db = DatabaseService::new(path).unwrap();
        assert_eq!(state(&db, "unrelated").as_deref(), Some("keep me"));
        let reader = db.read();
        let sessions = session_index::load_snapshot(reader.conn(), "/work", false)
            .unwrap()
            .sessions;
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].session_id, "survives");
        assert!(sessions[0].archived);
        let count: i64 = reader
            .conn()
            .query_row("SELECT count(*) FROM archived_sessions", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, 1);
        let migrated: i64 = reader
            .conn()
            .query_row(
                "SELECT count(*) FROM refinery_schema_history WHERE version BETWEEN 8 AND 10",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(migrated, 3);
    }

    fn catalog(db: &DatabaseService) -> Option<serde_json::Value> {
        AppStateKvService::get_json::<Vec<SavedProject>>(db.read().conn(), "saved_projects")
            .unwrap()
            .map(|projects| json!(projects))
    }

    const RECENTS: &str = r#"[
        {"path":"axome://alpha/repo","opened_at":"2025-01-01T01:00:00.123967+01:00"},
        {"path":"/repo","opened_at":"2025-01-01T00:00:01.01Z"},
        {"path":"axome://alpha/repo","opened_at":"2025-01-01T00:00:00.042Z"},
        {"path":"/unmatched","opened_at":"1969-12-31T23:59:59.9999Z"},
        {"path":"axome://beta/repo","opened_at":"not a timestamp"},
        {"path":"/no-zone","opened_at":"2025-01-01T00:00:00"},
        "not an object"
    ]"#;

    #[test]
    fn v9_qualifies_project_identities_and_merges_only_matching_recents() {
        let (_dir, db) = migrate_v8(
            Some(
                r#"[
                {"target":"local","path":"/repo","addedAt":10},
                {"target":"local","path":"axome://alpha/repo","addedAt":30},
                {"target":"beta","path":"/repo","addedAt":40},
                {"target":"alpha","path":"/repo","addedAt":20},
                {"target":"local","path":"axome://alpha//other","addedAt":50},
                {"target":"beta","path":"relative","addedAt":60},
                {"target":"local","path":"/wrong-type","addedAt":"0"},
                {"target":"local","path":"/out-of-range","addedAt":9223372036854775808},
                "not an object"
            ]"#,
            ),
            Some(RECENTS),
        );
        assert_eq!(
            catalog(&db),
            Some(json!([
                {"path":"/repo", "addedAt":10, "lastOpenedAt":1_735_689_601_010_i64},
                {"path":"axome://alpha/repo", "addedAt":20, "lastOpenedAt":1_735_689_600_123_i64},
                {"path":"axome://beta/repo", "addedAt":40, "lastOpenedAt":40},
                {"path":"axome://alpha//other", "addedAt":50, "lastOpenedAt":50},
                {"path":"axome://beta/relative", "addedAt":60, "lastOpenedAt":60}
            ]))
        );
        assert_eq!(state(&db, "recent_folders"), None);
        assert_eq!(state(&db, "web_workbench_manifest"), None);
    }

    #[test]
    fn v9_seeds_from_recents_only_when_the_catalog_is_absent() {
        let (_dir, db) = migrate_v8(None, Some(RECENTS));
        assert_eq!(
            catalog(&db),
            Some(json!([
                {"path":"axome://alpha/repo", "addedAt":1_735_689_600_042_i64, "lastOpenedAt":1_735_689_600_123_i64},
                {"path":"/repo", "addedAt":1_735_689_601_010_i64, "lastOpenedAt":1_735_689_601_010_i64},
                {"path":"/unmatched", "addedAt":-1, "lastOpenedAt":-1}
            ]))
        );
        assert_eq!(state(&db, "recent_folders"), None);

        let (_dir, db) = migrate_v8(Some("[]"), Some(RECENTS));
        assert_eq!(catalog(&db), Some(json!([])));
        assert_eq!(state(&db, "recent_folders"), None);

        let (_dir, db) = migrate_v8(None, Some("not valid JSON"));
        assert_eq!(catalog(&db), None);
        assert_eq!(state(&db, "recent_folders"), None);
    }

    #[test]
    fn v9_malformed_catalog_preserves_the_database() {
        for malformed in ["{broken", "{}", r#""not an array""#] {
            let (_dir, db) = migrate_v8(Some(malformed), Some(RECENTS));
            assert_eq!(state(&db, "saved_projects").as_deref(), Some(malformed));
            assert_eq!(state(&db, "recent_folders"), None);
            assert_eq!(state(&db, "web_workbench_manifest"), None);
            let transcript: Vec<u8> = db
                .read()
                .conn()
                .query_row(
                    "SELECT output FROM completed_runs WHERE run_id = 'kept-run'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(transcript, b"transcript");
        }
    }
}
