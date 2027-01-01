//! Three-step staged publish flow (`publish_begin`, `upload_blob`, `publish_commit`)
//! and version retention.

use super::{
    active_referenced_bytes, db_err, ensure_slug_available,
    gc::evict_expired_staging,
    invalid, io_err, not_found,
    validate::{
        expiry_to_rfc3339, expiry_to_str, generate_cookie_nonce, generate_slug, is_expired,
        normalize_artifact_path, valid_blake3, validate_csp,
    },
    ShareStore, MAX_CONCURRENT_STAGING_SESSIONS, STAGING_TTL,
};
use crate::crypto::hash_password;
use axome_client::peer_auth::atomic_write_private;
use axome_protocol::{
    rpc::WireError,
    share::{
        valid_artifact_slug, ArtifactCsp, ArtifactDetail, ArtifactExpiry, ArtifactFileEntry,
        PublishUploadPlan,
    },
};
use chrono::Utc;
use parking_lot::Mutex;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use std::{
    collections::{HashMap, HashSet},
    fs, io,
    time::SystemTime,
};
use uuid::Uuid;

/// Input to [`ShareStore::publish_begin`].
#[derive(Debug, Clone)]
pub struct PublishBeginInput {
    pub existing_id: Option<String>,
    pub custom_slug: Option<String>,
    pub title: String,
    pub note: Option<String>,
    pub csp: ArtifactCsp,
    pub spa_fallback: bool,
    /// Required when creating a new artifact; `None` on update preserves existing expiry.
    pub expiry: Option<ArtifactExpiry>,
    pub password: Option<String>,
    pub project: Option<String>,
    pub publisher_machine: String,
    pub source_session_id: Option<String>,
    pub files: Vec<ArtifactFileEntry>,
}

pub(super) struct StagedPublish {
    artifact_id: String,
    is_update: bool,
    custom_slug: bool,
    input: PublishBeginInput,
    total_bytes: u64,
    /// `blake3 -> size` for all unique files in this publish.
    all_blobs: HashMap<String, u64>,
    /// `blake3 -> size` for blobs not present on disk during `publish_begin`.
    missing_blobs: HashMap<String, u64>,
    uploaded: HashSet<String>,
    committing: bool,
    pub(super) created_at: SystemTime,
}

struct CommitGuard<'a> {
    staging: &'a Mutex<HashMap<String, StagedPublish>>,
    upload_id: &'a str,
    committed: bool,
}

impl Drop for CommitGuard<'_> {
    fn drop(&mut self) {
        if !self.committed {
            if let Some(session) = self.staging.lock().get_mut(self.upload_id) {
                session.committing = false;
            }
        }
    }
}

impl ShareStore {
    fn max_staged_bytes(&self) -> u64 {
        self.limits
            .max_total_bytes
            .min(self.limits.max_artifact_bytes.saturating_mul(32))
    }

    /// Step 1 of the 3-step publish flow: validate manifest, lease blobs in SQLite,
    /// and return missing BLAKE3 hashes.
    pub fn publish_begin(
        &self,
        mut input: PublishBeginInput,
    ) -> Result<PublishUploadPlan, WireError> {
        if input.title.trim().is_empty() {
            return Err(invalid("artifact title must not be empty"));
        }
        if input.password.as_deref().is_some_and(str::is_empty) {
            return Err(invalid("password must not be empty"));
        }
        if input.existing_id.is_none() && input.expiry.is_none() {
            return Err(invalid("expiry is required when publishing a new artifact"));
        }
        if input.expiry == Some(ArtifactExpiry::Never) && !self.limits.allow_never_expire {
            return Err(invalid(
                "never-expiring artifacts are disabled on this host",
            ));
        }
        validate_csp(&input.csp)?;

        if input.files.is_empty() {
            return Err(invalid("artifact must contain at least one file"));
        }
        if input.files.len() > self.limits.max_files_per_artifact as usize {
            return Err(invalid(format!(
                "artifact has {} files, exceeding limit of {}",
                input.files.len(),
                self.limits.max_files_per_artifact
            )));
        }

        let mut seen_paths = HashSet::new();
        let mut all_blobs: HashMap<String, u64> = HashMap::new();
        let mut total_bytes: u64 = 0;
        let mut entry_count = 0usize;

        for file in &mut input.files {
            file.path = normalize_artifact_path(&file.path)?;
            if !seen_paths.insert(file.path.clone()) {
                return Err(invalid(format!("duplicate file path: {}", file.path)));
            }
            if !valid_blake3(&file.blake3) {
                return Err(invalid(format!("invalid blake3 digest for {}", file.path)));
            }
            if let Some(&prev_size) = all_blobs.get(&file.blake3) {
                if prev_size != file.size {
                    return Err(invalid(format!(
                        "conflicting sizes for blake3 digest {}",
                        file.blake3
                    )));
                }
            } else {
                all_blobs.insert(file.blake3.clone(), file.size);
            }
            if file.is_entry {
                entry_count += 1;
            }
            total_bytes = total_bytes
                .checked_add(file.size)
                .ok_or_else(|| invalid("artifact total size overflow"))?;
        }

        if entry_count > 1 {
            return Err(invalid("artifact may mark at most one entry file"));
        }
        if total_bytes > self.limits.max_artifact_bytes {
            return Err(WireError::TooLarge {
                size: total_bytes,
                limit: self.limits.max_artifact_bytes,
            });
        }

        let now = Utc::now();
        let now_str = now.to_rfc3339();
        let now_unix = now.timestamp();
        let cutoff_unix = now_unix - STAGING_TTL.as_secs() as i64;
        let upload_id = Uuid::new_v4().to_string();

        // Hold shared GC lock across staging lease insert and blob existence check
        // so concurrent GC cannot unlink deduplicated blobs before we pin them.
        let _gc_guard = self.lock_gc_shared()?;

        let (artifact_id, is_update, custom_slug, evicted_ids) = {
            let mut conn = self.write_db.lock();
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db_err)?;

            let evicted_ids = evict_expired_staging(&tx, cutoff_unix)?;

            let (active_sessions, active_staged_bytes): (i64, i64) = tx
                .query_row(
                    "SELECT COUNT(*), COALESCE(SUM(total_bytes), 0) FROM staging_uploads",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .map_err(db_err)?;
            if active_sessions as usize >= MAX_CONCURRENT_STAGING_SESSIONS {
                return Err(WireError::Io {
                    message: format!(
                        "too many concurrent publish sessions (limit {MAX_CONCURRENT_STAGING_SESSIONS})"
                    ),
                });
            }
            let max_staged = self.max_staged_bytes();
            let projected_staged = (active_staged_bytes.max(0) as u64).saturating_add(total_bytes);
            if projected_staged > max_staged {
                return Err(WireError::TooLarge {
                    size: projected_staged,
                    limit: max_staged,
                });
            }

            let (artifact_id, is_update, custom_slug) =
                if let Some(existing_id) = input.existing_id.clone() {
                    if let Some(slug) = input.custom_slug.as_deref() {
                        if slug != existing_id {
                            return Err(invalid(
                                "cannot change slug during publish; use update_metadata instead",
                            ));
                        }
                    }
                    let row: Option<(i64, Option<String>)> = tx
                        .query_row(
                            "SELECT custom_slug, expires_at FROM artifacts WHERE id = ?1",
                            params![existing_id],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()
                        .map_err(db_err)?;
                    let Some((custom_slug_i, expires_at)) = row else {
                        return Err(not_found(format!("artifact '{existing_id}' not found")));
                    };
                    if is_expired(expires_at.as_deref(), &now_str) {
                        return Err(not_found(format!("artifact '{existing_id}' not found")));
                    }
                    (existing_id, true, custom_slug_i != 0)
                } else if let Some(slug) = input.custom_slug.clone() {
                    valid_artifact_slug(&slug).map_err(invalid)?;
                    ensure_slug_available(&tx, &slug, &now_str, false)?;
                    (slug, false, true)
                } else {
                    let mut candidate = generate_slug()?;
                    while tx
                        .query_row(
                            "SELECT 1 FROM artifacts WHERE id = ?1",
                            params![candidate],
                            |_| Ok(()),
                        )
                        .optional()
                        .map_err(db_err)?
                        .is_some()
                    {
                        candidate = generate_slug()?;
                    }
                    (candidate, false, false)
                };

            let used = active_referenced_bytes(&tx, &now_str)?;
            let extra = unreferenced_blob_bytes(&tx, &all_blobs)?;
            let projected = used.saturating_add(extra);
            if projected > self.limits.max_total_bytes {
                return Err(WireError::TooLarge {
                    size: projected,
                    limit: self.limits.max_total_bytes,
                });
            }

            // Record staging lease and pin every manifest hash in SQLite before checking disk.
            tx.execute(
                "INSERT INTO staging_uploads (upload_id, total_bytes, created_at)
                 VALUES (?1, ?2, ?3)",
                params![upload_id, total_bytes as i64, now_unix],
            )
            .map_err(db_err)?;
            {
                let mut stmt = tx
                    .prepare("INSERT INTO staging_blobs (upload_id, blake3) VALUES (?1, ?2)")
                    .map_err(db_err)?;
                for hash in all_blobs.keys() {
                    stmt.execute(params![upload_id, hash]).map_err(db_err)?;
                }
            }
            tx.commit().map_err(db_err)?;
            (artifact_id, is_update, custom_slug, evicted_ids)
        };

        let mut missing_blobs = HashMap::new();
        for (hash, size) in &all_blobs {
            if !self.blob_path(hash).is_file() {
                missing_blobs.insert(hash.clone(), *size);
            }
        }
        drop(_gc_guard);

        let mut missing_hashes: Vec<String> = missing_blobs.keys().cloned().collect();
        missing_hashes.sort();

        if !missing_hashes.is_empty() {
            if let Err(error) = fs::create_dir_all(self.staging_dir_for(&upload_id)) {
                let conn = self.write_db.lock();
                let _ = conn.execute(
                    "DELETE FROM staging_uploads WHERE upload_id = ?1",
                    params![upload_id],
                );
                return Err(io_err(error));
            }
        }

        {
            let mut staging = self.staging.lock();
            for evicted in &evicted_ids {
                staging.remove(evicted);
            }
            staging.insert(
                upload_id.clone(),
                StagedPublish {
                    artifact_id,
                    is_update,
                    custom_slug,
                    input,
                    total_bytes,
                    all_blobs,
                    missing_blobs,
                    uploaded: HashSet::new(),
                    committing: false,
                    created_at: SystemTime::now(),
                },
            );
        }

        for evicted in evicted_ids {
            let _ = fs::remove_dir_all(self.staging_dir_for(&evicted));
        }

        Ok(PublishUploadPlan {
            upload_id,
            missing_hashes,
            max_artifact_bytes: self.limits.max_artifact_bytes,
        })
    }

    /// Step 2 of the 3-step publish flow: verify BLAKE3 + size and stage the blob atomically.
    pub fn upload_blob(
        &self,
        upload_id: &str,
        blake3_hex: &str,
        bytes: &[u8],
    ) -> Result<(), WireError> {
        if !valid_blake3(blake3_hex) {
            return Err(invalid("invalid blake3 digest"));
        }
        let expected_size = {
            let staging = self.staging.lock();
            let Some(session) = staging.get(upload_id) else {
                return Err(not_found(format!("upload session '{upload_id}' not found")));
            };
            if session.committing {
                return Err(invalid(format!(
                    "upload '{upload_id}' is currently committing"
                )));
            }
            let Some(&size) = session.missing_blobs.get(blake3_hex) else {
                return Err(invalid(format!(
                    "blob '{blake3_hex}' is not expected for upload '{upload_id}'"
                )));
            };
            size
        };

        if bytes.len() as u64 != expected_size {
            return Err(invalid(format!(
                "blob '{blake3_hex}' size mismatch: expected {expected_size}, got {}",
                bytes.len()
            )));
        }
        let actual_hash = blake3::hash(bytes).to_hex();
        if actual_hash.as_str() != blake3_hex {
            return Err(invalid(format!(
                "blob hash mismatch: expected {blake3_hex}, got {actual_hash}"
            )));
        }

        let dir = self.staging_dir_for(upload_id);
        fs::create_dir_all(&dir).map_err(io_err)?;
        atomic_write_private(&dir, blake3_hex, bytes, false).map_err(io_err)?;

        let mut staging = self.staging.lock();
        let Some(session) = staging.get_mut(upload_id) else {
            let _ = fs::remove_file(dir.join(blake3_hex));
            return Err(not_found(format!("upload session '{upload_id}' expired")));
        };
        session.uploaded.insert(blake3_hex.to_owned());
        Ok(())
    }

    /// Step 3 of the 3-step publish flow: commit blobs and version atomically.
    pub fn publish_commit(&self, upload_id: &str) -> Result<ArtifactDetail, WireError> {
        let (artifact_id, is_update, custom_slug, input, total_bytes, all_blobs, missing_hashes) = {
            let mut staging = self.staging.lock();
            let Some(session) = staging.get_mut(upload_id) else {
                return Err(not_found(format!("upload session '{upload_id}' not found")));
            };
            if session.committing {
                return Err(invalid(format!(
                    "upload '{upload_id}' is already committing"
                )));
            }
            if session.uploaded.len() != session.missing_blobs.len() {
                let mut still_missing: Vec<_> = session
                    .missing_blobs
                    .keys()
                    .filter(|h| !session.uploaded.contains(*h))
                    .cloned()
                    .collect();
                still_missing.sort();
                return Err(invalid(format!(
                    "upload '{upload_id}' is missing {} blob(s): {}",
                    still_missing.len(),
                    still_missing.join(", ")
                )));
            }
            session.committing = true;
            (
                session.artifact_id.clone(),
                session.is_update,
                session.custom_slug,
                session.input.clone(),
                session.total_bytes,
                session.all_blobs.clone(),
                session.missing_blobs.keys().cloned().collect::<Vec<_>>(),
            )
        };

        let mut guard = CommitGuard {
            staging: &self.staging,
            upload_id,
            committed: false,
        };

        // Hash optional password outside both the DB lock and GC lock.
        let new_password_hash = match input.password.as_deref() {
            Some(pw) => Some(hash_password(pw)?),
            None => None,
        };

        // Hold shared GC lock while moving blobs into content-addressed storage and committing.
        let _gc_guard = self.lock_gc_shared()?;

        let staging_dir = self.staging_dir_for(upload_id);
        let mut lease_expired = false;
        let detail = (|| -> Result<ArtifactDetail, WireError> {
            for hash in &missing_hashes {
                let target = self.blob_path(hash);
                if !target.is_file() {
                    let parent = target.parent().expect("blob path has prefix parent");
                    fs::create_dir_all(parent).map_err(io_err)?;
                    let staged = staging_dir.join(hash);
                    if let Err(error) = fs::rename(&staged, &target) {
                        if !target.is_file() {
                            if error.kind() == io::ErrorKind::NotFound {
                                let still_leased = {
                                    let conn = self.write_db.lock();
                                    lease_present(&conn, upload_id)?
                                };
                                if !still_leased {
                                    lease_expired = true;
                                    return Err(not_found(format!(
                                        "upload session '{upload_id}' expired"
                                    )));
                                }
                            }
                            return Err(io_err(error));
                        }
                    }
                }
            }

            // Verify all referenced blobs exist on disk before committing DB state.
            for hash in all_blobs.keys() {
                if !self.blob_path(hash).is_file() {
                    return Err(WireError::Io {
                        message: format!("missing blob '{hash}' on disk"),
                    });
                }
            }

            let now = Utc::now();
            let now_str = now.to_rfc3339();
            let csp_json = serde_json::to_string(&input.csp).map_err(|e| WireError::Internal {
                message: e.to_string(),
            })?;

            let mut conn = self.write_db.lock();
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db_err)?;

            if !lease_present(&tx, upload_id)? {
                lease_expired = true;
                return Err(not_found(format!("upload session '{upload_id}' expired")));
            }

            let used = active_referenced_bytes(&tx, &now_str)?;
            let delta_bytes = unreferenced_blob_bytes(&tx, &all_blobs)?;
            let projected = used.saturating_add(delta_bytes);
            if projected > self.limits.max_total_bytes {
                return Err(WireError::TooLarge {
                    size: projected,
                    limit: self.limits.max_total_bytes,
                });
            }

            let next_version: u32 = if is_update {
                self.ensure_active_artifact(&tx, &artifact_id, &now_str)?;
                let max_ver: u32 = tx
                    .query_row(
                        "SELECT COALESCE(MAX(version), 0) FROM versions WHERE artifact_id = ?1",
                        params![artifact_id],
                        |r| r.get(0),
                    )
                    .map_err(db_err)?;
                let next = max_ver + 1;

                tx.execute(
                    "UPDATE artifacts
                     SET title = ?1, active_version = ?2, csp_json = ?3,
                         spa_fallback = ?4, project = ?5, publisher_machine = ?6,
                         source_session_id = ?7, updated_at = ?8
                     WHERE id = ?9",
                    params![
                        input.title,
                        next,
                        csp_json,
                        input.spa_fallback as i64,
                        input.project,
                        input.publisher_machine,
                        input.source_session_id,
                        now_str,
                        artifact_id,
                    ],
                )
                .map_err(db_err)?;
                if let Some(pw_hash) = new_password_hash.as_deref() {
                    tx.execute(
                        "UPDATE artifacts
                         SET password_hash = ?1, password_version = password_version + 1
                         WHERE id = ?2",
                        params![pw_hash, artifact_id],
                    )
                    .map_err(db_err)?;
                }
                if let Some(expiry) = input.expiry {
                    let expires_at = expiry_to_rfc3339(now, expiry);
                    let expiry_kind = expiry_to_str(expiry);
                    tx.execute(
                        "UPDATE artifacts
                         SET expires_at = ?1, expiry_kind = ?2
                         WHERE id = ?3",
                        params![expires_at, expiry_kind, artifact_id],
                    )
                    .map_err(db_err)?;
                }
                next
            } else {
                let expiry = input
                    .expiry
                    .ok_or_else(|| invalid("expiry is required when publishing a new artifact"))?;
                let expires_at = expiry_to_rfc3339(now, expiry);
                let expiry_kind = expiry_to_str(expiry);
                ensure_slug_available(&tx, &artifact_id, &now_str, true)?;
                let cookie_nonce = generate_cookie_nonce()?;
                tx.execute(
                    "INSERT INTO artifacts (
                        id, title, custom_slug, active_version, cookie_nonce, csp_json,
                        spa_fallback, password_hash, password_version, project,
                        publisher_machine, source_session_id, created_at, updated_at,
                        expires_at, expiry_kind
                     ) VALUES (?1, ?2, ?3, 1, ?4, ?5, ?6, ?7, 0, ?8, ?9, ?10, ?11, ?11, ?12, ?13)",
                    params![
                        artifact_id,
                        input.title,
                        custom_slug as i64,
                        cookie_nonce,
                        csp_json,
                        input.spa_fallback as i64,
                        new_password_hash,
                        input.project,
                        input.publisher_machine,
                        input.source_session_id,
                        now_str,
                        expires_at,
                        expiry_kind,
                    ],
                )
                .map_err(db_err)?;
                1
            };

            tx.execute(
                "INSERT INTO versions (artifact_id, version, note, total_bytes, delta_bytes, file_count, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    artifact_id,
                    next_version,
                    input.note,
                    total_bytes as i64,
                    delta_bytes as i64,
                    input.files.len() as i64,
                    now_str,
                ],
            )
            .map_err(db_err)?;

            {
                let mut stmt = tx
                    .prepare(
                        "INSERT INTO version_files (artifact_id, version, path, blake3, size, content_type, is_entry)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    )
                    .map_err(db_err)?;
                for file in &input.files {
                    stmt.execute(params![
                        artifact_id,
                        next_version,
                        file.path,
                        file.blake3,
                        file.size as i64,
                        file.content_type,
                        file.is_entry as i64,
                    ])
                    .map_err(db_err)?;
                }
            }

            enforce_retention(
                &tx,
                &artifact_id,
                next_version,
                self.limits.max_versions_per_artifact,
            )?;
            tx.execute(
                "DELETE FROM staging_uploads WHERE upload_id = ?1",
                params![upload_id],
            )
            .map_err(db_err)?;
            let detail = self.load_detail_with(&tx, &artifact_id, &now_str)?;
            tx.commit().map_err(db_err)?;
            Ok(detail)
        })();

        drop(_gc_guard);

        let detail = match detail {
            Ok(detail) => detail,
            Err(error) => {
                if lease_expired {
                    guard.committed = true;
                    self.staging.lock().remove(upload_id);
                }
                return Err(error);
            }
        };

        guard.committed = true;
        self.staging.lock().remove(upload_id);
        let _ = fs::remove_dir_all(&staging_dir);

        Ok(detail)
    }
}

fn lease_present(conn: &Connection, upload_id: &str) -> Result<bool, WireError> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM staging_uploads WHERE upload_id = ?1",
            params![upload_id],
            |r| r.get::<_, i64>(0),
        )
        .optional()
        .map_err(db_err)?
        .is_some())
}

fn unreferenced_blob_bytes(
    conn: &Connection,
    blobs: &HashMap<String, u64>,
) -> Result<u64, WireError> {
    let mut stmt = conn
        .prepare("SELECT 1 FROM version_files WHERE blake3 = ?1 LIMIT 1")
        .map_err(db_err)?;
    let mut total = 0u64;
    for (hash, &size) in blobs {
        let present = stmt
            .query_row(params![hash], |_| Ok(()))
            .optional()
            .map_err(db_err)?
            .is_some();
        if !present {
            total = total.saturating_add(size);
        }
    }
    Ok(total)
}

fn enforce_retention(
    conn: &Connection,
    artifact_id: &str,
    active_version: u32,
    limit: Option<u32>,
) -> Result<(), WireError> {
    let Some(limit) = limit else {
        return Ok(());
    };
    let keep_others = limit.saturating_sub(1);
    conn.execute(
        "DELETE FROM versions
         WHERE artifact_id = ?1
           AND version != ?2
           AND version NOT IN (
               SELECT version FROM versions
               WHERE artifact_id = ?1 AND version != ?2
               ORDER BY version DESC
               LIMIT ?3
           )",
        params![artifact_id, active_version, keep_others],
    )
    .map_err(db_err)?;
    Ok(())
}
