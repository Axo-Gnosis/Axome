use crate::errors::ApiError;
use std::path::{Component, Path, PathBuf};

/// Parse a routed folder path without normalizing its authority or path.
/// An ordinary filesystem path has no remote route.
pub fn split_remote_path(path: &str) -> Result<Option<(&str, &str)>, ApiError> {
    let Some(remote) = path.strip_prefix("axome://") else {
        return Ok(None);
    };
    if let Some(separator) = remote.find('/').filter(|separator| *separator > 0) {
        return Ok(Some((&remote[..separator], &remote[separator..])));
    }
    Err(ApiError::InvalidArgument(format!(
        "Invalid remote path: {path}"
    )))
}

/// Canonicalize a user-supplied folder path and require it to be a directory.
pub fn resolve_folder(path: &str) -> Result<PathBuf, ApiError> {
    let canonical = std::fs::canonicalize(path)
        .map_err(|_| ApiError::NotFound(format!("Folder not found: {path}")))?;
    if !canonical.is_dir() {
        return Err(ApiError::InvalidArgument(format!(
            "Not a directory: {path}"
        )));
    }
    Ok(canonical)
}

/// Normalize an absolute path lexically without resolving symlinks.
pub fn normalize_absolute_path(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();

    for component in path.components() {
        match component {
            Component::Prefix(prefix) => normalized.push(prefix.as_os_str()),
            Component::RootDir => normalized.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(
                    normalized.components().next_back(),
                    Some(Component::Normal(_))
                ) {
                    normalized.pop();
                }
            }
            Component::Normal(part) => normalized.push(part),
        }
    }

    normalized
}
