use crate::rpc::WireError;
use serde::Serialize;

/// Unified error type returned by host operations and application commands.
///
/// Serializes as its message, the shape native commands return; typed errors
/// cross the RPC boundary as [`WireError`].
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

    /// A folder path does not exist. Typed so a deleted folder is never
    /// confused with one that exists but cannot be read.
    #[error("Folder not found: {path}")]
    FolderMissing { path: String },

    #[error("Invalid argument: {0}")]
    InvalidArgument(String),

    #[error("Internal error: {0}")]
    Internal(String),

    /// Reaching or managing the Axome service failed: the local service
    /// lifecycle, the desktop pipe, or a client call that never got a reply.
    #[error("Service error: {0}")]
    Service(String),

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

    /// A custom artifact subdomain slug is already claimed on the share host.
    #[error("{message}")]
    ShareSlugTaken { slug: String, message: String },

    /// A configured share host could not be reached.
    #[error("{message}")]
    ShareHostUnavailable { host: String, message: String },
}

impl Serialize for ApiError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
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
            ApiError::FolderMissing { path } => WireError::FolderMissing { path },
            ApiError::InvalidArgument(message) => WireError::InvalidArgument { message },
            ApiError::Internal(message) => WireError::Internal { message },
            ApiError::Service(message) => WireError::Internal { message },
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
            ApiError::ShareSlugTaken { slug, message } => {
                WireError::ShareSlugTaken { slug, message }
            }
            ApiError::ShareHostUnavailable { host, message } => {
                WireError::ShareHostUnavailable { host, message }
            }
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
            WireError::FolderMissing { path } => ApiError::FolderMissing { path },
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
            WireError::Unauthorized { message } | WireError::JoinAccepted { message } => {
                ApiError::Service(message)
            }
            WireError::ShareSlugTaken { slug, message } => {
                ApiError::ShareSlugTaken { slug, message }
            }
            WireError::ShareHostUnavailable { host, message } => {
                ApiError::ShareHostUnavailable { host, message }
            }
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
    fn share_slug_taken_round_trips_over_wire() {
        let wire = WireError::from(ApiError::ShareSlugTaken {
            slug: "my-demo".to_string(),
            message: "slug already taken".to_string(),
        });
        assert_eq!(
            wire,
            WireError::ShareSlugTaken {
                slug: "my-demo".to_string(),
                message: "slug already taken".to_string(),
            }
        );

        match ApiError::from(wire) {
            ApiError::ShareSlugTaken { slug, message } => {
                assert_eq!(slug, "my-demo");
                assert_eq!(message, "slug already taken");
            }
            error => panic!("expected ShareSlugTaken, got {error:?}"),
        }
    }

    #[test]
    fn share_host_unavailable_round_trips_over_wire() {
        let error = ApiError::ShareHostUnavailable {
            host: "host-1".to_string(),
            message: "share host offline".to_string(),
        };
        assert_eq!(error.to_string(), "share host offline");
        let wire = WireError::from(error);
        assert_eq!(
            wire,
            WireError::ShareHostUnavailable {
                host: "host-1".to_string(),
                message: "share host offline".to_string(),
            }
        );

        match ApiError::from(wire) {
            ApiError::ShareHostUnavailable { host, message } => {
                assert_eq!(host, "host-1");
                assert_eq!(message, "share host offline");
            }
            error => panic!("expected ShareHostUnavailable, got {error:?}"),
        }
    }

    #[test]
    fn errors_serialize_as_their_message() {
        assert_eq!(
            serde_json::to_value(ApiError::Io("disk full".to_string())).unwrap(),
            json!("IO error: disk full")
        );
        assert_eq!(
            serde_json::to_value(ApiError::TooLarge {
                size: 20,
                limit: 16
            })
            .unwrap(),
            json!("File is 20 bytes; the read limit is 16 bytes")
        );
    }
}
