//! Host-agnostic browser hook and presentation event types.

use std::sync::Arc;

use playwright_rs::protocol::ColorScheme;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum BrowserColorScheme {
    #[default]
    Auto,
    Dark,
    Light,
}

impl BrowserColorScheme {
    pub(crate) fn to_playwright(self) -> ColorScheme {
        match self {
            Self::Auto => ColorScheme::NoOverride,
            Self::Dark => ColorScheme::Dark,
            Self::Light => ColorScheme::Light,
        }
    }
}

#[derive(Default, Clone)]
pub struct BrowserHooks {
    /// Optional JavaScript injected before page scripts run, wrapped by this crate so it executes
    /// only when `location.protocol === 'file:'`.
    pub local_init_script: Option<Arc<str>>,
    /// Optional JavaScript evaluated after navigation/reload on `file://` pages so reused tabs
    /// stay synchronized with live host theme updates.
    pub local_apply_script: Option<Arc<str>>,
}

/// Wraps a host-supplied init script so it executes strictly on `file://` pages.
pub fn wrap_local_init_script(script: &str) -> String {
    format!("(() => {{ if (location.protocol !== 'file:') return; {script} }})();")
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BrowserTabSummary {
    pub tab_id: String,
    pub scope_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_dir: Option<String>,
    #[serde(default)]
    pub isolated: bool,
    pub name: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_url: Option<String>,
    pub title: String,
    pub persist: bool,
}

#[derive(Debug, Clone)]
pub enum BrowserEvent {
    TabPresented {
        tab: BrowserTabSummary,
        session_id: Option<String>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_local_init_script_guards_on_file_protocol() {
        let wrapped = wrap_local_init_script("window.__test = 1;");
        assert!(wrapped.contains("location.protocol !== 'file:'"));
        assert!(wrapped.contains("window.__test = 1;"));
    }
}
