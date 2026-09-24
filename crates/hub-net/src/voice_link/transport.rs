//! The voice link transport seam: a [`ScopedLink`] that also carries
//! unreliable datagrams and reports its connection's current path, over real
//! Iroh here and over [`super::MemoryVoiceNetwork`] in tests.

use std::sync::Arc;

use hub_core::voice_link::VOICE_LINK_ALPN;
use iroh::{
    endpoint::{Connection, PathList, SendDatagramError},
    protocol::{AcceptError, ProtocolHandler},
};
use n0_future::StreamExt;
use tokio::{
    sync::{mpsc, watch},
    task::JoinHandle,
};

use crate::{
    AuthenticatedTransportPeer, HubTransportPath, IrohEndpoint, IrohEndpointAddr,
    scoped_link::{
        IrohScopedLink, ScopedLink, ScopedLinkClosed, ScopedLinkError, ScopedLinkFuture,
        ScopedRecvStream, ScopedSendStream,
    },
};

/// One established voice link connection: a [`ScopedLink`] for the reliable
/// control stream, plus datagrams for media and the connection's current
/// path, which decides whether media may be sent at all.
pub trait VoiceLinkTransport: ScopedLink {
    /// Queues one unreliable datagram without waiting.
    fn send_datagram(&self, datagram: Vec<u8>) -> Result<(), VoiceLinkDatagramError>;

    /// Receives the next datagram the peer sent.
    fn read_datagram(&self) -> ScopedLinkFuture<'_, Result<Vec<u8>, ScopedLinkError>>;

    /// The largest datagram the current path carries, `None` when the peer
    /// takes no datagrams.
    fn max_datagram_size(&self) -> Option<usize>;

    /// The connection's current path, updated as it changes.
    fn path(&self) -> watch::Receiver<HubTransportPath>;
}

/// Why a datagram could not be queued.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum VoiceLinkDatagramError {
    #[error("the voice link's connection carries no datagrams")]
    Unsupported,
    #[error("the datagram is larger than the voice link's current path carries")]
    TooLarge,
    #[error("the voice link's connection is closed")]
    Closed,
}

/// Establishes outbound voice link connections.
pub trait VoiceLinkDialer: Send + Sync {
    /// Dials `remote` on [`VOICE_LINK_ALPN`].
    fn dial(
        &self,
        remote: IrohEndpointAddr,
    ) -> ScopedLinkFuture<'_, Result<Arc<dyn VoiceLinkTransport>, ScopedLinkError>>;
}

/// Dials voice links over a real Iroh endpoint.
#[derive(Clone)]
pub struct IrohVoiceLinkDialer {
    endpoint: IrohEndpoint,
}

impl IrohVoiceLinkDialer {
    #[must_use]
    pub fn new(endpoint: IrohEndpoint) -> Self {
        Self { endpoint }
    }
}

impl VoiceLinkDialer for IrohVoiceLinkDialer {
    fn dial(
        &self,
        remote: IrohEndpointAddr,
    ) -> ScopedLinkFuture<'_, Result<Arc<dyn VoiceLinkTransport>, ScopedLinkError>> {
        Box::pin(async move {
            let connection = self
                .endpoint
                .connect(remote, VOICE_LINK_ALPN)
                .await
                .map_err(ScopedLinkError::Connect)?;
            Ok(Arc::new(IrohVoiceLink::new(connection)) as Arc<dyn VoiceLinkTransport>)
        })
    }
}

/// An Iroh [`ProtocolHandler`] for [`VOICE_LINK_ALPN`] that hands every
/// accepted connection to its paired channel, registered on the shared
/// router with [`crate::HubRouterBuilder::accept_voice_link`]. Whoever holds
/// the receiver must keep draining it and pass each link to
/// [`super::accept_voice_link`], which applies the link cap; a link left
/// queued holds its connection open, unanswered.
#[derive(Debug)]
pub struct IrohVoiceLinkAcceptHandler {
    sender: mpsc::UnboundedSender<Arc<dyn VoiceLinkTransport>>,
}

impl IrohVoiceLinkAcceptHandler {
    #[must_use]
    pub fn channel() -> (Self, mpsc::UnboundedReceiver<Arc<dyn VoiceLinkTransport>>) {
        let (sender, receiver) = mpsc::unbounded_channel();
        (Self { sender }, receiver)
    }
}

impl ProtocolHandler for IrohVoiceLinkAcceptHandler {
    async fn accept(&self, connection: Connection) -> Result<(), AcceptError> {
        let link: Arc<dyn VoiceLinkTransport> = Arc::new(IrohVoiceLink::new(connection.clone()));
        if self.sender.send(link).is_err() {
            // Nobody accepts voice links; let the connection close.
            return Ok(());
        }
        // Keep the router's handle, and with it the connection, for the
        // link's whole lifetime.
        let _ = connection.closed().await;
        Ok(())
    }
}

/// A voice link over one Iroh connection: the scoped link's streams, the
/// connection's datagrams, and a task that follows its selected path.
struct IrohVoiceLink {
    link: IrohScopedLink,
    path: watch::Receiver<HubTransportPath>,
    path_task: JoinHandle<()>,
}

impl IrohVoiceLink {
    fn new(connection: Connection) -> Self {
        let (sender, path) = watch::channel(selected_path(&connection.paths()));
        let watched = connection.clone();
        let path_task = tokio::spawn(async move {
            // Ends when the connection closes.
            let mut snapshots = watched.paths_stream();
            while let Some(paths) = snapshots.next().await {
                let current = selected_path(&paths);
                sender.send_if_modified(|held| {
                    let changed = *held != current;
                    *held = current;
                    changed
                });
            }
        });
        Self {
            link: IrohScopedLink { connection },
            path,
            path_task,
        }
    }
}

impl Drop for IrohVoiceLink {
    fn drop(&mut self) {
        self.path_task.abort();
    }
}

/// Direct when the selected path is an IP path, relayed when it runs through
/// a relay, unknown while no path is selected.
fn selected_path(paths: &PathList<'_>) -> HubTransportPath {
    match paths.iter().find(|path| path.is_selected()) {
        Some(path) if path.is_ip() => HubTransportPath::Direct,
        Some(path) if path.is_relay() => HubTransportPath::Relay,
        _ => HubTransportPath::Unknown,
    }
}

impl ScopedLink for IrohVoiceLink {
    fn remote(&self) -> AuthenticatedTransportPeer {
        self.link.remote()
    }

    fn export_secret(&self, label: &[u8], context: &[u8]) -> Result<[u8; 32], ScopedLinkError> {
        self.link.export_secret(label, context)
    }

    fn open_bi(
        &self,
    ) -> ScopedLinkFuture<'_, Result<(ScopedSendStream, ScopedRecvStream), ScopedLinkError>> {
        self.link.open_bi()
    }

    fn accept_bi(
        &self,
    ) -> ScopedLinkFuture<'_, Result<(ScopedSendStream, ScopedRecvStream), ScopedLinkError>> {
        self.link.accept_bi()
    }

    fn close(&self, code: u32, reason: &[u8]) {
        self.link.close(code, reason);
    }

    fn closed(&self) -> ScopedLinkFuture<'_, ScopedLinkClosed> {
        self.link.closed()
    }
}

impl VoiceLinkTransport for IrohVoiceLink {
    fn send_datagram(&self, datagram: Vec<u8>) -> Result<(), VoiceLinkDatagramError> {
        self.link
            .connection
            .send_datagram(datagram.into())
            .map_err(|error| match error {
                SendDatagramError::TooLarge => VoiceLinkDatagramError::TooLarge,
                SendDatagramError::ConnectionLost(_) => VoiceLinkDatagramError::Closed,
                _ => VoiceLinkDatagramError::Unsupported,
            })
    }

    fn read_datagram(&self) -> ScopedLinkFuture<'_, Result<Vec<u8>, ScopedLinkError>> {
        let connection = self.link.connection.clone();
        Box::pin(async move {
            connection
                .read_datagram()
                .await
                .map(|datagram| datagram.to_vec())
                .map_err(ScopedLinkError::Connection)
        })
    }

    fn max_datagram_size(&self) -> Option<usize> {
        self.link.connection.max_datagram_size()
    }

    fn path(&self) -> watch::Receiver<HubTransportPath> {
        self.path.clone()
    }
}
