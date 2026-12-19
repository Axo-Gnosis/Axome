use anyhow::{bail, Context, Result};
use axome_client::{wire::read_frame, Identity, RemoteClient, RemoteError};
use axome_protocol::rpc::{EventFrame, HostEventWire};
use axome_server::{auth, serve, ServeOptions, ServerHandle};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc,
};
use tempfile::TempDir;

pub const FAKE_LSP_SERVER_ID: &str = "dev.axome.nix::nil";

pub async fn next_host_event(recv: &mut quinn::RecvStream) -> Result<HostEventWire> {
    match read_frame::<EventFrame>(recv).await? {
        EventFrame::Host { host: None, event } => Ok(event),
        other => bail!("expected a local host event, received {other:?}"),
    }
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
    pub endpoint: quinn::Endpoint,
    pub identity: Identity,
    pub handle: ServerHandle,
}

impl Daemon {
    pub async fn start(server_config: Option<serde_json::Value>) -> Result<Self> {
        Self::start_at(server_config, "127.0.0.1:0").await
    }

    pub async fn start_at(server_config: Option<serde_json::Value>, listen: &str) -> Result<Self> {
        let config = tempfile::tempdir()?;
        let data = tempfile::tempdir()?;
        let identity_dir = tempfile::tempdir()?;
        if let Some(contents) = server_config {
            fs::write(config.path().join("server.jsonc"), contents.to_string())?;
        }
        let identity = Identity::load_or_generate(identity_dir.path(), "peer")?;
        let endpoint = quinn::Endpoint::client("0.0.0.0:0".parse()?)?;
        let mut options = serve_dirs(config.path(), data.path());
        options.listen = Some(listen.parse()?);
        let handle = serve(options).await?;
        Ok(Self {
            config,
            data,
            endpoint,
            identity,
            handle,
        })
    }

    pub fn pair_link(&self) -> Result<String> {
        Ok(axome_protocol::pairing::PairLink {
            host: self.handle.local_addr.ip().to_string(),
            port: self.handle.local_addr.port(),
            fingerprint: self.handle.fingerprint.to_string(),
            token: auth::write_pairing_token(self.config.path(), false)?,
            join: false,
        }
        .to_string())
    }

    pub async fn client(&self) -> Result<RemoteClient, RemoteError> {
        RemoteClient::connect(
            &self.endpoint,
            self.handle.local_addr,
            &self.identity,
            self.handle.fingerprint,
        )
        .await
    }

    pub async fn client_as_new_identity(&self) -> Result<RemoteClient> {
        let dir = tempfile::tempdir()?;
        let identity = Identity::load_or_generate(dir.path(), "peer")?;
        Ok(RemoteClient::connect(
            &self.endpoint,
            self.handle.local_addr,
            &identity,
            self.handle.fingerprint,
        )
        .await?)
    }

    pub async fn paired_client(&self) -> Result<RemoteClient> {
        let token = auth::write_pairing_token(self.config.path(), false)?;
        let client = self.client().await?;
        client.pair(&token, "test client", false).await?;
        Ok(client)
    }

    pub async fn restart(mut self) -> Result<Self> {
        self.handle.shutdown().await;
        self.handle = serve(serve_dirs(self.config.path(), self.data.path())).await?;
        Ok(self)
    }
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

#[path = "../../src/test_support.rs"]
pub mod test_support;
