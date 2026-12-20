//! The machines this one reaches: the list, pairing with another machine
//! through its link, renaming, removing, and revoking a paired peer.
use crate::{
    auth,
    context::{on_host, ServerContext},
    coordinator, membership, route,
};
use axome_client::{parse_id, Client, ClientError, MachineId};
use axome_core::{errors::ApiError, Host};
use axome_protocol::{
    machines::{Machine, MachineSource, Membership},
    pairing::PairLink,
    rpc::WireError,
    settings::MachineSettings,
};
use std::{collections::BTreeMap, sync::Arc, time::Duration};

const PAIR_TIMEOUT: Duration = Duration::from_secs(30);

fn validate_name(name: &str) -> Result<(), ApiError> {
    if name.is_empty()
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return Err(ApiError::InvalidArgument(
            "Machine name must match [A-Za-z0-9_-]+".into(),
        ));
    }
    Ok(())
}

async fn settings(host: &Arc<Host>) -> Result<BTreeMap<String, MachineSettings>, WireError> {
    on_host(host, |host| {
        Ok(host.settings_get_effective(None)?.settings.machines)
    })
    .await
}

/// The coordinator list this machine is a member of, if any.
pub(crate) async fn membership(host: &Arc<Host>) -> Result<Option<Membership>, WireError> {
    on_host(host, |host| {
        Ok(membership::get(
            &host.dirs.data,
            &host.settings_get_effective(None)?.settings.machines,
        )?)
    })
    .await
}

pub(crate) async fn list(host: &Arc<Host>) -> Result<Vec<Machine>, WireError> {
    on_host(host, |host| {
        let mut machines = Vec::new();
        for (name, remote) in host.settings_get_effective(None)?.settings.machines {
            if let Err(error) = parse_id(&remote.id) {
                tracing::warn!(%name, %error, "skipping invalid remote");
                continue;
            }
            machines.push(Machine {
                id: remote.id,
                name,
                addresses: remote.addresses,
                source: MachineSource::Direct,
            });
        }
        for machine in membership::machines(&host.dirs.data)? {
            if !machines.iter().any(|direct| direct.id == machine.id) {
                machines.push(Machine {
                    id: machine.id,
                    name: machine.name,
                    addresses: machine.addresses,
                    source: MachineSource::Coordinator,
                });
            }
        }
        Ok(machines)
    })
    .await
}

pub(crate) async fn pair(
    host: &Arc<Host>,
    context: &Arc<ServerContext>,
    link: String,
    name: String,
    replace: bool,
) -> Result<Machine, WireError> {
    validate_name(&name)?;
    let link = link
        .parse::<PairLink>()
        .map_err(ApiError::InvalidArgument)?;
    let key = parse_id(&link.id).map_err(|e| ApiError::InvalidArgument(e.to_string()))?;
    let _edit = if link.join {
        Some(context.config_edit.lock().await)
    } else {
        None
    };
    let joining = if link.join {
        let guard = context.membership.lock().await;
        if context.config.coordinator() {
            return Err(ApiError::InvalidArgument(
                "A coordinator cannot join another list.".into(),
            )
            .into());
        }
        if let Some(managed) = membership(host).await? {
            return Err(ApiError::InvalidArgument(format!(
                "Already managed by {}. Leave it first.",
                managed.coordinator_name
            ))
            .into());
        }
        Some(guard)
    } else {
        None
    };
    let expected = settings(host).await?;
    if expected.contains_key(&name) != replace {
        return Err(ApiError::InvalidArgument(if replace {
            format!("Machine `{name}` no longer exists; use Pair instead")
        } else {
            format!("Machine `{name}` already exists; use Re-pair instead")
        })
        .into());
    }
    let unavailable = |error: ClientError| WireError::HostUnavailable {
        host: link.id.clone(),
        message: error.to_string(),
    };
    let network = context.network.get(context).await.map_err(unavailable)?;
    if link.join {
        let relays = context
            .config
            .effective(link.relays.clone())
            .map_err(|e| ApiError::InvalidArgument(e.to_string()))?;
        network
            .set_relays(&relays)
            .await
            .map_err(|e| ApiError::InvalidArgument(e.to_string()))?;
    }
    let result: Result<_, WireError> = async {
        let client = pair_with(&network, &link, key, &name).await?;
        let mut machines = expected.clone();
        let old = machines.insert(
            name.clone(),
            MachineSettings {
                addresses: link.addresses.clone(),
                id: link.id.clone(),
            },
        );
        let unchanged = expected == machines;
        on_host(host, move |host| {
            host.settings_replace_machines(expected, machines)
        })
        .await?;
        if let Some(mut slot) = joining {
            membership::join(context, &mut slot, key, client, link.relays.clone()).await?;
        } else {
            client.close();
            // Re-pairing can restore access without changing the watched settings.
            if unchanged {
                context.machines_changed();
            }
        }
        Ok(old)
    }
    .await;
    if link.join && result.is_err() {
        // An unsuccessful invitation must not leave its relay pins installed.
        context
            .network
            .refresh_relays(context)
            .await
            .map_err(unavailable)?;
    }
    if let Some(previous) = result?.filter(|previous| previous.id != link.id) {
        route::close_machine(context, &previous.id).await;
    }
    Ok(Machine {
        id: link.id,
        name,
        addresses: link.addresses,
        source: MachineSource::Direct,
    })
}

async fn pair_with(
    network: &crate::endpoint::Network,
    link: &PairLink,
    key: MachineId,
    name: &str,
) -> Result<Client, WireError> {
    let addr = network.address_of(key, &link.addresses).await;
    if addr.addrs.is_empty() {
        return Err(WireError::InvalidArgument {
            message: "This link has no address this computer can reach. Add a relay both machines use, or pair on the same network.".into(),
        });
    }
    let direct_only = addr.relay_urls().next().is_none();
    let client = Client::connect(network.endpoint(), addr)
        .await
        .map_err(|error| WireError::HostUnavailable {
            host: link.id.clone(),
            message: if direct_only {
                format!("{error} (no shared relay)")
            } else {
                error.to_string()
            },
        })?;
    let label = if link.join {
        crate::config::machine_name()
    } else {
        name.to_owned()
    };
    // The other machine answers at once; a stuck one must not hold this RPC.
    tokio::time::timeout(PAIR_TIMEOUT, client.pair(&link.token, &label, link.join))
        .await
        .unwrap_or_else(|_| {
            Err(ClientError::Timeout(format!(
                "The other machine did not answer the pairing request within {} seconds",
                PAIR_TIMEOUT.as_secs()
            )))
        })
        .map_err(|error| match error {
            ClientError::Wire(WireError::Unauthorized { message }) => {
                WireError::InvalidArgument { message }
            }
            other => WireError::HostUnavailable {
                host: link.id.clone(),
                message: other.to_string(),
            },
        })?;
    Ok(client)
}

pub(crate) async fn rename(host: &Arc<Host>, id: String, name: String) -> Result<(), WireError> {
    change(host, &id, Some(name)).await
}

pub(crate) async fn remove(
    host: &Arc<Host>,
    context: &Arc<ServerContext>,
    id: String,
) -> Result<(), WireError> {
    change(host, &id, None).await?;
    route::close_machine(context, &id).await;
    Ok(())
}

async fn change(host: &Arc<Host>, id: &str, name: Option<String>) -> Result<(), WireError> {
    parse_id(id).map_err(|error| ApiError::InvalidArgument(error.to_string()))?;
    let expected = settings(host).await?;
    let (current, entry) = expected
        .iter()
        .find(|(_, entry)| entry.id == id)
        .ok_or_else(|| ApiError::NotFound(format!("Unknown machine {id}")))?;
    let mut machines = expected.clone();
    machines.remove(current);
    if let Some(name) = name {
        validate_name(&name)?;
        if expected.contains_key(&name) {
            return Err(ApiError::InvalidArgument("Machine name already exists".into()).into());
        }
        machines.insert(name, entry.clone());
    }
    on_host(host, move |host| {
        host.settings_replace_machines(expected, machines)
    })
    .await
}

/// Revokes a paired device, or with `member` a coordinator list member, and
/// closes its connections.
pub(crate) async fn revoke(
    host: &Arc<Host>,
    context: &Arc<ServerContext>,
    key: MachineId,
    member: bool,
) -> Result<(), WireError> {
    let extra = context.config.authorized_keys_file.clone();
    let _pairing = context.pairing.lock().await;
    on_host(host, move |host| {
        if extra.is_some_and(|path| auth::file_contains_id(&path, key)) {
            return Err(ApiError::InvalidArgument(
                "declared in configuration".into(),
            ));
        }
        if member
            && !coordinator::list(&host.dirs.data)?
                .iter()
                .any(|m| m.id == key.to_string())
        {
            return Err(ApiError::NotFound(format!(
                "Unknown member {}",
                key.to_string()
            )));
        }
        if !auth::remove(&host.dirs.config, key)? && !member {
            return Err(ApiError::NotFound(format!("Unknown device {key}")));
        }
        coordinator::remove(&host.dirs.data, &key.to_string())?;
        Ok(())
    })
    .await?;
    let _ = context.revoked.send(key);
    context.machines_changed();
    Ok(())
}
