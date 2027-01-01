//! Expired artifact, staging lease, and unreferenced blob garbage collection.

use super::{db_err, ShareStore, BLOBS_DIR, STAGING_DIR, STAGING_TTL};
use axome_protocol::rpc::WireError;
use chrono::Utc;
use rusqlite::{params, Connection, TransactionBehavior};
use std::{collections::HashSet, fs, time::SystemTime};

/// Summary returned by [`ShareStore::gc`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GcReport {
    pub expired_artifacts: u32,
    pub removed_blobs: u32,
    pub removed_staged: u32,
}

impl ShareStore {
    /// Delete expired artifacts, sweep unreferenced blobs, and remove abandoned
    /// upload staging directories older than 30 minutes.
    pub fn gc(&self) -> Result<GcReport, WireError> {
        let snapshot_start = SystemTime::now();
        let _gc_guard = self.lock_gc_exclusive()?;

        let now = Utc::now();
        let now_str = now.to_rfc3339();
        let cutoff_unix = now.timestamp() - STAGING_TTL.as_secs() as i64;
        let cutoff_time = snapshot_start
            .checked_sub(STAGING_TTL)
            .unwrap_or(SystemTime::UNIX_EPOCH);

        let (expired_artifacts, expired_staging_ids, active_staging_ids, referenced) = {
            let mut conn = self.write_db.lock();
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db_err)?;
            let expired = tx
                .execute(
                    "DELETE FROM artifacts WHERE expires_at IS NOT NULL AND expires_at <= ?1",
                    params![now_str],
                )
                .map_err(db_err)? as u32;
            let evicted = evict_expired_staging(&tx, cutoff_unix)?;

            let mut stmt = tx
                .prepare("SELECT upload_id FROM staging_uploads")
                .map_err(db_err)?;
            let active_ids = stmt
                .query_map([], |r| r.get::<_, String>(0))
                .map_err(db_err)?
                .collect::<Result<HashSet<_>, _>>()
                .map_err(db_err)?;
            drop(stmt);

            let mut stmt = tx
                .prepare(
                    "SELECT DISTINCT blake3 FROM version_files
                     UNION
                     SELECT DISTINCT blake3 FROM staging_blobs",
                )
                .map_err(db_err)?;
            let hashes = stmt
                .query_map([], |r| r.get::<_, String>(0))
                .map_err(db_err)?
                .collect::<Result<HashSet<_>, _>>()
                .map_err(db_err)?;
            drop(stmt);

            tx.commit().map_err(db_err)?;
            (expired, evicted, active_ids, hashes)
        };

        // Prune in-memory staging map and collect stale directories, releasing lock before I/O.
        let mut stale_ids: Vec<String> = expired_staging_ids;
        {
            let mut staging = self.staging.lock();
            let mut drop_from_mem = Vec::new();
            for (upload_id, session) in staging.iter() {
                if !active_staging_ids.contains(upload_id) || session.created_at <= cutoff_time {
                    drop_from_mem.push(upload_id.clone());
                }
            }
            for id in drop_from_mem {
                staging.remove(&id);
                if !stale_ids.contains(&id) {
                    stale_ids.push(id);
                }
            }
        }

        let mut removed_staged = 0u32;
        for id in &stale_ids {
            let dir = self.staging_dir_for(id);
            if dir.exists() && fs::remove_dir_all(&dir).is_ok() {
                removed_staged += 1;
            }
        }

        // Sweep any orphaned staging directories left behind by a prior crash.
        let staging_root = self.data_dir.join(STAGING_DIR);
        if let Ok(entries) = fs::read_dir(&staging_root) {
            for entry in entries.flatten() {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().into_owned();
                if active_staging_ids.contains(&name) {
                    continue;
                }
                let old = entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .map(|t| t <= cutoff_time)
                    .unwrap_or(true);
                if old {
                    let removed = if path.is_dir() {
                        fs::remove_dir_all(&path).is_ok()
                    } else {
                        fs::remove_file(&path).is_ok()
                    };
                    if removed {
                        removed_staged += 1;
                    }
                }
            }
        }

        let mut removed_blobs = 0u32;
        let blobs_root = self.data_dir.join(BLOBS_DIR);
        if let Ok(prefixes) = fs::read_dir(&blobs_root) {
            for prefix in prefixes.flatten() {
                let prefix_path = prefix.path();
                if !prefix_path.is_dir() {
                    continue;
                }
                let mut empty = true;
                if let Ok(files) = fs::read_dir(&prefix_path) {
                    for file in files.flatten() {
                        let name = file.file_name().to_string_lossy().into_owned();
                        if referenced.contains(&name) {
                            empty = false;
                            continue;
                        }
                        // Belt-and-suspenders: never unlink a blob modified after snapshot start.
                        let newer = file
                            .metadata()
                            .and_then(|m| m.modified())
                            .is_ok_and(|modified| modified > snapshot_start);
                        if newer {
                            empty = false;
                        } else if fs::remove_file(file.path()).is_ok() {
                            removed_blobs += 1;
                        } else {
                            empty = false;
                        }
                    }
                }
                if empty {
                    let _ = fs::remove_dir(&prefix_path);
                }
            }
        }

        Ok(GcReport {
            expired_artifacts,
            removed_blobs,
            removed_staged,
        })
    }
}

pub(super) fn evict_expired_staging(
    conn: &Connection,
    cutoff_unix: i64,
) -> Result<Vec<String>, WireError> {
    let mut stmt = conn
        .prepare("SELECT upload_id FROM staging_uploads WHERE created_at <= ?1")
        .map_err(db_err)?;
    let ids = stmt
        .query_map(params![cutoff_unix], |r| r.get::<_, String>(0))
        .map_err(db_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_err)?;
    drop(stmt);
    if !ids.is_empty() {
        conn.execute(
            "DELETE FROM staging_uploads WHERE created_at <= ?1",
            params![cutoff_unix],
        )
        .map_err(db_err)?;
    }
    Ok(ids)
}
