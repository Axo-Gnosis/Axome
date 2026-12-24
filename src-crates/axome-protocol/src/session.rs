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

/// How a run a chat reports ended. Aborted runs and fork endings are never reported.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SettledOutcome {
    Done,
    Failed,
    Interrupted,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChatRunSummary {
    pub run_id: String,
    pub outcome: SettledOutcome,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChatRow {
    pub session_id: String,
    pub folder_path: String,
    /// Whether the folder currently exists on disk.
    pub folder_exists: bool,
    pub title: Option<String>,
    pub icon: Option<String>,
    pub last_message: Option<LastMessage>,
    pub message_count: Option<u32>,
    pub updated_at: Option<String>,
    /// Model used by the latest assistant turn, not the configured default.
    pub model: Option<String>,
    pub done: bool,
    /// The completion the user has not seen yet. May precede the index refresh for that run.
    pub unseen_run_id: Option<String>,
    /// Latest settled run, independent of whether the chat has been read.
    pub last_run: Option<ChatRunSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChatList {
    pub chats: Vec<ChatRow>,
    pub refreshing: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChatCopied {
    pub folder_path: String,
    pub session_id: String,
}

/// The chat a move created. The original is Done unless `source_open` says why not.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChatMoved {
    pub folder_path: String,
    pub session_id: String,
    /// Why the original could not be marked Done; the copy exists either way.
    pub source_open: Option<String>,
}
