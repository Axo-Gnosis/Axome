//! Staging, HTML theme/kit baking, BLAKE3 hashing, and audit orchestration for published web
//! artifacts.

use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

use axome_protocol::browser::BrowserThemeSync;
use axome_protocol::settings::{SecretPolicy, ShareSettings};
use axome_protocol::share::{
    encode_base36_u128, validate_artifact_rel_path, ArtifactAuditFinding, ArtifactAuditReport,
    ArtifactAuditSeverity, ArtifactCsp, ArtifactFileEntry, DEFAULT_MAX_ARTIFACT_BYTES,
    DEFAULT_MAX_FILES_PER_ARTIFACT, RESERVED_UNLOCK_SEGMENT,
};

use super::audit;
use super::backend::StagedFile;
use crate::errors::ApiError;
use crate::services::browser_kit;

const SKIPPED_DIRS: &[&str] = &[".git", "node_modules", "target"];

#[derive(Debug, Clone, Copy)]
pub(crate) struct StageLimits {
    pub max_artifact_bytes: u64,
    pub max_files_per_artifact: u32,
}

impl Default for StageLimits {
    fn default() -> Self {
        Self {
            max_artifact_bytes: DEFAULT_MAX_ARTIFACT_BYTES,
            max_files_per_artifact: DEFAULT_MAX_FILES_PER_ARTIFACT,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct StagedPublish {
    pub files: Vec<StagedFile>,
    pub entries: Vec<ArtifactFileEntry>,
    pub total_bytes: u64,
    pub audit: ArtifactAuditReport,
    pub suggested_random_id: String,
}

/// Staged file payloads spilled to a private RAII temp directory while awaiting human approval,
/// keeping pending approval cards free of large in-memory byte buffers.
pub(crate) struct SpilledPublish {
    _dir: tempfile::TempDir,
    files: Vec<(ArtifactFileEntry, PathBuf)>,
}

impl SpilledPublish {
    pub(crate) fn spill(cache_dir: &Path, staged: Vec<StagedFile>) -> Result<Self, ApiError> {
        let staging_root = cache_dir.join("staging");
        fs::create_dir_all(&staging_root)
            .map_err(|err| ApiError::Io(format!("{}: {err}", staging_root.display())))?;
        let dir = tempfile::Builder::new()
            .prefix("publish-")
            .tempdir_in(&staging_root)
            .map_err(|err| ApiError::Io(format!("{}: {err}", staging_root.display())))?;
        let mut files = Vec::with_capacity(staged.len());
        for (idx, file) in staged.into_iter().enumerate() {
            let path = dir.path().join(format!("{idx}.blob"));
            fs::write(&path, &file.bytes)
                .map_err(|err| ApiError::Io(format!("{}: {err}", path.display())))?;
            files.push((file.entry, path));
        }
        Ok(Self { _dir: dir, files })
    }

    pub(crate) fn load(&self) -> Result<Vec<StagedFile>, ApiError> {
        let mut out = Vec::with_capacity(self.files.len());
        for (entry, path) in &self.files {
            let bytes =
                fs::read(path).map_err(|err| ApiError::Io(format!("{}: {err}", path.display())))?;
            out.push(StagedFile {
                entry: entry.clone(),
                bytes,
            });
        }
        Ok(out)
    }
}

fn validate_rel(rel: &str) -> Result<PathBuf, ApiError> {
    validate_artifact_rel_path(rel)
        .map(PathBuf::from)
        .map_err(ApiError::InvalidArgument)
}

fn is_env_filename(name: &str) -> bool {
    name == ".env" || name.starts_with(".env.")
}

fn is_skipped_dir_name(name: &str) -> bool {
    SKIPPED_DIRS.contains(&name) || name == RESERVED_UNLOCK_SEGMENT
}

fn blocked_source_reason(path: &Path) -> Option<String> {
    for component in path.components() {
        if let Component::Normal(seg) = component {
            let s = seg.to_string_lossy();
            if SKIPPED_DIRS.contains(&s.as_ref()) {
                return Some(format!("{s}/ is not allowed in published artifacts"));
            }
            if s == RESERVED_UNLOCK_SEGMENT {
                return Some(format!("{RESERVED_UNLOCK_SEGMENT} is reserved"));
            }
            if is_env_filename(&s) {
                return Some(".env files are not allowed in published artifacts".to_owned());
            }
        }
    }
    None
}

fn has_parent_traversal(raw: &Path) -> bool {
    raw.components()
        .any(|component| matches!(component, Component::ParentDir))
}

pub(super) fn lowercase_ext(path: &str) -> Option<String> {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
}

fn content_type_for_path(path: &str) -> &'static str {
    match lowercase_ext(path).as_deref() {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js" | "mjs") => "application/javascript; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("wasm") => "application/wasm",
        Some("txt") => "text/plain; charset=utf-8",
        Some("md") => "text/markdown; charset=utf-8",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        Some("ico") => "image/x-icon",
        Some("xml") => "application/xml; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn is_html_path(path: &str) -> bool {
    matches!(lowercase_ext(path).as_deref(), Some("html" | "htm"))
}

fn is_text_path(path: &str) -> bool {
    matches!(
        lowercase_ext(path).as_deref(),
        Some("html" | "htm" | "css" | "js" | "mjs" | "json" | "svg" | "txt" | "md" | "xml")
    )
}

fn path_to_slash_string(rel: &Path) -> String {
    rel.components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn resolve_source_path(
    source: &str,
    local_dir: &Path,
    cwd: &Path,
) -> Result<(PathBuf, PathBuf, bool), ApiError> {
    if source.is_empty() || source.contains('\0') {
        return Err(ApiError::InvalidArgument(
            "Artifact source path cannot be empty".into(),
        ));
    }

    if let Some(rest) = source.strip_prefix("local://") {
        let rel = validate_rel(rest.trim_end_matches('/'))?;
        let candidate = local_dir.join(&rel);
        let root = fs::canonicalize(local_dir).map_err(|err| {
            ApiError::NotFound(format!("Session local:// directory not found: {err}"))
        })?;
        let canonical = fs::canonicalize(&candidate).map_err(|err| {
            ApiError::NotFound(format!("Artifact source not found ({source}): {err}"))
        })?;
        if !canonical.starts_with(&root) {
            return Err(ApiError::InvalidArgument(format!(
                "Artifact source symlink escapes local:// root: {source}"
            )));
        }
        return Ok((candidate, root, false));
    }

    let raw = Path::new(source);
    if has_parent_traversal(raw) {
        return Err(ApiError::InvalidArgument(format!(
            "Artifact source path must not contain '..': {source}"
        )));
    }
    let candidate = if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        cwd.join(raw)
    };
    let cwd_root = fs::canonicalize(cwd)
        .map_err(|err| ApiError::NotFound(format!("Workspace root not found: {err}")))?;
    let canonical = fs::canonicalize(&candidate).map_err(|err| {
        ApiError::NotFound(format!("Artifact source not found ({source}): {err}"))
    })?;
    if !canonical.starts_with(&cwd_root) {
        return Err(ApiError::InvalidArgument(format!(
            "Artifact source must reside inside the workspace or local://: {source}"
        )));
    }
    let outside_local = match fs::canonicalize(local_dir) {
        Ok(local_root) => !canonical.starts_with(&local_root),
        Err(_) => true,
    };
    Ok((candidate, cwd_root, outside_local))
}

fn collect_dir_files(
    dir_root: &Path,
    current: &Path,
    visited: &mut HashSet<PathBuf>,
    max_files: u32,
    out: &mut Vec<(String, PathBuf)>,
) -> Result<(), ApiError> {
    let entries = fs::read_dir(current)
        .map_err(|err| ApiError::Io(format!("{}: {err}", current.display())))?;
    let mut items = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|err| ApiError::Io(err.to_string()))?;
        items.push(entry);
    }
    items.sort_by_key(|e| e.file_name());

    for entry in items {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)
            .map_err(|err| ApiError::Io(format!("{}: {err}", path.display())))?;
        let is_symlink = meta.file_type().is_symlink();

        let (is_dir, is_file, resolved) = if is_symlink {
            let target = fs::canonicalize(&path).map_err(|err| {
                ApiError::InvalidArgument(format!(
                    "Symlink in artifact source cannot be resolved ({}): {err}",
                    path.display()
                ))
            })?;
            if !target.starts_with(dir_root) {
                return Err(ApiError::InvalidArgument(format!(
                    "Symlink escapes source root: {}",
                    path.display()
                )));
            }
            (target.is_dir(), target.is_file(), target)
        } else {
            (meta.is_dir(), meta.is_file(), path.clone())
        };

        if is_dir {
            if is_skipped_dir_name(&name_str) {
                continue;
            }
            let canonical = if is_symlink {
                resolved
            } else {
                fs::canonicalize(&resolved)
                    .map_err(|err| ApiError::Io(format!("{}: {err}", resolved.display())))?
            };
            if !visited.insert(canonical) {
                continue;
            }
            collect_dir_files(dir_root, &path, visited, max_files, out)?;
        } else if is_file {
            if is_env_filename(&name_str) || name_str == RESERVED_UNLOCK_SEGMENT {
                continue;
            }
            if out.len() >= max_files as usize {
                return Err(ApiError::InvalidArgument(format!(
                    "Artifact exceeds maximum file count ({max_files})"
                )));
            }
            let rel = path.strip_prefix(dir_root).map_err(|_| {
                ApiError::InvalidArgument(format!(
                    "Artifact file outside source root: {}",
                    path.display()
                ))
            })?;
            out.push((path_to_slash_string(rel), resolved));
        }
    }
    Ok(())
}

fn pick_entry_index(rel_paths: &[String]) -> Option<usize> {
    if rel_paths.is_empty() {
        return None;
    }
    if let Some(pos) = rel_paths.iter().position(|p| p == "index.html") {
        return Some(pos);
    }
    let html_positions: Vec<usize> = rel_paths
        .iter()
        .enumerate()
        .filter_map(|(i, p)| is_html_path(p).then_some(i))
        .collect();
    if html_positions.len() == 1 {
        return Some(html_positions[0]);
    }
    Some(0)
}

/// Generates a 128-bit random lowercase alphanumeric identifier passing `valid_artifact_slug`.
fn generate_random_id() -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(uuid::Uuid::new_v4().as_bytes());
    hasher.update(uuid::Uuid::new_v4().as_bytes());
    let digest = hasher.finalize();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest.as_bytes()[..16]);
    encode_base36_u128(u128::from_be_bytes(bytes))
}

/// Resolves, validates, bakes (`axome-kit`/`axome-theme`), scrubs local paths, hashes with
/// BLAKE3, and audits a file or directory source before publishing.
pub(crate) fn stage_source(
    source: &str,
    local_dir: &Path,
    cwd: &Path,
    csp: &ArtifactCsp,
    settings: &ShareSettings,
    theme_sync: &BrowserThemeSync,
    limits: StageLimits,
) -> Result<StagedPublish, ApiError> {
    let (candidate, allowed_root, outside_local) = resolve_source_path(source, local_dir, cwd)?;
    let meta = fs::metadata(&candidate).map_err(|err| {
        ApiError::NotFound(format!("Artifact source not found ({source}): {err}"))
    })?;

    let mut raw_files: Vec<(String, PathBuf)> = Vec::new();
    if meta.is_file() {
        let rel_to_root = fs::canonicalize(&candidate)
            .ok()
            .and_then(|c| c.strip_prefix(&allowed_root).ok().map(Path::to_path_buf))
            .unwrap_or_else(|| candidate.clone());
        if let Some(reason) = blocked_source_reason(&rel_to_root) {
            return Err(ApiError::InvalidArgument(reason));
        }
        let file_name = candidate
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| {
                ApiError::InvalidArgument(format!("Invalid source filename: {source}"))
            })?;
        let staged_name = if is_html_path(file_name) {
            "index.html".to_owned()
        } else {
            file_name.to_owned()
        };
        validate_rel(&staged_name)?;
        raw_files.push((staged_name, candidate));
    } else if meta.is_dir() {
        let dir_root = fs::canonicalize(&candidate)
            .map_err(|err| ApiError::Io(format!("{}: {err}", candidate.display())))?;
        if let Ok(rel_to_root) = dir_root.strip_prefix(&allowed_root) {
            if let Some(reason) = blocked_source_reason(rel_to_root) {
                return Err(ApiError::InvalidArgument(reason));
            }
        }
        let mut visited = HashSet::new();
        visited.insert(dir_root.clone());
        collect_dir_files(
            &dir_root,
            &dir_root,
            &mut visited,
            limits.max_files_per_artifact,
            &mut raw_files,
        )?;
        if raw_files.is_empty() {
            return Err(ApiError::InvalidArgument(format!(
                "Artifact source directory contains no publishable files: {source}"
            )));
        }
        raw_files.sort_by(|a, b| a.0.cmp(&b.0));
    } else {
        return Err(ApiError::InvalidArgument(format!(
            "Artifact source must be a regular file or directory: {source}"
        )));
    }

    if raw_files.len() > limits.max_files_per_artifact as usize {
        return Err(ApiError::InvalidArgument(format!(
            "Artifact exceeds maximum file count ({})",
            limits.max_files_per_artifact
        )));
    }
    let mut pre_read_bytes = 0u64;
    for (_, disk_path) in &raw_files {
        let file_len = fs::metadata(disk_path)
            .map_err(|err| ApiError::Io(format!("{}: {err}", disk_path.display())))?
            .len();
        pre_read_bytes = pre_read_bytes.saturating_add(file_len);
        if pre_read_bytes > limits.max_artifact_bytes {
            return Err(ApiError::InvalidArgument(format!(
                "Artifact exceeds maximum size ({})",
                axome_protocol::share::format_bytes(limits.max_artifact_bytes)
            )));
        }
    }

    let rel_paths: Vec<String> = raw_files.iter().map(|(p, _)| p.clone()).collect();
    let entry_index = pick_entry_index(&rel_paths);
    let cwd_needles = if settings.scrub_local_paths {
        audit::build_cwd_needles(cwd)
    } else {
        Vec::new()
    };
    let home_needle = if settings.scrub_local_paths {
        std::env::var_os("HOME")
            .map(|h| h.to_string_lossy().trim_end_matches('/').to_owned())
            .filter(|h| !h.is_empty() && h != "/")
    } else {
        None
    };
    let secret_severity = match settings.secret_policy {
        SecretPolicy::HardBlock => ArtifactAuditSeverity::Block,
        SecretPolicy::WarnConfirm => ArtifactAuditSeverity::Warning,
    };

    let mut files = Vec::with_capacity(raw_files.len());
    let mut entries = Vec::with_capacity(raw_files.len());
    let mut total_bytes = 0u64;
    let mut audit = ArtifactAuditReport::default();

    for (idx, (rel_path, disk_path)) in raw_files.into_iter().enumerate() {
        validate_rel(&rel_path)?;
        let content_type = content_type_for_path(&rel_path).to_owned();
        let mut bytes = fs::read(&disk_path)
            .map_err(|err| ApiError::Io(format!("{}: {err}", disk_path.display())))?;

        if audit::is_sensitive_filename(&rel_path) {
            audit.findings.push(ArtifactAuditFinding {
                severity: secret_severity,
                kind: "sensitive_file".to_owned(),
                path: rel_path.clone(),
                detail: "Sensitive credential or key filename detected".to_owned(),
            });
        }

        if is_text_path(&rel_path) {
            bytes = match String::from_utf8(bytes) {
                Ok(mut text) => {
                    if is_html_path(&rel_path) {
                        text = browser_kit::bake_html(&text, theme_sync);
                    }
                    if settings.scrub_local_paths {
                        let (scrubbed, scrubbed_count) =
                            audit::scrub_text(text, &cwd_needles, home_needle.as_deref());
                        text = scrubbed;
                        audit.scrubbed_paths = audit.scrubbed_paths.saturating_add(scrubbed_count);
                    }
                    text.into_bytes()
                }
                Err(err) => err.into_bytes(),
            };
        }

        audit.findings.extend(audit::scan_bytes_secrets(
            &rel_path,
            &bytes,
            secret_severity,
        ));

        let hash = blake3::hash(&bytes).to_hex().to_string();
        let size = bytes.len() as u64;
        total_bytes = total_bytes.saturating_add(size);
        if total_bytes > limits.max_artifact_bytes {
            return Err(ApiError::InvalidArgument(format!(
                "Artifact exceeds maximum size ({})",
                axome_protocol::share::format_bytes(limits.max_artifact_bytes)
            )));
        }
        let entry = ArtifactFileEntry {
            path: rel_path,
            blake3: hash,
            size,
            content_type,
            is_entry: entry_index == Some(idx),
        };
        entries.push(entry.clone());
        files.push(StagedFile { entry, bytes });
    }

    if !audit.findings.is_empty() {
        audit.has_escalation = true;
        audit
            .escalation_reasons
            .push("Potential secrets or sensitive files detected".to_owned());
    }
    if *csp != ArtifactCsp::SelfContained {
        audit.has_escalation = true;
        audit
            .escalation_reasons
            .push("External CSP origins requested".to_owned());
    }
    if outside_local {
        audit.has_escalation = true;
        audit
            .escalation_reasons
            .push("Source path is outside session local:// directory".to_owned());
    }

    Ok(StagedPublish {
        files,
        entries,
        total_bytes,
        audit,
        suggested_random_id: generate_random_id(),
    })
}
