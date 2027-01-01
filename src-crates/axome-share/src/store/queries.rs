//! Artifact queries, metadata/access mutations, version management, and HTTP snapshot lookup.

use super::{
    active_referenced_bytes, db_err, ensure_slug_available, invalid, not_found,
    validate::{
        expiry_from_str, expiry_to_rfc3339, expiry_to_str, generate_cookie_nonce, is_expired,
        normalize_artifact_path, parse_csp, valid_blake3,
    },
    ShareStore, SUMMARY_SELECT,
};
use crate::crypto::hash_password;
use axome_protocol::{
    rpc::WireError,
    share::{
        valid_artifact_slug, ArtifactCsp, ArtifactDetail, ArtifactExpiry, ArtifactFileEntry,
        ArtifactSummary, ArtifactVersionInfo,
    },
};
use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension, Row, TransactionBehavior};
use std::path::PathBuf;

/// Input to [`ShareStore::update_metadata`].
#[derive(Debug, Clone)]
pub struct UpdateMetadataInput {
    pub id: String,
    pub title: Option<String>,
    pub new_slug: Option<String>,
    pub expiry: Option<ArtifactExpiry>,
    pub lock_csp_self_contained: bool,
}

/// Read-only artifact snapshot used by the public HTTP server.
#[derive(Debug, Clone)]
pub struct HttpArtifact {
    pub id: String,
    pub title: String,
    pub cookie_nonce: String,
    pub csp: ArtifactCsp,
    pub spa_fallback: bool,
    pub password_hash: Option<String>,
    pub password_version: i64,
    pub files: Vec<ArtifactFileEntry>,
}

impl ShareStore {
    pub fn list(&self) -> Result<Vec<ArtifactSummary>, WireError> {
        let now_str = Utc::now().to_rfc3339();
        let conn = self.read_pool.checkout()?;
        let sql = format!(
            "SELECT {SUMMARY_SELECT}
             FROM artifacts a
             LEFT JOIN versions v
               ON v.artifact_id = a.id AND v.version = a.active_version
             WHERE a.expires_at IS NULL OR a.expires_at > ?1
             ORDER BY a.updated_at DESC, a.id ASC"
        );
        let mut stmt = conn.prepare(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map(params![now_str], |row| self.summary_from_row(row))
            .map_err(db_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
    }

    pub fn inspect(&self, id: &str) -> Result<ArtifactDetail, WireError> {
        let now_str = Utc::now().to_rfc3339();
        let conn = self.read_pool.checkout()?;
        self.load_detail_with(&conn, id, &now_str)
    }

    /// Resolve a single artifact file's wire metadata and on-disk blob path without buffering.
    pub fn inspect_for_read_file(
        &self,
        id: &str,
        path: &str,
    ) -> Result<(ArtifactFileEntry, PathBuf), WireError> {
        let normalized = normalize_artifact_path(path)?;
        let now_str = Utc::now().to_rfc3339();
        let conn = self.read_pool.checkout()?;
        let active_version = self.ensure_active_artifact(&conn, id, &now_str)?;
        let entry = conn
            .query_row(
                "SELECT path, blake3, size, content_type, is_entry
                 FROM version_files
                 WHERE artifact_id = ?1 AND version = ?2 AND path = ?3",
                params![id, active_version, normalized],
                file_entry_from_row,
            )
            .optional()
            .map_err(db_err)?
            .ok_or_else(|| not_found(format!("file '{normalized}' not found in '{id}'")))?;
        if !valid_blake3(&entry.blake3) {
            return Err(WireError::Database {
                message: format!("invalid stored blake3 digest for '{normalized}'"),
            });
        }
        let path = self.blob_path(&entry.blake3);
        Ok((entry, path))
    }

    /// Resolve all files in an artifact's active version with their on-disk blob paths.
    pub fn inspect_for_bundle(
        &self,
        id: &str,
    ) -> Result<Vec<(ArtifactFileEntry, PathBuf)>, WireError> {
        let now_str = Utc::now().to_rfc3339();
        let conn = self.read_pool.checkout()?;
        let active_version = self.ensure_active_artifact(&conn, id, &now_str)?;
        let files = load_version_files(&conn, id, active_version)?;
        let mut out = Vec::with_capacity(files.len());
        for entry in files {
            if !valid_blake3(&entry.blake3) {
                return Err(WireError::Database {
                    message: format!("invalid stored blake3 digest for '{}'", entry.path),
                });
            }
            let path = self.blob_path(&entry.blake3);
            out.push((entry, path));
        }
        Ok(out)
    }

    pub fn update_metadata(&self, input: UpdateMetadataInput) -> Result<ArtifactDetail, WireError> {
        if let Some(ref title) = input.title {
            if title.trim().is_empty() {
                return Err(invalid("artifact title must not be empty"));
            }
        }
        if input.expiry == Some(ArtifactExpiry::Never) && !self.limits.allow_never_expire {
            return Err(invalid(
                "never-expiring artifacts are disabled on this host",
            ));
        }
        if let Some(ref slug) = input.new_slug {
            valid_artifact_slug(slug).map_err(invalid)?;
        }

        let now = Utc::now();
        let now_str = now.to_rfc3339();
        let mut conn = self.write_db.lock();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_err)?;

        self.ensure_active_artifact(&tx, &input.id, &now_str)?;

        let mut current_id = input.id.clone();
        if let Some(new_slug) = input.new_slug.as_deref() {
            if new_slug != current_id {
                ensure_slug_available(&tx, new_slug, &now_str, true)?;
                let new_nonce = generate_cookie_nonce()?;
                tx.execute(
                    "UPDATE artifacts
                     SET id = ?1, custom_slug = 1, cookie_nonce = ?2,
                         password_version = password_version + 1, updated_at = ?3
                     WHERE id = ?4",
                    params![new_slug, new_nonce, now_str, current_id],
                )
                .map_err(db_err)?;
                current_id = new_slug.to_owned();
            }
        }

        if let Some(ref title) = input.title {
            tx.execute(
                "UPDATE artifacts SET title = ?1, updated_at = ?2 WHERE id = ?3",
                params![title, now_str, current_id],
            )
            .map_err(db_err)?;
        }

        if let Some(expiry) = input.expiry {
            let expires_at = expiry_to_rfc3339(now, expiry);
            let expiry_kind = expiry_to_str(expiry);
            tx.execute(
                "UPDATE artifacts SET expires_at = ?1, expiry_kind = ?2, updated_at = ?3 WHERE id = ?4",
                params![expires_at, expiry_kind, now_str, current_id],
            )
            .map_err(db_err)?;
        }

        if input.lock_csp_self_contained {
            let csp_json = serde_json::to_string(&ArtifactCsp::SelfContained).map_err(|e| {
                WireError::Internal {
                    message: e.to_string(),
                }
            })?;
            tx.execute(
                "UPDATE artifacts SET csp_json = ?1, updated_at = ?2 WHERE id = ?3",
                params![csp_json, now_str, current_id],
            )
            .map_err(db_err)?;
        }

        let detail = self.load_detail_with(&tx, &current_id, &now_str)?;
        tx.commit().map_err(db_err)?;
        Ok(detail)
    }

    /// Set or clear the artifact password. Always increments `password_version`
    /// so all existing unlock cookies are invalidated immediately.
    pub fn set_password(
        &self,
        id: &str,
        password: Option<&str>,
    ) -> Result<ArtifactDetail, WireError> {
        let new_hash = match password {
            Some("") => return Err(invalid("password must not be empty")),
            Some(pw) => Some(hash_password(pw)?),
            None => None,
        };
        let now_str = Utc::now().to_rfc3339();
        let mut conn = self.write_db.lock();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_err)?;
        self.ensure_active_artifact(&tx, id, &now_str)?;
        tx.execute(
            "UPDATE artifacts
             SET password_hash = ?1, password_version = password_version + 1, updated_at = ?2
             WHERE id = ?3",
            params![new_hash, now_str, id],
        )
        .map_err(db_err)?;
        let detail = self.load_detail_with(&tx, id, &now_str)?;
        tx.commit().map_err(db_err)?;
        Ok(detail)
    }

    pub fn set_active_version(&self, id: &str, version: u32) -> Result<ArtifactDetail, WireError> {
        let now_str = Utc::now().to_rfc3339();
        let mut conn = self.write_db.lock();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_err)?;
        self.ensure_active_artifact(&tx, id, &now_str)?;
        let exists: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM versions WHERE artifact_id = ?1 AND version = ?2",
                params![id, version],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)?;
        if exists.is_none() {
            return Err(not_found(format!(
                "version {version} not found for artifact '{id}'"
            )));
        }
        tx.execute(
            "UPDATE artifacts SET active_version = ?1, updated_at = ?2 WHERE id = ?3",
            params![version, now_str, id],
        )
        .map_err(db_err)?;
        let detail = self.load_detail_with(&tx, id, &now_str)?;
        tx.commit().map_err(db_err)?;
        Ok(detail)
    }

    pub fn drop_version(&self, id: &str, version: u32) -> Result<ArtifactDetail, WireError> {
        let now_str = Utc::now().to_rfc3339();
        let mut conn = self.write_db.lock();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_err)?;
        let active_version = self.ensure_active_artifact(&tx, id, &now_str)?;
        if version == active_version {
            return Err(invalid("cannot drop the active version"));
        }
        let deleted = tx
            .execute(
                "DELETE FROM versions WHERE artifact_id = ?1 AND version = ?2",
                params![id, version],
            )
            .map_err(db_err)?;
        if deleted == 0 {
            return Err(not_found(format!(
                "version {version} not found for artifact '{id}'"
            )));
        }
        let detail = self.load_detail_with(&tx, id, &now_str)?;
        tx.commit().map_err(db_err)?;
        Ok(detail)
    }

    pub fn revoke(&self, id: &str) -> Result<(), WireError> {
        let deleted = {
            let conn = self.write_db.lock();
            conn.execute("DELETE FROM artifacts WHERE id = ?1", params![id])
                .map_err(db_err)?
        };
        if deleted == 0 {
            return Err(not_found(format!("artifact '{id}' not found")));
        }
        Ok(())
    }

    pub fn revoke_all(&self) -> Result<u32, WireError> {
        let deleted = {
            let conn = self.write_db.lock();
            conn.execute("DELETE FROM artifacts", []).map_err(db_err)?
        };
        Ok(deleted as u32)
    }

    /// Active (non-expired) artifact count and total distinct referenced blob bytes.
    pub fn usage(&self) -> Result<(u32, u64), WireError> {
        let now_str = Utc::now().to_rfc3339();
        let conn = self.read_pool.checkout()?;
        let count: u32 = conn
            .query_row(
                "SELECT COUNT(*) FROM artifacts WHERE expires_at IS NULL OR expires_at > ?1",
                params![now_str],
                |r| r.get(0),
            )
            .map_err(db_err)?;
        let bytes = active_referenced_bytes(&conn, &now_str)?;
        Ok((count, bytes))
    }

    /// Strictly read-only lookup for the public HTTP server.
    pub fn lookup_for_http(&self, id: &str) -> Result<Option<HttpArtifact>, WireError> {
        let now_str = Utc::now().to_rfc3339();
        let conn = self.read_pool.checkout()?;
        let row = conn
            .query_row(
                "SELECT id, title, cookie_nonce, csp_json, spa_fallback, password_hash,
                        password_version, active_version
                 FROM artifacts
                 WHERE id = ?1 AND (expires_at IS NULL OR expires_at > ?2)",
                params![id, now_str],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, Option<String>>(5)?,
                        r.get::<_, i64>(6)?,
                        r.get::<_, u32>(7)?,
                    ))
                },
            )
            .optional()
            .map_err(db_err)?;
        let Some((
            id,
            title,
            cookie_nonce,
            csp_json,
            spa_fallback,
            password_hash,
            password_version,
            active_version,
        )) = row
        else {
            return Ok(None);
        };
        let files = load_version_files(&conn, &id, active_version)?;
        Ok(Some(HttpArtifact {
            id,
            title,
            cookie_nonce,
            csp: parse_csp(&csp_json)?,
            spa_fallback: spa_fallback != 0,
            password_hash,
            password_version,
            files,
        }))
    }

    pub(super) fn ensure_active_artifact(
        &self,
        conn: &Connection,
        id: &str,
        now_str: &str,
    ) -> Result<u32, WireError> {
        let row: Option<(u32, Option<String>)> = conn
            .query_row(
                "SELECT active_version, expires_at FROM artifacts WHERE id = ?1",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(db_err)?;
        let Some((active_version, expires_at)) = row else {
            return Err(not_found(format!("artifact '{id}' not found")));
        };
        if is_expired(expires_at.as_deref(), now_str) {
            return Err(not_found(format!("artifact '{id}' not found")));
        }
        Ok(active_version)
    }

    pub(super) fn load_detail_with(
        &self,
        conn: &Connection,
        id: &str,
        now_str: &str,
    ) -> Result<ArtifactDetail, WireError> {
        let sql = format!(
            "SELECT {SUMMARY_SELECT}, a.spa_fallback
             FROM artifacts a
             LEFT JOIN versions v
               ON v.artifact_id = a.id AND v.version = a.active_version
             WHERE a.id = ?1 AND (a.expires_at IS NULL OR a.expires_at > ?2)"
        );
        let row: Option<(ArtifactSummary, i64)> = conn
            .query_row(&sql, params![id, now_str], |r| {
                Ok((self.summary_from_row(r)?, r.get(15)?))
            })
            .optional()
            .map_err(db_err)?;
        let Some((summary, spa_fallback)) = row else {
            return Err(not_found(format!("artifact '{id}' not found")));
        };
        let files = load_version_files(conn, id, summary.active_version)?;
        let versions = load_versions(conn, id)?;
        Ok(ArtifactDetail {
            summary,
            spa_fallback: spa_fallback != 0,
            files,
            versions,
            retention_limit: self.limits.max_versions_per_artifact,
        })
    }

    fn summary_from_row(&self, row: &Row<'_>) -> rusqlite::Result<ArtifactSummary> {
        let id: String = row.get(0)?;
        let csp_json: String = row.get(3)?;
        let expiry_s: String = row.get(4)?;
        let csp = parse_csp(&csp_json).map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(
                3,
                rusqlite::types::Type::Text,
                format!("{e:?}").into(),
            )
        })?;
        let expiry = expiry_from_str(&expiry_s).map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(
                4,
                rusqlite::types::Type::Text,
                format!("{e:?}").into(),
            )
        })?;
        Ok(ArtifactSummary {
            host_id: String::new(),
            url: self.artifact_url(&id),
            id,
            title: row.get(1)?,
            custom_slug: row.get::<_, i64>(2)? != 0,
            csp,
            expiry,
            password_protected: row.get::<_, i64>(5)? != 0,
            active_version: row.get(6)?,
            total_bytes: row.get::<_, i64>(7)? as u64,
            file_count: row.get::<_, i64>(8)? as u32,
            project: row.get(9)?,
            publisher_machine: row.get(10)?,
            source_session_id: row.get(11)?,
            created_at: row.get(12)?,
            updated_at: row.get(13)?,
            expires_at: row.get(14)?,
        })
    }
}

fn file_entry_from_row(row: &Row<'_>) -> rusqlite::Result<ArtifactFileEntry> {
    Ok(ArtifactFileEntry {
        path: row.get(0)?,
        blake3: row.get(1)?,
        size: row.get::<_, i64>(2)? as u64,
        content_type: row.get(3)?,
        is_entry: row.get::<_, i64>(4)? != 0,
    })
}

fn load_version_files(
    conn: &Connection,
    id: &str,
    version: u32,
) -> Result<Vec<ArtifactFileEntry>, WireError> {
    let mut stmt = conn
        .prepare(
            "SELECT path, blake3, size, content_type, is_entry
             FROM version_files
             WHERE artifact_id = ?1 AND version = ?2
             ORDER BY path ASC",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map(params![id, version], file_entry_from_row)
        .map_err(db_err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
}

fn load_versions(conn: &Connection, id: &str) -> Result<Vec<ArtifactVersionInfo>, WireError> {
    let mut stmt = conn
        .prepare(
            "SELECT version, note, total_bytes, delta_bytes, file_count, created_at
             FROM versions
             WHERE artifact_id = ?1
             ORDER BY version DESC",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map(params![id], |r| {
            Ok(ArtifactVersionInfo {
                version: r.get(0)?,
                note: r.get(1)?,
                total_bytes: r.get::<_, i64>(2)? as u64,
                delta_bytes: r.get::<_, i64>(3)? as u64,
                file_count: r.get::<_, i64>(4)? as u32,
                created_at: r.get(5)?,
            })
        })
        .map_err(db_err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
}
