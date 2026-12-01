use crate::rpc::PtyCursor;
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

/// A finished run kept until it is closed, even after its output tail expired.
/// `finished_at` is Unix epoch milliseconds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompletedTerminalItem {
    pub run_id: String,
    pub folder_path: String,
    pub kind: PtyKind,
    pub finished_at: i64,
    pub exit_code: Option<i32>,
    pub output_available: bool,
}

/// `Stop` ends the process and keeps the finished run; `Close` discards it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TerminalAction {
    Stop,
    Close,
}

/// Events for a host run. A shell can reuse its run ID across process incarnations.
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
    /// Marks the end of replay. Not a retained lifecycle event.
    Synced {
        run_id: String,
        exited: bool,
    },
}

/// Ordered delivery shared by native IPC and the adapters for remote streams.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PtyReplay {
    Reset {
        cursor: PtyCursor,
        lost_bytes: u64,
    },
    Output {
        start_offset: u64,
        bytes: Vec<u8>,
    },
    Event {
        sequence: u64,
        event: PtyEvent,
    },
    /// Transport failure, separate from the host's retained lifecycle events.
    Closed {
        message: String,
    },
}
