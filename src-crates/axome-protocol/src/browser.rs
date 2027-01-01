use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum BrowserColorScheme {
    #[default]
    Auto,
    Dark,
    Light,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BrowserConsoleEntry {
    #[serde(default)]
    pub seq: u64,
    pub level: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BrowserNetworkEntry {
    #[serde(default)]
    pub seq: u64,
    pub method: String,
    pub url: String,
    pub status: Option<u16>,
    pub failure: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BrowserTelemetry {
    #[serde(default)]
    pub seq: u64,
    pub console: Vec<BrowserConsoleEntry>,
    pub network: Vec<BrowserNetworkEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BrowserThemeSlot {
    pub polarity: String,
    pub css_vars: BTreeMap<String, String>,
    pub colors: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BrowserThemeSync {
    pub active_polarity: String,
    pub dark: BrowserThemeSlot,
    pub light: BrowserThemeSlot,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BrowserPresentedEvent {
    pub folder_path: String,
    pub url: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_wire_types_round_trip() {
        let presented = BrowserPresentedEvent {
            folder_path: "/repo".into(),
            url: "http://localhost:5173".into(),
            title: "Dev".into(),
            display_url: None,
            session_id: Some("sess-1".into()),
        };
        let encoded = serde_json::to_string(&presented).unwrap();
        let decoded: BrowserPresentedEvent = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, presented);

        let sync = crate::browser_kit::default_theme_sync();
        let sync_json = serde_json::to_string(&sync).unwrap();
        let sync_decoded: BrowserThemeSync = serde_json::from_str(&sync_json).unwrap();
        assert_eq!(sync_decoded, sync);
    }
}
