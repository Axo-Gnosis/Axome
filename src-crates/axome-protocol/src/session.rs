use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MessageRole {
    User,
    Agent,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LastMessage {
    pub role: MessageRole,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct IndexedSession {
    pub session_id: String,
    pub title: Option<String>,
    pub icon: Option<String>,
    pub last_message: Option<LastMessage>,
    pub message_count: Option<u32>,
    pub updated_at: Option<String>,
    /// Model used by the latest assistant turn, not the configured default.
    pub model: Option<String>,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub pinned: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SessionIndexSnapshot {
    pub sessions: Vec<IndexedSession>,
    pub refreshing: bool,
    /// Last successful listing, even if a later attempt failed.
    pub last_refreshed_at: Option<String>,
    pub error: Option<String>,
    /// Non-fatal problems in the last successful listing.
    pub warning: Option<String>,
}
