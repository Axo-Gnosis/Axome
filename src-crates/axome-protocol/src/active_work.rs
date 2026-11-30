use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveChatItem {
    pub session_id: String,
    pub folder_path: String,
    pub title: String,
    pub updated_at: i64,
    pub summary: crate::chat::ChatLiveSummary,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ActiveTerminalItem {
    pub run_id: String,
    pub folder_path: String,
    pub kind: crate::pty::PtyKind,
    pub started_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveWorkSnapshot {
    pub chats: Vec<ActiveChatItem>,
    pub terminals: Vec<ActiveTerminalItem>,
    /// Configured remote authorities whose work could not be observed.
    #[serde(default)]
    pub unreachable: Vec<String>,
}
