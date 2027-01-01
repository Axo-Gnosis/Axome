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
) -> Result<(Vec<ShareHost>, HashMap<String, Vec<SharedRelay>>), WireError> {
    let file = read_hosts_file(&dirs.config).map_err(io_wire)?;
    let mirrored = membership::share_hosts(&dirs.data).map_err(io_wire)?;
    Ok(merge_hosts(&file, mirrored))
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

pub(super) fn set_default_host_id(dirs: &HostDirs, id: &str) -> io::Result<bool> {
    let mut file = read_hosts_file(&dirs.config)?;
    let mirrored = membership::share_hosts(&dirs.data)?;
    let exists = file.hosts.iter().any(|h| h.id == id) || mirrored.iter().any(|h| h.id == id);
    if !exists {
        return Ok(false);
    }
    file.default_host_id = Some(id.to_owned());
    write_hosts_file(&dirs.config, &file)?;
    Ok(true)
}

pub(super) fn merge_hosts(
    file: &ShareHostsFile,
    mirrored: Vec<SharedShareHost>,
) -> (Vec<ShareHost>, HashMap<String, Vec<SharedRelay>>) {
    let mut hosts = Vec::new();
    let mut relays = HashMap::new();
    let mut seen = HashSet::new();

    for entry in &file.hosts {
        if seen.insert(entry.id.clone()) {
            if !entry.relays.is_empty() {
                relays.insert(entry.id.clone(), entry.relays.clone());
            }
            hosts.push(ShareHost {
                id: entry.id.clone(),
                name: entry.name.clone(),
                base_domain: entry.base_domain.clone(),
                addresses: entry.addresses.clone(),
                source: ShareHostSource::Direct,
                is_default: false,
            });
        }
    }

    for entry in mirrored {
        if seen.insert(entry.id.clone()) {
            if !entry.relays.is_empty() {
                relays.insert(entry.id.clone(), entry.relays);
            }
            hosts.push(ShareHost {
                id: entry.id,
                name: entry.name,
                base_domain: entry.base_domain,
                addresses: entry.addresses,
                source: ShareHostSource::Coordinator,
                is_default: false,
            });
        }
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
