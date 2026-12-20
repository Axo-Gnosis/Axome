use axome_protocol::errors::ApiError;
use percent_encoding::percent_decode_str;
use tauri::ipc::{InvokeBody, Request};
use uuid::Uuid;

/// `invoke('dnd_save_dropped_bytes', bytes, {headers: {'x-axome-name': encodeURIComponent(name)}})`
/// writes one dropped image and returns its path. The raw body is the whole
/// invoke payload, so the name travels in a header, percent-encoded because
/// header values are ASCII.
#[tauri::command]
pub async fn dnd_save_dropped_bytes(request: Request<'_>) -> Result<String, ApiError> {
    let suggested_name = request
        .headers()
        .get("x-axome-name")
        .and_then(|value| value.to_str().ok())
        .map(decode_name)
        .ok_or_else(|| ApiError::InvalidArgument("Expected x-axome-name header".into()))?;
    let InvokeBody::Raw(bytes) = request.body() else {
        return Err(ApiError::InvalidArgument(
            "Expected a binary dropped image".into(),
        ));
    };
    if bytes.is_empty() {
        return Err(ApiError::InvalidArgument(
            "Dropped image payload is empty".to_string(),
        ));
    }

    // ponytail: drops stay in /tmp/axome-drops until the OS clears /tmp; delete
    // each file once its path has been consumed if the directory grows.
    let temp_dir = std::env::temp_dir().join("axome-drops");
    std::fs::create_dir_all(&temp_dir)
        .map_err(|e| ApiError::Io(format!("Failed to create temp drop directory: {}", e)))?;

    let safe_name = sanitize_filename(&suggested_name);
    let file_path = temp_dir.join(format!("{}-{}", Uuid::new_v4(), safe_name));
    std::fs::write(&file_path, bytes)
        .map_err(|e| ApiError::Io(format!("Failed to write dropped bytes: {}", e)))?;

    Ok(file_path.to_string_lossy().into_owned())
}

fn decode_name(header: &str) -> String {
    percent_decode_str(header).decode_utf8_lossy().into_owned()
}

fn sanitize_filename(input: &str) -> String {
    let candidate = input
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '.' || ch == '_' || ch == '-' {
                ch
            } else {
                '_'
            }
        })
        .collect::<String>();

    if candidate.trim_matches('_').is_empty() {
        "dropped-image.png".to_string()
    } else {
        candidate
    }
}

#[cfg(test)]
mod tests {
    use super::{decode_name, sanitize_filename};

    /// The webview sends `encodeURIComponent(name)`; a non-ASCII name must
    /// decode to the original before sanitizing, and no separator survives.
    #[test]
    fn non_ascii_drop_names_decode_then_sanitize() {
        // encodeURIComponent("фото 1/2.png")
        let name = decode_name("%D1%84%D0%BE%D1%82%D0%BE%201%2F2.png");
        assert_eq!(name, "фото 1/2.png");
        assert_eq!(sanitize_filename(&name), "_____1_2.png");

        assert_eq!(decode_name("shot.png"), "shot.png");
        assert_eq!(
            sanitize_filename(&decode_name("%E5%9B%BE")),
            "dropped-image.png"
        );
    }
}
