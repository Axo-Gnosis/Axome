//! SQLite metadata store, content-addressed BLAKE3 blob storage, and garbage collection.

mod gc;
mod publish;
mod queries;
mod validate;

pub use gc::GcReport;
pub use publish::PublishBeginInput;
pub use queries::{HttpArtifact, UpdateMetadataInput};
pub use validate::valid_blake3;

use crate::config::ShareLimitsConfig;
use axome_protocol::rpc::WireError;
use parking_lot::Mutex;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use std::{
    collections::HashMap,
    fs::{self, OpenOptions},
    io,
    ops::Deref,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    time::Duration,
};
use validate::is_expired;

const DB_FILE: &str = "share.db";
const GC_LOCK_FILE: &str = ".gc.lock";
const BLOBS_DIR: &str = "blobs";
const STAGING_DIR: &str = "staging";
const STAGING_TTL: Duration = Duration::from_secs(30 * 60);
const MAX_CONCURRENT_STAGING_SESSIONS: usize = 32;
const READ_POOL_SIZE: usize = 4;

/// Shared column projection for `ShareStore::summary_from_row`.
const SUMMARY_SELECT: &str = "\
    a.id, a.title, a.custom_slug, a.csp_json, a.expiry_kind, \
    a.password_hash IS NOT NULL, a.active_version, \
    COALESCE(v.total_bytes, 0), COALESCE(v.file_count, 0), \
    a.project, a.publisher_machine, a.source_session_id, \
    a.created_at, a.updated_at, a.expires_at";

struct ReadPool {
    db_path: PathBuf,
    idle: Mutex<Vec<Connection>>,
}

impl ReadPool {
    fn new(db_path: PathBuf) -> anyhow::Result<Self> {
        let mut idle = Vec::with_capacity(2);
        for _ in 0..2 {
            idle.push(open_read_connection(&db_path)?);
        }
        Ok(Self {
            db_path,
            idle: Mutex::new(idle),
        })
    }

    fn checkout(&self) -> Result<ReadConn<'_>, WireError> {
        let conn = match self.idle.lock().pop() {
            Some(conn) => conn,
            None => open_read_connection(&self.db_path).map_err(|error| WireError::Database {
                message: error.to_string(),
            })?,
        };
        Ok(ReadConn {
            pool: self,
            conn: Some(conn),
        })
    }
}

struct ReadConn<'a> {
    pool: &'a ReadPool,
    conn: Option<Connection>,
}

impl Deref for ReadConn<'_> {
    type Target = Connection;

    fn deref(&self) -> &Self::Target {
        self.conn.as_ref().expect("read connection present")
    }
}

impl Drop for ReadConn<'_> {
    fn drop(&mut self) {
        if let Some(conn) = self.conn.take() {
            let mut idle = self.pool.idle.lock();
            if idle.len() < READ_POOL_SIZE {
                idle.push(conn);
            }
        }
    }
}

fn open_read_connection(db_path: &Path) -> anyhow::Result<Connection> {
    let conn = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.execute_batch(
        "PRAGMA query_only = ON;
         PRAGMA busy_timeout = 5000;",
    )?;
    Ok(conn)
}

pub struct ShareStore {
    data_dir: PathBuf,
    base_domain: String,
    limits: ShareLimitsConfig,
    write_db: Mutex<Connection>,
    read_pool: ReadPool,
    staging: Mutex<HashMap<String, publish::StagedPublish>>,
}

impl ShareStore {
    pub fn open(
        data_dir: &Path,
        base_domain: String,
        limits: ShareLimitsConfig,
    ) -> anyhow::Result<Self> {
        fs::create_dir_all(data_dir)?;
        fs::create_dir_all(data_dir.join(BLOBS_DIR))?;
        fs::create_dir_all(data_dir.join(STAGING_DIR))?;

        let db_path = data_dir.join(DB_FILE);
        let conn = Connection::open(&db_path)?;
        fs::set_permissions(&db_path, fs::Permissions::from_mode(0o600))?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;",
        )?;
        init_schema(&conn)?;

        let read_pool = ReadPool::new(db_path)?;

        Ok(Self {
            data_dir: data_dir.to_path_buf(),
            base_domain,
            limits,
            write_db: Mutex::new(conn),
            read_pool,
            staging: Mutex::new(HashMap::new()),
        })
    }

    pub fn base_domain(&self) -> &str {
        &self.base_domain
    }

    pub fn limits(&self) -> &ShareLimitsConfig {
        &self.limits
    }

    pub fn blob_path(&self, hash: &str) -> PathBuf {
        self.data_dir.join(BLOBS_DIR).join(&hash[..2]).join(hash)
    }

    fn artifact_url(&self, id: &str) -> String {
        format!("https://{id}.{}", self.base_domain)
    }

    fn staging_dir_for(&self, upload_id: &str) -> PathBuf {
        self.data_dir.join(STAGING_DIR).join(upload_id)
    }

    /// Lock ordering invariant: always acquire the cross-process GC flock
    /// (`_gc_guard`) BEFORE locking `write_db`, and never acquire `self.staging`
    /// while holding `write_db`. Drop `write_db` before pruning stale in-memory
    /// staging entries.
    fn open_gc_lock(&self) -> Result<fs::File, WireError> {
        OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .mode(0o600)
            .open(self.data_dir.join(GC_LOCK_FILE))
            .map_err(io_err)
    }

    fn lock_gc_shared(&self) -> Result<fs::File, WireError> {
        let file = self.open_gc_lock()?;
        file.lock_shared().map_err(io_err)?;
        Ok(file)
    }

    fn lock_gc_exclusive(&self) -> Result<fs::File, WireError> {
        let file = self.open_gc_lock()?;
        file.lock().map_err(io_err)?;
        Ok(file)
    }
}

/// Ensure `slug` is not held by an active artifact. When `delete_expired` is
/// `true`, remove any expired row occupying `slug` so callers can insert or
/// rename into it inside the same transaction.
fn ensure_slug_available(
    tx: &Connection,
    slug: &str,
    now_str: &str,
    delete_expired: bool,
) -> Result<(), WireError> {
    let existing: Option<Option<String>> = tx
        .query_row(
            "SELECT expires_at FROM artifacts WHERE id = ?1",
            params![slug],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_err)?;
    if let Some(expires_at) = existing {
        if !is_expired(expires_at.as_deref(), now_str) {
            return Err(WireError::ShareSlugTaken {
                message: format!("slug '{slug}' is already in use"),
                slug: slug.to_owned(),
            });
        }
        if delete_expired {
            tx.execute("DELETE FROM artifacts WHERE id = ?1", params![slug])
                .map_err(db_err)?;
        }
    }
    Ok(())
}

fn active_referenced_bytes(conn: &Connection, now_str: &str) -> Result<u64, WireError> {
    let bytes: i64 = conn
        .query_row(
            "SELECT COALESCE(SUM(size), 0) FROM (
                SELECT vf.blake3, MAX(vf.size) AS size
                FROM version_files vf
                INNER JOIN artifacts a ON a.id = vf.artifact_id
                WHERE a.expires_at IS NULL OR a.expires_at > ?1
                GROUP BY vf.blake3
            )",
            params![now_str],
            |r| r.get(0),
        )
        .map_err(db_err)?;
    Ok(bytes.max(0) as u64)
}

fn init_schema(conn: &Connection) -> anyhow::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS artifacts (
            id TEXT PRIMARY KEY,
            title TEXT NOT NULL,
            custom_slug INTEGER NOT NULL,
            active_version INTEGER NOT NULL,
            cookie_nonce TEXT NOT NULL,
            csp_json TEXT NOT NULL,
            spa_fallback INTEGER NOT NULL,
            password_hash TEXT,
            password_version INTEGER NOT NULL DEFAULT 0,
            project TEXT,
            publisher_machine TEXT NOT NULL,
            source_session_id TEXT,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL,
            expires_at TEXT,
            expiry_kind TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS versions (
            artifact_id TEXT NOT NULL REFERENCES artifacts(id) ON DELETE CASCADE ON UPDATE CASCADE,
            version INTEGER NOT NULL,
            note TEXT,
            total_bytes INTEGER NOT NULL,
            delta_bytes INTEGER NOT NULL,
            file_count INTEGER NOT NULL,
            created_at TEXT NOT NULL,
            PRIMARY KEY(artifact_id, version)
        );
        CREATE TABLE IF NOT EXISTS version_files (
            artifact_id TEXT NOT NULL,
            version INTEGER NOT NULL,
            path TEXT NOT NULL,
            blake3 TEXT NOT NULL,
            size INTEGER NOT NULL,
            content_type TEXT NOT NULL,
            is_entry INTEGER NOT NULL,
            PRIMARY KEY(artifact_id, version, path),
            FOREIGN KEY(artifact_id, version) REFERENCES versions(artifact_id, version) ON DELETE CASCADE ON UPDATE CASCADE
        );
        CREATE INDEX IF NOT EXISTS idx_version_files_blake3 ON version_files(blake3);
        CREATE TABLE IF NOT EXISTS staging_uploads (
            upload_id TEXT PRIMARY KEY,
            total_bytes INTEGER NOT NULL,
            created_at INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS staging_blobs (
            upload_id TEXT NOT NULL REFERENCES staging_uploads(upload_id) ON DELETE CASCADE,
            blake3 TEXT NOT NULL,
            PRIMARY KEY(upload_id, blake3)
        );
        CREATE INDEX IF NOT EXISTS idx_staging_blobs_blake3 ON staging_blobs(blake3);",
    )?;
    Ok(())
}

fn invalid(message: impl Into<String>) -> WireError {
    WireError::InvalidArgument {
        message: message.into(),
    }
}

fn not_found(message: impl Into<String>) -> WireError {
    WireError::NotFound {
        message: message.into(),
    }
}

fn db_err(error: rusqlite::Error) -> WireError {
    WireError::Database {
        message: error.to_string(),
    }
}

fn io_err(error: io::Error) -> WireError {
    WireError::Io {
        message: error.to_string(),
    }
}
