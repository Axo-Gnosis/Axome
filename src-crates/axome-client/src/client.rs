use crate::{
    transport::{Connection, Endpoint, EndpointAddr, RecvStream, SendStream},
    wire::{read_frame, write_frame_with_limit},
    MachineId, RemoteError,
};
use axome_protocol::chat::ChatPart;
use axome_protocol::machines::MachineRoute;
use axome_protocol::rpc::{
    EventFrame, Open, Reply, Request, Response, Routed, WireError, ALPN, MAX_FRAME_BYTES,
    MAX_REQUEST_FRAME_BYTES,
};
use futures_util::{stream, Stream, StreamExt};
use serde::Serialize;
use std::time::Duration;
use tokio::time::timeout;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// One authenticated connection to an Axome server.
pub struct RemoteClient {
    connection: Connection,
    pub(crate) owned: Option<Endpoint>,
}

impl RemoteClient {
    pub async fn connect(endpoint: &Endpoint, addr: EndpointAddr) -> Result<Self, RemoteError> {
        let connection = timeout(CONNECT_TIMEOUT, endpoint.connect(addr, ALPN))
            .await
            .map_err(|_| {
                RemoteError::Transport(format!(
                    "connection timed out after {} seconds",
                    CONNECT_TIMEOUT.as_secs()
                ))
            })?
            .map_err(|error| RemoteError::transport("connect to machine", error))?;
        Ok(Self {
            connection,
            owned: None,
        })
    }

    pub fn remote_id(&self) -> MachineId {
        self.connection.remote_id()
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

    /// Run one request/response exchange. Normal RPCs have a deadline;
    /// messages carrying Content attachments take as long as the upload needs.
    ///
    /// An RPC may carry a file body, so its open frame is bounded by the
    /// whole-frame ceiling rather than the small intake cap. The daemon only
    /// accepts a frame that large once this connection is paired.
    pub async fn call(&self, host: Option<&str>, request: &Request) -> Result<Reply, RemoteError> {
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
        let unbounded = match request {
            // Attachments upload up to MAX_CONTENT_BYTES; that takes as long as the link needs.
            Request::ChatPrompt { parts, .. }
            | Request::ChatSteer { parts, .. }
            | Request::ChatFollowUp { parts, .. } => parts
                .iter()
                .any(|part| matches!(part, ChatPart::Content { .. })),
            _ => false,
        };
        if unbounded {
            return self.exchange(&open).await;
        }
        timeout(REQUEST_TIMEOUT, self.exchange(&open))
            .await
            .map_err(|_| {
                RemoteError::Timeout(format!(
                    "remote request timed out after {} seconds",
                    REQUEST_TIMEOUT.as_secs()
                ))
            })?
    }

    pub async fn call_as<T>(
        &self,
        host: Option<&str>,
        request: &Request,
        pick: fn(Reply) -> Result<T, WireError>,
    ) -> Result<T, RemoteError> {
        pick(self.call(host, request).await?).map_err(RemoteError::Wire)
    }

    async fn exchange(&self, open: &impl Serialize) -> Result<Reply, RemoteError> {
        let (mut send, mut recv) = self.open_frame(open, MAX_FRAME_BYTES).await?;
        send.finish()
            .map_err(|error| RemoteError::transport("finish request stream", error))?;
        match read_frame::<Response>(&mut recv).await? {
            Ok(reply) => Ok(reply),
            Err(error) => Err(RemoteError::Wire(error)),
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
    ) -> Result<(SendStream, RecvStream), RemoteError> {
        self.open_frame(
            &Routed {
                host: host.map(str::to_owned),
                open,
            },
            MAX_REQUEST_FRAME_BYTES,
        )
        .await
    }

    pub async fn events(
        &self,
    ) -> Result<impl Stream<Item = Result<EventFrame, RemoteError>>, RemoteError> {
        let streams = self.open_stream(None, Open::Events).await?;
        Ok(stream::try_unfold(streams, |(send, mut recv)| async move {
            let event = read_frame(&mut recv).await?;
            Ok(Some((event, (send, recv))))
        }))
    }

    async fn open_frame<T: Serialize>(
        &self,
        open: &T,
        limit: usize,
    ) -> Result<(SendStream, RecvStream), RemoteError> {
        let (mut send, recv) = self
            .connection
            .open_bi()
            .await
            .map_err(|error| RemoteError::Connection(format!("open stream: {error}")))?;
        write_frame_with_limit(&mut send, open, limit).await?;
        Ok((send, recv))
    }

    pub async fn pair(&self, token: &str, name: &str, join: bool) -> Result<(), RemoteError> {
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
    pub fn closed(
        &self,
    ) -> impl std::future::Future<Output = iroh::endpoint::ConnectionError> + '_ {
        self.connection.closed()
    }

    pub fn close(&self) {
        self.connection.close(0u32.into(), b"bye");
    }
}

impl Drop for RemoteClient {
    fn drop(&mut self) {
        if let (Some(endpoint), Ok(runtime)) =
            (self.owned.take(), tokio::runtime::Handle::try_current())
        {
            runtime.spawn(async move { endpoint.close().await });
        }
    }
}
