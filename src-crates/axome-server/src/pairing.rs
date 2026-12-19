use crate::auth;
use axome_client::MachineId;
use axome_core::errors::ApiError;
use axome_protocol::{pairing::PairLink, server_config::SharedRelay};
use std::path::Path;

pub struct PairingLink {
    pub link: String,
    pub token: String,
}

pub(crate) fn issue(
    config_dir: &Path,
    id: MachineId,
    addresses: Vec<String>,
    relays: Vec<SharedRelay>,
    coordinator: bool,
    join: bool,
) -> anyhow::Result<PairingLink> {
    if join && !coordinator {
        return Err(
            ApiError::InvalidArgument("Only a coordinator can create a join link".into()).into(),
        );
    }
    let token = auth::write_pairing_token(config_dir, join)?;
    let link = PairLink {
        id: id.to_string(),
        token: token.clone(),
        join,
        addresses,
        relays,
    }
    .to_string();
    Ok(PairingLink { link, token })
}
