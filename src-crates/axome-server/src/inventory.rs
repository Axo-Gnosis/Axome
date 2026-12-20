//! All readers, including redials, use the same immutable destination list.
//! Writers serialize from before a settings read through route cleanup: an old
//! read cannot undo a write, and re-adding an ID cannot race its removal.
use crate::{
    context::{on_host, ServerContext},
    route,
};
use axome_client::parse_id;
use axome_core::{
    errors::ApiError, services::settings_resolution::resolve_effective_settings_for_folder_path,
    Host, HostDirs,
};
use axome_protocol::{
    machines::{Machine, MachineSource},
    rpc::WireError,
    settings::{MachineSettings, SettingsDiagnosticSeverity},
};
use parking_lot::RwLock;
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};
use tokio::sync::Mutex;

type Direct = BTreeMap<String, MachineSettings>;

pub(crate) struct Inventory {
    writer: Mutex<()>,
    current: RwLock<Arc<Snapshot>>,
}

pub(crate) struct Snapshot {
    /// Unfiltered for settings_replace_machines' compare-and-swap.
    pub direct: Direct,
    managed: Vec<Machine>,
    pub rows: Vec<Machine>,
    by_id: HashMap<String, usize>,
    conflicts: HashMap<String, String>,
}

impl Snapshot {
    fn new(direct: Direct, managed: Vec<Machine>) -> Self {
        let mut names = HashMap::<&str, Vec<&str>>::new();
        for (name, entry) in &direct {
            names.entry(&entry.id).or_default().push(name);
        }
        let mut conflicts = HashMap::new();
        for (id, aliases) in names {
            if aliases.len() > 1 {
                let message = format!(
                    "Machine ID {id} is used by {}. Correct the duplicate names in settings.jsonc.",
                    aliases.join(", ")
                );
                tracing::warn!("{message}");
                conflicts.insert(id.to_owned(), message);
            }
        }
        // Keep direct rows first, in settings order, then the coordinator's order.
        let mut rows = Vec::new();
        let mut by_id = HashMap::new();
        let configured = direct.iter().map(|(name, remote)| Machine {
            id: remote.id.clone(),
            name: name.clone(),
            addresses: remote.addresses.clone(),
            source: MachineSource::Direct,
        });
        for machine in configured.chain(managed.iter().cloned()) {
            if conflicts.contains_key(&machine.id) || by_id.contains_key(&machine.id) {
                continue;
            }
            if let Err(error) = parse_id(&machine.id) {
                tracing::warn!(name = %machine.name, %error, "skipping invalid remote");
                continue;
            }
            by_id.insert(machine.id.clone(), rows.len());
            rows.push(machine);
        }
        Self {
            direct,
            managed,
            rows,
            by_id,
            conflicts,
        }
    }

    pub fn get(&self, id: &str) -> Result<Option<&Machine>, String> {
        if let Some(message) = self.conflicts.get(id) {
            return Err(message.clone());
        }
        Ok(self.by_id.get(id).map(|&index| &self.rows[index]))
    }

    pub fn check_name(&self, id: &str, name: &str) -> Result<(), ApiError> {
        let replacing = self.direct.get(name).map(|entry| entry.id.as_str());
        if let Some(previous) = replacing {
            self.get(previous).map_err(ApiError::InvalidArgument)?;
        }
        // A Re-pair to a different ID can reveal a shadowed managed row.
        if self.managed.iter().any(|m| {
            m.name == name
                && m.id != id
                && (Some(m.id.as_str()) == replacing
                    || !self.direct.values().any(|entry| entry.id == m.id))
        }) {
            return Err(ApiError::InvalidArgument(format!(
                "Machine name `{name}` is managed by the coordinator"
            )));
        }
        Ok(())
    }
}

fn settings(dirs: &HostDirs) -> Result<Direct, ApiError> {
    let resolved = resolve_effective_settings_for_folder_path(dirs, None);
    // Only a rejected layer means there was no snapshot. A missing file or
    // field-level warnings must not mask removal of a machine.
    if resolved
        .diagnostics
        .iter()
        .any(|d| d.severity == SettingsDiagnosticSeverity::Error)
    {
        return Err(ApiError::InvalidArgument(
            "Cannot read or parse settings.jsonc".into(),
        ));
    }
    Ok(resolved.settings.machines)
}

impl Inventory {
    pub fn new(dirs: &HostDirs, managed: Vec<Machine>) -> Self {
        let direct = settings(dirs).unwrap_or_else(|error| {
            tracing::warn!(%error, "starting without direct machines");
            Direct::new()
        });
        Self {
            writer: Mutex::new(()),
            current: RwLock::new(Arc::new(Snapshot::new(direct, managed))),
        }
    }

    pub fn read(&self) -> Arc<Snapshot> {
        self.current.read().clone()
    }
}

impl ServerContext {
    /// Called only by the serialized writer. Release the snapshot lock before
    /// walking sessions. Re-pair and membership details can change without
    /// changing routes, so explicit writes always announce.
    async fn publish(&self, direct: Direct, managed: Vec<Machine>) {
        let old = self.inventory.read();
        if old.direct != direct || old.managed != managed {
            let next = Arc::new(Snapshot::new(direct, managed));
            *self.inventory.current.write() = next.clone();
            if old.by_id.keys().any(|id| !next.by_id.contains_key(id)) {
                route::close_removed(self, &next.by_id).await;
            }
        }
        self.machines_changed();
    }

    pub(crate) async fn refresh_machines(&self) -> Result<Arc<Snapshot>, ApiError> {
        let _writer = self.inventory.writer.lock().await;
        let dirs = self.dirs.clone();
        let direct = tokio::task::spawn_blocking(move || settings(&dirs)).await??;
        let current = self.inventory.read();
        if current.direct != direct {
            self.publish(direct, current.managed.clone()).await;
        }
        Ok(self.inventory.read())
    }

    pub(crate) async fn mirror_changed(&self, managed: Vec<Machine>) {
        let _writer = self.inventory.writer.lock().await;
        self.publish(self.inventory.read().direct.clone(), managed)
            .await;
    }

    pub(crate) async fn replace_machines(
        &self,
        host: &Arc<Host>,
        expected: &Direct,
        direct: Direct,
        assignment: Option<(&str, &str)>,
    ) -> Result<(), WireError> {
        let _writer = self.inventory.writer.lock().await;
        let current = self.inventory.read();
        // The direct ID checks were made against `expected`. A sync can also
        // reserve the name without changing that map, even during Re-pair.
        if &current.direct != expected {
            return Err(ApiError::InvalidArgument("Remote settings changed; retry".into()).into());
        }
        if let Some((id, name)) = assignment {
            current.check_name(id, name)?;
        }
        // The disk CAS still guards hand edits not yet seen by the watcher.
        let expected = expected.clone();
        let machines = direct.clone();
        on_host(host, move |host| {
            host.settings_replace_machines(expected, machines)
        })
        .await?;
        self.publish(direct, current.managed.clone()).await;
        Ok(())
    }
}
