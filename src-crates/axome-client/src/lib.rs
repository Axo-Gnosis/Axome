pub mod client;
pub mod identity;
pub mod local;
mod ops;
pub mod peer_auth;
pub mod relay;
pub mod transport;
pub mod wire;

pub use client::Client;
pub use identity::{parse_id, Identity, MachineId};

use axome_protocol::{errors::ApiError, rpc::WireError};

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("{0}")]
    Transport(String),
    #[error("{0}")]
    Connection(String),
    #[error("{0}")]
    Timeout(String),
    /// The service answered with a typed error; displays its human message.
    #[error("{}", ApiError::from(.0.clone()))]
    Wire(WireError),
    #[error("{0}")]
    Identity(String),
}

impl ClientError {
    fn transport(context: impl std::fmt::Display, error: impl std::fmt::Display) -> Self {
        Self::Transport(format!("{context}: {error}"))
    }

    fn identity(context: impl std::fmt::Display, error: impl std::fmt::Display) -> Self {
        Self::Identity(format!("{context}: {error}"))
    }
}

/// The service's typed error as it sent it; any other failure means the
/// service itself could not be reached or understood.
impl From<ClientError> for ApiError {
    fn from(error: ClientError) -> Self {
        match error {
            ClientError::Wire(error) => error.into(),
            error => ApiError::Service(error.to_string()),
        }
    }
}
