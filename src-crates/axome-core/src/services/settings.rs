use crate::errors::ApiError;
use jsonc_parser::{
    cst::{CstInputValue, CstRootNode},
    ParseOptions,
};
use parking_lot::{Mutex, MutexGuard};
use serde_json::{json, Map, Value};
use std::{
    io::Write,
    path::{Path, PathBuf},
};

pub struct SettingsService;

// All in-process settings read/modify/write operations share this lock.
static SETTINGS_MUTATION: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, PartialEq)]
pub struct SettingsJsoncLayer {
    pub path: PathBuf,
    pub loaded: bool,
    pub value: Value,
}

impl SettingsService {
    // ponytail: one lock for all settings paths; split per path if contention matters.
    pub(crate) fn mutation_lock() -> MutexGuard<'static, ()> {
        SETTINGS_MUTATION.lock()
    }

    /// Rename is the commit point; failures before it leave the destination intact.
    pub(crate) fn write_atomic(path: &Path, contents: &str) -> Result<(), String> {
        // Replace a symlink's target, not the link: home-manager and dotfiles
        // setups own the link. A missing file has nothing to resolve.
        let path = &std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let temporary = path.with_file_name(format!(".settings-{}.tmp", uuid::Uuid::new_v4()));
        let mut created = false;
        let result = (|| -> std::io::Result<()> {
            let parent = path.parent().ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "Settings path has no parent",
                )
            })?;
            std::fs::create_dir_all(parent)?;
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&temporary)?;
            created = true;
            file.write_all(contents.as_bytes())?;
            match std::fs::metadata(path) {
                Ok(metadata) => file.set_permissions(metadata.permissions())?,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
            file.sync_all()?;
            drop(file);
            std::fs::rename(&temporary, path)
        })();
        if result.is_err() && created {
            let _ = std::fs::remove_file(&temporary);
        }
        result.map_err(|error| format!("Failed to write settings file {}: {error}", path.display()))
    }

    pub fn update_section(
        path: &Path,
        section: &str,
        update: impl FnOnce(Value) -> Result<Value, ApiError>,
    ) -> Result<(), ApiError> {
        Self::validate_top_level_section(section)?;
        Self::update_key(path, section, |value| update(value).map(Some))
    }

    fn update_key(
        path: &Path,
        section: &str,
        update: impl FnOnce(Value) -> Result<Option<Value>, ApiError>,
    ) -> Result<(), ApiError> {
        let _guard = Self::mutation_lock();
        let original = match std::fs::read_to_string(path) {
            Ok(original) => original,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => "{\n}\n".to_string(),
            Err(error) => {
                return Err(ApiError::Io(format!(
                    "Failed to read settings file {}: {error}",
                    path.display()
                )))
            }
        };
        let mut root = if original.trim().is_empty() {
            json!({})
        } else {
            jsonc_parser::parse_to_serde_value::<Value>(&original, &Default::default())
                .map_err(|error| ApiError::Internal(format!("Invalid settings JSONC: {error}")))?
        };
        let previous = root
            .get_mut(section)
            .map(Value::take)
            .unwrap_or(Value::Null);
        let value = update(previous)?;
        let patched = patch_top_level_section(&original, section, value.as_ref())
            .map_err(ApiError::Internal)?;
        if !root.is_object() && !root.is_null() {
            return Err(ApiError::InvalidArgument(
                "Settings root must be an object".to_string(),
            ));
        }
        Self::write_atomic(path, &patched).map_err(ApiError::Io)
    }

    pub fn ensure_file(path: &Path) -> Result<(), ApiError> {
        let _guard = Self::mutation_lock();
        if path.exists() {
            return Ok(());
        }
        Self::write_atomic(path, "{\n}\n").map_err(ApiError::Io)
    }

    pub fn object_property<'a>(
        root: &'a mut Value,
        key: &str,
    ) -> Result<&'a mut Map<String, Value>, ApiError> {
        if root.is_null() {
            *root = json!({});
        }
        let object = root.as_object_mut().ok_or_else(|| {
            ApiError::InvalidArgument("Settings root must be an object".to_string())
        })?;
        let value = object.entry(key.to_string()).or_insert_with(|| json!({}));
        if value.is_null() {
            *value = json!({});
        }
        value.as_object_mut().ok_or_else(|| {
            ApiError::InvalidArgument(format!("Settings `{key}` section must be an object"))
        })
    }

    fn validate_top_level_section(section: &str) -> Result<(), ApiError> {
        if matches!(
            section,
            "window"
                | "typography"
                | "nix"
                | "explorer"
                | "git"
                | "formatting"
                | "shell"
                | "lsp"
                | "machines"
                | "axo"
                | "memory"
                | "predict"
        ) {
            Ok(())
        } else {
            Err(ApiError::InvalidArgument(format!(
                "Unsupported settings section `{section}`"
            )))
        }
    }

    pub fn read_jsonc_layer_or_empty(path: &Path) -> Result<SettingsJsoncLayer, String> {
        let raw = match std::fs::read_to_string(path) {
            Ok(raw) => raw,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(SettingsJsoncLayer {
                    path: path.to_path_buf(),
                    loaded: false,
                    value: json!({}),
                });
            }
            Err(error) => {
                return Err(format!(
                    "Failed to read settings file {}: {}",
                    path.display(),
                    error
                ));
            }
        };

        let value = if raw.trim().is_empty() {
            json!({})
        } else {
            jsonc_parser::parse_to_serde_value::<Value>(&raw, &Default::default()).map_err(
                |error| {
                    format!(
                        "Failed to parse settings file {}: {}",
                        path.display(),
                        error
                    )
                },
            )?
        };

        Ok(SettingsJsoncLayer {
            path: path.to_path_buf(),
            loaded: true,
            value,
        })
    }
}

/// Checks whether `path` (following symlinks, e.g. into `/nix/store`) exists and can be
/// atomically rewritten without opening it (`O_WRONLY` emits `IN_CLOSE_WRITE` on Linux inotify).
/// Returns the canonical target path when writable; broken symlinks return `None`.
pub fn writable_existing_target(path: &Path) -> Option<PathBuf> {
    let resolved = std::fs::canonicalize(path).ok()?;
    let file_ok = path_is_writable(&resolved, false);
    let parent_ok = resolved
        .parent()
        .is_some_and(|parent| path_is_writable(parent, true));
    (file_ok && parent_ok).then_some(resolved)
}

/// Checks whether a config file path can be created or atomically updated.
/// Broken symlinks report `false` so Axome never clobbers a dangling external link.
pub fn is_config_path_writable(path: &Path) -> bool {
    if writable_existing_target(path).is_some() {
        return true;
    }
    match std::fs::symlink_metadata(path) {
        Ok(_) => false,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => existing_watch_parent(path)
            .is_some_and(|ancestor| path_is_writable(&ancestor, true)),
        Err(_) => false,
    }
}

/// Returns the nearest existing ancestor directory for `path`, mapping an empty parent to `.`.
pub fn existing_watch_parent(path: &Path) -> Option<PathBuf> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut current = Some(parent);
    while let Some(candidate) = current {
        if candidate.exists() {
            return Some(candidate.to_path_buf());
        }
        current = candidate
            .parent()
            .filter(|next| !next.as_os_str().is_empty());
    }
    None
}

fn path_is_writable(path: &Path, is_dir: bool) -> bool {
    let Ok(resolved) = std::fs::canonicalize(path) else {
        return false;
    };
    let Ok(metadata) = resolved.metadata() else {
        return false;
    };
    if resolved.starts_with("/nix/store") || metadata.permissions().readonly() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let Ok(c_path) = CString::new(resolved.as_os_str().as_bytes()) else {
            return false;
        };
        let mode = if is_dir {
            libc::W_OK | libc::X_OK
        } else {
            libc::W_OK
        };
        // SAFETY: `c_path` is a live NUL-terminated path string; `access(2)` only inspects
        // kernel permissions/mounts without opening the file or modifying metadata.
        unsafe { libc::access(c_path.as_ptr(), mode) == 0 }
    }
    #[cfg(not(unix))]
    {
        let _ = is_dir;
        true
    }
}

/// Set or remove a top-level key without rewriting unrelated JSONC.
pub fn patch_jsonc_key(path: &Path, key: &str, value: Option<Value>) -> Result<(), ApiError> {
    SettingsService::update_key(path, key, |_| Ok(value))
}

fn patch_top_level_section(
    original: &str,
    section: &str,
    value: Option<&Value>,
) -> Result<String, String> {
    let root = CstRootNode::parse(original, &ParseOptions::default())
        .map_err(|error| format!("Failed to parse settings JSONC: {error}"))?;
    let object = root
        .object_value_or_create()
        .ok_or_else(|| "Settings JSONC root must be an object".to_string())?;
    let Some(value) = value else {
        if let Some(property) = object.get(section) {
            property.remove();
        }
        return Ok(root.to_string());
    };
    let input = serde_value_to_cst_input(value)?;

    match object.get(section) {
        Some(property) => property.set_value(input),
        None => {
            object.append(section, input);
        }
    }

    Ok(root.to_string())
}

fn serde_value_to_cst_input(value: &Value) -> Result<CstInputValue, String> {
    Ok(match value {
        Value::Null => CstInputValue::Null,
        Value::Bool(value) => CstInputValue::Bool(*value),
        Value::Number(value) => CstInputValue::Number(value.to_string()),
        Value::String(value) => CstInputValue::String(value.clone()),
        Value::Array(values) => CstInputValue::Array(
            values
                .iter()
                .map(serde_value_to_cst_input)
                .collect::<Result<Vec<_>, _>>()?,
        ),
        Value::Object(values) => CstInputValue::Object(
            values
                .iter()
                .map(|(key, value)| Ok((key.clone(), serde_value_to_cst_input(value)?)))
                .collect::<Result<Vec<_>, String>>()?,
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Host;
    use axome_protocol::settings::{LspServerConfigRecord, LspTraceLevel};
    use std::fs;
    use uuid::Uuid;

    fn temp_root(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("axome-settings-{name}-{}", Uuid::new_v4()))
    }

    #[test]
    fn failed_atomic_replace_keeps_destination_and_removes_temporary() {
        let root = temp_root("atomic-failure");
        let path = root.join("settings.jsonc");
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("original"), "untouched").unwrap();
        assert!(SettingsService::write_atomic(&path, "replacement").is_err());
        assert_eq!(
            std::fs::read_to_string(path.join("original")).unwrap(),
            "untouched"
        );
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn atomic_replace_preserves_private_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let root = temp_root("atomic-permissions");
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("settings.jsonc");
        SettingsService::write_atomic(&path, "initial").unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
        SettingsService::write_atomic(&path, "replacement").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "replacement");
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o640
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn atomic_replace_writes_through_symlink() {
        let root = temp_root("atomic-symlink");
        std::fs::create_dir_all(&root).unwrap();
        let target = root.join("managed.jsonc");
        let link = root.join("settings.jsonc");
        std::fs::write(&target, "initial").unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();
        SettingsService::write_atomic(&link, "replacement").unwrap();
        assert!(std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "replacement");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn patch_jsonc_key_preserves_comments() {
        let root = temp_root("server-config");
        fs::create_dir_all(&root).unwrap();
        let path = root.join("server.jsonc");
        fs::write(&path, "{\n  // Keep this.\n  \"web\": {}\n}\n").unwrap();
        for value in [Some(json!("0.0.0.0:7420")), None] {
            patch_jsonc_key(&path, "listen", value.clone()).unwrap();
            assert!(fs::read_to_string(&path).unwrap().contains("// Keep this."));
            let layer = SettingsService::read_jsonc_layer_or_empty(&path).unwrap();
            assert_eq!(layer.value.get("listen"), value.as_ref());
            assert_eq!(layer.value["web"], json!({}));
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn patch_preserves_unknown_keys_and_untouched_comments() {
        let original = r#"{
  // Untouched comment must stay.
  "future_top": { "keep": true },
  "typography": {
    // Touched-section comments may be lost.
    "terminalFontSize": 13
  }
}
"#;

        let patched = patch_top_level_section(
            original,
            "typography",
            Some(&json!({
                "terminalFontFamily": "Iosevka",
                "terminalFontSize": 15
            })),
        )
        .expect("patch succeeds");

        assert!(patched.contains("Untouched comment must stay"));
        assert!(patched.contains("future_top"));
        assert!(patched.contains("Iosevka"));
        assert!(patched.contains("terminalFontSize"));

        let parsed = jsonc_parser::parse_to_serde_value::<Value>(&patched, &Default::default())
            .expect("patched JSONC parses");
        assert_eq!(parsed["future_top"]["keep"], json!(true));
        assert_eq!(parsed["typography"]["terminalFontSize"], json!(15));
    }

    #[test]
    fn patch_adds_missing_top_level_section() {
        let patched = patch_top_level_section(
            r#"{
  "future_top": true
}
"#,
            "formatting",
            Some(&json!({ "json": { "formatter": "biome" } })),
        )
        .expect("patch succeeds");

        assert!(patched.contains("future_top"));
        assert!(patched.contains("formatting"));

        let parsed = jsonc_parser::parse_to_serde_value::<Value>(&patched, &Default::default())
            .expect("patched JSONC parses");
        assert_eq!(parsed["future_top"], json!(true));
        assert_eq!(parsed["formatting"]["json"]["formatter"], json!("biome"));
    }

    #[test]
    fn patch_creates_object_for_empty_file() {
        let patched = patch_top_level_section("", "general", Some(&json!({ "theme": "system" })))
            .expect("patch succeeds");

        let parsed = jsonc_parser::parse_to_serde_value::<Value>(&patched, &Default::default())
            .expect("patched JSONC parses");
        assert_eq!(parsed["general"]["theme"], json!("system"));
    }

    #[test]
    fn patch_rejects_non_object_root() {
        let error = patch_top_level_section("[]", "general", Some(&json!({ "theme": "system" })))
            .expect_err("non-object root rejected");

        assert!(error.contains("root must be an object"));
    }
    #[test]
    fn concurrent_section_updates_keep_every_entry() {
        let root = temp_root("concurrent");
        let path = root.join("settings.jsonc");
        let barrier = std::sync::Barrier::new(16);
        std::thread::scope(|scope| {
            for index in 0..8 {
                let path = &path;
                let barrier = &barrier;
                scope.spawn(move || {
                    let config = LspServerConfigRecord {
                        server_definition_id: format!("server-{index}"),
                        enabled: true,
                        binary_path_override: None,
                        extra_args: vec![format!("--writer-{index}")],
                        trace: LspTraceLevel::Messages,
                        settings: Some(json!({ "writer": index })),
                    };
                    barrier.wait();
                    SettingsService::update_section(path, "lsp", Host::lsp_server_update(&config))
                        .unwrap();
                });
                scope.spawn(move || {
                    barrier.wait();
                    SettingsService::update_section(path, "machines", |machines| {
                        let mut root = json!({ "machines": machines });
                        let entries = SettingsService::object_property(&mut root, "machines")?;
                        entries.insert(
                            index.to_string(),
                            json!({ "address": format!("host-{index}:7420") }),
                        );
                        Ok(Value::Object(std::mem::take(entries)))
                    })
                    .unwrap();
                });
            }
        });
        let layer = SettingsService::read_jsonc_layer_or_empty(&path).unwrap();
        for index in 0..8 {
            assert_eq!(
                layer.value["lsp"]["servers"][format!("server-{index}")]["settings"]["writer"],
                json!(index)
            );
            assert_eq!(
                layer.value["machines"][index.to_string()]["address"],
                format!("host-{index}:7420")
            );
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejected_mutation_leaves_settings_unchanged() {
        let root = temp_root("rejected");
        fs::create_dir_all(&root).unwrap();
        let path = root.join("settings.jsonc");
        let original = "{ /* keep */ \"machines\": { \"existing\": {} } }\n";
        fs::write(&path, original).unwrap();
        let result = SettingsService::update_section(&path, "machines", |_| {
            Err(ApiError::InvalidArgument("duplicate remote".to_string()))
        });
        assert!(result.is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn ensure_folder_settings_file_creates_parent_and_file() {
        let root = temp_root("folder-file");
        fs::create_dir_all(&root).expect("folder root created");
        let path = crate::dirs::folder_settings_path(&root);
        SettingsService::ensure_file(&path).expect("settings file created");
        assert_eq!(path, root.join(".axome/settings.jsonc"));
        assert_eq!(fs::read_to_string(&path).expect("file read"), "{\n}\n");
        fs::remove_dir_all(root).expect("temp dir removed");
    }

    #[test]
    fn update_section_preserves_unknown_top_level() {
        let root = temp_root("patch-section");
        fs::create_dir_all(&root).expect("temp dir created");
        let path = root.join("settings.jsonc");
        fs::write(
            &path,
            "{\n  \"future_top\": true,\n  \"typography\": { \"codeFontSize\": 13 }\n}\n",
        )
        .expect("settings file written");
        SettingsService::update_section(&path, "typography", |_| Ok(json!({ "codeFontSize": 16 })))
            .expect("section patched");
        let patched = fs::read_to_string(&path).expect("patched file read");
        let parsed = jsonc_parser::parse_to_serde_value::<Value>(&patched, &Default::default())
            .expect("patched parses");
        assert_eq!(parsed["future_top"], json!(true));
        assert_eq!(parsed["typography"]["codeFontSize"], json!(16));
        fs::remove_dir_all(root).expect("temp dir removed");
    }

    #[test]
    fn object_property_update_preserves_sibling_entries() {
        let root = temp_root("patch-machines");
        fs::create_dir_all(&root).expect("temp dir created");
        let path = root.join("settings.jsonc");
        fs::write(
            &path,
            "{\n  \"machines\": {\n    \"box-a\": { \"address\": \"10.0.0.1:4242\" }\n  }\n}\n",
        )
        .expect("settings file written");
        SettingsService::update_section(&path, "machines", |machines| {
            let mut root = json!({ "machines": machines });
            let entries = SettingsService::object_property(&mut root, "machines")?;
            entries.insert("box-b".to_string(), json!({ "address": "10.0.0.2:4242" }));
            Ok(Value::Object(std::mem::take(entries)))
        })
        .expect("machines patched");
        let patched = fs::read_to_string(&path).expect("patched file read");
        let parsed = jsonc_parser::parse_to_serde_value::<Value>(&patched, &Default::default())
            .expect("patched parses");
        assert_eq!(
            parsed["machines"]["box-a"]["address"],
            json!("10.0.0.1:4242")
        );
        assert_eq!(
            parsed["machines"]["box-b"]["address"],
            json!("10.0.0.2:4242")
        );
        fs::remove_dir_all(root).expect("temp dir removed");
    }
    #[test]
    fn missing_jsonc_layer_is_empty_unloaded_object() {
        let path = temp_root("missing").join("settings.jsonc");
        let layer = SettingsService::read_jsonc_layer_or_empty(&path).expect("missing is empty");
        assert_eq!(layer.path, path);
        assert!(!layer.loaded);
        assert_eq!(layer.value, json!({}));
        assert!(!path.exists());
        assert!(!path.parent().unwrap().exists());
    }

    #[test]
    fn jsonc_layer_accepts_comments() {
        let root = temp_root("comments");
        std::fs::create_dir_all(&root).expect("temp dir created");
        let path = root.join("settings.jsonc");
        std::fs::write(
            &path,
            "{\n  // comment\n  \"general\": { \"theme\": \"system\" }\n}\n",
        )
        .expect("settings file written");

        let layer = SettingsService::read_jsonc_layer_or_empty(&path).expect("jsonc parses");
        assert!(layer.loaded);
        assert_eq!(layer.value["general"]["theme"], "system");
    }

    #[cfg(unix)]
    #[test]
    fn broken_symlink_reports_read_only() {
        let root = temp_root("broken-symlink");
        fs::create_dir_all(&root).unwrap();
        let link = root.join("theme.jsonc");
        std::os::unix::fs::symlink(root.join("missing.jsonc"), &link).unwrap();
        assert!(writable_existing_target(&link).is_none());
        assert!(!is_config_path_writable(&link));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn relative_missing_config_uses_dot_parent() {
        let parent = existing_watch_parent(Path::new("server.jsonc"));
        assert_eq!(parent.as_deref(), Some(Path::new(".")));
    }
}
