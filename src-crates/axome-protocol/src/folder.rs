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

/// A folder this host remembers as a project: pinned, or opened by a client.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProjectRow {
    pub folder_path: String,
    pub pinned: bool,
    /// RFC 3339, the last time a client opened it as a project.
    pub opened_at: String,
    /// RFC 3339, when the user removed this project from Recent; cleared on open or pin.
    pub dismissed_at: Option<String>,
    /// Whether the folder currently exists on disk.
    pub exists: bool,
}
