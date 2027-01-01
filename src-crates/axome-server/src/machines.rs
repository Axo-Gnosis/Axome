//! Direct pairings and coordinator invitations.
use crate::{
    context::{on_host, ServerContext},
    membership, route,
};
use axome_client::{parse_id, Client, ClientError, MachineId};
use axome_core::{errors::ApiError, Host};
use axome_protocol::{
    machines::{Machine, MachineSource, Membership},
    pairing::{PairKind, PairLink},
    rpc::WireError,
    settings::MachineSettings,
};
use std::{sync::Arc, time::Duration};

const PAIR_TIMEOUT: Duration = Duration::from_secs(30);

fn validate_name(name: &str) -> Result<(), ApiError> {
    if !axome_protocol::pairing::valid_machine_name(name) {
        return Err(ApiError::InvalidArgument(
            "Machine name must match [A-Za-z0-9_-]+".into(),
        ));
    }
    Ok(())
}

pub(crate) async fn membership(
    host: &Arc<Host>,
    context: &ServerContext,
) -> Result<Option<Membership>, WireError> {
    let inventory = context.inventory.read();
    let follow = context.config.follow.clone();
    on_host(host, move |host| {
        Ok(membership::get(
            &host.dirs.data,
            &inventory.rows,
            follow.as_ref(),
        )?)
    })
    .await
}

pub(crate) fn list(context: &ServerContext) -> Vec<Machine> {
    context.inventory.read().rows.clone()
}

fn accepted_failure(what: &str) -> WireError {
    WireError::JoinAccepted {
        message: format!(
            "The coordinator accepted this invitation, but this computer could not save its {what}. \
             Check the coordinator’s member list and request a new link."
        ),
    }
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
        .map_err(|_| ApiError::InvalidArgument("Invalid pairing link.".into()))?;
    if matches!(link.kind, PairKind::Share { .. }) {
        return Err(WireError::InvalidArgument {
            message: "This is a share-host pairing link; pair it in Settings → Sharing".into(),
        });
    }
    let join_relays = match &link.kind {
        PairKind::Join { relays } => Some(relays),
        PairKind::Direct | PairKind::Share { .. } => None,
    };
    let is_join = join_relays.is_some();
    let key = parse_id(&link.id)
        .map_err(|_| ApiError::InvalidArgument("Invalid pairing link.".into()))?;
    let _edit = if is_join {
        Some(context.config_edit.lock().await)
    } else {
        None
    };
    let joining = if is_join {
        let mut guard = context.membership.lock().await;
        if context.config.coordinator() {
            return Err(ApiError::InvalidArgument(
                "A coordinator cannot join another list.".into(),
            )
            .into());
        }
        if let Some(managed) = membership(host, context).await? {
            return Err(ApiError::InvalidArgument(format!(
                "Already managed by {}. Leave it first.",
                managed.coordinator_name
            ))
            .into());
        }
        membership::finish_removal(&mut guard).await;
        Some(guard)
    } else {
        None
    };
    // A hand edit may not have reached the watcher yet. Validate before spending the link.
    let inventory = context.refresh_machines().await?;
    if let Some(machine) = inventory.get(&link.id).map_err(ApiError::InvalidArgument)? {
        if machine.source == MachineSource::Direct && machine.name != name {
            return Err(ApiError::InvalidArgument(format!(
                "This machine is already paired as {}. Use Rename instead.",
                machine.name
            ))
            .into());
        }
    }
    inventory.check_name(&link.id, &name)?;
    if inventory.direct.contains_key(&name) != replace {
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
    if let Some(relays) = join_relays {
        context
            .network
            .invitation_relays(context, &network, relays.clone())
            .await
            .map_err(|_| {
                ApiError::InvalidArgument("Could not apply the invitation’s relay settings.".into())
            })?;
    }
    let result: Result<_, WireError> = async {
        let client = pair_with(&network, &link, key, &name).await?;
        let mut machines = inventory.direct.clone();
        machines.insert(
            name.clone(),
            MachineSettings {
                addresses: link.addresses.clone(),
                id: link.id.clone(),
            },
        );
        if let Err(error) = context
            .replace_machines(host, &inventory.direct, machines, Some((&link.id, &name)))
            .await
        {
            client.close();
            return Err(if is_join {
                accepted_failure("machine settings")
            } else {
                error
            });
        }
        route::wake_machine(context, &link.id).await;
        if let Some(mut slot) = joining {
            let relays = join_relays.cloned().unwrap_or_default();
            membership::join(context, &mut slot, key, client, relays)
                .await
                .map_err(|_| accepted_failure("membership"))?;
        } else {
            client.close();
        }
        Ok(())
    }
    .await;
    if is_join && result.is_err() {
        // Refresh retries independently. Preserve the original pairing failure.
        let _ = context.network.refresh_relays(context).await;
    }
    result?;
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
    let is_join = matches!(link.kind, PairKind::Join { .. });
    let label = if is_join {
        crate::config::machine_name()
    } else {
        name.to_owned()
    };
    // The other machine answers at once; a stuck one must not hold this RPC.
    tokio::time::timeout(PAIR_TIMEOUT, client.pair(&link.token, &label, is_join))
        .await
        .map_err(|_| WireError::HostUnavailable {
            host: link.id.clone(),
            message: format!(
                "The other machine did not answer the pairing request within {} seconds",
                PAIR_TIMEOUT.as_secs()
            ),
        })?
        .map_err(|error| match error {
            ClientError::Wire(WireError::Unauthorized { .. }) => WireError::InvalidArgument {
                message: "The pairing link is invalid or expired.".into(),
            },
            _ => WireError::HostUnavailable {
                host: link.id.clone(),
                message: "The other machine did not confirm pairing.".into(),
            },
        })?;
    Ok(client)
}

pub(crate) async fn rename(
    host: &Arc<Host>,
    context: &ServerContext,
    id: String,
    name: String,
) -> Result<(), WireError> {
    change(host, context, &id, Some(name)).await
}

pub(crate) async fn remove(
    host: &Arc<Host>,
    context: &ServerContext,
    id: String,
) -> Result<(), WireError> {
    change(host, context, &id, None).await
}

async fn change(
    host: &Arc<Host>,
    context: &ServerContext,
    id: &str,
    name: Option<String>,
) -> Result<(), WireError> {
    parse_id(id).map_err(|error| ApiError::InvalidArgument(error.to_string()))?;
    let inventory = context.inventory.read();
    let current = inventory
        .get(id)
        .map_err(ApiError::InvalidArgument)?
        .filter(|row| row.source == MachineSource::Direct)
        .ok_or_else(|| ApiError::NotFound(format!("Unknown machine {id}")))?;
    let mut machines = inventory.direct.clone();
    let entry = machines.remove(&current.name).expect("direct machine");
    if let Some(name) = &name {
        validate_name(name)?;
        if inventory.direct.contains_key(name) {
            return Err(ApiError::InvalidArgument("Machine name already exists".into()).into());
        }
        machines.insert(name.clone(), entry);
    }
    context
        .replace_machines(
            host,
            &inventory.direct,
            machines,
            name.as_deref().map(|name| (id, name)),
        )
        .await
}
