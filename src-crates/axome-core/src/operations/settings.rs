use crate::{
    errors::ApiError,
    services::{
        settings::SettingsService, settings_resolution::resolve_effective_settings_for_folder_path,
    },
    Host,
};
use axome_protocol::settings::{
    EffectiveSettingsPayload, FormattingSettings, MachineSettings, MemorySettings, NixSettings,
    PredictSettings, SettingsFileResult, SettingsLayerKind, SettingsPayload, ShellConfigRecord,
    TypographySettings, WindowSettings,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;

impl Host {
    pub fn settings_get(&self) -> Result<SettingsPayload, ApiError> {
        self.watch_settings_paths(None);
        let resolved = resolve_effective_settings_for_folder_path(&self.dirs, None);

        Ok(SettingsPayload {
            axo: resolved.settings.axo,
            memory: resolved.settings.memory,
            predict: resolved.settings.predict,
            window: resolved.settings.window,
            typography: resolved.settings.typography,
            nix: resolved.settings.nix,
            formatting: resolved.settings.formatting,
            lsp: resolved.settings.lsp,
            shell: resolved.settings.shell,
        })
    }

    pub fn settings_get_effective(
        &self,
        folder_path: Option<String>,
    ) -> Result<EffectiveSettingsPayload, ApiError> {
        let folder_path = folder_path
            .as_deref()
            .map(crate::services::folders::resolve_folder)
            .transpose()?;
        self.watch_settings_paths(folder_path.as_deref());
        let resolved =
            resolve_effective_settings_for_folder_path(&self.dirs, folder_path.as_deref());
        Ok(EffectiveSettingsPayload {
            settings: resolved.settings,
            diagnostics: resolved.diagnostics,
        })
    }

    /// Atomically update a section against its latest committed value.
    pub(crate) fn settings_update_global_section(
        &self,
        section: &str,
        update: impl FnOnce(Value) -> Result<Value, ApiError>,
    ) -> Result<(), ApiError> {
        let path = self.dirs.settings_path();
        SettingsService::update_section(&path, section, update)?;
        self.settings_watchers
            .notify(SettingsLayerKind::Global, None);
        Ok(())
    }

    pub fn settings_replace_machines(
        &self,
        expected: BTreeMap<String, MachineSettings>,
        machines: BTreeMap<String, MachineSettings>,
    ) -> Result<(), ApiError> {
        self.settings_update_global_section("machines", |section| {
            let current: Option<BTreeMap<String, MachineSettings>> =
                serde_json::from_value(section).map_err(|error| {
                    ApiError::InvalidArgument(format!("Invalid machines: {error}"))
                })?;
            if current.unwrap_or_default() != expected {
                return Err(ApiError::InvalidArgument(
                    "Remote settings changed; retry".into(),
                ));
            }
            serde_json::to_value(machines).map_err(|error| ApiError::Internal(error.to_string()))
        })
    }

    pub fn settings_create_global_file(&self) -> Result<SettingsFileResult, ApiError> {
        let path = self.dirs.settings_path();
        SettingsService::ensure_file(&path)?;
        Ok(SettingsFileResult {
            path: path.to_string_lossy().into_owned(),
        })
    }

    pub fn settings_open_folder_file(
        &self,
        folder_path: String,
    ) -> Result<SettingsFileResult, ApiError> {
        let path = crate::dirs::folder_settings_path(Path::new(&folder_path));
        SettingsService::ensure_file(&path)?;
        Ok(SettingsFileResult {
            path: path.to_string_lossy().into_owned(),
        })
    }

    pub fn settings_set_window(
        &self,
        settings: WindowSettings,
    ) -> Result<WindowSettings, ApiError> {
        let value = serde_json::to_value(&settings)
            .map_err(|error| ApiError::Internal(error.to_string()))?;
        self.settings_update_global_section("window", |_| Ok(value))?;
        Ok(settings)
    }

    pub fn settings_set_typography(
        &self,
        settings: TypographySettings,
    ) -> Result<TypographySettings, ApiError> {
        let value = serde_json::to_value(&settings)
            .map_err(|error| ApiError::Internal(error.to_string()))?;
        self.settings_update_global_section("typography", |_| Ok(value))?;
        Ok(settings)
    }

    pub fn settings_set_nix(&self, settings: NixSettings) -> Result<NixSettings, ApiError> {
        let value = serde_json::to_value(&settings)
            .map_err(|error| ApiError::Internal(error.to_string()))?;
        self.settings_update_global_section("nix", |_| Ok(value))?;
        Ok(settings)
    }

    pub fn settings_set_memory(
        &self,
        settings: MemorySettings,
    ) -> Result<MemorySettings, ApiError> {
        let value = serde_json::to_value(&settings)
            .map_err(|error| ApiError::Internal(error.to_string()))?;
        self.settings_update_global_section("memory", |_| Ok(value))?;
        Ok(settings)
    }

    pub fn settings_set_predict(
        &self,
        settings: PredictSettings,
    ) -> Result<PredictSettings, ApiError> {
        let value = serde_json::to_value(&settings)
            .map_err(|error| ApiError::Internal(error.to_string()))?;
        self.settings_update_global_section("predict", |_| Ok(value))?;
        Ok(settings)
    }

    pub fn settings_set_shell_config(
        &self,
        config: ShellConfigRecord,
    ) -> Result<ShellConfigRecord, ApiError> {
        self.settings_update_global_section("shell", |mut shell| {
            if !shell.is_object() {
                shell = json!({});
            }
            shell["binaryPathOverride"] = json!(config.binary_path_override);
            shell["extraArgs"] = json!(config.extra_args);
            Ok(shell)
        })?;
        Ok(config)
    }

    pub fn settings_set_formatting(
        &self,
        formatting: FormattingSettings,
    ) -> Result<FormattingSettings, ApiError> {
        let value = serde_json::to_value(&formatting)
            .map_err(|error| ApiError::Internal(error.to_string()))?;
        self.settings_update_global_section("formatting", |_| Ok(value))?;
        Ok(formatting)
    }

    pub fn settings_paths_watched(&self, folder_path: &Path) -> bool {
        self.settings_watchers.is_watching(folder_path)
    }

    pub fn watch_settings_paths(&self, folder_path: Option<&Path>) {
        if let Err(error) = self.settings_watchers.watch_global() {
            tracing::warn!("settings global watcher failed: {error}");
        }

        if let Some(folder_path) = folder_path {
            if let Err(error) = self.settings_watchers.watch_folder(folder_path) {
                tracing::warn!("settings folder watcher failed: {error}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, sync::Arc};

    #[test]
    fn shell_config_write_preserves_presets() {
        let home =
            std::env::temp_dir().join(format!("axome-shell-settings-{}", uuid::Uuid::new_v4()));
        let host = Host::new(
            crate::HostOptions::new(crate::HostDirs::under(&home), "test.db"),
            Arc::new(|_| Ok(())),
        )
        .unwrap();
        let preset = json!({
            "command": "/bin/sh",
            "args": ["-l"],
            "env": { "DEV": "1" },
            "startup": "echo ready"
        });
        let path = host.dirs.settings_path();
        fs::create_dir_all(&host.dirs.config).unwrap();
        fs::write(
            &path,
            json!({ "shell": {
                "binaryPathOverride": "/old/shell",
                "extraArgs": ["--old"],
                "presets": { "dev": preset },
                "defaultPreset": "dev",
                "future_key": true
            } })
            .to_string(),
        )
        .unwrap();
        for binary_path_override in [Some("/new/shell".to_string()), None] {
            let config = ShellConfigRecord {
                binary_path_override,
                extra_args: vec!["--new".to_string()],
            };
            assert_eq!(
                host.settings_set_shell_config(config.clone()).unwrap(),
                config
            );
            let layer = SettingsService::read_jsonc_layer_or_empty(&path).unwrap();
            let shell = &layer.value["shell"];
            assert_eq!(shell["presets"]["dev"], preset);
            assert_eq!(shell["defaultPreset"], "dev");
            assert_eq!(shell["future_key"], true);
            assert_eq!(
                shell["binaryPathOverride"],
                json!(config.binary_path_override)
            );
            assert_eq!(shell["extraArgs"], json!(config.extra_args));
        }
        drop(host);
        fs::remove_dir_all(home).unwrap();
    }
}
