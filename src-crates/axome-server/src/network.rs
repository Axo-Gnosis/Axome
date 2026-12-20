use crate::{config::Listening, dispatch::ServerContext, membership, server::run_server};
use axome_client::{
    transport::{Network, NetworkOptions},
    RemoteError,
};
use axome_core::Host;
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
    sync::{watch, Mutex},
    task::JoinHandle,
    time::{sleep, Instant},
};

#[derive(Default)]
pub(crate) struct NetworkSlot {
    state: Mutex<Slot>,
}

#[derive(Default)]
struct Slot {
    running: Option<Running>,
    /// Set by `stop` and never cleared: once the service shuts down nothing
    /// binds again. Turning network access off live leaves it unset, so
    /// outbound calls still redial.
    closed: bool,
}

impl Slot {
    fn open(&self) -> Result<(), RemoteError> {
        if self.closed {
            return Err(RemoteError::Transport(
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

fn effective(
    context: &ServerContext,
) -> Result<Vec<axome_protocol::server_config::SharedRelay>, RemoteError> {
    membership::relays(&context.dirs.data)
        .map_err(anyhow::Error::from)
        .and_then(|managed| context.config.effective(managed))
        .map_err(|e| RemoteError::Transport(e.to_string()))
}

async fn bind(
    context: &ServerContext,
    listen: Option<SocketAddr>,
) -> Result<Arc<Network>, RemoteError> {
    let relays = effective(context)?;
    let until = Instant::now() + Duration::from_secs(2);
    let network = loop {
        let options = NetworkOptions {
            listen,
            port_mapping: context.config.port_mapping,
        };
        match Network::bind(&context.identity, options).await {
            Ok(network) => break network,
            Err(e)
                if Instant::now() < until
                    && e.to_string()
                        .to_lowercase()
                        .contains("address already in use") =>
            {
                sleep(Duration::from_millis(100)).await
            }
            Err(e) => return Err(e),
        }
    };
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

    pub async fn refresh_relays(&self, context: &ServerContext) -> Result<(), RemoteError> {
        let state = self.state.lock().await;
        if let Some(running) = state.running.as_ref() {
            running.network.set_relays(&effective(context)?).await?;
        }
        Ok(())
    }

    /// Without network access the first outbound call opens ephemeral sockets.
    pub async fn get(&self, context: &ServerContext) -> Result<Arc<Network>, RemoteError> {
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
    ) -> Result<Option<SocketAddr>, RemoteError> {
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
                return Err(RemoteError::Transport("No bound network socket".into()));
            };
            let accepting = Some(Accepting::start(host, context, network.clone()));
            (Some(Running { network, accepting }), Some(bound))
        } else {
            (None, None)
        };
        context.config.set_listening(Listening { requested, bound });
        // A draining connection may itself be waiting for the slot (e.g. sync).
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
            state.running.take()
        };
        if let Some(previous) = previous {
            previous.retire().await;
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
