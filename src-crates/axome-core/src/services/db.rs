use parking_lot::{Mutex, MutexGuard};
use refinery::{embed_migrations, error::Kind};
use rusqlite::Connection;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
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
/// migration.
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

fn preserve_incompatible(db_path: &Path) -> anyhow::Result<PathBuf> {
    let seconds = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let backup = db_path.with_added_extension(format!("incompatible-{seconds}"));
    let files = ["", "-wal", "-shm"].map(|suffix| {
        let append = |path: &Path| {
            let mut name = path.as_os_str().to_owned();
            name.push(suffix);
            PathBuf::from(name)
        };
        (append(db_path), append(&backup))
    });
    for (_, target) in &files {
        anyhow::ensure!(
            !target.try_exists()?,
            "Backup already exists: {}",
            target.display()
        );
    }
    for (source, target) in files {
        if source == db_path || source.try_exists()? {
            std::fs::rename(source, target)?;
        }
    }
    Ok(backup)
}

impl DatabaseService {
    /// Open (or create) the database and run pending migrations before
    /// building the read pool.
    pub fn new(db_path: PathBuf) -> Result<Self, anyhow::Error> {
        // Ensure the parent directory exists
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let writer = match open_migrated(&db_path) {
            Ok(conn) => conn,
            Err(error) => {
                if !matches!(
                    error
                        .downcast_ref::<refinery::Error>()
                        .map(refinery::Error::kind),
                    Some(Kind::DivergentVersion(..) | Kind::MissingVersion(_))
                ) {
                    return Err(error);
                }
                // Keep the old file. The fresh DB loses pins, archive marks, app state,
                // Nix env settings and cache, completed-run transcripts and the rebuildable
                // session index. Project issue databases are separate and untouched.
                let backup = preserve_incompatible(&db_path)?;
                warn!(
                    "Moved incompatible database to {} ({error}); starting fresh",
                    backup.display()
                );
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

    #[test]
    fn unknown_applied_version_preserves_the_old_database() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db.sqlite");
        open_migrated(&path)
            .unwrap()
            .execute_batch(
                "INSERT INTO refinery_schema_history VALUES (999999, 'future', '2025-01-01T00:00:00Z', '1');",
            )
            .unwrap();

        let db = DatabaseService::new(path.clone()).unwrap();
        let backup = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|p| {
                p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .strip_prefix("db.sqlite.incompatible-")
                    .is_some_and(|seconds| seconds.parse::<u64>().is_ok())
            })
            .unwrap();
        let has_future_version = |conn: &Connection| {
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM refinery_schema_history WHERE version = 999999)",
                [],
                |row| row.get::<_, bool>(0),
            )
            .unwrap()
        };
        assert!(has_future_version(&Connection::open(backup).unwrap()));
        assert!(path.is_file());
        assert!(!has_future_version(db.read().conn()));
        db.write()
            .conn()
            .execute_batch("DELETE FROM app_state")
            .unwrap();
    }

    #[test]
    fn unopenable_database_is_left_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db.sqlite");
        std::fs::create_dir(&path).unwrap();
        let wal = dir.path().join("db.sqlite-wal");
        std::fs::write(&wal, b"untouched").unwrap();
        assert!(DatabaseService::new(path.clone()).is_err());
        assert!(path.is_dir());
        assert_eq!(std::fs::read(wal).unwrap(), b"untouched");
    }

    #[test]
    fn a_database_from_another_schema_history_is_recreated() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db.sqlite");
        Connection::open(&path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE refinery_schema_history
                   (version INT4 PRIMARY KEY, name VARCHAR(255), applied_on VARCHAR(255), checksum VARCHAR(255));
                 INSERT INTO refinery_schema_history VALUES (1, 'initial', '2025-01-01T00:00:00Z', '1');
                 CREATE TABLE app_state (stale TEXT);",
            )
            .unwrap();

        let db = DatabaseService::new(path).unwrap();
        let rows: i64 = db
            .read()
            .conn()
            .query_row(
                "SELECT count(*) FROM app_state WHERE key = 'x'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(rows, 0);
    }
}
