//! Coordinator-side roster. All read/modify/write operations run under the
//! pairing lock, alongside changes to authorized_keys.
use crate::{auth, config, context::ServerContext, session::unauthorized};
use axome_client::MachineId;
use axome_core::errors::ApiError;
use axome_protocol::{
    machines::{Member, MemberList, MemberMachine, MemberSync},
    rpc::WireError,
    share::SharedShareHost,
};
use chrono::Utc;
use serde::{de::DeserializeOwned, Serialize};
use std::{collections::BTreeMap, fs, io, path::Path, sync::Arc};

const MEMBERS: &str = "members.json";
const SHARE_HOSTS: &str = "coordinator_share_hosts.json";

pub(crate) fn read<T: DeserializeOwned>(dir: &Path, file: &str) -> io::Result<Option<T>> {
    match fs::read(dir.join(file)) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(io::Error::other),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(crate) fn write(dir: &Path, file: &str, value: &impl Serialize) -> io::Result<()> {
    let bytes = serde_json::to_vec(value).map_err(io::Error::other)?;
    axome_client::peer_auth::atomic_write_private(dir, file, &bytes, false)?;
    sync_committed_dir(dir);
    Ok(())
}

/// The change is already visible to authorization checks. A failed directory
/// sync cannot roll it back; callers must still publish the committed state.
pub(crate) fn sync_committed_dir(dir: &Path) {
    if let Err(error) = axome_client::peer_auth::sync_dir(dir) {
        tracing::error!(%error, "Directory sync failed: grant change committed but may not survive power loss");
    }
}

pub(crate) fn list(data: &Path) -> io::Result<Vec<Member>> {
    Ok(read(data, MEMBERS)?.unwrap_or_default())
}

fn merge_members(mut persisted: Vec<Member>, declared: &BTreeMap<String, String>) -> Vec<Member> {
    persisted.retain(|m| !m.declared || declared.contains_key(&m.id));
    for member in &mut persisted {
        if let Some(name) = declared.get(&member.id) {
            member.name = name.clone();
            member.declared = true;
        }
    }
    for (id, name) in declared {
        if !persisted.iter().any(|m| &m.id == id) {
            persisted.push(Member {
                id: id.clone(),
                name: name.clone(),
                addresses: None,
                joined_at: String::new(),
                last_seen: None,
                declared: true,
            });
        }
    }
    persisted
}

/// Coordinator roster merging `members.json` with declarative `members` from
/// `server.jsonc`. Persisted entries marked `declared` whose ID is no longer
/// declared are ignored so removing a member from config revokes it immediately.
pub(crate) fn effective_list(
    data: &Path,
    declared: &BTreeMap<String, String>,
) -> io::Result<Vec<Member>> {
    Ok(merge_members(list(data)?, declared))
}

pub(crate) fn share_hosts(data: &Path) -> io::Result<Vec<SharedShareHost>> {
    Ok(read(data, SHARE_HOSTS)?.unwrap_or_default())
}

/// Effective fleet-shared `axome-share` hosts, merging declarative `shareHosts`
/// from `server.jsonc` (which win on duplicate ID) with `coordinator_share_hosts.json`.
pub(crate) fn effective_share_hosts(
    data: &Path,
    declared: &[SharedShareHost],
) -> io::Result<Vec<SharedShareHost>> {
    let mut hosts = declared.to_vec();
    for entry in share_hosts(data)? {
        if !hosts.iter().any(|h| h.id == entry.id) {
            hosts.push(entry);
        }
    }
    Ok(hosts)
}

/// Upsert a fleet-shared `axome-share` host in `coordinator_share_hosts.json`
/// (strictly separate from `members.json`). Returns the previous entry, if any,
/// so a failed pair handshake can roll back cleanly.
pub(crate) fn register_share_host(
    data: &Path,
    entry: SharedShareHost,
) -> io::Result<Option<SharedShareHost>> {
    let mut hosts = share_hosts(data)?;
    let previous = if let Some(existing) = hosts.iter_mut().find(|h| h.id == entry.id) {
        Some(std::mem::replace(existing, entry))
    } else {
        hosts.push(entry);
        None
    };
    write(data, SHARE_HOSTS, &hosts)?;
    Ok(previous)
}

pub(crate) fn restore_share_host(
    data: &Path,
    id: &str,
    previous: Option<SharedShareHost>,
) -> io::Result<()> {
    let mut hosts = share_hosts(data)?;
    match previous {
        Some(entry) => {
            if let Some(existing) = hosts.iter_mut().find(|h| h.id == id) {
                *existing = entry;
            } else {
                hosts.push(entry);
            }
        }
        None => hosts.retain(|h| h.id != id),
    }
    write(data, SHARE_HOSTS, &hosts)
}

pub(crate) fn remove_share_host(data: &Path, id: &str) -> io::Result<bool> {
    let mut hosts = share_hosts(data)?;
    let count = hosts.len();
    hosts.retain(|h| h.id != id);
    if count == hosts.len() {
        return Ok(false);
    }
    write(data, SHARE_HOSTS, &hosts)?;
    Ok(true)
}

pub(crate) fn join(data: &Path, key: MachineId, name: String) -> io::Result<()> {
    let mut members = list(data)?;
    let id = key.to_string();
    if let Some(member) = members.iter_mut().find(|m| m.id == id) {
        member.name = name;
    } else {
        members.push(Member {
            id,
            name,
            addresses: None,
            joined_at: Utc::now().to_rfc3339(),
            last_seen: None,
            declared: false,
        });
    }
    write(data, MEMBERS, &members)
}

pub(crate) fn remove(data: &Path, mut members: Vec<Member>, id: &str) -> io::Result<bool> {
    let count = members.len();
    members.retain(|m| m.id != id);
    if count == members.len() {
        return Ok(false);
    }
    write(data, MEMBERS, &members)?;
    Ok(true)
}

pub(crate) async fn sync(
    context: &Arc<ServerContext>,
    key: MachineId,
    mut addresses: Option<Vec<String>>,
) -> Result<MemberSync, WireError> {
    let _pairing = context.pairing.lock().await;
    if !context.config.coordinator() {
        return Err(unauthorized("not a coordinator"));
    }
    let network = context
        .network
        .current()
        .await
        .ok_or_else(|| unauthorized("not a coordinator"))?;
    let context = context.clone();
    tokio::task::spawn_blocking(move || {
        let data = &context.dirs.data;
        let declared = &context.config.declared_members;
        let mut persisted: Vec<Member> = list(data)
            .map_err(ApiError::from)?
            .into_iter()
            .filter(|m| !m.declared || declared.contains_key(&m.id))
            .collect();
        let id = key.to_string();
        if let Some(addresses) = &mut addresses {
            addresses.sort();
        }
        let now = Utc::now().to_rfc3339();
        let changed = if let Some(member) = persisted.iter_mut().find(|m| m.id == id) {
            // Sync carries no label. Declared config name wins, then operator edits
            // in authorized_keys, then the stored name.
            let name = declared
                .get(&id)
                .cloned()
                .or_else(|| {
                    auth::direct_devices(
                        &context.dirs.config,
                        context.config.authorized_keys_file.as_deref(),
                    )
                    .into_iter()
                    .find(|device| device.id == id)
                    .map(|device| device.name)
                })
                .unwrap_or_else(|| member.name.clone());
            let changed = member.addresses != addresses || member.name != name;
            member.addresses = addresses;
            member.name = name;
            member.last_seen = Some(now);
            changed
        } else if let Some(name) = declared.get(&id) {
            persisted.push(Member {
                id: id.clone(),
                name: name.clone(),
                addresses,
                joined_at: now.clone(),
                last_seen: Some(now),
                declared: true,
            });
            true
        } else {
            // A non-member learns only that; its addresses are not recorded.
            return Ok(MemberSync::NotMember);
        };
        write(data, MEMBERS, &persisted).map_err(ApiError::from)?;
        if changed {
            context.machines_changed();
        }
        let effective = merge_members(persisted, declared);
        let mut machines: Vec<_> = effective
            .into_iter()
            .filter(|m| m.id != id)
            .map(|m| MemberMachine {
                id: m.id,
                name: m.name,
                addresses: m.addresses,
            })
            .collect();
        machines.push(MemberMachine {
            id: context.config.machine_id.clone(),
            name: config::machine_name(),
            addresses: Some(context.config.addresses(&network, None)),
        });
        let relays = context.config.own_relays().map_err(ApiError::from)?;
        let declared_share_hosts = context
            .config
            .resolved_share_hosts()
            .map_err(ApiError::from)?;
        let share_hosts =
            effective_share_hosts(data, &declared_share_hosts).map_err(ApiError::from)?;
        Ok(MemberSync::Members(MemberList {
            machines,
            relays,
            share_hosts,
        }))
    })
    .await
    .map_err(ApiError::from)?
}

/// Return the coordinator's own machine id plus all current member ids to a
/// registered `axome-share` host. Strictly rejects any caller not present in
/// `coordinator_share_hosts.json` or declarative `shareHosts` in `server.jsonc`.
pub(crate) async fn share_publishers(
    context: &Arc<ServerContext>,
    caller_id: MachineId,
) -> Result<Vec<String>, WireError> {
    let _pairing = context.pairing.lock().await;
    if !context.config.coordinator() {
        return Err(unauthorized("not a coordinator"));
    }
    let context = context.clone();
    tokio::task::spawn_blocking(move || {
        let data = &context.dirs.data;
        let caller = caller_id.to_string();
        let allowed = context.config.is_declared_share_host(&caller)
            || share_hosts(data)
                .map_err(ApiError::from)?
                .iter()
                .any(|h| h.id == caller);
        if !allowed {
            return Err(unauthorized("not a registered share host"));
        }
        let members =
            effective_list(data, &context.config.declared_members).map_err(ApiError::from)?;
        let mut publishers = Vec::with_capacity(members.len() + 1);
        publishers.push(context.config.machine_id.clone());
        for member in members {
            if !publishers.contains(&member.id) {
                publishers.push(member.id);
            }
        }
        Ok(publishers)
    })
    .await
    .map_err(ApiError::from)?
}
