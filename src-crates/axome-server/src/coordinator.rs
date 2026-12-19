//! Coordinator-side roster. All read/modify/write operations run under the
//! pairing lock, alongside changes to authorized_keys.
use crate::{auth, config, dispatch::ServerContext, session::unauthorized};
use axome_client::Fingerprint;
use axome_core::errors::ApiError;
use axome_protocol::{
    machines::{Member, MemberMachine, Reachable},
    rpc::WireError,
};
use chrono::Utc;
use serde::{de::DeserializeOwned, Serialize};
use std::{
    fs, io,
    net::{IpAddr, SocketAddr},
    path::Path,
};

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
    Ok(())
}

pub(crate) fn list(data: &Path) -> io::Result<Vec<Member>> {
    Ok(read(data, MEMBERS)?.unwrap_or_default())
}

pub(crate) fn join(data: &Path, key: Fingerprint, name: String) -> io::Result<()> {
    let mut members = list(data)?;
    let id = key.id();
    if let Some(member) = members.iter_mut().find(|m| m.id == id) {
        member.name = name;
    } else {
        members.push(Member {
            id,
            name,
            address: None,
            joined_at: Utc::now().to_rfc3339(),
            last_seen: None,
        });
    }
    write(data, MEMBERS, &members)
}

pub(crate) fn remove(data: &Path, id: &str) -> io::Result<bool> {
    let mut members = list(data)?;
    let Some(index) = members.iter().position(|m| m.id == id) else {
        return Ok(false);
    };
    members.remove(index);
    write(data, MEMBERS, &members)?;
    Ok(true)
}

pub(crate) fn sync(
    context: &ServerContext,
    key: Fingerprint,
    peer: IpAddr,
    local: Option<IpAddr>,
    reachable: Option<Reachable>,
) -> Result<Vec<MemberMachine>, WireError> {
    let data = &context.dirs.data;
    let mut members = list(data).map_err(ApiError::from)?;
    let id = key.id();
    let member = members
        .iter_mut()
        .find(|m| m.id == id)
        .ok_or_else(|| unauthorized("not a member"))?;
    let address = match reachable {
        Some(Reachable::Address(address)) => Some(address),
        Some(Reachable::Port(port)) => Some(SocketAddr::new(peer, port).to_string()),
        None => None,
    };
    // Sync carries no label. Pick up operator edits to the paired device name.
    let name = auth::list(
        &context.dirs.config,
        context.authorized_keys_file.as_deref(),
    )
    .into_iter()
    .find(|device| device.fingerprint == key.to_string())
    .map(|device| device.name)
    .unwrap_or_else(|| member.name.clone());
    let changed = member.address != address || member.name != name;
    member.address = address;
    member.name = name;
    member.last_seen = Some(Utc::now().to_rfc3339());
    write(data, MEMBERS, &members).map_err(ApiError::from)?;
    if changed {
        context.machines_changed();
    }
    let mut machines: Vec<_> = members
        .into_iter()
        .filter(|m| m.id != id)
        .filter_map(|m| {
            Some(MemberMachine {
                id: m.id,
                name: m.name,
                address: m.address?,
            })
        })
        .collect();
    let bound = context.config.bound;
    machines.push(MemberMachine {
        id: context.config.machine_id.clone(),
        name: config::machine_name(),
        address: context.config.advertise_address.clone().unwrap_or_else(|| {
            SocketAddr::new(local.unwrap_or(bound.ip()), bound.port()).to_string()
        }),
    });
    Ok(machines)
}
