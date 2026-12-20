use anyhow::Context;
use axome_client::{local, Identity};
use axome_core::{run_supervisor, HostDirs, SUPERVISOR_ROUTE};
use axome_server::{serve, AlreadyRunning, ServeOptions};
use clap::{Parser, Subcommand};
use std::{ffi::OsStr, net::SocketAddr, path::PathBuf, process::ExitCode};
use tracing_subscriber::EnvFilter;

#[derive(Parser)]
#[command(name = "axome-server")]
struct Cli {
    #[arg(long, global = true)]
    config_dir: Option<PathBuf>,
    #[arg(long, global = true)]
    data_dir: Option<PathBuf>,
    #[arg(long, global = true)]
    cache_dir: Option<PathBuf>,
    /// Server config; defaults to `<config-dir>/server.jsonc`.
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    /// Web frontend used when `web.assetsDir` is unset; packaged launchers set this.
    #[arg(long, global = true)]
    web_assets_dir: Option<PathBuf>,
    /// Bun executable; packaged launchers set this.
    #[arg(long, global = true, value_name = "PATH")]
    bun: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    Serve {
        /// Accept other machines on ADDR (overrides `network` and `listen`).
        #[arg(long, value_name = "ADDR")]
        listen: Option<SocketAddr>,
        /// Desktop executable for the tray. Defaults to `axome` on PATH.
        #[arg(long, value_name = "PATH")]
        desktop: Option<PathBuf>,
    },
    Pair {
        #[arg(long)]
        host: Option<String>,
        /// Invite a member to this coordinator’s machine list.
        #[arg(long)]
        join: bool,
    },
    /// Print this machine's id, or that of an identity file.
    Id { file: Option<PathBuf> },
    /// Write a new identity to FILE and print its id.
    Keygen { file: PathBuf },
}

/// glibc gives every thread its own arena, up to eight per core, and memory freed after a chat
/// loads stays scattered across them instead of being reused or returned. Two arenas measured
/// ~30% less resident memory with several chats open and no change in switch latency.
/// Must run before the runtime starts any thread.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn limit_malloc_arenas() {
    // SAFETY: mallopt only changes allocator tuning, and no other thread exists yet.
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 2);
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn limit_malloc_arenas() {}

fn main() -> ExitCode {
    limit_malloc_arenas();
    let mut args = std::env::args_os();
    if args.nth(1).as_deref() == Some(OsStr::new(SUPERVISOR_ROUTE)) {
        return run_supervisor(args);
    }

    let result = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("build server runtime")
        .and_then(|runtime| runtime.block_on(run()));
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            if matches!(
                error.downcast_ref::<local::LocalServiceError>(),
                Some(local::LocalServiceError::NotRunning)
            ) {
                eprintln!("{error}");
                return ExitCode::from(2);
            }
            eprintln!("Error: {error:?}");
            if error.is::<AlreadyRunning>() {
                ExitCode::from(3)
            } else {
                ExitCode::FAILURE
            }
        }
    }
}

async fn run() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let mut dirs = HostDirs::from_env().map_err(anyhow::Error::msg)?;
    if let Some(config) = cli.config_dir {
        dirs.config = config;
    }
    if let Some(data) = cli.data_dir {
        dirs.data = data;
    }
    if let Some(cache) = cli.cache_dir {
        dirs.cache = cache;
    }
    let config_file = cli
        .config
        .unwrap_or_else(|| axome_server::config::default_path(&dirs.config));

    match cli.command {
        Command::Serve { listen, desktop } => {
            tracing_subscriber::fmt()
                .with_env_filter(
                    EnvFilter::try_from_default_env()
                        .unwrap_or_else(|_| EnvFilter::new("axome_server=info,axome_core=info")),
                )
                .init();
            let handle = serve(ServeOptions {
                dirs,
                config_file: Some(config_file),
                listen,
                desktop_command: desktop,
                web_assets_dir: cli.web_assets_dir,
                bun: cli.bun,
                web_heartbeat: Default::default(),
            })
            .await?;
            tracing::info!(id = %handle.id, local = %handle.local_addr, "service listening");
            if let Some(addr) = handle.network_addr {
                tracing::info!(%addr, "accepting other machines");
            }
            if let Some(addr) = handle.web_addr {
                tracing::warn!(%addr, "web has no authentication and grants the server OS user's filesystem and process authority");
                if !addr.ip().is_loopback() {
                    tracing::warn!(%addr, "web is exposed on a non-loopback address without authentication");
                }
                tracing::info!("web listening on http://{addr}");
            }
            let signal_result = tokio::select! {
                result = wait_for_shutdown() => result,
                _ = handle.quit_requested() => Ok(()),
                _ = handle.closed() => Err(anyhow::anyhow!("service listener stopped unexpectedly")),
            };
            handle.shutdown().await;
            signal_result?;
        }
        Command::Pair { host, join } => {
            let client = local::connect(&dirs, &local::discover(&dirs)?).await?;
            println!("{}", client.pairing_create(host, join).await?);
        }
        Command::Id { file } => {
            let identity = match file {
                Some(file) => Identity::load(&file)?,
                None => axome_server::config::identity(
                    &dirs.config,
                    &axome_server::config::load(&config_file)?,
                )?,
            };
            println!("{}", identity.id());
        }
        Command::Keygen { file } => println!("{}", Identity::create(&file)?.id()),
    }
    Ok(())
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
