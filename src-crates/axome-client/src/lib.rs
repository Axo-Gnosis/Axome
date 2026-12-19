pub mod client;
pub mod identity;
pub mod local;
mod ops;
pub mod transport;
pub mod wire;

pub use client::RemoteClient;
pub use identity::{parse_id, Identity, MachineId};

#[derive(Debug, thiserror::Error)]
pub enum RemoteError {
    #[error("{0}")]
    Transport(String),
    #[error("{0}")]
    Connection(String),
    #[error("{0}")]
    Timeout(String),
    #[error("{0:?}")]
    Wire(axome_protocol::rpc::WireError),
    #[error("{0}")]
    Identity(String),
}

impl RemoteError {
    fn transport(context: impl std::fmt::Display, error: impl std::fmt::Display) -> Self {
        Self::Transport(format!("{context}: {error}"))
    }

    fn identity(context: impl std::fmt::Display, error: impl std::fmt::Display) -> Self {
        Self::Identity(format!("{context}: {error}"))
    }
}
