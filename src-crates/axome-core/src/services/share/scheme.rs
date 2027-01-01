//! `artifact://` read-only scheme and content-addressed disk cache for axo sessions.

use std::fmt::Write;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use ::axo::{Scheme, SchemeContext, SchemeUrl, Target};
use async_trait::async_trait;
use axo_agent::ToolError;
use axome_protocol::share::{validate_artifact_rel_path, ArtifactDetail};

use super::ShareService;
use crate::errors::ApiError;

const ARTIFACT_CACHE_BUDGET_BYTES: u64 = 256 * 1024 * 1024;

pub(crate) const ARTIFACT_SCHEME_DOC: &str = "`artifact://`: read-only view of your published web artifacts. `read(\"artifact://\")` lists live artifacts, `read(\"artifact://<id>\")` reads metadata and file manifest, `read(\"artifact://<id>/<path>\")` reads a file. Draft edits in `local://` and use the `artifact` tool to `pull` or `publish`.";

pub(crate) struct ArtifactScheme {
    share: Arc<ShareService>,
}

impl ArtifactScheme {
    pub(crate) fn new(share: Arc<ShareService>) -> Self {
        Self { share }
    }
}

#[async_trait]
impl Scheme for ArtifactScheme {
    fn name(&self) -> &str {
        "artifact"
    }

    fn prompt_doc(&self) -> &str {
        ARTIFACT_SCHEME_DOC
    }

    async fn resolve(&self, url: &SchemeUrl, _cx: &SchemeContext) -> Result<Target, ToolError> {
        let trimmed = url.path.trim_matches('/');
        if trimmed.is_empty() {
            return Ok(Target::Virtual);
        }
        let Some((id, file_path)) = trimmed.split_once('/') else {
            self.share
                .find_artifact(None, trimmed)
                .await
                .map_err(tool_error)?;
            return Ok(Target::Virtual);
        };
        if id.is_empty() {
            return Err(ToolError("Artifact id cannot be empty".into()));
        }
        let rel = validate_artifact_rel_path(file_path)
            .map_err(ApiError::InvalidArgument)
            .map_err(tool_error)?;
        let (host_id, detail) = self
            .share
            .find_artifact(None, id)
            .await
            .map_err(tool_error)?;
        let entry = detail
            .files
            .iter()
            .find(|f| f.path == rel)
            .ok_or_else(|| ToolError(format!("Artifact file not found: {id}/{rel}")))?;
        let hash = entry.blake3.as_str();
        if hash.len() < 2 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(ToolError(format!(
                "Invalid artifact content hash for {id}/{rel}"
            )));
        }
        let ext = Path::new(&rel)
            .extension()
            .and_then(|e| e.to_str())
            .filter(|e| !e.is_empty() && e.bytes().all(|b| b.is_ascii_alphanumeric()))
            .map(|e| format!(".{e}"))
            .unwrap_or_default();
        let cache_root = self.share.dirs.cache.join("artifacts");
        let cache_path = cache_root
            .join(&host_id)
            .join(&hash[..2])
            .join(format!("{hash}{ext}"));
        if !tokio::fs::try_exists(&cache_path).await.unwrap_or(false) {
            let file = self
                .share
                .backend
                .read_artifact_file(&host_id, id, &rel)
                .await
                .map_err(tool_error)?;
            let target = cache_path.clone();
            let root = cache_root.clone();
            tokio::task::spawn_blocking(move || {
                write_cache_blob_atomic(&root, &target, &file.bytes)
            })
            .await
            .map_err(|err| ToolError(err.to_string()))?
            .map_err(tool_error)?;
        }
        Ok(Target::File {
            path: cache_path,
            writable: false,
        })
    }

    async fn read(&self, url: &SchemeUrl, _cx: &SchemeContext) -> Result<String, ToolError> {
        let trimmed = url.path.trim_matches('/');
        if trimmed.is_empty() {
            let artifacts = self
                .share
                .backend
                .list_artifacts(None)
                .await
                .map_err(tool_error)?;
            if artifacts.is_empty() {
                return Ok("No published artifacts.".into());
            }
            let mut out = String::from("Published artifacts:\n");
            for item in artifacts {
                let expires = item.expires_at.as_deref().unwrap_or("never");
                let _ = writeln!(
                    out,
                    "- {} — {} (v{}, {} bytes, host {}, expires {}): {}",
                    item.id,
                    item.title,
                    item.active_version,
                    item.total_bytes,
                    item.host_id,
                    expires,
                    item.url
                );
            }
            return Ok(out);
        }

        let (_, detail) = self
            .share
            .find_artifact(None, trimmed)
            .await
            .map_err(tool_error)?;
        Ok(format_artifact_detail(&detail))
    }
}

fn format_artifact_detail(detail: &ArtifactDetail) -> String {
    let s = &detail.summary;
    let mut out = format!("Artifact {} — {}\n", s.id, s.title);
    let _ = writeln!(out, "URL: {}", s.url);
    let _ = writeln!(out, "Host: {}", s.host_id);
    let _ = writeln!(out, "Active version: v{}", s.active_version);
    let _ = writeln!(
        out,
        "Size: {} bytes ({} files)",
        s.total_bytes, s.file_count
    );
    let _ = writeln!(out, "SPA fallback: {}", detail.spa_fallback);
    let _ = writeln!(out, "Password protected: {}", s.password_protected);
    let _ = writeln!(
        out,
        "Expires: {}",
        s.expires_at.as_deref().unwrap_or("never")
    );
    out.push_str("\nFiles:\n");
    for file in &detail.files {
        let entry_mark = if file.is_entry { " (entry)" } else { "" };
        let _ = writeln!(
            out,
            "- {}{} ({} bytes, {}, blake3:{})",
            file.path, entry_mark, file.size, file.content_type, file.blake3
        );
    }
    out
}

pub(super) fn tool_error(err: ApiError) -> ToolError {
    ToolError(err.to_string())
}

fn write_cache_blob_atomic(cache_root: &Path, target: &Path, bytes: &[u8]) -> Result<(), ApiError> {
    let parent = target
        .parent()
        .ok_or_else(|| ApiError::Io(format!("Invalid cache path: {}", target.display())))?;
    std::fs::create_dir_all(parent)
        .map_err(|err| ApiError::Io(format!("{}: {err}", parent.display())))?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)
        .map_err(|err| ApiError::Io(format!("{}: {err}", parent.display())))?;
    temp.write_all(bytes)
        .map_err(|err| ApiError::Io(format!("{}: {err}", target.display())))?;
    temp.as_file()
        .flush()
        .map_err(|err| ApiError::Io(format!("{}: {err}", target.display())))?;
    temp.persist(target)
        .map_err(|err| ApiError::Io(format!("{}: {}", target.display(), err.error)))?;
    prune_cache_budget(cache_root, ARTIFACT_CACHE_BUDGET_BYTES);
    Ok(())
}

fn prune_cache_budget(root: &Path, budget: u64) {
    let mut entries: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
    collect_cache_files(root, &mut entries);
    let mut total: u64 = entries.iter().map(|(_, size, _)| *size).sum();
    if total <= budget {
        return;
    }
    entries.sort_by_key(|(_, _, modified)| *modified);
    for (path, size, _) in entries {
        if total <= budget {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(size);
        }
    }
}

fn collect_cache_files(dir: &Path, out: &mut Vec<(PathBuf, u64, SystemTime)>) {
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in read_dir.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_dir() {
            collect_cache_files(&path, out);
        } else if meta.is_file() {
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            out.push((path, meta.len(), modified));
        }
    }
}

impl ShareService {
    pub(crate) fn scheme(self: &Arc<Self>) -> Arc<dyn Scheme> {
        Arc::new(ArtifactScheme::new(Arc::clone(self)))
    }
}
