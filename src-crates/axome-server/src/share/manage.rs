//! `#[authority(local)]` share-host management RPC commands.

use super::{
    store::{self, StoredShareHost},
    wire::{dial_endpoint, io_wire, send_on, unavailable, unexpected_reply, PAIR_TIMEOUT},
};
use crate::{auth, config, context::ServerContext, coordinator};
use axome_client::parse_id;
use axome_core::errors::ApiError;
use axome_protocol::{
    pairing::{PairKind, PairLink},
    rpc::WireError,
    share::{
        CoordinatorMirrorSpec, ShareControlReply, ShareControlRequest, ShareHost, ShareHostSource,
        SharedShareHost,
    },
};
use std::sync::Arc;

/// Pair with an `axome-share` host using an `axome-pair://...?share&u=...` link.
pub(crate) async fn pair_share_host(
    context: &Arc<ServerContext>,
    link_str: String,
    name: String,
    share_with_fleet: bool,
) -> Result<ShareHost, WireError> {
    let link = link_str
        .parse::<PairLink>()
        .map_err(|error| WireError::InvalidArgument {
            message: format!("Invalid share host pairing link: {error}"),
        })?;
    let PairKind::Share {
        base_domain,
        relays: share_relays,
    } = link.kind
    else {
        return Err(WireError::InvalidArgument {
            message: "Expected an axome-share pairing link (?share)".into(),
        });
    };
    let trimmed = name.trim();
    let name = if trimmed.is_empty() {
        base_domain.clone()
    } else {
        trimmed.to_owned()
    };
    let share_id = parse_id(&link.id).map_err(|error| WireError::InvalidArgument {
        message: format!("Invalid share host id: {error}"),
    })?;

    let coordinator_spec = if share_with_fleet {
        if !context.config.coordinator() {
            return Err(WireError::InvalidArgument {
                message: "Only a coordinator can share a host with the fleet".into(),
            });
        }
        let network =
            context
                .network
                .current()
                .await
                .ok_or_else(|| WireError::InvalidArgument {
                    message: "Network not running".into(),
                })?;
        let relays = context.config.own_relays().map_err(ApiError::from)?;
        Some(CoordinatorMirrorSpec {
            id: context.config.machine_id.clone(),
            addresses: context.config.addresses(&network, None),
            relays,
        })
    } else {
        None
    };

    // Register in coordinator_share_hosts.json BEFORE dialing so axome-share can
    // immediately sync publishers on its inbound callback after handling `Pair`.
    let previous_shared = if share_with_fleet {
        let entry = SharedShareHost {
            id: link.id.clone(),
            name: name.clone(),
            base_domain: base_domain.clone(),
            addresses: link.addresses.clone(),
            relays: share_relays.clone(),
        };
        let _pairing = context.pairing.lock().await;
        let data = context.dirs.data.clone();
        tokio::task::spawn_blocking(move || coordinator::register_share_host(&data, entry))
            .await
            .map_err(ApiError::from)?
            .map_err(io_wire)?
    } else {
        None
    };

    let network = match context.network.get(context).await {
        Ok(network) => network,
        Err(error) => {
            if share_with_fleet {
                rollback_shared_host(context, &link.id, previous_shared).await;
            }
            return Err(unavailable(&link.id, error));
        }
    };

    let installed_relays = !share_relays.is_empty();
    if installed_relays {
        if let Err(error) = network.ensure_relays(&share_relays).await {
            if share_with_fleet {
                rollback_shared_host(context, &link.id, previous_shared).await;
            }
            return Err(WireError::InvalidArgument {
                message: format!("Could not apply the pairing link's relay settings: {error}"),
            });
        }
    }

    let pair_result = async {
        let conn =
            dial_endpoint(&network, share_id, &link.addresses, &share_relays, &link.id).await?;
        let req = ShareControlRequest::Pair {
            token: link.token.clone(),
            name: config::machine_name(),
            coordinator: coordinator_spec,
        };
        let reply = send_on(&conn, &link.id, &req, PAIR_TIMEOUT).await;
        conn.close(0u32.into(), b"done");
        match reply? {
            ShareControlReply::Paired => Ok(()),
            ShareControlReply::Error(WireError::Unauthorized { .. }) => {
                Err(WireError::InvalidArgument {
                    message: "The pairing link is invalid or expired.".into(),
                })
            }
            ShareControlReply::Error(error) => Err(error),
            other => Err(unexpected_reply(&link.id, other)),
        }
    }
    .await;

    if let Err(error) = pair_result {
        if installed_relays {
            context.share_backend.sync_extra_relays().await;
        }
        if share_with_fleet {
            rollback_shared_host(context, &link.id, previous_shared).await;
        }
        return Err(error);
    }

    let stored = StoredShareHost {
        id: link.id.clone(),
        name: name.clone(),
        base_domain: base_domain.clone(),
        addresses: link.addresses.clone(),
        relays: share_relays,
    };
    let (hosts, hosts_changed) = {
        let _hosts = context.share_backend.hosts_lock.lock().await;
        let config_dir = context.dirs.config.clone();
        let upsert_res =
            tokio::task::spawn_blocking(move || store::upsert_direct_host(&config_dir, stored))
                .await
                .map_err(ApiError::from)
                .and_then(|res| res.map_err(|err| ApiError::Io(err.to_string())));
        if let Err(error) = upsert_res {
            drop(_hosts);
            if installed_relays {
                context.share_backend.sync_extra_relays().await;
            }
            if share_with_fleet {
                rollback_shared_host(context, &link.id, previous_shared).await;
            }
            return Err(error.into());
        }
        context.share_backend.refresh_locked().await
    };
    if hosts_changed {
        context.share_backend.notify_hosts_changed();
    }
    context.shares_changed();
    if share_with_fleet {
        context.machines_changed();
    }
    let host = hosts
        .into_iter()
        .find(|h| h.id == link.id)
        .unwrap_or(ShareHost {
            id: link.id,
            name,
            base_domain,
            addresses: link.addresses,
            source: ShareHostSource::Direct,
            is_default: true,
            declared: false,
        });
    Ok(host)
}

async fn rollback_shared_host(
    context: &Arc<ServerContext>,
    id: &str,
    previous: Option<SharedShareHost>,
) {
    let _pairing = context.pairing.lock().await;
    let data = context.dirs.data.clone();
    let id = id.to_owned();
    let _ =
        tokio::task::spawn_blocking(move || coordinator::restore_share_host(&data, &id, previous))
            .await;
}

pub(crate) async fn remove_share_host(
    context: &Arc<ServerContext>,
    id: String,
) -> Result<(), WireError> {
    if context.config.is_declared_share_host(&id) {
        return Err(WireError::InvalidArgument {
            message: "Share host is declared in configuration".into(),
        });
    }
    let removed_direct = {
        let _hosts = context.share_backend.hosts_lock.lock().await;
        let config_dir = context.dirs.config.clone();
        let id_clone = id.clone();
        tokio::task::spawn_blocking(move || store::remove_direct_host(&config_dir, &id_clone))
            .await
            .map_err(ApiError::from)?
            .map_err(io_wire)?
    };

    // Unconditionally clean coordinator_share_hosts.json even when coordinator mode
    // is disabled, matching `pairing::revoke`.
    let removed_shared = {
        let _pairing = context.pairing.lock().await;
        let data = context.dirs.data.clone();
        let id_clone = id.clone();
        let removed =
            tokio::task::spawn_blocking(move || coordinator::remove_share_host(&data, &id_clone))
                .await
                .map_err(ApiError::from)?
                .map_err(io_wire)?;
        if removed {
            if let Ok(key) = parse_id(&id) {
                auth::disconnect_if_unpaired(context, key);
            }
        }
        removed
    };

    if !removed_direct && !removed_shared {
        return Err(WireError::NotFound {
            message: format!("Unknown share host {id}"),
        });
    }
    context.share_backend.drop_connection(&id).await;
    context.share_backend.refresh_async().await;
    context.shares_changed();
    if removed_shared {
        context.machines_changed();
    }
    Ok(())
}

pub(crate) async fn set_default_share_host(
    context: &Arc<ServerContext>,
    id: String,
) -> Result<(), WireError> {
    let changed = {
        let _hosts = context.share_backend.hosts_lock.lock().await;
        let dirs = context.dirs.clone();
        let id_clone = id.clone();
        let is_declared = context.config.is_declared_share_host(&id);
        let updated = tokio::task::spawn_blocking(move || {
            store::set_default_host_id(&dirs, is_declared, &id_clone)
        })
        .await
        .map_err(ApiError::from)?
        .map_err(io_wire)?;
        if !updated {
            return Err(WireError::NotFound {
                message: format!("Unknown share host {id}"),
            });
        }
        context.share_backend.refresh_locked().await.1
    };

    if changed {
        context.share_backend.notify_hosts_changed();
    }
    context.shares_changed();
    Ok(())
}
