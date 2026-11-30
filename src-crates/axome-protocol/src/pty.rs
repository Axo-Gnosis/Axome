use serde::{Deserialize, Serialize};

/// Identity expected by an attaching client, independent of its view or transport.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PtyKind {
    Shell { preset: Option<String> },
    Task { task_id: String },
}

/// Events emitted over the lifecycle channel. `run_id` is the ephemeral
/// PTY identity minted by the frontend for one spawn; the durable tab
/// identity never reaches this layer.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum PtyEvent {
    Started {
        run_id: String,
        pid: Option<u32>,
    },
    Exit {
        run_id: String,
        code: Option<i32>,
    },
    Error {
        run_id: String,
        message: String,
    },
    /// Marks the end of replay for this attachment.
    Synced {
        run_id: String,
        sequence: u64,
    },
}
