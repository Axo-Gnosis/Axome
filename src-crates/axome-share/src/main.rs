use anyhow::{ensure, Context};
use axome_client::{relay::resolve_relays, Identity};
use axome_protocol::{pairing::valid_domain, share::format_bytes};
use axome_share::{
    auth, build_pair_link_addresses,
    config::{self, ShareDirs},
    start_daemon,
    store::ShareStore,
};
use clap::{Parser, Subcommand};
use std::{
    path::{Path, PathBuf},
    process::ExitCode,
};
use tracing_subscriber::EnvFilter;

#[derive(Parser)]
#[command(name = "axome-share")]
struct Cli {
    /// Config file path; defaults to `<config-dir>/share.jsonc`.
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    #[arg(long, global = true)]
    config_dir: Option<PathBuf>,
    #[arg(long, global = true)]
    data_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the public HTTP server, iroh control plane, coordinator mirror, and GC loop.
    Serve,
    /// Generate a single-use 10-minute pairing link for a publisher machine.
    Pair {
        #[arg(long)]
        host: Option<String>,
    },
    /// Print this share host's MachineId, or that of an identity file.
    Id { file: Option<PathBuf> },
    /// Write a new 0600 Ed25519 identity to FILE and print its MachineId.
    Keygen { file: PathBuf },
    /// List active artifacts stored in `share.db`.
    List,
    /// Revoke an artifact immediately and sweep unreferenced blobs.
    Revoke { id: String },
    /// Delete expired artifacts and sweep unreferenced BLAKE3 blobs.
    Gc,
}

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Error: {error:?}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let dirs = ShareDirs::resolve(cli.config_dir, cli.data_dir)?;
    let config_file = cli
        .config
        .unwrap_or_else(|| config::default_path(&dirs.config));

    match cli.command {
        Command::Serve => {
            tracing_subscriber::fmt()
                .with_env_filter(
                    EnvFilter::try_from_default_env()
                        .unwrap_or_else(|_| EnvFilter::new("axome_share=info")),
                )
                .init();
            let cfg = config::load(&config_file)?;
            let daemon = start_daemon(dirs, cfg).await?;
            tracing::info!(
                id = %daemon.machine_id(),
                http = %daemon.http_addr(),
                iroh = ?daemon.iroh_addrs(),
                "axome-share listening"
            );
            wait_for_shutdown().await?;
            daemon.shutdown().await;
        }
        Command::Pair { host } => {
            let cfg = config::load(&config_file)?;
            ensure!(
                !cfg.base_domain.is_empty() && valid_domain(&cfg.base_domain),
                "baseDomain must be configured in {} before generating a pair link",
                config_file.display()
            );
            let identity = config::identity(&dirs.config, &cfg)?;
            let relays = resolve_relays(&cfg.relays)?;
            let fallback = if !cfg.listen.ip().is_unspecified() {
                vec![cfg.listen.to_string()]
            } else {
                Vec::new()
            };
            let addresses = build_pair_link_addresses(
                cfg.listen.port(),
                host.as_deref(),
                cfg.advertise_address.as_deref(),
                fallback,
            )?;
            let token = auth::write_pairing_token(&dirs.config)?;
            println!(
                "{}",
                auth::format_pair_link(identity.id(), &token, &cfg.base_domain, addresses, relays)
            );
        }
        Command::Id { file } => {
            let identity = match file {
                Some(file) => Identity::load(&file)?,
                None => {
                    let cfg = config::load(&config_file)?;
                    config::identity(&dirs.config, &cfg)?
                }
            };
            println!("{}", identity.id());
        }
        Command::Keygen { file } => {
            println!("{}", Identity::create(&file)?.id());
        }
        Command::List => {
            let store = open_store(&config_file, &dirs)?;
            let items = store
                .list()
                .map_err(|e| anyhow::anyhow!("list artifacts: {e:?}"))?;
            if items.is_empty() {
                println!("No active artifacts.");
            } else {
                println!(
                    "{:<26}  {:>7}  {:>10}  {:<25}  TITLE",
                    "ID", "VERSION", "SIZE", "EXPIRES"
                );
                for item in items {
                    let expires = item.expires_at.as_deref().unwrap_or("never");
                    println!(
                        "{:<26}  {:>7}  {:>10}  {:<25}  {}",
                        item.id,
                        format!("v{}", item.active_version),
                        format_bytes(item.total_bytes),
                        expires,
                        item.title
                    );
                }
            }
        }
        Command::Revoke { id } => {
            let store = open_store(&config_file, &dirs)?;
            store
                .revoke(&id)
                .map_err(|e| anyhow::anyhow!("revoke '{id}': {e:?}"))?;
            let report = store
                .gc()
                .map_err(|e| anyhow::anyhow!("gc after revoke: {e:?}"))?;
            println!("Revoked '{id}' (removed {} blob(s)).", report.removed_blobs);
        }
        Command::Gc => {
            let store = open_store(&config_file, &dirs)?;
            let report = store.gc().map_err(|e| anyhow::anyhow!("gc: {e:?}"))?;
            println!(
                "GC complete: {} expired artifact(s), {} blob(s), {} stale staging dir(s) removed.",
                report.expired_artifacts, report.removed_blobs, report.removed_staged
            );
        }
    }
    Ok(())
}

fn open_store(config_file: &Path, dirs: &ShareDirs) -> anyhow::Result<ShareStore> {
    let cfg = config::load(config_file)?;
    ShareStore::open(&dirs.data, cfg.base_domain, cfg.limits)
}

#[cfg(unix)]
async fn wait_for_shutdown() -> anyhow::Result<()> {
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .context("install SIGTERM handler")?;
    tokio::select! {
        result = tokio::signal::ctrl_c() => result.context("wait for Ctrl-C")?,
        _ = terminate.recv() => {},
    }
    Ok(())
}

#[cfg(not(unix))]
async fn wait_for_shutdown() -> anyhow::Result<()> {
    tokio::signal::ctrl_c().await.context("wait for Ctrl-C")
}
