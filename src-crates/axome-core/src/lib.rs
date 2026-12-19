#![recursion_limit = "256"]

mod dirs;
pub mod errors;
pub mod events;
mod host;
mod operations;
pub mod services;

pub use dirs::HostDirs;
pub use host::{Host, HostOptions, PtyStreamAttachment};
pub use services::axo::tree::{TreeAssistantBlock, TreeJournal, TreeRecord, TreeRecordKind};

/// Encodes raw digest bytes as lowercase hexadecimal.
pub fn encode_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

pub const SUPERVISOR_ROUTE: &str = "__axo-supervisor";

pub fn run_supervisor(
    args: impl IntoIterator<Item = std::ffi::OsString>,
) -> std::process::ExitCode {
    axo::exec::supervisor::run(args)
}
