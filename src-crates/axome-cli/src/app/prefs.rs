//! Fullscreen-only display preferences persisted as `cli.json` in the Axome
//! config directory.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::theme::ThemeMode;

const FILE: &str = "cli.json";

/// Missing fields (and unreadable files) fall back to [`Default`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct CliPrefs {
    pub theme: ThemeMode,
    pub show_images: bool,
    pub project_colors: bool,
}

impl Default for CliPrefs {
    fn default() -> Self {
        Self {
            theme: ThemeMode::default(),
            show_images: true,
            project_colors: true,
        }
    }
}

impl CliPrefs {
    pub fn load(config_dir: &Path) -> Self {
        std::fs::read_to_string(config_dir.join(FILE))
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    pub fn save(self, config_dir: &Path) {
        let _ = std::fs::create_dir_all(config_dir);
        if let Ok(json) = serde_json::to_string_pretty(&self) {
            let _ = std::fs::write(config_dir.join(FILE), json);
        }
    }
}
