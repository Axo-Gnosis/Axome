use anyhow::{anyhow, Context};
use axome_client::{local, Identity};
use axome_core::{run_supervisor, HostDirs, SUPERVISOR_ROUTE};
use axome_protocol::{
    machines::MachineSource,
    pairing::{PairKind, PairLink},
    share::ShareHostSource,
};
use axome_server::{serve, AlreadyRunning, ServeOptions};
use clap::{Parser, Subcommand};
use std::{
    ffi::OsStr,
    io::{self, Read},
    net::SocketAddr,
    path::PathBuf,
    process::ExitCode,
};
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
    /// Accept a pairing, coordinator join, or share-host link on this running service.
    Join {
        /// `axome-pair://...` link; omit or pass `-` to read from stdin.
        link: Option<String>,
        /// Local name for the paired machine, coordinator, or share host.
        #[arg(short, long)]
        name: String,
        /// Replace an existing direct machine with the same name.
        #[arg(long)]
        replace: bool,
        /// Enable incoming network access after joining (ignored if already on).
        #[arg(long)]
        network: bool,
        /// Share a paired `axome-share` host with this coordinator's fleet.
        #[arg(long)]
        share_with_fleet: bool,
    },
    /// Leave the currently joined coordinator machine list.
    Leave,
    /// List this service's identity, membership, paired machines, and coordinator roster.
    Machines,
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
            let client = connect_local(&dirs).await?;
            println!("{}", client.pairing_create(host, join).await?);
        }
        Command::Join {
            link,
            name,
            replace,
            network,
            share_with_fleet,
        } => cmd_join(&dirs, link, name, replace, network, share_with_fleet).await?,
        Command::Leave => {
            let client = connect_local(&dirs).await?;
            client.membership_leave().await?;
            println!("Left machine list.");
        }
        Command::Machines => cmd_machines(&dirs).await?,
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

async fn connect_local(dirs: &HostDirs) -> anyhow::Result<axome_client::Client> {
    Ok(local::connect(dirs, &local::discover(dirs)?).await?)
}

async fn cmd_join(
    dirs: &HostDirs,
    link: Option<String>,
    name: String,
    replace: bool,
    network: bool,
    share_with_fleet: bool,
) -> anyhow::Result<()> {
    let link = read_link(link)?;
    let parsed: PairLink = link
        .parse()
        .map_err(|error| anyhow!("invalid pairing link: {error}"))?;
    match parsed.kind {
        PairKind::Share { .. } => {
            anyhow::ensure!(
                !replace && !network,
                "--replace and --network apply only to machine or coordinator links"
            );
            let client = connect_local(dirs).await?;
            let host = client.share_host_pair(link, name, share_with_fleet).await?;
            println!(
                "Paired share host {} ({}, {})",
                host.name, host.base_domain, host.id
            );
        }
        PairKind::Direct | PairKind::Join { .. } => {
            anyhow::ensure!(
                !share_with_fleet,
                "--share-with-fleet applies only to axome-share links"
            );
            let client = connect_local(dirs).await?;
            let machine = client.machine_pair(link, name, replace).await?;
            if network {
                let cfg = client.server_config_get().await?;
                if !cfg.network {
                    client.server_config_set_network(true).await?;
                }
            }
            if matches!(parsed.kind, PairKind::Join { .. }) {
                println!("Joined {} ({})", machine.name, machine.id);
            } else {
                println!("Paired {} ({})", machine.name, machine.id);
            }
        }
    }
    Ok(())
}

async fn cmd_machines(dirs: &HostDirs) -> anyhow::Result<()> {
    let client = connect_local(dirs).await?;
    let cfg = client.server_config_get().await?;
    let membership = client.membership_get().await?;
    let machines = client.machines_list().await?;
    let share_hosts = client.share_hosts_list().await?;
    let members = if cfg.coordinator {
        Some(client.members_list().await?)
    } else {
        None
    };
    let net = if cfg.network {
        format!("listening on {}", cfg.listen)
    } else {
        "outgoing-only".into()
    };
    let role = if cfg.coordinator { ", coordinator" } else { "" };
    println!(
        "This machine: {} ({}) [{net}{role}]",
        cfg.machine_name, cfg.machine_id
    );
    if let Some(m) = membership {
        let origin = if m.declared { "declared" } else { "joined" };
        let synced = if m.synced_at.is_empty() {
            "waiting for first sync".into()
        } else {
            format!("synced {}", m.synced_at)
        };
        println!(
            "Following: {} ({}) [{origin}, {synced}]",
            m.coordinator_name, m.coordinator_id
        );
    }
    println!("\nMachines:");
    if machines.is_empty() {
        println!("  (none)");
    } else {
        for m in machines {
            let source = match m.source {
                MachineSource::Direct => "direct",
                MachineSource::Coordinator => "coordinator",
            };
            println!(
                "  {}  {}  [{source}]  {}",
                m.name,
                m.id,
                format_addrs(&m.addresses)
            );
        }
    }
    if let Some(members) = members {
        println!("\nList members:");
        if members.is_empty() {
            println!("  (none)");
        } else {
            for m in members {
                let origin = if m.declared { "declared" } else { "joined" };
                let addrs = match m.addresses.as_deref() {
                    None => "outgoing-only".into(),
                    Some(addrs) => format_addrs(addrs),
                };
                let seen = m.last_seen.as_deref().unwrap_or("never");
                println!(
                    "  {}  {}  [{origin}]  {addrs}  (last seen: {seen})",
                    m.name, m.id
                );
            }
        }
    }
    if !share_hosts.is_empty() {
        println!("\nShare hosts:");
        for h in share_hosts {
            let source = match h.source {
                ShareHostSource::Direct => "direct",
                ShareHostSource::Coordinator => "coordinator",
            };
            let origin = if h.declared { ", declared" } else { "" };
            let default_tag = if h.is_default { ", default" } else { "" };
            println!(
                "  {}  {}  {}  [{source}{origin}{default_tag}]  {}",
                h.name,
                h.base_domain,
                h.id,
                format_addrs(&h.addresses)
            );
        }
    }
    Ok(())
}

fn format_addrs(addrs: &[String]) -> String {
    if addrs.is_empty() {
        "via relay".into()
    } else {
        addrs.join(", ")
    }
}

fn read_link(arg: Option<String>) -> anyhow::Result<String> {
    let raw = match arg {
        Some(link) if link != "-" => link,
        _ => {
            let mut buf = String::new();
            io::stdin()
                .read_to_string(&mut buf)
                .context("read pairing link from stdin")?;
            buf
        }
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(anyhow!("pairing link is empty"));
    }
    Ok(trimmed.to_owned())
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
