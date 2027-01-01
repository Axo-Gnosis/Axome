use anyhow::{bail, Context, Result};
use axome_client::{
    local,
    transport::{EndpointAddr, RecvStream},
    wire::read_frame,
    Client, ClientError, Identity,
};
use axome_protocol::rpc::{EventFrame, HostEventWire, Open, Request, WireError};
use axome_protocol::server_config::SharedRelay;
use axome_protocol::settings::SettingsLayerKind;
use axome_server::{
    endpoint::{Network, NetworkOptions},
    pairing, serve, ServeOptions, ServerHandle,
};
use std::net::{Ipv4Addr, SocketAddr};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc,
    time::Duration,
};
use tempfile::TempDir;
use tokio::time::timeout;

pub const FAKE_LSP_SERVER_ID: &str = "dev.axome.nix::nil";
pub const WAIT: Duration = Duration::from_secs(5);
/// For PTY output and large transfers, which take longer under load.
pub const OUTPUT_TIMEOUT: Duration = Duration::from_secs(15);

pub async fn wait_closed(client: &Client) {
    timeout(Duration::from_secs(3), client.closed())
        .await
        .expect("server did not close connection");
}

pub async fn root_entries(
    client: &Client,
    folder_path: &str,
) -> Result<Vec<axome_protocol::files::DirEntry>, ClientError> {
    client
        .files_read_dir(folder_path.to_owned(), String::new(), false)
        .await
}

pub async fn next_host_event(recv: &mut RecvStream) -> Result<HostEventWire> {
    match read_frame::<EventFrame>(recv).await? {
        EventFrame::Host { host: None, event } => Ok(event),
        other => bail!("expected a local host event, received {other:?}"),
    }
}

/// A client on the service's computer, over its loopback endpoint.
pub async fn local_client_at(config: &Path, data: &Path) -> Result<Client> {
    let dirs = serve_dirs(config, data).dirs;
    Ok(local::connect(&dirs, &local::discover(&dirs)?).await?)
}

pub async fn machines_changed(events: &mut RecvStream) -> Result<()> {
    timeout(WAIT, async {
        loop {
            // Other frames, routed ones included, are not this event.
            if matches!(
                read_frame(events).await?,
                EventFrame::Host {
                    host: None,
                    event: HostEventWire::MachinesChanged(())
                }
            ) {
                return Ok::<_, anyhow::Error>(());
            }
        }
    })
    .await
    .context("no machines-changed event")?
}

/// The next global settings change newer than `after`; returns its generation.
pub async fn next_global_settings_event(recv: &mut RecvStream, after: u64) -> Result<u64> {
    timeout(WAIT, async {
        loop {
            if let HostEventWire::SettingsChanged(event) = next_host_event(recv).await? {
                if event.layer == SettingsLayerKind::Global && event.generation > after {
                    assert_eq!(event.folder_path, None);
                    assert!(event.diagnostics.is_empty());
                    return Ok::<u64, anyhow::Error>(event.generation);
                }
            }
        }
    })
    .await
    .context("no global settings event after update")?
}

/// Consume only the QUIC opening reply, leaving raw event framing to the test.
pub async fn open_events(client: &Client) -> Result<RecvStream> {
    timeout(WAIT, async {
        let (_send, mut recv) = client.open_stream(None, Open::Events).await?;
        read_frame::<Result<(), WireError>>(&mut recv)
            .await?
            .map_err(ClientError::Wire)?;
        Ok(recv)
    })
    .await
    .context("event stream did not become ready")?
}

pub fn serve_dirs(config: &Path, data: &Path) -> ServeOptions {
    ServeOptions {
        dirs: axome_core::HostDirs {
            config: config.to_path_buf(),
            data: data.to_path_buf(),
            cache: data.join("cache"),
        },
        listen: Some("127.0.0.1:0".parse().unwrap()),
        config_file: None,
        web_assets_dir: None,
        bun: None,
        web_heartbeat: Default::default(),
        desktop_command: None,
    }
}

pub struct Daemon {
    pub config: TempDir,
    pub data: TempDir,
    networks: parking_lot::Mutex<Vec<Network>>,
    pub identity: Identity,
    pub handle: ServerHandle,
}

impl Daemon {
    pub async fn start(server_config: Option<serde_json::Value>) -> Result<Self> {
        Self::start_at(server_config, Some("127.0.0.1:0".parse()?)).await
    }

    pub async fn start_private() -> Result<Self> {
        Self::start_at(Some(serde_json::json!({"listen":"127.0.0.1:0"})), None).await
    }

    async fn start_at(
        server_config: Option<serde_json::Value>,
        listen: Option<SocketAddr>,
    ) -> Result<Self> {
        let config = tempfile::tempdir()?;
        let data = tempfile::tempdir()?;
        let identity_dir = tempfile::tempdir()?;
        if let Some(contents) = server_config {
            fs::write(config.path().join("server.jsonc"), contents.to_string())?;
        }
        let identity = Identity::load_or_generate(identity_dir.path(), "peer")?;
        let mut options = serve_dirs(config.path(), data.path());
        options.listen = listen;
        let handle = serve(options).await?;
        Ok(Self {
            config,
            data,
            networks: Default::default(),
            identity,
            handle,
        })
    }

    pub async fn pair_link(&self, join: bool) -> Result<String> {
        Ok(self
            .local_client()
            .await?
            .pairing_create(Some("127.0.0.1".into()), join)
            .await?)
    }

    pub async fn connect(
        &self,
        identity: &Identity,
        addr: SocketAddr,
    ) -> Result<Client, ClientError> {
        let network = Network::bind(
            identity,
            NetworkOptions {
                listen: None,
                port_mapping: false,
            },
        )
        .await?;
        let client = Client::connect(
            network.endpoint(),
            EndpointAddr::from_parts(self.handle.id, [iroh::TransportAddr::Ip(addr)]),
        )
        .await?;
        self.networks.lock().push(network);
        Ok(client)
    }

    pub async fn client(&self) -> Result<Client, ClientError> {
        self.connect(&self.identity, self.handle.network_addr.unwrap())
            .await
    }

    pub async fn client_as_new_identity(&self) -> Result<Client> {
        let dir = tempfile::tempdir()?;
        let identity = Identity::load_or_generate(dir.path(), "peer")?;
        Ok(self
            .connect(&identity, self.handle.network_addr.unwrap())
            .await?)
    }

    pub async fn paired_client(&self) -> Result<Client> {
        self.pair_client("test client", false).await
    }

    pub async fn pair_client(&self, name: &str, join: bool) -> Result<Client> {
        let token = pairing::write_token(self.config.path(), join)?;
        let client = self.client().await?;
        client.pair(&token, name, join).await?;
        Ok(client)
    }

    pub async fn local_client(&self) -> Result<Client> {
        local_client_at(self.config.path(), self.data.path()).await
    }

    pub async fn restart(mut self) -> Result<Self> {
        self.handle.shutdown().await;
        self.handle = serve(serve_dirs(self.config.path(), self.data.path())).await?;
        Ok(self)
    }
}

/// Every row only clients on the service's computer may call, written out by
/// hand: deriving it from the table's `#[authority(local)]` tags could not
/// catch a dropped tag.
pub fn local_only_requests() -> Vec<Request> {
    vec![
        Request::EnvironmentAdopt {
            vars: Default::default(),
        },
        Request::MachinePair {
            link: String::new(),
            name: String::new(),
            replace: false,
        },
        Request::MachineRename {
            id: String::new(),
            name: String::new(),
        },
        Request::MachineRemove { id: String::new() },
        Request::DevicesList {},
        Request::DeviceRemove { id: String::new() },
        Request::ServiceQuit {},
        Request::ServerConfigGet {},
        Request::ServerConfigSetNetwork { enabled: false },
        Request::ServerConfigSetCoordinator { enabled: true },
        Request::ServerConfigSetRelay {
            relay: axome_protocol::server_config::RelayConfig {
                url: "https://test".into(),
                pin: None,
                token: None,
                token_file: None,
                quic_port: None,
            },
        },
        Request::ServerConfigRemoveRelay {
            url: "https://test".into(),
        },
        Request::ServerConfigProbeRelay {
            url: "https://test".into(),
        },
        Request::PairingCreate {
            host: None,
            join: false,
        },
        Request::MembershipGet {},
        Request::MembershipLeave {},
        Request::MembersList {},
        Request::MemberRemove { id: String::new() },
        Request::ShareHostPair {
            link: String::new(),
            name: String::new(),
            share_with_fleet: false,
        },
        Request::ShareHostRemove { id: String::new() },
        Request::ShareHostSetDefault { id: String::new() },
        Request::ShareArtifactDownload {
            host_id: String::new(),
            id: String::new(),
            destination: "/nonexistent/axome-test".into(),
        },
    ]
}

/// A self-signed relay on `host`, pinned to its certificate.
pub async fn relay(host: Ipv4Addr) -> Result<(SharedRelay, iroh_relay::server::Server)> {
    use iroh_relay::server::{
        testing::self_signed_tls_certs_and_config, CertConfig, QuicConfig, RelayConfig, RelayUrls,
        Server, ServerConfig, TlsConfig,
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

pub fn init_repo(path: &Path) -> Result<()> {
    fs::create_dir_all(path)?;
    let status = Command::new("git")
        .args(["-c", "init.defaultBranch=main", "init"])
        .current_dir(path)
        .status()
        .context("launch git init")?;
    if !status.success() {
        bail!("git init failed with {status}");
    }
    fs::write(path.join("hello.txt"), "sentinel\n")?;
    fs::create_dir_all(path.join("src"))?;
    fs::write(path.join("src/lib.rs"), "pub fn sentinel() {}\n")?;
    fs::create_dir_all(path.join(".axome"))?;
    // Keep fixture settings out of working-tree assertions.
    fs::write(path.join(".git/info/exclude"), ".axome/\n")?;
    // Use the same non-login shell regardless of the test user's shell settings.
    fs::write(
        path.join(".axome/settings.jsonc"),
        r#"{"shell":{"binaryPathOverride":"sh","extraArgs":[]}}"#,
    )?;
    Ok(())
}

pub fn once_task(command: &str) -> String {
    serde_json::json!({"version":1,"tasks":[{"id":"once","label":"Once","command":command,"singleton":true}]}).to_string()
}

pub fn mkfifo(path: &Path) -> Result<()> {
    let status = Command::new("mkfifo").arg(path).status()?;
    if !status.success() {
        bail!("mkfifo failed with {status}");
    }
    Ok(())
}

/// Reports the FIFO open, so callers know the daemon reached its blocking read.
pub struct StalledTask {
    path: PathBuf,
    release: Option<mpsc::Sender<()>>,
    writer: Option<std::thread::JoinHandle<std::io::Result<()>>>,
}

impl StalledTask {
    pub fn new(path: PathBuf, command: &str) -> Result<(Self, tokio::sync::oneshot::Receiver<()>)> {
        mkfifo(&path)?;
        let contents = once_task(command);
        let (opened, reached) = tokio::sync::oneshot::channel();
        let (release, resume) = mpsc::channel();
        let writer_path = path.clone();
        let writer = std::thread::spawn(move || {
            let mut fifo = OpenOptions::new().write(true).open(&writer_path)?;
            let _ = opened.send(());
            let _ = resume.recv();
            fifo.write_all(contents.as_bytes())
        });
        Ok((
            Self {
                path,
                release: Some(release),
                writer: Some(writer),
            },
            reached,
        ))
    }

    pub fn unblock(&mut self) -> Result<()> {
        self.release.take();
        self.writer
            .take()
            .expect("FIFO writer already joined")
            .join()
            .expect("FIFO writer panicked")?;
        Ok(())
    }
}

impl Drop for StalledTask {
    fn drop(&mut self) {
        self.release.take();
        if let Some(writer) = self.writer.take() {
            // Linux RDWR opens without a peer, even if the daemon never read.
            let _ = OpenOptions::new().read(true).write(true).open(&self.path);
            let _ = writer.join();
        }
    }
}

pub fn enable_fake_lsp(repo: &Path) -> Result<()> {
    let script = repo.join("fake-lsp.sh");
    fs::write(
        &script,
        r#"#!/bin/sh
say() {
  printf 'Content-Length: %s\r\n\r\n%s' "${#1}" "$1"
}
say '{"jsonrpc":"2.0","method":"window/logMessage","params":{"type":3,"message":"fake-lsp-started"}}'
while IFS= read -r line; do
  case "$line" in
    *initialize*) say '{"jsonrpc":"2.0","id":1,"result":{"capabilities":{}}}' ;;
  esac
done
"#,
    )?;
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755))?;
    fs::write(repo.join(".axome/settings.jsonc"), serde_json::json!({
        "shell": {"binaryPathOverride": "sh", "extraArgs": []},
        "lsp": {"servers": {FAKE_LSP_SERVER_ID: {"enabled": true, "binaryPathOverride": script}}}
    }).to_string())?;
    Ok(())
}

pub mod chat_worktree;

#[path = "../../src/test_support.rs"]
pub mod test_support;
