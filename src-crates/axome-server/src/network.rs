use crate::{
    config::Listening,
    context::ServerContext,
    endpoint::{Network, NetworkOptions},
    membership,
    peer::run_server,
    route,
};
use axome_client::ClientError;
use axome_core::Host;
use axome_protocol::server_config::SharedRelay;
use std::{
    net::SocketAddr,
    sync::{Arc, Weak},
};
use tokio::{
    sync::{watch, Mutex},
    task::JoinHandle,
};

#[derive(Default)]
pub(crate) struct NetworkSlot {
    state: Mutex<Slot>,
}

#[derive(Default)]
struct Slot {
    running: Option<Running>,
    /// Pending until the endpoint accepts current settings or is replaced.
    relay_retry: Option<JoinHandle<()>>,
    /// Set by `stop` and never cleared: once the service shuts down nothing
    /// binds again. Turning network access off live leaves it unset, so
    /// outbound calls still redial.
    closed: bool,
}

impl Slot {
    fn clear_retry(&mut self) {
        if let Some(retry) = self.relay_retry.take() {
            retry.abort();
        }
    }

    fn open(&self) -> Result<(), ClientError> {
        if self.closed {
            return Err(ClientError::Transport(
                "The service is shutting down".into(),
            ));
        }
        Ok(())
    }
}

struct Running {
    network: Arc<Network>,
    accepting: Option<Accepting>,
}

struct Accepting {
    stop: watch::Sender<bool>,
    accept: JoinHandle<()>,
    status: JoinHandle<()>,
}

fn effective(context: &ServerContext) -> Result<Vec<SharedRelay>, ClientError> {
    membership::relays(&context.dirs.data)
        .map_err(anyhow::Error::from)
        .and_then(|managed| context.config.effective(managed))
        .map_err(|e| ClientError::Transport(e.to_string()))
}

async fn bind(
    context: &ServerContext,
    listen: Option<SocketAddr>,
) -> Result<Arc<Network>, ClientError> {
    let relays = effective(context)?;
    let options = NetworkOptions {
        listen,
        port_mapping: context.config.port_mapping,
    };
    let network = Network::bind(&context.identity, options).await?;
    if let Err(error) = network.set_relays(&relays).await {
        network.endpoint().close().await;
        return Err(error);
    }
    Ok(Arc::new(network))
}

impl NetworkSlot {
    pub async fn current(&self) -> Option<Arc<Network>> {
        self.state
            .lock()
            .await
            .running
            .as_ref()
            .map(|running| running.network.clone())
    }

    /// The join holds the config and membership locks. A pending retry must not
    /// undo the link's temporary pins while pairing. On failure the caller
    /// refreshes from disk, just as it does after a committed mirror change.
    pub async fn invitation_relays(
        &self,
        context: &ServerContext,
        network: &Network,
        relays: Vec<SharedRelay>,
    ) -> Result<(), ClientError> {
        let mut state = self.state.lock().await;
        state.open()?;
        let relays = context
            .config
            .effective(relays)
            .map_err(|_| ClientError::Transport("Cannot load relay configuration".into()))?;
        network.set_relays(&relays).await?;
        state.clear_retry();
        Ok(())
    }

    pub async fn refresh_relays(&self, context: &Arc<ServerContext>) -> Result<(), ClientError> {
        let mut state = self.state.lock().await;
        let Some(running) = &state.running else {
            // A new endpoint always binds from current settings.
            return Ok(());
        };
        if running.apply_relays(context).await.is_ok() {
            state.clear_retry();
            return Ok(());
        }
        if state.relay_retry.is_none() {
            tracing::warn!("Cannot apply relay configuration; retrying in the background");
            state.relay_retry = Some(tokio::spawn(retry_relays(Arc::downgrade(context))));
        }
        Err(ClientError::Transport(
            "Relay settings saved but not yet applied. Retrying automatically.".into(),
        ))
    }

    /// Without network access the first outbound call opens ephemeral sockets.
    pub async fn get(&self, context: &ServerContext) -> Result<Arc<Network>, ClientError> {
        let mut state = self.state.lock().await;
        if let Some(running) = state.running.as_ref() {
            return Ok(running.network.clone());
        }
        state.open()?;
        let network = bind(context, None).await?;
        state.running = Some(Running {
            network: network.clone(),
            accepting: None,
        });
        Ok(network)
    }

    /// The one way to start or stop accepting other machines, at startup and
    /// live. The outcome is recorded in the running config under the slot
    /// lock, so the two never disagree and a closed slot records nothing.
    pub async fn listen(
        &self,
        host: &Arc<Host>,
        context: &Arc<ServerContext>,
        requested: SocketAddr,
        enabled: bool,
    ) -> Result<Option<SocketAddr>, ClientError> {
        let mut state = self.state.lock().await;
        state.open()?;
        let (next, bound) = if enabled {
            let network = bind(context, Some(requested)).await?;
            let sockets = network.endpoint().bound_sockets();
            let Some(bound) = sockets
                .iter()
                .find(|addr| addr.is_ipv4())
                .or(sockets.first())
                .copied()
            else {
                network.endpoint().close().await;
                return Err(ClientError::Transport("No bound network socket".into()));
            };
            let accepting = Some(Accepting::start(host, context, network.clone()));
            (Some(Running { network, accepting }), Some(bound))
        } else {
            (None, None)
        };
        context.config.set_listening(Listening { requested, bound });
        // A draining connection may itself be waiting for the slot (e.g. sync).
        state.clear_retry();
        let previous = std::mem::replace(&mut state.running, next);
        drop(state);
        if let Some(previous) = previous {
            previous.retire().await;
        }
        Ok(bound)
    }

    /// Shutdown only: closes the slot for good, see `Slot::closed`.
    pub async fn stop(&self) {
        let previous = {
            let mut state = self.state.lock().await;
            state.closed = true;
            state.clear_retry();
            state.running.take()
        };
        if let Some(previous) = previous {
            previous.retire().await;
        }
    }
}

/// One retry loop per pending change. Re-read under the slot lock instead
/// of replaying a relay list that may have been superseded during backoff.
async fn retry_relays(context: Weak<ServerContext>) {
    let mut delay = 1;
    loop {
        route::backoff(&mut delay).await;
        let Some(context) = context.upgrade() else {
            return;
        };
        let mut state = context.network.state.lock().await;
        let Some(running) = &state.running else {
            return;
        };
        if state.relay_retry.is_none() {
            return;
        }
        if running.apply_relays(&context).await.is_ok() {
            state.relay_retry = None;
            context.config_changed();
            return;
        }
    }
}

impl Accepting {
    fn start(host: &Arc<Host>, context: &Arc<ServerContext>, network: Arc<Network>) -> Self {
        let (stop, mut shutdown) = watch::channel(false);
        let accept = tokio::spawn(run_server(
            network.endpoint().clone(),
            false,
            host.clone(),
            context.clone(),
            shutdown.clone(),
        ));
        let context = context.clone();
        let status = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = shutdown.changed() => break,
                    _ = network.relay_status_changed() => context.config_changed(),
                }
            }
        });
        Self {
            stop,
            accept,
            status,
        }
    }
}

impl Running {
    async fn apply_relays(&self, context: &ServerContext) -> Result<(), ClientError> {
        self.network.set_relays(&effective(context)?).await
    }

    async fn retire(self) {
        if let Some(accepting) = self.accepting {
            let _ = accepting.stop.send(true);
            for task in [accepting.accept, accepting.status] {
                if let Err(error) = task.await {
                    tracing::error!(%error, "network task failed");
                }
            }
        }
        self.network.endpoint().close().await;
    }
}
