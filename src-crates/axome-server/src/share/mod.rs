//! Direct share-host storage, pairing, and `IrohShareBackend` over `SHARE_ALPN`.

mod manage;
mod store;
mod wire;

pub(crate) use manage::{pair_share_host, remove_share_host, set_default_share_host};

use crate::context::ServerContext;
use async_trait::async_trait;
use axome_client::{
    parse_id,
    transport::{Connection, RecvStream},
};
use axome_core::{
    errors::ApiError,
    services::share::{
        ArtifactBundleFile, PublishBundleRequest, ShareBackend, UpdateArtifactRequest,
    },
    HostDirs,
};
use axome_protocol::{
    rpc::WireError,
    server_config::SharedRelay,
    share::{
        ArtifactDetail, ArtifactFileEntry, ArtifactSummary, ShareControlReply, ShareControlRequest,
        ShareHost, ShareHostStatus, SharedShareHost,
    },
};
use futures_util::future::join_all;
use parking_lot::RwLock;
use std::{
    collections::HashMap,
    sync::{Arc, OnceLock, Weak},
};
use wire::{
    dial_endpoint, offline_status, open_and_send, read_raw_entry, send_on, unavailable,
    unexpected_reply, upload_missing_blobs, wire_message, CONTROL_TIMEOUT,
};

#[derive(Default)]
struct ShareCache {
    hosts: Vec<ShareHost>,
    relays: HashMap<String, Vec<SharedRelay>>,
}

type HostsChangeCallback = Arc<dyn Fn() + Send + Sync>;

fn declared_snapshot_for(context: Option<&ServerContext>) -> (Vec<SharedShareHost>, bool) {
    let Some(context) = context else {
        return (Vec::new(), false);
    };
    let is_coordinator = context.config.coordinator();
    let declared = match context.config.resolved_share_hosts() {
        Ok(hosts) => hosts,
        Err(error) => {
            tracing::warn!(%error, "failed to resolve declared shareHosts");
            Vec::new()
        }
    };
    (declared, is_coordinator)
}

/// Concrete `ShareBackend` talking to `axome-share` hosts over `SHARE_ALPN`.
pub(crate) struct IrohShareBackend {
    dirs: HostDirs,
    machine_name: String,
    context: OnceLock<Weak<ServerContext>>,
    on_hosts_change: OnceLock<HostsChangeCallback>,
    cache: RwLock<ShareCache>,
    hosts_lock: tokio::sync::Mutex<()>,
    connections: tokio::sync::Mutex<HashMap<String, Connection>>,
}

impl IrohShareBackend {
    pub(crate) fn new(dirs: HostDirs, machine_name: String) -> Self {
        let backend = Self {
            dirs,
            machine_name,
            context: OnceLock::new(),
            on_hosts_change: OnceLock::new(),
            cache: RwLock::new(ShareCache::default()),
            hosts_lock: tokio::sync::Mutex::new(()),
            connections: tokio::sync::Mutex::new(HashMap::new()),
        };
        let _ = backend.refresh();
        backend
    }

    pub(crate) fn bind_context(&self, context: &Arc<ServerContext>) {
        if self.context.set(Arc::downgrade(context)).is_ok() {
            let _ = self.refresh();
        }
    }

    pub(crate) fn bind_hosts_change_notifier(&self, callback: HostsChangeCallback) {
        let _ = self.on_hosts_change.set(callback);
    }

    fn notify_hosts_changed(&self) {
        if let Some(cb) = self.on_hosts_change.get() {
            cb();
        }
    }

    /// Synchronous refresh used only during startup before the async runtime serves requests.
    pub(crate) fn refresh(&self) -> Vec<ShareHost> {
        let context = self.context.get().and_then(Weak::upgrade);
        let (declared, is_coordinator) = declared_snapshot_for(context.as_deref());
        match store::load_merged(&self.dirs, &declared, is_coordinator) {
            Ok((hosts, relays)) => {
                *self.cache.write() = ShareCache {
                    hosts: hosts.clone(),
                    relays,
                };
                hosts
            }
            Err(error) => {
                tracing::warn!(
                    ?error,
                    "failed to refresh share hosts; keeping previous cache"
                );
                self.cache.read().hosts.clone()
            }
        }
    }

    /// Re-read direct and coordinator-mirrored share hosts off the async runtime,
    /// drop stale pooled connections, sync extra relays, and notify open sessions on change.
    pub(crate) async fn refresh_async(&self) -> Vec<ShareHost> {
        let (hosts, changed) = {
            let _lock = self.hosts_lock.lock().await;
            self.refresh_locked().await
        };
        if changed {
            self.notify_hosts_changed();
        }
        hosts
    }

    /// Caller must hold `self.hosts_lock`. Returns `(hosts, hosts_changed)` so
    /// `notify_hosts_changed()` can run after releasing the lock.
    async fn refresh_locked(&self) -> (Vec<ShareHost>, bool) {
        let dirs = self.dirs.clone();
        let context = self.context.get().and_then(Weak::upgrade);
        let loaded = tokio::task::spawn_blocking(move || {
            let (declared, is_coordinator) = declared_snapshot_for(context.as_deref());
            store::load_merged(&dirs, &declared, is_coordinator)
        })
        .await;
        let (hosts, relays) = match loaded {
            Ok(Ok(merged)) => merged,
            Ok(Err(error)) => {
                tracing::warn!(
                    ?error,
                    "failed to refresh share hosts; keeping previous cache"
                );
                return (self.cache.read().hosts.clone(), false);
            }
            Err(error) => {
                tracing::warn!(%error, "share host refresh task failed; keeping previous cache");
                return (self.cache.read().hosts.clone(), false);
            }
        };

        let (hosts_changed, relays_changed, drop_ids) = {
            let mut cache = self.cache.write();
            let hosts_changed = cache.hosts != hosts;
            let relays_changed = cache.relays != relays;
            let mut drop_ids = Vec::new();
            for old_id in cache.relays.keys() {
                if cache.relays.get(old_id) != relays.get(old_id) {
                    drop_ids.push(old_id.clone());
                }
            }
            for old_host in &cache.hosts {
                if !hosts.iter().any(|h| h.id == old_host.id) && !drop_ids.contains(&old_host.id) {
                    drop_ids.push(old_host.id.clone());
                }
            }
            cache.hosts = hosts.clone();
            cache.relays = relays;
            (hosts_changed, relays_changed, drop_ids)
        };

        for id in drop_ids {
            self.drop_connection(&id).await;
        }
        if relays_changed {
            self.sync_extra_relays_locked().await;
        }
        (hosts, hosts_changed)
    }

    pub(crate) async fn sync_extra_relays(&self) {
        let _lock = self.hosts_lock.lock().await;
        self.sync_extra_relays_locked().await;
    }

    async fn sync_extra_relays_locked(&self) {
        let all_extra_relays: Vec<SharedRelay> = self
            .cache
            .read()
            .relays
            .values()
            .flatten()
            .cloned()
            .collect();
        if let Some(context) = self.context.get().and_then(Weak::upgrade) {
            if let Some(network) = context.network.current().await {
                if let Err(error) = network.sync_extra_relays(&all_extra_relays).await {
                    tracing::warn!(%error, "failed to sync share host extra relays");
                }
            }
        }
    }

    fn hosts_list(&self) -> Vec<ShareHost> {
        self.cache.read().hosts.clone()
    }

    fn server_context(&self, host_id: &str) -> Result<Arc<ServerContext>, WireError> {
        self.context
            .get()
            .and_then(Weak::upgrade)
            .ok_or_else(|| unavailable(host_id, "server context is not available"))
    }

    fn cached_target(&self, host_id: &str) -> Result<(ShareHost, Vec<SharedRelay>), WireError> {
        let cache = self.cache.read();
        let host = cache
            .hosts
            .iter()
            .find(|h| h.id == host_id)
            .cloned()
            .ok_or_else(|| WireError::NotFound {
                message: format!("Share host '{host_id}' not found"),
            })?;
        let extra_relays = cache.relays.get(host_id).cloned().unwrap_or_default();
        Ok((host, extra_relays))
    }

    async fn dial_host(&self, host_id: &str) -> Result<(ShareHost, Connection), WireError> {
        let (host, extra_relays) = self.cached_target(host_id)?;
        {
            let mut conns = self.connections.lock().await;
            if let Some(conn) = conns.get(host_id) {
                if conn.close_reason().is_none() {
                    return Ok((host, conn.clone()));
                }
                conns.remove(host_id);
            }
        }
        let key = parse_id(&host.id).map_err(|error| WireError::InvalidArgument {
            message: format!("Invalid share host id '{}': {error}", host.id),
        })?;
        let context = self.server_context(host_id)?;
        let network = context
            .network
            .get(&context)
            .await
            .map_err(|error| unavailable(host_id, error))?;
        let conn = dial_endpoint(&network, key, &host.addresses, &extra_relays, host_id).await?;
        let mut conns = self.connections.lock().await;
        if !self.cache.read().hosts.iter().any(|h| h.id == host_id) {
            drop(conns);
            conn.close(0u32.into(), b"removed");
            return Err(WireError::NotFound {
                message: format!("Share host '{host_id}' not found"),
            });
        }
        if let Some(existing) = conns.get(host_id) {
            if existing.close_reason().is_none() {
                let existing = existing.clone();
                drop(conns);
                conn.close(0u32.into(), b"superseded");
                return Ok((host, existing));
            }
        }
        conns.insert(host_id.to_owned(), conn.clone());
        Ok((host, conn))
    }

    async fn invalidate_connection(&self, host_id: &str, bad: &Connection) {
        let mut conns = self.connections.lock().await;
        if conns
            .get(host_id)
            .is_some_and(|existing| existing.stable_id() == bad.stable_id())
        {
            conns.remove(host_id);
        }
    }

    async fn drop_connection(&self, host_id: &str) {
        if let Some(conn) = self.connections.lock().await.remove(host_id) {
            conn.close(0u32.into(), b"removed");
        }
    }

    async fn send_with_retry(
        &self,
        host_id: &str,
        request: &ShareControlRequest,
    ) -> Result<(Connection, ShareControlReply, RecvStream), WireError> {
        let (_, conn) = self.dial_host(host_id).await?;
        match open_and_send(&conn, host_id, request, CONTROL_TIMEOUT).await {
            Ok((ShareControlReply::Error(error), _)) => Err(error),
            Ok((reply, recv)) => Ok((conn, reply, recv)),
            Err(WireError::ShareHostUnavailable { .. }) => {
                // Retry once on a fresh connection in case the pooled QUIC conn went stale.
                self.invalidate_connection(host_id, &conn).await;
                let (_, fresh) = self.dial_host(host_id).await?;
                match open_and_send(&fresh, host_id, request, CONTROL_TIMEOUT).await? {
                    (ShareControlReply::Error(error), _) => Err(error),
                    (reply, recv) => Ok((fresh, reply, recv)),
                }
            }
            Err(err) => Err(err),
        }
    }

    async fn call_stream(
        &self,
        host_id: &str,
        request: &ShareControlRequest,
    ) -> Result<(ShareControlReply, RecvStream), WireError> {
        let (_, reply, recv) = self.send_with_retry(host_id, request).await?;
        Ok((reply, recv))
    }

    async fn call_reply(
        &self,
        host_id: &str,
        request: &ShareControlRequest,
    ) -> Result<ShareControlReply, WireError> {
        let (_, reply, _) = self.send_with_retry(host_id, request).await?;
        Ok(reply)
    }

    async fn call_detail(
        &self,
        host_id: &str,
        request: &ShareControlRequest,
    ) -> Result<ArtifactDetail, ApiError> {
        match self.call_reply(host_id, request).await? {
            ShareControlReply::Artifact(detail) => Ok(detail),
            other => Err(unexpected_reply(host_id, other).into()),
        }
    }
}

#[async_trait]
impl ShareBackend for IrohShareBackend {
    fn has_hosts(&self) -> bool {
        !self.cache.read().hosts.is_empty()
    }

    async fn hosts(&self) -> Result<Vec<ShareHost>, ApiError> {
        Ok(self.hosts_list())
    }

    async fn hosts_status(&self) -> Result<Vec<ShareHostStatus>, ApiError> {
        let hosts = self.hosts_list();
        Ok(join_all(hosts.into_iter().map(|host| async move {
            match self
                .call_reply(&host.id, &ShareControlRequest::Status)
                .await
            {
                Ok(ShareControlReply::Status(status)) => status,
                Ok(other) => offline_status(host.id, format!("unexpected reply: {other:?}")),
                Err(error) => offline_status(host.id, wire_message(&error)),
            }
        }))
        .await)
    }

    async fn host_test(&self, host_id: &str) -> Result<ShareHostStatus, ApiError> {
        let _ = self.cached_target(host_id)?;
        Ok(
            match self.call_reply(host_id, &ShareControlRequest::Status).await {
                Ok(ShareControlReply::Status(status)) => status,
                Ok(other) => {
                    offline_status(host_id.to_owned(), format!("unexpected reply: {other:?}"))
                }
                Err(error) => offline_status(host_id.to_owned(), wire_message(&error)),
            },
        )
    }

    async fn list_artifacts(
        &self,
        host_id: Option<&str>,
    ) -> Result<Vec<ArtifactSummary>, ApiError> {
        if let Some(host_id) = host_id {
            return match self.call_reply(host_id, &ShareControlRequest::List).await? {
                ShareControlReply::List(items) => Ok(items),
                other => Err(unexpected_reply(host_id, other).into()),
            };
        }
        let hosts = self.hosts_list();
        if hosts.is_empty() {
            return Ok(Vec::new());
        }
        let results = join_all(hosts.iter().map(|host| async move {
            match self.call_reply(&host.id, &ShareControlRequest::List).await {
                Ok(ShareControlReply::List(items)) => Ok(items),
                Ok(other) => Err(unexpected_reply(&host.id, other)),
                Err(error) => Err(error),
            }
        }))
        .await;
        let mut combined = Vec::new();
        let mut any_ok = false;
        let mut last_err = None;
        for result in results {
            match result {
                Ok(items) => {
                    any_ok = true;
                    combined.extend(items);
                }
                Err(error) => {
                    tracing::debug!(
                        ?error,
                        "skipping unreachable share host during artifact list"
                    );
                    last_err = Some(error);
                }
            }
        }
        if !any_ok {
            if let Some(error) = last_err {
                return Err(error.into());
            }
        }
        Ok(combined)
    }

    async fn inspect_artifact(&self, host_id: &str, id: &str) -> Result<ArtifactDetail, ApiError> {
        self.call_detail(host_id, &ShareControlRequest::Inspect { id: id.to_owned() })
            .await
    }

    async fn read_artifact_file(
        &self,
        host_id: &str,
        id: &str,
        path: &str,
    ) -> Result<ArtifactBundleFile, ApiError> {
        let (reply, mut recv) = self
            .call_stream(
                host_id,
                &ShareControlRequest::ReadFile {
                    id: id.to_owned(),
                    path: path.to_owned(),
                },
            )
            .await?;
        match reply {
            ShareControlReply::File { file } => {
                let bytes = read_raw_entry(&mut recv, host_id, &file).await?;
                Ok(ArtifactBundleFile {
                    path: file.path,
                    content_type: file.content_type,
                    bytes,
                })
            }
            other => Err(unexpected_reply(host_id, other).into()),
        }
    }

    async fn pull_bundle(
        &self,
        host_id: &str,
        id: &str,
    ) -> Result<Vec<ArtifactBundleFile>, ApiError> {
        let (reply, mut recv) = self
            .call_stream(
                host_id,
                &ShareControlRequest::PullBundle { id: id.to_owned() },
            )
            .await?;
        match reply {
            ShareControlReply::Bundle { files } => {
                let mut out = Vec::with_capacity(files.len());
                for entry in files {
                    let bytes = read_raw_entry(&mut recv, host_id, &entry).await?;
                    out.push(ArtifactBundleFile {
                        path: entry.path,
                        content_type: entry.content_type,
                        bytes,
                    });
                }
                Ok(out)
            }
            other => Err(unexpected_reply(host_id, other).into()),
        }
    }

    async fn publish_bundle(
        &self,
        host_id: &str,
        req: PublishBundleRequest,
    ) -> Result<ArtifactDetail, ApiError> {
        let files: Vec<ArtifactFileEntry> = req.files.iter().map(|f| f.entry.clone()).collect();
        let begin = ShareControlRequest::PublishBegin {
            existing_id: req.existing_id,
            custom_slug: req.custom_slug,
            title: req.title,
            note: req.note,
            csp: req.csp,
            spa_fallback: req.spa_fallback,
            expiry: req.expiry,
            password: req.password,
            project: req.project,
            publisher_machine: self.machine_name.clone(),
            source_session_id: req.source_session_id,
            files,
        };
        let (conn, reply, _) = self.send_with_retry(host_id, &begin).await?;
        let plan = match reply {
            ShareControlReply::PublishPlan(plan) => plan,
            other => return Err(unexpected_reply(host_id, other).into()),
        };

        upload_missing_blobs(
            &conn,
            host_id,
            &plan.upload_id,
            plan.max_artifact_bytes,
            &plan.missing_hashes,
            &req.files,
        )
        .await?;

        let commit = ShareControlRequest::PublishCommit {
            upload_id: plan.upload_id,
        };
        match send_on(&conn, host_id, &commit, CONTROL_TIMEOUT).await? {
            ShareControlReply::Artifact(detail) => Ok(detail),
            ShareControlReply::Error(error) => Err(error.into()),
            other => Err(unexpected_reply(host_id, other).into()),
        }
    }

    async fn update_metadata(
        &self,
        host_id: &str,
        id: &str,
        req: UpdateArtifactRequest,
    ) -> Result<ArtifactDetail, ApiError> {
        if let Some(slug) = req.new_slug.as_deref() {
            axome_protocol::share::valid_artifact_slug(slug).map_err(ApiError::InvalidArgument)?;
        }
        self.call_detail(
            host_id,
            &ShareControlRequest::UpdateMetadata {
                id: id.to_owned(),
                title: req.title,
                new_slug: req.new_slug,
                expiry: req.expiry,
                lock_csp_self_contained: req.lock_csp_self_contained,
            },
        )
        .await
    }

    async fn set_password(
        &self,
        host_id: &str,
        id: &str,
        password: Option<String>,
    ) -> Result<ArtifactDetail, ApiError> {
        self.call_detail(
            host_id,
            &ShareControlRequest::SetPassword {
                id: id.to_owned(),
                password,
            },
        )
        .await
    }

    async fn set_active_version(
        &self,
        host_id: &str,
        id: &str,
        version: u32,
    ) -> Result<ArtifactDetail, ApiError> {
        self.call_detail(
            host_id,
            &ShareControlRequest::SetActiveVersion {
                id: id.to_owned(),
                version,
            },
        )
        .await
    }

    async fn drop_version(
        &self,
        host_id: &str,
        id: &str,
        version: u32,
    ) -> Result<ArtifactDetail, ApiError> {
        self.call_detail(
            host_id,
            &ShareControlRequest::DropVersion {
                id: id.to_owned(),
                version,
            },
        )
        .await
    }

    async fn revoke(&self, host_id: &str, id: &str) -> Result<(), ApiError> {
        match self
            .call_reply(host_id, &ShareControlRequest::Revoke { id: id.to_owned() })
            .await?
        {
            ShareControlReply::Revoked => Ok(()),
            other => Err(unexpected_reply(host_id, other).into()),
        }
    }

    async fn revoke_all(&self, host_id: &str) -> Result<u32, ApiError> {
        match self
            .call_reply(host_id, &ShareControlRequest::RevokeAll)
            .await?
        {
            ShareControlReply::RevokedAll(count) => Ok(count),
            other => Err(unexpected_reply(host_id, other).into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{config::RunningConfig, coordinator};
    use axome_client::{transport::EndpointAddr, wire::write_raw_frame_parts, Identity};
    use axome_core::services::share::StagedFile;
    use axome_protocol::share::{ArtifactCsp, ArtifactExpiry, ShareHostSource, SharedShareHost};
    use axome_share::config::{ShareConfig, ShareDirs};
    use iroh::Watcher;
    use std::fs;

    #[tokio::test(flavor = "multi_thread")]
    async fn iroh_share_backend_delta_publishes_and_reads_artifacts() -> anyhow::Result<()> {
        let share_tmp = tempfile::tempdir()?;
        let mut share_cfg = ShareConfig::default();
        share_cfg.base_domain = "share.example.test".into();
        share_cfg.listen = "127.0.0.1:0".parse()?;
        share_cfg.http_listen = "127.0.0.1:0".parse()?;
        let share_daemon =
            axome_share::start_daemon(ShareDirs::under(share_tmp.path()), share_cfg).await?;
        let link = share_daemon.create_pair_link(Some("127.0.0.1"))?;

        let srv_tmp = tempfile::tempdir()?;
        let dirs = HostDirs::under(srv_tmp.path());
        fs::create_dir_all(&dirs.config)?;
        fs::create_dir_all(&dirs.data)?;
        let identity = Identity::load_or_generate(&dirs.config, "server")?;
        let local_id = Identity::load_or_generate(&dirs.data, "local")?.id();
        let cfg = RunningConfig::new(
            identity.id(),
            crate::config::default_path(&dirs.config),
            None,
            &Default::default(),
        );
        let backend = Arc::new(IrohShareBackend::new(dirs.clone(), "dev-box".into()));
        assert!(!backend.has_hosts());
        let context = Arc::new(ServerContext::new(
            local_id,
            identity,
            dirs.clone(),
            cfg,
            tokio::sync::broadcast::channel(16).0,
            Vec::new(),
            Arc::clone(&backend),
        ));
        backend.bind_context(&context);

        let host = pair_share_host(&context, link, "Home".into(), false)
            .await
            .unwrap();
        assert!(backend.has_hosts());
        assert!(host.is_default);
        assert_eq!(host.source, ShareHostSource::Direct);

        let index_v1 = b"<html><body>v1</body></html>".to_vec();
        let shared_css = b"body { color: black; }".to_vec();
        let staged = |path: &str, content_type: &str, is_entry: bool, bytes: Vec<u8>| StagedFile {
            entry: ArtifactFileEntry {
                path: path.into(),
                blake3: blake3::hash(&bytes).to_hex().to_string(),
                size: bytes.len() as u64,
                content_type: content_type.into(),
                is_entry,
            },
            bytes,
        };

        let v1 = backend
            .publish_bundle(
                &host.id,
                PublishBundleRequest {
                    existing_id: None,
                    custom_slug: Some("delta-demo".into()),
                    title: "Delta Demo".into(),
                    note: Some("first".into()),
                    csp: ArtifactCsp::SelfContained,
                    spa_fallback: false,
                    expiry: Some(ArtifactExpiry::Days7),
                    password: None,
                    project: Some("axome".into()),
                    source_session_id: Some("sess-1".into()),
                    files: vec![
                        staged("index.html", "text/html", true, index_v1),
                        staged("style.css", "text/css", false, shared_css.clone()),
                    ],
                },
            )
            .await?;
        assert_eq!(v1.summary.id, "delta-demo");
        assert_eq!(v1.summary.active_version, 1);
        assert_eq!(v1.summary.publisher_machine, "dev-box");

        let index_v2 = b"<html><body>v2</body></html>".to_vec();
        let v2 = backend
            .publish_bundle(
                &host.id,
                PublishBundleRequest {
                    existing_id: Some("delta-demo".into()),
                    custom_slug: None,
                    title: "Delta Demo".into(),
                    note: Some("second".into()),
                    csp: ArtifactCsp::SelfContained,
                    spa_fallback: false,
                    expiry: Some(ArtifactExpiry::Days7),
                    password: None,
                    project: Some("axome".into()),
                    source_session_id: Some("sess-1".into()),
                    files: vec![
                        staged("index.html", "text/html", true, index_v2.clone()),
                        staged("style.css", "text/css", false, shared_css),
                    ],
                },
            )
            .await?;
        assert_eq!(v2.summary.active_version, 2);
        let v2_info = v2.versions.iter().find(|v| v.version == 2).unwrap();
        assert_eq!(v2_info.delta_bytes, index_v2.len() as u64);

        let file = backend
            .read_artifact_file(&host.id, "delta-demo", "index.html")
            .await?;
        assert_eq!(file.bytes, index_v2);

        let bundle = backend.pull_bundle(&host.id, "delta-demo").await?;
        assert_eq!(bundle.len(), 2);

        context.network.stop().await;
        share_daemon.shutdown().await;
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn read_raw_entry_rejects_corrupted_blake3_payload() -> anyhow::Result<()> {
        let srv_tmp = tempfile::tempdir()?;
        let id_a = Identity::load_or_generate(srv_tmp.path(), "a")?;
        let id_b = Identity::load_or_generate(srv_tmp.path(), "b")?;
        let ep_a = axome_client::transport::builder_with_alpn(
            &id_a,
            axome_protocol::share::SHARE_ALPN,
            true,
        )
        .relay_mode(iroh::RelayMode::Disabled)
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0")?
        .bind()
        .await?;
        let ep_b = axome_client::transport::builder_with_alpn(
            &id_b,
            axome_protocol::share::SHARE_ALPN,
            false,
        )
        .relay_mode(iroh::RelayMode::Disabled)
        .bind()
        .await?;
        let addr_a = EndpointAddr::from_parts(
            id_a.id(),
            [iroh::TransportAddr::Ip(ep_a.bound_sockets()[0])],
        );

        let accept = tokio::spawn(async move {
            let incoming = ep_a.accept().await.unwrap();
            let conn = incoming.await.unwrap();
            let (mut send, _recv) = conn.accept_bi().await.unwrap();
            write_raw_frame_parts(&mut send, &[], b"corrupted!", 64)
                .await
                .unwrap();
            send.finish().unwrap();
            let _ = conn.closed().await;
            ep_a.close().await;
        });

        let conn_b = ep_b
            .connect(addr_a, axome_protocol::share::SHARE_ALPN)
            .await?;
        let (mut send_b, mut recv_b) = conn_b.open_bi().await?;
        send_b.write_all(b"go").await?;
        send_b.finish()?;

        let expected_hash = blake3::hash(b"clean data").to_hex().to_string();
        let entry = ArtifactFileEntry {
            path: "index.html".into(),
            blake3: expected_hash,
            size: b"corrupted!".len() as u64,
            content_type: "text/html".into(),
            is_entry: true,
        };
        let err = read_raw_entry(&mut recv_b, "host-1", &entry)
            .await
            .unwrap_err();
        assert!(
            matches!(err, WireError::ShareHostUnavailable { ref message, .. } if message.contains("blake3 mismatch")),
            "expected blake3 mismatch error, got {err:?}"
        );

        conn_b.close(0u32.into(), b"done");
        accept.await?;
        ep_b.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn remove_share_host_cleans_coordinator_file_when_coordinator_disabled(
    ) -> anyhow::Result<()> {
        let srv_tmp = tempfile::tempdir()?;
        let dirs = HostDirs::under(srv_tmp.path());
        fs::create_dir_all(&dirs.config)?;
        fs::create_dir_all(&dirs.data)?;
        let identity = Identity::load_or_generate(&dirs.config, "server")?;
        let local_id = Identity::load_or_generate(&dirs.data, "local")?.id();
        let cfg = RunningConfig::new(
            identity.id(),
            crate::config::default_path(&dirs.config),
            None,
            &Default::default(),
        );
        assert!(!cfg.coordinator());

        let share_id = iroh::SecretKey::from_bytes(&[7u8; 32]).public();
        coordinator::register_share_host(
            &dirs.data,
            SharedShareHost {
                id: share_id.to_string(),
                name: "OldShared".into(),
                base_domain: "share.example.test".into(),
                addresses: Vec::new(),
                relays: Vec::new(),
            },
        )?;
        assert_eq!(coordinator::share_hosts(&dirs.data)?.len(), 1);

        let backend = Arc::new(IrohShareBackend::new(dirs.clone(), "dev-box".into()));
        let context = Arc::new(ServerContext::new(
            local_id,
            identity,
            dirs.clone(),
            cfg,
            tokio::sync::broadcast::channel(16).0,
            Vec::new(),
            Arc::clone(&backend),
        ));
        backend.bind_context(&context);
        let mut revoked = context.revoked.subscribe();

        remove_share_host(&context, share_id.to_string())
            .await
            .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        assert!(coordinator::share_hosts(&dirs.data)?.is_empty());
        assert_eq!(revoked.try_recv()?, share_id);
        Ok(())
    }

    async fn test_relay(
        host: std::net::Ipv4Addr,
    ) -> anyhow::Result<(SharedRelay, iroh_relay::server::Server)> {
        use iroh_relay::server::{
            testing::self_signed_tls_certs_and_config, CertConfig, QuicConfig, RelayConfig,
            RelayUrls, Server, ServerConfig, TlsConfig,
        };
        use sha2::{Digest, Sha256};
        let (certs, server_config) = self_signed_tls_certs_and_config();
        let listener = std::net::TcpListener::bind((host, 0))?;
        let tls = TlsConfig::from_https_listener(listener, CertConfig::Manual { server_config })?;
        let url = format!("https://{}", tls.https_bind_addr);
        let mut relay = RelayConfig::new((host, 0));
        relay.tls = Some(tls);
        relay.key_cache_capacity = Some(1024);
        relay.relay_urls = Some(RelayUrls::new([url.parse()?])?);
        let mut config = ServerConfig::default();
        config.relay = Some(relay);
        config.quic = Some(QuicConfig::new((host, 0)));
        let server = Server::spawn(config).await?;
        let shared = SharedRelay {
            url,
            token: None,
            pin: Some(hex::encode(Sha256::digest(certs[0].as_ref()))),
            quic_port: server.quic_addr().map(|addr| addr.port()),
        };
        Ok((shared, server))
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn pair_share_host_invalid_token_prunes_relay_and_pin_and_keeps_home_relays(
    ) -> anyhow::Result<()> {
        let (fleet_relay, _fleet_srv) = test_relay(std::net::Ipv4Addr::LOCALHOST).await?;
        let (share_relay, _share_relay_srv) =
            test_relay(std::net::Ipv4Addr::new(127, 0, 0, 2)).await?;

        let share_tmp = tempfile::tempdir()?;
        let mut share_cfg = ShareConfig::default();
        share_cfg.base_domain = "share-prune.example.test".into();
        share_cfg.listen = "127.0.0.1:0".parse()?;
        share_cfg.http_listen = "127.0.0.1:0".parse()?;
        share_cfg.relays = vec![axome_protocol::server_config::RelayConfig {
            url: share_relay.url.clone(),
            pin: share_relay.pin.clone(),
            token: None,
            token_file: None,
            quic_port: share_relay.quic_port,
        }];
        let share_daemon =
            axome_share::start_daemon(ShareDirs::under(share_tmp.path()), share_cfg).await?;
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while !share_daemon
                .endpoint()
                .home_relay_status()
                .get()
                .iter()
                .any(|s| s.is_connected())
            {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        })
        .await?;

        let srv_tmp = tempfile::tempdir()?;
        let dirs = HostDirs::under(srv_tmp.path());
        fs::create_dir_all(&dirs.config)?;
        fs::create_dir_all(&dirs.data)?;
        let identity = Identity::load_or_generate(&dirs.config, "server")?;
        let local_id = Identity::load_or_generate(&dirs.data, "local")?.id();
        let cfg = RunningConfig::new(
            identity.id(),
            crate::config::default_path(&dirs.config),
            None,
            &Default::default(),
        );
        let backend = Arc::new(IrohShareBackend::new(dirs.clone(), "dev-box".into()));
        let context = Arc::new(ServerContext::new(
            local_id,
            identity,
            dirs,
            cfg,
            tokio::sync::broadcast::channel(16).0,
            Vec::new(),
            Arc::clone(&backend),
        ));
        backend.bind_context(&context);

        let network = context.network.get(&context).await?;
        network
            .set_relays(std::slice::from_ref(&fleet_relay))
            .await?;
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while !network
                .home_relays()
                .iter()
                .any(|(url, connected, _)| url == &fleet_relay.url && *connected)
            {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        })
        .await?;

        let mut bad_link = share_daemon
            .create_pair_link(None)?
            .parse::<axome_protocol::pairing::PairLink>()
            .map_err(anyhow::Error::msg)?;
        bad_link.addresses.clear();
        bad_link.token = "wrong-token".into();
        let err = pair_share_host(&context, bad_link.to_string(), "Bad".into(), false)
            .await
            .unwrap_err();
        assert!(
            matches!(err, WireError::InvalidArgument { .. }),
            "expected InvalidArgument, got {err:?}"
        );

        // Failed pairing link's relay and TLS pin must be pruned from extra_relays and live endpoint.
        assert!(network.extra_relay_urls().is_empty());
        let pinned_hosts = network.pinned_hosts();
        assert_eq!(pinned_hosts, vec!["127.0.0.1".to_owned()]);
        let share_relay_url: iroh::RelayUrl = share_relay.url.parse()?;
        assert!(
            !network
                .endpoint()
                .home_relay_status()
                .get()
                .iter()
                .any(|s| s.url() == &share_relay_url),
            "failed share relay leaked into live endpoint"
        );
        // Fleet home_relays() must remain undisturbed.
        let home = network.home_relays();
        assert_eq!(home.len(), 1);
        assert_eq!(home[0].0, fleet_relay.url);

        context.network.stop().await;
        share_daemon.shutdown().await;
        Ok(())
    }
}
