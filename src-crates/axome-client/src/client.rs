use crate::{
    transport::{Connection, Endpoint, EndpointAddr, RecvStream, SendStream},
    wire::{read_frame, read_frame_with_limit, write_frame_with_limit},
    ClientError,
};
use axome_protocol::machines::MachineRoute;
use axome_protocol::rpc::{
    EventFrame, Open, Reply, Request, Response, Routed, WireError, ALPN, MAX_FRAME_BYTES,
    MAX_REQUEST_FRAME_BYTES,
};
use futures_util::{stream, Stream, StreamExt};
use iroh::endpoint::ConnectionError;
use serde::Serialize;
use std::time::Duration;
use tokio::time::timeout;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Application close code of a loopback connection the service ended because a
/// quit was requested. Every other close (SIGTERM, restart, crash) leaves a
/// client free to reconnect.
pub const QUIT_CLOSE_CODE: u32 = 2;

/// Whether the service ended this connection on a requested quit.
pub fn is_quit(error: &ConnectionError) -> bool {
    matches!(error, ConnectionError::ApplicationClosed(close) if close.error_code == QUIT_CLOSE_CODE.into())
}

/// One authenticated connection to an Axome server.
pub struct Client {
    connection: Connection,
    pub(crate) owned: Option<Endpoint>,
}

impl Client {
    pub async fn connect(endpoint: &Endpoint, addr: EndpointAddr) -> Result<Self, ClientError> {
        let connection = timeout(CONNECT_TIMEOUT, endpoint.connect(addr, ALPN))
            .await
            .map_err(|_| {
                ClientError::Transport(format!(
                    "connection timed out after {} seconds",
                    CONNECT_TIMEOUT.as_secs()
                ))
            })?
            .map_err(|error| ClientError::transport("connect to machine", error))?;
        Ok(Self {
            connection,
            owned: None,
        })
    }

    pub fn route(&self) -> Option<MachineRoute> {
        let paths = self.connection.paths();
        let path = paths.iter().find(|path| path.is_selected())?;
        if path.is_relay() {
            Some(MachineRoute::Relay)
        } else if path.is_ip() {
            Some(MachineRoute::Direct)
        } else {
            None
        }
    }

    pub async fn route_changed(&self) {
        self.connection.path_events().next().await;
    }

    /// Run one request/response exchange. It ends when the reply arrives or the
    /// connection closes (see `transport::IDLE_TIMEOUT`); a caller that must
    /// not wait on a live but stuck peer sets its own bound.
    ///
    /// An RPC may carry a file body, so its open frame is bounded by the
    /// whole-frame ceiling rather than the small intake cap. The service accepts
    /// a frame that large only from a trusted session: its local client or a
    /// paired machine.
    pub async fn call(&self, host: Option<&str>, request: &Request) -> Result<Reply, ClientError> {
        // Serialize the RPC variant by reference: requests can contain whole files.
        #[derive(Serialize)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum BorrowedOpen<'a> {
            Rpc(&'a Request),
        }
        let open = Routed {
            host: host.map(str::to_owned),
            open: BorrowedOpen::Rpc(request),
        };
        self.exchange(&open).await
    }

    pub async fn call_as<T>(
        &self,
        host: Option<&str>,
        request: &Request,
        pick: fn(Reply) -> Result<T, WireError>,
    ) -> Result<T, ClientError> {
        pick(self.call(host, request).await?).map_err(ClientError::Wire)
    }

    async fn exchange(&self, open: &impl Serialize) -> Result<Reply, ClientError> {
        let (mut send, mut recv) = self.open_frame(open, MAX_FRAME_BYTES).await?;
        send.finish()
            .map_err(|error| ClientError::transport("finish request stream", error))?;
        match read_frame::<Response>(&mut recv).await? {
            Ok(reply) => Ok(reply),
            Err(error) => Err(ClientError::Wire(error)),
        }
    }

    /// Open a lifetime stream. Callers own its timeout and shutdown policy.
    ///
    /// Every non-RPC open is small, so these stay inside the intake cap and
    /// keep working before pairing.
    pub async fn open_stream(
        &self,
        host: Option<&str>,
        open: Open,
    ) -> Result<(SendStream, RecvStream), ClientError> {
        self.open_frame(
            &Routed {
                host: host.map(str::to_owned),
                open,
            },
            MAX_REQUEST_FRAME_BYTES,
        )
        .await
    }

    /// Returns only once the service is buffering events for this session.
    pub async fn events(
        &self,
    ) -> Result<impl Stream<Item = Result<EventFrame, ClientError>>, ClientError> {
        let streams = timeout(CONNECT_TIMEOUT, async {
            let (send, mut recv) = self.open_stream(None, Open::Events).await?;
            read_frame_with_limit::<Result<(), WireError>>(&mut recv, MAX_REQUEST_FRAME_BYTES)
                .await?
                .map_err(ClientError::Wire)?;
            Ok::<_, ClientError>((send, recv))
        })
        .await
        .map_err(|_| ClientError::Timeout("event subscription timed out".into()))??;
        Ok(stream::try_unfold(streams, |(send, mut recv)| async move {
            let event = read_frame(&mut recv).await?;
            Ok(Some((event, (send, recv))))
        }))
    }

    async fn open_frame<T: Serialize>(
        &self,
        open: &T,
        limit: usize,
    ) -> Result<(SendStream, RecvStream), ClientError> {
        let (mut send, recv) = self
            .connection
            .open_bi()
            .await
            .map_err(|error| ClientError::Connection(format!("open stream: {error}")))?;
        write_frame_with_limit(&mut send, open, limit).await?;
        Ok((send, recv))
    }

    pub async fn pair(&self, token: &str, name: &str, join: bool) -> Result<(), ClientError> {
        self.call_as(
            None,
            &Request::Pair {
                token: token.to_owned(),
                join,
                name: name.to_owned(),
            },
            Reply::pair,
        )
        .await
    }

    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    /// Resolve when QUIC closes locally or remotely.
    pub fn closed(&self) -> impl std::future::Future<Output = ConnectionError> + '_ {
        self.connection.closed()
    }

    /// The service closed this connection on a requested quit. A shutting-down
    /// service closes the connection before it ends any stream, so this is
    /// settled by the time a stream on it ends.
    pub fn closed_by_quit(&self) -> bool {
        self.connection
            .close_reason()
            .is_some_and(|error| is_quit(&error))
    }

    /// A connection the service already closed keeps that close as its reason:
    /// a later local close would replace it in `closed()`.
    pub fn close(&self) {
        if self.connection.close_reason().is_none() {
            self.connection.close(0u32.into(), b"bye");
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        if let (Some(endpoint), Ok(runtime)) =
            (self.owned.take(), tokio::runtime::Handle::try_current())
        {
            runtime.spawn(async move { endpoint.close().await });
        }
    }
}
