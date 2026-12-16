//! Linux clipboard image paste (`Alt+V`, Wayland `wl-paste` / X11 `xclip`)
//! and dropped image path detection from Ghostty/terminal bracketed paste.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{anyhow, bail, Result};
use base64::Engine as _;

const MAX_IMAGE_BYTES: usize = 20 * 1024 * 1024;

pub(super) struct ClipboardImage {
    pub name: String,
    pub bytes_b64: String,
    pub byte_len: usize,
}

/// If a bracketed paste is a single existing local image file path (e.g. from
/// dragging an image onto Ghostty), returns its canonical path.
pub(super) fn extract_dropped_image_path(paste: &str) -> Option<PathBuf> {
    let trimmed = paste.trim();
    if trimmed.is_empty() || trimmed.contains('\n') || trimmed.contains('\r') {
        return None;
    }
    let unquoted = trimmed
        .strip_prefix('\'')
        .and_then(|s| s.strip_suffix('\''))
        .or_else(|| trimmed.strip_prefix('"').and_then(|s| s.strip_suffix('"')))
        .unwrap_or(trimmed);
    let raw_path = unquoted
        .strip_prefix("file://")
        .map(percent_decode_simple)
        .unwrap_or_else(|| unquoted.to_owned());
    let path = PathBuf::from(&raw_path);
    if !is_image_extension(&path) || !path.is_file() {
        return None;
    }
    Some(path)
}

/// Reads an image from the host clipboard using `wl-paste` (Wayland) or
/// `xclip` (X11), returning base64-encoded bytes ready for `ChatPart::Content`.
pub(super) fn read_clipboard_image() -> Result<ClipboardImage> {
    let candidates = [
        ("image/png", "png"),
        ("image/webp", "webp"),
        ("image/jpeg", "jpg"),
        ("image/gif", "gif"),
    ];

    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        if let Ok(list) = Command::new("wl-paste").arg("--list-types").output() {
            if list.status.success() {
                let types = String::from_utf8_lossy(&list.stdout);
                for (mime, ext) in candidates {
                    if types.lines().any(|t| t.trim().eq_ignore_ascii_case(mime)) {
                        let out = Command::new("wl-paste")
                            .args(["--no-newline", "--type", mime])
                            .output()
                            .map_err(|e| anyhow!("wl-paste failed: {e}"))?;
                        if out.status.success() && !out.stdout.is_empty() {
                            return encode_image(ext, out.stdout);
                        }
                    }
                }
                bail!("Clipboard has no image (found text or unsupported MIME types).");
            }
        }
    }

    // X11 fallback via `xclip`.
    for (mime, ext) in candidates {
        if let Ok(out) = Command::new("xclip")
            .args(["-selection", "clipboard", "-t", mime, "-o"])
            .output()
        {
            if out.status.success() && !out.stdout.is_empty() {
                return encode_image(ext, out.stdout);
            }
        }
    }

    bail!("No image found in clipboard (requires `wl-paste` on Wayland or `xclip` on X11).")
}

fn encode_image(ext: &str, bytes: Vec<u8>) -> Result<ClipboardImage> {
    if bytes.len() > MAX_IMAGE_BYTES {
        bail!(
            "Clipboard image is too large ({:.1} MiB; max 20 MiB).",
            bytes.len() as f64 / (1024.0 * 1024.0)
        );
    }
    let byte_len = bytes.len();
    let bytes_b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Ok(ClipboardImage {
        name: format!("clipboard.{ext}"),
        bytes_b64,
        byte_len,
    })
}

fn is_image_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "webp" | "gif"
            )
        })
}

fn percent_decode_simple(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(b) = u8::from_str_radix(hex, 16) {
                    out.push(b);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_dropped_image_path_handles_quotes_and_file_urls() {
        let dir = std::env::temp_dir().join(format!("axome-cli-img-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let img = dir.join("my shot.png");
        std::fs::write(&img, b"fake").unwrap();

        let quoted = format!("'{}'", img.display());
        assert_eq!(
            extract_dropped_image_path(&quoted).as_deref(),
            Some(img.as_path())
        );

        let url = format!("file://{}", img.display().to_string().replace(' ', "%20"));
        assert_eq!(
            extract_dropped_image_path(&url).as_deref(),
            Some(img.as_path())
        );

        // Non-image text or missing paths return None.
        assert!(extract_dropped_image_path("hello world").is_none());
        assert!(extract_dropped_image_path("/nonexistent/file.png").is_none());

        let _ = std::fs::remove_file(&img);
        let _ = std::fs::remove_dir(&dir);
    }
}
