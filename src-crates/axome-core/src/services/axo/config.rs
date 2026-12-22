use std::path::Path;

use axo::{ConfigLayer, ConfigSource, PromptOverride, UserConfig, PROMPT_NAMES};
use axome_protocol::axo_settings::{AxoAgySettings, AxoModelPolicy, AxoPiSettings};
use axome_protocol::settings::SettingsLayerKind;

use crate::{
    errors::ApiError,
    services::{
        integrations::IntegrationService,
        settings_resolution::{load_settings_layer, validated_layer, SettingsLayerLoad},
    },
    HostDirs,
};

/// One read of the global settings file: everything a host reconciliation applies, derived
/// from the same parsed layer so policy, pi and extensions never come from different edits.
pub(super) struct HostSettings {
    pub extended_context: bool,
    /// `Err` holds an `InvalidArgument` message for a hand edit that no longer parses.
    pub policy: Result<AxoModelPolicy, String>,
    pub pi: Result<AxoPiSettings, String>,
    pub agy: Result<AxoAgySettings, String>,
    /// The unvalidated layer; the extension service keeps its own last-good lists and
    /// diagnostics for malformed entries.
    pub layer: SettingsLayerLoad,
}

impl HostSettings {
    /// Reads the global settings file once; only I/O fails here.
    pub(super) fn load(dirs: &HostDirs) -> Result<Self, ApiError> {
        let path = dirs.settings_path();
        // Preserve IO errors; the settings loader reports malformed JSON through diagnostics.
        read_optional(&path).map_err(super::axo_error)?;
        let layer = load_settings_layer(SettingsLayerKind::Global, path);
        let catalog = IntegrationService::current();
        let mut axo = validated_layer(
            SettingsLayerKind::Global,
            layer.clone(),
            &catalog.settings_ids,
        )
        .and_then(|mut layer| layer.get_mut("axo").map(serde_json::Value::take))
        .unwrap_or_default();
        let mut take = |key: &str| {
            axo.get_mut(key)
                .map(serde_json::Value::take)
                .filter(|value| !value.is_null())
        };
        // Validation has already stripped malformed policy lists.
        let policy = take("modelPolicy")
            .map(serde_json::from_value)
            .transpose()
            .map(Option::unwrap_or_default)
            .map_err(|error| format!("axo.modelPolicy: {error}"));
        let pi = take("pi")
            .map(serde_json::from_value)
            .transpose()
            .map(Option::unwrap_or_default)
            .map_err(|error| format!("axo.pi: {error}"));
        let agy = take("agy")
            .map(serde_json::from_value)
            .transpose()
            .map(Option::unwrap_or_default)
            .map_err(|error| format!("axo.agy: {error}"));
        let extended_context = take("extendedContext")
            .and_then(|value| value.as_bool())
            .unwrap_or(false);
        Ok(Self {
            extended_context,
            policy,
            pi,
            agy,
            layer,
        })
    }

    pub(super) fn policy(&self) -> Result<&AxoModelPolicy, ApiError> {
        self.policy
            .as_ref()
            .map_err(|message| ApiError::InvalidArgument(message.clone()))
    }
}

pub(crate) struct AxomeConfig {
    pub dirs: HostDirs,
}

impl AxomeConfig {
    fn layer(&self, root: &Path, kind: SettingsLayerKind) -> Result<ConfigLayer, axo::Error> {
        let path = root.join(crate::dirs::SETTINGS_FILE);
        let settings = read_settings(&path, kind)?;
        let axo = root.join(crate::dirs::AXO_DIR);
        let mut layer = ConfigLayer {
            origin: path.display().to_string(),
            settings,
            skill_roots: vec![axo.join("skills")],
            agent_roots: vec![axo.join("agents")],
            mode_roots: vec![axo.join("modes")],
            keyword_roots: vec![axo.join("keywords")],
            ..Default::default()
        };
        for name in PROMPT_NAMES {
            let path = axo.join("prompts").join(format!("{name}.md"));
            if let Some(text) = read_optional(&path)? {
                layer.prompts.insert(
                    name.to_owned(),
                    PromptOverride {
                        origin: path.display().to_string(),
                        text,
                    },
                );
            }
        }
        Ok(layer)
    }
}

impl ConfigSource for AxomeConfig {
    fn user(&self) -> Result<UserConfig, axo::Error> {
        let mut layer = self.layer(&self.dirs.config, SettingsLayerKind::Global)?;
        if let Some(settings) = layer.settings.as_mut() {
            prepare_user_settings(settings);
        }
        Ok(UserConfig {
            layer,
            context_files: vec![self
                .dirs
                .config
                .join(crate::dirs::AXO_DIR)
                .join("AGENTS.md")],
        })
    }

    fn project(&self, cwd: &Path) -> Result<ConfigLayer, axo::Error> {
        self.layer(
            &cwd.join(crate::dirs::FOLDER_CONFIG_DIR),
            SettingsLayerKind::Folder,
        )
    }
}

pub(super) fn read_settings(
    path: &Path,
    kind: SettingsLayerKind,
) -> Result<Option<serde_json::Value>, axo::Error> {
    // Preserve IO errors; the settings loader reports malformed JSON through diagnostics.
    read_optional(path)?;
    let catalog = IntegrationService::current();
    Ok(validated_layer(
        kind,
        load_settings_layer(kind, path.to_owned()),
        &catalog.settings_ids,
    )
    .and_then(|mut layer| layer.get_mut("axo").map(serde_json::Value::take)))
}

/// An Axome-owned key of the "axo" settings object: the folder layer, else the global one.
pub(super) fn host_setting(
    dirs: &HostDirs,
    folder: &Path,
    key: &str,
) -> Result<Option<serde_json::Value>, axo::Error> {
    for (path, kind) in [
        (
            crate::dirs::folder_settings_path(folder),
            SettingsLayerKind::Folder,
        ),
        (dirs.settings_path(), SettingsLayerKind::Global),
    ] {
        let value = read_settings(&path, kind)?
            .and_then(|mut settings| settings.get_mut(key).map(serde_json::Value::take))
            .filter(|value| !value.is_null());
        if value.is_some() {
            return Ok(value);
        }
    }
    Ok(None)
}

pub(crate) fn home_folder(dirs: &HostDirs) -> Result<Option<String>, axo::Error> {
    Ok(
        read_settings(&dirs.settings_path(), SettingsLayerKind::Global)?
            .and_then(|settings| settings.get("homeFolder")?.as_str().map(str::to_owned)),
    )
}

/// The folder's `plansDir` as configured (relative to the folder, or absolute), else the default.
pub(super) fn plans_dir(dirs: &HostDirs, folder: &Path) -> Result<String, axo::Error> {
    Ok(host_setting(dirs, folder, "plansDir")?
        .as_ref()
        .and_then(serde_json::Value::as_str)
        .filter(|dir| !dir.is_empty())
        .unwrap_or(axome_protocol::axo_settings::DEFAULT_PLANS_DIR)
        .to_owned())
}

/// Whether new chats in `folder` get a generated title and icon (`generateTitles`, default on).
pub(super) fn generate_titles(dirs: &HostDirs, folder: &Path) -> bool {
    host_setting(dirs, folder, "generateTitles")
        .unwrap_or_else(|error| {
            tracing::warn!(%error, "could not read generateTitles; using the default");
            None
        })
        .and_then(|value| value.as_bool())
        .unwrap_or(true)
}

/// Resolves effective `axo.browser` settings (global-only per `GLOBAL_ONLY_POINTERS`)
/// into `axome_browser::BrowserConfig`.
pub(super) fn browser_config(dirs: &HostDirs, folder: &Path) -> axome_browser::BrowserConfig {
    let settings =
        crate::services::settings_resolution::resolve_effective_settings_for_folder_path(
            dirs,
            Some(folder),
        )
        .settings
        .axo
        .browser;
    axome_browser::BrowserConfig {
        enabled: settings.enabled,
        headless: settings.headless,
        cdp_url: settings.cdp_url,
        executable_path: settings.executable_path,
        idle_close_secs: settings.idle_close_secs,
        spill_dir: dirs.cache.join("browser"),
    }
}

/// Readies the global `axo` layer for axo: drops the host-owned `extensions` list and points
/// `@default` and every unset built-in role at a nonempty `defaultModel`.
pub(super) fn prepare_user_settings(settings: &mut serde_json::Value) {
    let Some(settings) = settings.as_object_mut() else {
        return;
    };
    settings.remove("extensions");
    let Some(default) = settings
        .get("defaultModel")
        .and_then(serde_json::Value::as_str)
        .filter(|model| !model.is_empty())
        .map(str::to_owned)
    else {
        return;
    };
    let roles = settings
        .entry("modelRoles")
        .or_insert(serde_json::Value::Null);
    if !roles.is_object() {
        *roles = serde_json::json!({});
    }
    let Some(roles) = roles.as_object_mut() else {
        return;
    };
    roles.insert("default".to_owned(), default.clone().into());
    for name in ["reason", "work", "dash", "conduct", "memory"] {
        roles.entry(name).or_insert_with(|| default.clone().into());
    }
}

pub(super) fn read_optional(path: &Path) -> Result<Option<String>, axo::Error> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(axo::Error::Io {
            path: path.to_owned(),
            source,
        }),
    }
}
#[cfg(test)]
mod tests {
    use super::prepare_user_settings;
    use serde_json::json;

    #[test]
    fn role_fallback_preserves_explicit_roles() {
        let mut unset = json!({"defaultModel": "provider/base:high:fast", "extensions": []});
        prepare_user_settings(&mut unset);
        assert_eq!(
            unset,
            json!({
                "defaultModel": "provider/base:high:fast",
                "modelRoles": {
                    "default": "provider/base:high:fast", "reason": "provider/base:high:fast",
                    "work": "provider/base:high:fast", "dash": "provider/base:high:fast",
                    "conduct": "provider/base:high:fast", "memory": "provider/base:high:fast"
                }
            })
        );

        let mut explicit = json!({
            "defaultModel": "provider/base",
            "modelRoles": {"work": "provider/work", "custom": "provider/custom"}
        });
        prepare_user_settings(&mut explicit);
        assert_eq!(
            explicit,
            json!({
                "defaultModel": "provider/base",
                "modelRoles": {
                    "work": "provider/work", "custom": "provider/custom",
                    "default": "provider/base", "reason": "provider/base",
                    "dash": "provider/base", "conduct": "provider/base", "memory": "provider/base"
                }
            })
        );

        let original = json!({"modelRoles": {"work": "provider/work"}, "defaultModel": ""});
        let mut no_default = original.clone();
        prepare_user_settings(&mut no_default);
        assert_eq!(no_default, original);
    }
}
