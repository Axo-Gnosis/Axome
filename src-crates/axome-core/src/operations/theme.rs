use crate::{
    errors::ApiError,
    services::{
        settings::{is_config_path_writable, SettingsService},
        theme::{read_theme_payload, validate_theme_file},
    },
    Host,
};
use axome_protocol::settings::{SettingsFileResult, ThemeFile, ThemeFilePayload};

impl Host {
    pub fn theme_get_global(&self) -> Result<ThemeFilePayload, ApiError> {
        self.watch_settings_paths(None);
        self.settings_watchers.sync_theme_external_watch();
        let path = self.dirs.theme_path();

        match read_theme_payload(&path) {
            Ok(payload) => {
                self.settings_watchers.record_theme(&payload);
                Ok(payload)
            }
            Err(error) => {
                let read_only = !is_config_path_writable(&path);
                tracing::warn!(path = %path.display(), %error, "falling back to default theme");
                Ok(ThemeFilePayload {
                    path: path.to_string_lossy().into_owned(),
                    loaded: false,
                    read_only,
                    theme: ThemeFile::default(),
                })
            }
        }
    }

    pub fn theme_set_global(&self, theme: ThemeFile) -> Result<ThemeFilePayload, ApiError> {
        let normalized = validate_theme_file(theme)?;
        let path = self.dirs.theme_path();
        let serialized = serde_json::to_string_pretty(&normalized)
            .map_err(|error| ApiError::Internal(format!("Failed to serialize theme: {error}")))?;
        {
            let _guard = SettingsService::mutation_lock();
            if !is_config_path_writable(&path) {
                return Err(ApiError::InvalidArgument(format!(
                    "Theme file {} is read-only (managed externally)",
                    path.display()
                )));
            }
            SettingsService::write_atomic(&path, &format!("{serialized}\n"))
                .map_err(ApiError::Io)?;
        }
        let payload = ThemeFilePayload {
            path: path.to_string_lossy().into_owned(),
            loaded: true,
            read_only: false,
            theme: normalized,
        };
        self.settings_watchers.notify_theme(payload.clone());
        Ok(payload)
    }

    pub fn theme_create_global_file(&self) -> Result<SettingsFileResult, ApiError> {
        let path = self.dirs.theme_path();
        let _guard = SettingsService::mutation_lock();
        // Use symlink_metadata so a dangling symlink (e.g. Matugen target not yet generated)
        // is never replaced with a regular file.
        if std::fs::symlink_metadata(&path).is_err() {
            if !is_config_path_writable(&path) {
                return Err(ApiError::InvalidArgument(format!(
                    "Theme directory for {} is read-only",
                    path.display()
                )));
            }
            let serialized = serde_json::to_string_pretty(&ThemeFile::default())
                .map_err(|error| ApiError::Internal(format!("Failed to serialize theme: {error}")))?;
            SettingsService::write_atomic(&path, &format!("{serialized}\n"))
                .map_err(ApiError::Io)?;
        }
        Ok(SettingsFileResult {
            path: path.to_string_lossy().into_owned(),
        })
    }
}
