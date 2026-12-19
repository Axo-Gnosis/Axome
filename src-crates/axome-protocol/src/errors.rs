use crate::rpc::WireError;
use serde::{ser::SerializeStruct, Serialize};

/// Unified error type returned by host operations and application commands.
///
/// Implements `Serialize` so errors can cross IPC/RPC boundaries as structured JSON.
#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("Database error: {0}")]
    Database(String),

    #[error("PTY error: {0}")]
    Pty(String),

    /// The owning host rejected a new run before spawning a process.
    #[error("Terminal launch rejected: {0}")]
    RunLaunchRejected(String),

    #[error("IO error: {0}")]
    Io(String),

    #[error("Not found: {0}")]
    NotFound(String),

    #[error("Invalid argument: {0}")]
    InvalidArgument(String),

    #[error("Internal error: {0}")]
    Internal(String),

    #[error("Remote error: {0}")]
    Remote(String),

    #[error("Host {host} unavailable: {message}")]
    HostUnavailable { host: String, message: String },

    #[error("Branch not fully merged: {branch}")]
    BranchUnmerged { branch: String, message: String },

    #[error("Working tree has uncommitted changes")]
    DirtyWorktree { message: String },

    /// The OS trash refused the item. Typed so the frontend can offer a
    /// permanent delete instead of failing.
    #[error("{message}")]
    TrashUnavailable { message: String },

    /// Push/pull/sync needs an upstream the branch does not have; the UI offers Publish.
    #[error("Branch '{branch}' has no upstream branch")]
    NoUpstream { branch: String },
    /// The remote refused the push (non-fast-forward or stale lease).
    #[error("{message}")]
    PushRejected { message: String },
    /// The command stopped on merge conflicts, or refused because unmerged paths remain.
    #[error("{message}")]
    MergeConflicts { message: String },
    /// The branch is checked out in another worktree.
    #[error("Branch '{branch}' is checked out in the worktree at {path}")]
    BranchInWorktree { branch: String, path: String },
    /// A linked worktree refused removal because it has modified or untracked files.
    #[error("{message}")]
    WorktreeHasChanges { path: String, message: String },
    /// Staging would record files that still contain conflict markers.
    #[error("Files still contain conflict markers: {}", paths.join(", "))]
    ConflictMarkers { paths: Vec<String> },

    /// A write lost a race: the file changed since the version the caller read.
    #[error("File changed on disk")]
    Conflict { current_version: String },

    /// A conditional write found nothing there: the file was deleted after the
    /// caller read it. Distinct from `Conflict`, which always has a current
    /// version to report; recreating a deleted file needs an explicit
    /// unconditional write.
    #[error("File deleted on disk")]
    Deleted { path: String },

    /// A start was refused because the session id already has a live server.
    /// Typed so the caller can decide: the owner of an id may replace its own
    /// orphan (a reloaded webview leaves one behind), while anyone else must
    /// not, because stopping is killing.
    #[error("LSP session {session_id} is already active")]
    LspAlreadyActive { session_id: String },

    /// A file exceeds a read ceiling. Typed so the editor can offer the
    /// streamed path instead of matching on message text.
    #[error("File is {size} bytes; the read limit is {limit} bytes")]
    TooLarge { size: u64, limit: u64 },
}

impl Serialize for ApiError {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        if let ApiError::HostUnavailable { host, message } = self {
            let mut state = serializer.serialize_struct("ApiError", 3)?;
            state.serialize_field("kind", "hostUnavailable")?;
            state.serialize_field("host", host)?;
            state.serialize_field("message", message)?;
            return state.end();
        }

        if let ApiError::BranchUnmerged { branch, message } = self {
            let mut state = serializer.serialize_struct("ApiError", 3)?;
            state.serialize_field("kind", "branchUnmerged")?;
            state.serialize_field("branch", branch)?;
            state.serialize_field("message", message)?;
            return state.end();
        }

        if let ApiError::DirtyWorktree { message } = self {
            let mut state = serializer.serialize_struct("ApiError", 2)?;
            state.serialize_field("kind", "dirtyWorktree")?;
            state.serialize_field("message", message)?;
            return state.end();
        }

        if let ApiError::TrashUnavailable { message } = self {
            let mut state = serializer.serialize_struct("ApiError", 2)?;
            state.serialize_field("kind", "trashUnavailable")?;
            state.serialize_field("message", message)?;
            return state.end();
        }

        if let ApiError::NoUpstream { branch } = self {
            let mut state = serializer.serialize_struct("ApiError", 3)?;
            state.serialize_field("kind", "noUpstream")?;
            state.serialize_field("branch", branch)?;
            state.serialize_field("message", &self.to_string())?;
            return state.end();
        }

        if let ApiError::PushRejected { .. } = self {
            let mut state = serializer.serialize_struct("ApiError", 2)?;
            state.serialize_field("kind", "pushRejected")?;
            state.serialize_field("message", &self.to_string())?;
            return state.end();
        }

        if let ApiError::MergeConflicts { .. } = self {
            let mut state = serializer.serialize_struct("ApiError", 2)?;
            state.serialize_field("kind", "mergeConflicts")?;
            state.serialize_field("message", &self.to_string())?;
            return state.end();
        }

        if let ApiError::BranchInWorktree { branch, path } = self {
            let mut state = serializer.serialize_struct("ApiError", 4)?;
            state.serialize_field("kind", "branchInWorktree")?;
            state.serialize_field("branch", branch)?;
            state.serialize_field("path", path)?;
            state.serialize_field("message", &self.to_string())?;
            return state.end();
        }

        if let ApiError::WorktreeHasChanges { path, .. } = self {
            let mut state = serializer.serialize_struct("ApiError", 3)?;
            state.serialize_field("kind", "worktreeHasChanges")?;
            state.serialize_field("path", path)?;
            state.serialize_field("message", &self.to_string())?;
            return state.end();
        }

        if let ApiError::ConflictMarkers { paths } = self {
            let mut state = serializer.serialize_struct("ApiError", 3)?;
            state.serialize_field("kind", "conflictMarkers")?;
            state.serialize_field("paths", paths)?;
            state.serialize_field("message", &self.to_string())?;
            return state.end();
        }

        if let ApiError::Conflict { current_version } = self {
            let mut state = serializer.serialize_struct("ApiError", 2)?;
            state.serialize_field("kind", "conflict")?;
            state.serialize_field("currentVersion", current_version)?;
            return state.end();
        }

        if let ApiError::Deleted { path } = self {
            let mut state = serializer.serialize_struct("ApiError", 2)?;
            state.serialize_field("kind", "deleted")?;
            state.serialize_field("path", path)?;
            return state.end();
        }

        if let ApiError::RunLaunchRejected(message) = self {
            let mut state = serializer.serialize_struct("ApiError", 2)?;
            state.serialize_field("kind", "runLaunchRejected")?;
            state.serialize_field("message", message)?;
            return state.end();
        }

        if let ApiError::LspAlreadyActive { session_id } = self {
            let mut state = serializer.serialize_struct("ApiError", 2)?;
            state.serialize_field("kind", "lspAlreadyActive")?;
            state.serialize_field("sessionId", session_id)?;
            return state.end();
        }

        if let ApiError::TooLarge { size, limit } = self {
            let mut state = serializer.serialize_struct("ApiError", 4)?;
            state.serialize_field("kind", "tooLarge")?;
            state.serialize_field("size", size)?;
            state.serialize_field("limit", limit)?;
            state.serialize_field("message", &self.to_string())?;
            return state.end();
        }

        // Keep legacy command errors as readable strings. Only typed
        // branches that frontend code matches directly serialize as objects.
        serializer.serialize_str(&self.to_string())
    }
}

impl From<ApiError> for WireError {
    fn from(error: ApiError) -> Self {
        match error {
            ApiError::HostUnavailable { host, message } => {
                WireError::HostUnavailable { host, message }
            }
            ApiError::Database(message) => WireError::Database { message },
            ApiError::Pty(message) => WireError::Pty { message },
            ApiError::RunLaunchRejected(message) => WireError::RunLaunchRejected { message },
            ApiError::Io(message) => WireError::Io { message },
            ApiError::NotFound(message) => WireError::NotFound { message },
            ApiError::InvalidArgument(message) => WireError::InvalidArgument { message },
            ApiError::Internal(message) => WireError::Internal { message },
            ApiError::Remote(message) => WireError::Internal { message },
            ApiError::BranchUnmerged { branch, message } => {
                WireError::BranchUnmerged { branch, message }
            }
            ApiError::DirtyWorktree { message } => WireError::DirtyWorktree { message },
            ApiError::TrashUnavailable { message } => WireError::TrashUnavailable { message },
            ApiError::NoUpstream { branch } => WireError::NoUpstream { branch },
            ApiError::PushRejected { message } => WireError::PushRejected { message },
            ApiError::MergeConflicts { message } => WireError::MergeConflicts { message },
            ApiError::BranchInWorktree { branch, path } => {
                WireError::BranchInWorktree { branch, path }
            }
            ApiError::WorktreeHasChanges { path, message } => {
                WireError::WorktreeHasChanges { path, message }
            }
            ApiError::ConflictMarkers { paths } => WireError::ConflictMarkers { paths },
            ApiError::Conflict { current_version } => WireError::Conflict { current_version },
            ApiError::Deleted { path } => WireError::Deleted { path },
            ApiError::LspAlreadyActive { session_id } => WireError::LspAlreadyActive { session_id },
            ApiError::TooLarge { size, limit } => WireError::TooLarge { size, limit },
        }
    }
}

impl From<WireError> for ApiError {
    fn from(error: WireError) -> Self {
        match error {
            WireError::HostUnavailable { host, message } => {
                ApiError::HostUnavailable { host, message }
            }
            WireError::Database { message } => ApiError::Database(message),
            WireError::Pty { message } => ApiError::Pty(message),
            WireError::RunLaunchRejected { message } => ApiError::RunLaunchRejected(message),
            WireError::Io { message } => ApiError::Io(message),
            WireError::NotFound { message } => ApiError::NotFound(message),
            WireError::InvalidArgument { message } => ApiError::InvalidArgument(message),
            WireError::Internal { message } => ApiError::Internal(message),
            WireError::BranchUnmerged { branch, message } => {
                ApiError::BranchUnmerged { branch, message }
            }
            WireError::DirtyWorktree { message } => ApiError::DirtyWorktree { message },
            WireError::TrashUnavailable { message } => ApiError::TrashUnavailable { message },
            WireError::NoUpstream { branch } => ApiError::NoUpstream { branch },
            WireError::PushRejected { message } => ApiError::PushRejected { message },
            WireError::MergeConflicts { message } => ApiError::MergeConflicts { message },
            WireError::BranchInWorktree { branch, path } => {
                ApiError::BranchInWorktree { branch, path }
            }
            WireError::WorktreeHasChanges { path, message } => {
                ApiError::WorktreeHasChanges { path, message }
            }
            WireError::ConflictMarkers { paths } => ApiError::ConflictMarkers { paths },
            WireError::Conflict { current_version } => ApiError::Conflict { current_version },
            WireError::Deleted { path } => ApiError::Deleted { path },
            WireError::LspAlreadyActive { session_id } => ApiError::LspAlreadyActive { session_id },
            WireError::TooLarge { size, limit } => ApiError::TooLarge { size, limit },
            WireError::Unauthorized { message } => ApiError::Remote(message),
        }
    }
}

#[cfg(feature = "host")]
impl From<rusqlite::Error> for ApiError {
    fn from(e: rusqlite::Error) -> Self {
        ApiError::Database(e.to_string())
    }
}

impl From<std::io::Error> for ApiError {
    fn from(e: std::io::Error) -> Self {
        ApiError::Io(e.to_string())
    }
}

#[cfg(feature = "host")]
impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        ApiError::Internal(e.to_string())
    }
}

#[cfg(feature = "host")]
impl From<tokio::task::JoinError> for ApiError {
    fn from(error: tokio::task::JoinError) -> Self {
        ApiError::Internal(error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn branch_unmerged_round_trips_over_wire() {
        let wire = WireError::from(ApiError::BranchUnmerged {
            branch: "feature".to_string(),
            message: "merge it first".to_string(),
        });
        assert_eq!(
            wire,
            WireError::BranchUnmerged {
                branch: "feature".to_string(),
                message: "merge it first".to_string(),
            }
        );

        match ApiError::from(wire) {
            ApiError::BranchUnmerged { branch, message } => {
                assert_eq!(branch, "feature");
                assert_eq!(message, "merge it first");
            }
            error => panic!("expected BranchUnmerged, got {error:?}"),
        }
    }

    #[test]
    fn io_round_trips_over_wire() {
        let wire = WireError::from(ApiError::Io("disk full".to_string()));
        assert_eq!(
            wire,
            WireError::Io {
                message: "disk full".to_string(),
            }
        );

        match ApiError::from(wire) {
            ApiError::Io(message) => assert_eq!(message, "disk full"),
            error => panic!("expected Io, got {error:?}"),
        }
    }

    #[test]
    fn legacy_errors_still_serialize_as_strings() {
        assert_eq!(
            serde_json::to_value(ApiError::Io("disk full".to_string())).unwrap(),
            json!("IO error: disk full")
        );
    }

    #[test]
    fn structured_errors_keep_frontend_shape() {
        assert_eq!(
            serde_json::to_value(ApiError::BranchUnmerged {
                branch: "feature".to_string(),
                message: "merge it first".to_string(),
            })
            .unwrap(),
            json!({
                "kind": "branchUnmerged",
                "branch": "feature",
                "message": "merge it first",
            })
        );
        assert_eq!(
            serde_json::to_value(ApiError::DirtyWorktree {
                message: "commit first".to_string(),
            })
            .unwrap(),
            json!({
                "kind": "dirtyWorktree",
                "message": "commit first",
            })
        );
        assert_eq!(
            serde_json::to_value(ApiError::TrashUnavailable {
                message: "no trash".into(),
            })
            .unwrap(),
            json!({
                "kind": "trashUnavailable",
                "message": "no trash",
            })
        );
        assert_eq!(
            serde_json::to_value(ApiError::NoUpstream {
                branch: "feature".to_string(),
            })
            .unwrap(),
            json!({
                "kind": "noUpstream",
                "branch": "feature",
                "message": "Branch 'feature' has no upstream branch",
            })
        );
        assert_eq!(
            serde_json::to_value(ApiError::PushRejected {
                message: "failed to push some refs".to_string(),
            })
            .unwrap(),
            json!({
                "kind": "pushRejected",
                "message": "failed to push some refs",
            })
        );
        assert_eq!(
            serde_json::to_value(ApiError::MergeConflicts {
                message: "CONFLICT (content): Merge conflict in a.txt".to_string(),
            })
            .unwrap(),
            json!({
                "kind": "mergeConflicts",
                "message": "CONFLICT (content): Merge conflict in a.txt",
            })
        );
        assert_eq!(
            serde_json::to_value(ApiError::BranchInWorktree {
                branch: "feature".to_string(),
                path: "/tmp/worktree".to_string(),
            })
            .unwrap(),
            json!({
                "kind": "branchInWorktree",
                "branch": "feature",
                "path": "/tmp/worktree",
                "message": "Branch 'feature' is checked out in the worktree at /tmp/worktree",
            })
        );
        assert_eq!(
            serde_json::to_value(ApiError::WorktreeHasChanges {
                path: "/tmp/worktree".to_string(),
                message: "worktree contains modified or untracked files".to_string(),
            })
            .unwrap(),
            json!({
                "kind": "worktreeHasChanges",
                "path": "/tmp/worktree",
                "message": "worktree contains modified or untracked files",
            })
        );
        assert_eq!(
            serde_json::to_value(ApiError::ConflictMarkers {
                paths: vec!["a.txt".to_string(), "b.txt".to_string()],
            })
            .unwrap(),
            json!({
                "kind": "conflictMarkers",
                "paths": ["a.txt", "b.txt"],
                "message": "Files still contain conflict markers: a.txt, b.txt",
            })
        );
        assert_eq!(
            serde_json::to_value(ApiError::Conflict {
                current_version: "abc123".to_string(),
            })
            .unwrap(),
            json!({
                "kind": "conflict",
                "currentVersion": "abc123",
            })
        );
        assert_eq!(
            serde_json::to_value(ApiError::Deleted {
                path: "src/main.rs".to_string(),
            })
            .unwrap(),
            json!({
                "kind": "deleted",
                "path": "src/main.rs",
            })
        );
        assert_eq!(
            serde_json::to_value(ApiError::LspAlreadyActive {
                session_id: "nil:/w@main".to_string(),
            })
            .unwrap(),
            json!({
                "kind": "lspAlreadyActive",
                "sessionId": "nil:/w@main",
            })
        );
        assert_eq!(
            serde_json::to_value(ApiError::TooLarge {
                size: 20,
                limit: 16
            })
            .unwrap(),
            json!({
                "kind": "tooLarge",
                "size": 20,
                "limit": 16,
                "message": "File is 20 bytes; the read limit is 16 bytes",
            })
        );
    }
}
