//! Synchronous `share_hosts.json` persistence and direct+coordinator merging.

use super::wire::io_wire;
use crate::{coordinator, membership};
use axome_core::HostDirs;
use axome_protocol::{
    rpc::WireError,
    server_config::SharedRelay,
    share::{ShareHost, ShareHostSource, SharedShareHost},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::Path,
};

const SHARE_HOSTS_FILE: &str = "share_hosts.json";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ShareHostsFile {
    #[serde(default)]
    pub(super) default_host_id: Option<String>,
    #[serde(default)]
    pub(super) hosts: Vec<StoredShareHost>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct StoredShareHost {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) base_domain: String,
    #[serde(default)]
    pub(super) addresses: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) relays: Vec<SharedRelay>,
}

pub(super) fn load_merged(
    dirs: &HostDirs,
    declared: &[SharedShareHost],
    is_coordinator: bool,
) -> Result<(Vec<ShareHost>, HashMap<String, Vec<SharedRelay>>), WireError> {
    let file = read_hosts_file(&dirs.config).map_err(io_wire)?;
    let mirrored = membership::share_hosts(&dirs.data).map_err(io_wire)?;
    Ok(merge_hosts(&file, declared, is_coordinator, mirrored))
}

pub(super) fn read_hosts_file(config_dir: &Path) -> io::Result<ShareHostsFile> {
    Ok(coordinator::read(config_dir, SHARE_HOSTS_FILE)?.unwrap_or_default())
}

pub(super) fn write_hosts_file(config_dir: &Path, file: &ShareHostsFile) -> io::Result<()> {
    fs::create_dir_all(config_dir)?;
    coordinator::write(config_dir, SHARE_HOSTS_FILE, file)
}

pub(super) fn upsert_direct_host(config_dir: &Path, entry: StoredShareHost) -> io::Result<()> {
    let mut file = read_hosts_file(config_dir)?;
    if let Some(existing) = file.hosts.iter_mut().find(|h| h.id == entry.id) {
        *existing = entry;
    } else {
        file.hosts.push(entry);
    }
    write_hosts_file(config_dir, &file)
}

pub(super) fn remove_direct_host(config_dir: &Path, id: &str) -> io::Result<bool> {
    let mut file = read_hosts_file(config_dir)?;
    let before = file.hosts.len();
    file.hosts.retain(|h| h.id != id);
    let removed = file.hosts.len() != before;
    if removed {
        if file.default_host_id.as_deref() == Some(id) {
            file.default_host_id = None;
        }
        write_hosts_file(config_dir, &file)?;
    }
    Ok(removed)
}

pub(super) fn set_default_host_id(
    dirs: &HostDirs,
    is_declared: bool,
    id: &str,
) -> io::Result<bool> {
    let mut file = read_hosts_file(&dirs.config)?;
    let mirrored = membership::share_hosts(&dirs.data)?;
    let exists =
        is_declared || file.hosts.iter().any(|h| h.id == id) || mirrored.iter().any(|h| h.id == id);
    if !exists {
        return Ok(false);
    }
    file.default_host_id = Some(id.to_owned());
    write_hosts_file(&dirs.config, &file)?;
    Ok(true)
}

pub(super) fn merge_hosts(
    file: &ShareHostsFile,
    declared: &[SharedShareHost],
    is_coordinator: bool,
    mirrored: Vec<SharedShareHost>,
) -> (Vec<ShareHost>, HashMap<String, Vec<SharedRelay>>) {
    let mut hosts = Vec::new();
    let mut relays = HashMap::new();
    let mut seen = HashSet::new();

    let mut push = |id: String,
                    name: String,
                    base_domain: String,
                    addresses: Vec<String>,
                    entry_relays: Vec<SharedRelay>,
                    source: ShareHostSource,
                    declared: bool| {
        if seen.insert(id.clone()) {
            if !entry_relays.is_empty() {
                relays.insert(id.clone(), entry_relays);
            }
            hosts.push(ShareHost {
                id,
                name,
                base_domain,
                addresses,
                source,
                is_default: false,
                declared,
            });
        }
    };

    let declared_source = if is_coordinator {
        ShareHostSource::Coordinator
    } else {
        ShareHostSource::Direct
    };
    for entry in declared {
        push(
            entry.id.clone(),
            entry.name.clone(),
            entry.base_domain.clone(),
            entry.addresses.clone(),
            entry.relays.clone(),
            declared_source,
            true,
        );
    }
    for entry in &file.hosts {
        push(
            entry.id.clone(),
            entry.name.clone(),
            entry.base_domain.clone(),
            entry.addresses.clone(),
            entry.relays.clone(),
            ShareHostSource::Direct,
            false,
        );
    }
    for entry in mirrored {
        push(
            entry.id,
            entry.name,
            entry.base_domain,
            entry.addresses,
            entry.relays,
            ShareHostSource::Coordinator,
            false,
        );
    }

    if let Some(default_id) = file.default_host_id.as_deref() {
        if let Some(host) = hosts.iter_mut().find(|h| h.id == default_id) {
            host.is_default = true;
            return (hosts, relays);
        }
    }
    if let Some(first) = hosts.first_mut() {
        first.is_default = true;
    }
    (hosts, relays)
}
