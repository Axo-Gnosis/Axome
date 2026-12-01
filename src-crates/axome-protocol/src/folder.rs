use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FolderInfo {
    pub path: String,
    pub name: String,
}

/// Where the browser's path bar starts: Home, or a volume (a
/// user-visible mount or the root filesystem) with its display label.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PathRoot {
    pub kind: PathRootKind,
    pub label: String,
    pub path: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathRootKind {
    Home,
    Volume,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FolderEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
}

/// One-shot project launch options. No environment or watcher is started.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectMenuConfig {
    pub shells: crate::shell::ShellListing,
    pub tasks: Vec<crate::task::TaskDefinition>,
    /// A malformed task file does not hide the shell presets.
    pub tasks_error: Option<String>,
}

/// A folder in this host’s project catalog. Both timestamps are Unix epoch milliseconds.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SavedProject {
    pub path: String,
    pub added_at: i64,
    pub last_opened_at: i64,
}
