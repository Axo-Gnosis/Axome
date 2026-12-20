//! Coordinator-side roster. All read/modify/write operations run under the
//! pairing lock, alongside changes to authorized_keys.
use crate::{auth, config, context::ServerContext, session::unauthorized};
use axome_client::MachineId;
use axome_core::errors::ApiError;
use axome_protocol::{
    machines::{Member, MemberList, MemberMachine, MemberSync},
    rpc::WireError,
};
use chrono::Utc;
use serde::{de::DeserializeOwned, Serialize};
use std::{fs, io, path::Path, sync::Arc};

const MEMBERS: &str = "members.json";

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
    // NamedTempFile is private (0600), and on the same filesystem as the target.
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(&mut temp, value)?;
    temp.as_file().sync_all()?;
    temp.persist(dir.join(file))?;
    sync_committed_dir(dir);
    Ok(())
}

pub(crate) fn sync_dir(dir: &Path) -> io::Result<()> {
    fs::File::open(dir)?.sync_all()
}

/// The change is already visible to authorization checks. A failed directory
/// sync cannot roll it back; callers must still publish the committed state.
pub(crate) fn sync_committed_dir(dir: &Path) {
    if let Err(error) = sync_dir(dir) {
        tracing::error!(%error, "Directory sync failed: grant change committed but may not survive power loss");
    }
}

pub(crate) fn list(data: &Path) -> io::Result<Vec<Member>> {
    Ok(read(data, MEMBERS)?.unwrap_or_default())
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
        let mut members = list(data).map_err(ApiError::from)?;
        let id = key.to_string();
        // A non-member learns only that; its addresses are not recorded.
        let Some(member) = members.iter_mut().find(|m| m.id == id) else {
            return Ok(MemberSync::NotMember);
        };
        if let Some(addresses) = &mut addresses {
            addresses.sort();
        }
        // Sync carries no label. Pick up operator edits to the paired device name.
        let name = auth::direct_devices(
            &context.dirs.config,
            context.config.authorized_keys_file.as_deref(),
        )
        .into_iter()
        .find(|device| device.id == id)
        .map(|device| device.name)
        .unwrap_or_else(|| member.name.clone());
        let changed = member.addresses != addresses || member.name != name;
        member.addresses = addresses;
        member.name = name;
        member.last_seen = Some(Utc::now().to_rfc3339());
        write(data, MEMBERS, &members).map_err(ApiError::from)?;
        if changed {
            context.machines_changed();
        }
        let mut machines: Vec<_> = members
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
        Ok(MemberSync::Members(MemberList { machines, relays }))
    })
    .await
    .map_err(ApiError::from)?
}
