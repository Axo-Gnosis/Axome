use crate::{errors::ApiError, Host};
use axome_protocol::settings::{
    is_valid_background_id, BackgroundContent, BackgroundEntry, SettingsFileResult,
};
use std::fs::{File, Metadata, OpenOptions};
use std::io::Read;
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::time::UNIX_EPOCH;

const MAX_BACKGROUND_BYTES: u64 = 512 * 1024;
const TITLE_SCAN_BYTES: usize = 8 * 1024;
const MAX_TITLE_CHARS: usize = 80;

impl Host {
    pub fn backgrounds_list(&self) -> Result<Vec<BackgroundEntry>, ApiError> {
        self.watch_settings_paths(None);
        let dir = self.dirs.backgrounds_dir();
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Vec::new());
            }
            Err(error) => {
                return Err(ApiError::Io(format!(
                    "Failed to read backgrounds directory {}: {error}",
                    dir.display()
                )));
            }
        };

        let mut items = Vec::new();
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            let Some(id) = file_name.to_str() else {
                continue;
            };
            if !is_valid_background_id(id) {
                continue;
            }
            let path = entry.path();
            // Follow symlinks (e.g. Nix / Home Manager) and require a regular readable file.
            let Ok((file, meta)) = open_background_file(&path, id) else {
                continue;
            };
            let version = background_version(&meta);
            let name = extract_html_title(file).unwrap_or_else(|| title_from_filename(id));
            items.push(BackgroundEntry {
                id: id.to_owned(),
                name,
                version,
            });
        }

        items.sort_by(|a, b| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
                .then_with(|| a.id.cmp(&b.id))
        });

        Ok(items)
    }

    pub fn backgrounds_read(&self, id: String) -> Result<BackgroundContent, ApiError> {
        if !is_valid_background_id(&id) {
            return Err(ApiError::InvalidArgument(format!(
                "Invalid background filename: {id}"
            )));
        }
        let path = self.dirs.backgrounds_dir().join(&id);
        let (file, _) = open_background_file(&path, &id)?;
        let mut bytes = Vec::new();
        file.take(MAX_BACKGROUND_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| ApiError::Io(format!("Failed to read background {id}: {error}")))?;
        if bytes.len() as u64 > MAX_BACKGROUND_BYTES {
            return Err(size_limit_error(&id));
        }
        let html = String::from_utf8(bytes)
            .map_err(|error| ApiError::Io(format!("Background {id} is not valid UTF-8: {error}")))?;
        Ok(BackgroundContent { id, html })
    }

    pub fn backgrounds_ensure_dir(&self) -> Result<SettingsFileResult, ApiError> {
        let dir = self.dirs.backgrounds_dir();
        std::fs::create_dir_all(&dir).map_err(|error| {
            ApiError::Io(format!(
                "Failed to create backgrounds directory {}: {error}",
                dir.display()
            ))
        })?;
        Ok(SettingsFileResult {
            path: dir.to_string_lossy().into_owned(),
        })
    }
}

fn size_limit_error(id: &str) -> ApiError {
    ApiError::InvalidArgument(format!(
        "Background {id} exceeds the {} KiB size limit",
        MAX_BACKGROUND_BYTES / 1024
    ))
}

fn open_background_file(path: &Path, id: &str) -> Result<(File, Metadata), ApiError> {
    let mut options = OpenOptions::new();
    options.read(true);
    // Avoid blocking on FIFOs while still following symlinks (do not pass O_NOFOLLOW).
    #[cfg(unix)]
    options.custom_flags(libc::O_NONBLOCK);
    let file = options.open(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            ApiError::NotFound(format!("Background not found: {id}"))
        } else {
            ApiError::Io(format!("Failed to open background {id}: {error}"))
        }
    })?;
    let meta = file
        .metadata()
        .map_err(|error| ApiError::Io(format!("Failed to stat background {id}: {error}")))?;
    if !meta.is_file() {
        return Err(ApiError::InvalidArgument(format!(
            "Background is not a file: {id}"
        )));
    }
    if meta.len() > MAX_BACKGROUND_BYTES {
        return Err(size_limit_error(id));
    }
    Ok((file, meta))
}

fn background_version(meta: &Metadata) -> String {
    let mtime_nanos = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |duration| duration.as_nanos());
    #[cfg(unix)]
    {
        format!("{}:{}:{}:{}", meta.dev(), meta.ino(), meta.len(), mtime_nanos)
    }
    #[cfg(not(unix))]
    {
        format!("{}:{}", meta.len(), mtime_nanos)
    }
}

fn title_from_filename(id: &str) -> String {
    let stem = id.strip_suffix(".html").unwrap_or(id);
    let mut words = Vec::new();
    for part in stem.split(['-', '_', ' ']) {
        if part.is_empty() {
            continue;
        }
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            let mut word = first.to_uppercase().to_string();
            word.push_str(chars.as_str());
            words.push(word);
        }
    }
    if words.is_empty() {
        stem.to_owned()
    } else {
        words.join(" ")
    }
}

fn extract_html_title(file: File) -> Option<String> {
    let mut buf = Vec::new();
    file.take(TITLE_SCAN_BYTES as u64)
        .read_to_end(&mut buf)
        .ok()?;
    let slice = String::from_utf8_lossy(&buf);
    extract_title_from_str(&slice)
}

fn extract_title_from_str(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut search_from = 0;
    let start_tag = loop {
        let rel = lower[search_from..].find("<title")?;
        let candidate = search_from + rel;
        let next = candidate + "<title".len();
        if matches!(bytes.get(next), Some(b'>') | Some(b' ' | b'\t' | b'\r' | b'\n' | b'\x0c')) {
            break candidate;
        }
        search_from = next;
    };
    let after_open = html[start_tag..].find('>')? + start_tag + 1;
    let end_rel = lower[after_open..].find("</title>")?;
    let raw = &html[after_open..after_open + end_rel];
    let cleaned: String = raw
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|ch| !ch.is_control())
        .take(MAX_TITLE_CHARS)
        .collect();
    let trimmed = cleaned.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derives_display_name_from_title_or_filename() {
        assert_eq!(
            extract_title_from_str("<head><TITLE>  Rain   Ripples </TITLE></head>").as_deref(),
            Some("Rain Ripples")
        );
        assert_eq!(
            extract_title_from_str("<titlebar>Wrong</titlebar><title>Right</title>").as_deref(),
            Some("Right")
        );
        assert_eq!(extract_title_from_str("<title>   </title>"), None);
        assert_eq!(title_from_filename("rain-ripples.html"), "Rain Ripples");
        assert_eq!(title_from_filename("topo_grid.html"), "Topo Grid");
    }

    #[test]
    fn rejects_background_exceeding_size_limit() {
        let dir = std::env::temp_dir().join(format!(
            "axome-bg-limit-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("too-big.html");
        std::fs::write(&path, vec![b'a'; (MAX_BACKGROUND_BYTES + 1) as usize]).unwrap();
        let err = open_background_file(&path, "too-big.html").unwrap_err();
        assert!(matches!(err, ApiError::InvalidArgument(_)));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
