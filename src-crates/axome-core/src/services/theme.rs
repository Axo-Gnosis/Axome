use crate::{
    errors::ApiError,
    services::settings::{is_config_path_writable, SettingsService},
};
use axome_protocol::settings::{ThemeFile, ThemeFilePayload, ThemePalette};
use serde_json::Value;
use std::path::Path;

fn normalize_hex(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let bytes = trimmed.as_bytes();
    if bytes.len() != 7 || bytes[0] != b'#' || !bytes[1..].iter().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(trimmed.to_ascii_lowercase())
}

fn validate_palette(palette: ThemePalette, slot: &str) -> Result<ThemePalette, ApiError> {
    let background = normalize_hex(&palette.background).ok_or_else(|| {
        ApiError::InvalidArgument(format!("Invalid {slot}.background hex color; expected #rrggbb"))
    })?;
    let foreground = normalize_hex(&palette.foreground).ok_or_else(|| {
        ApiError::InvalidArgument(format!("Invalid {slot}.foreground hex color; expected #rrggbb"))
    })?;
    let accent = normalize_hex(&palette.accent).ok_or_else(|| {
        ApiError::InvalidArgument(format!("Invalid {slot}.accent hex color; expected #rrggbb"))
    })?;
    Ok(ThemePalette {
        background,
        foreground,
        accent,
    })
}

pub(crate) fn validate_theme_file(file: ThemeFile) -> Result<ThemeFile, ApiError> {
    Ok(ThemeFile {
        light: validate_palette(file.light, "light")?,
        dark: validate_palette(file.dark, "dark")?,
    })
}

/// Reads and normalizes a `theme.jsonc` file into a [`ThemeFilePayload`].
pub(crate) fn read_theme_payload(path: &Path) -> Result<ThemeFilePayload, String> {
    let read_only = !is_config_path_writable(path);
    let layer = SettingsService::read_jsonc_layer_or_empty(path)?;
    let theme = resolve_theme_value(&layer.value, path);
    Ok(ThemeFilePayload {
        path: layer.path.to_string_lossy().into_owned(),
        loaded: layer.loaded,
        read_only,
        theme,
    })
}

/// Resolves a potentially partial JSONC object into a complete [`ThemeFile`].
/// Missing or invalid fields fall back to slot defaults so external generators
/// (Nix, Matugen, Stylix) can omit unused sections.
pub(crate) fn resolve_theme_value(root: &Value, path: &Path) -> ThemeFile {
    let Some(obj) = root.as_object() else {
        if !root.is_null() {
            tracing::warn!(path = %path.display(), "theme file root must be a JSON object");
        }
        return ThemeFile::default();
    };
    ThemeFile {
        light: resolve_palette(obj.get("light"), ThemePalette::default_light(), "light", path),
        dark: resolve_palette(obj.get("dark"), ThemePalette::default_dark(), "dark", path),
    }
}

fn resolve_palette(
    value: Option<&Value>,
    fallback: ThemePalette,
    slot: &str,
    path: &Path,
) -> ThemePalette {
    let Some(value) = value else {
        return fallback;
    };
    let Some(obj) = value.as_object() else {
        tracing::warn!(path = %path.display(), slot, "theme slot must be an object");
        return fallback;
    };

    let pick_color = |field: &str, default: String| -> String {
        match obj.get(field) {
            None | Some(Value::Null) => default,
            Some(Value::String(raw)) => match normalize_hex(raw) {
                Some(hex) => hex,
                None => {
                    tracing::warn!(path = %path.display(), slot, field, "invalid hex color; using default");
                    default
                }
            },
            Some(_) => {
                tracing::warn!(path = %path.display(), slot, field, "expected #rrggbb string; using default");
                default
            }
        }
    };

    ThemePalette {
        background: pick_color("background", fallback.background),
        foreground: pick_color("foreground", fallback.foreground),
        accent: pick_color("accent", fallback.accent),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn resolves_partial_external_theme() {
        let resolved = resolve_theme_value(
            &json!({
                "dark": {
                    "background": "#0E0501",
                    "foreground": "#E2CABA",
                    "accent": "#EBA563"
                }
            }),
            Path::new("/tmp/theme.jsonc"),
        );

        assert_eq!(resolved.light, ThemePalette::default_light());
        assert_eq!(
            resolved.dark,
            ThemePalette {
                background: "#0e0501".to_string(),
                foreground: "#e2caba".to_string(),
                accent: "#eba563".to_string(),
            }
        );
    }

    #[test]
    fn invalid_hex_falls_back_per_field() {
        let resolved = resolve_theme_value(
            &json!({
                "light": {
                    "background": "not-a-color",
                    "foreground": "#111111",
                    "accent": "#222222"
                }
            }),
            Path::new("/tmp/theme.jsonc"),
        );

        assert_eq!(
            resolved.light.background,
            ThemePalette::default_light().background
        );
        assert_eq!(resolved.light.foreground, "#111111");
        assert_eq!(resolved.light.accent, "#222222");
    }
}
