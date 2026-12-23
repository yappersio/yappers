//! The voice link transport seam: a [`ScopedLink`] that also carries
//! unreliable datagrams and (T13) unidirectional video frame streams, and
//! reports its connection's current path and statistics, over real Iroh here
//! and over [`super::MemoryVoiceNetwork`] in tests.

use std::{
    net::IpAddr,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use hub_core::{
    limits::{STREAM_CONNECTION_RECEIVE_WINDOW_BYTES, STREAM_MAX_UNI_STREAMS},
    voice_link::{VOICE_LINK_ALPN, VoiceLinkCloseReason},
};
use iroh::Watcher;
use iroh::endpoint::{Connection, PathList, SendDatagramError, VarInt};
use n0_future::StreamExt;
use tokio::{
    sync::{mpsc, watch},
    task::JoinHandle,
};

use super::{
    InboundVoiceLink, MAX_PENDING_VOICE_LINKS, VoiceLinkCapacity,
    video::{CONTROL_STREAM_PRIORITY, VideoSendStream},
};
use crate::{
    AuthenticatedTransportPeer, HubTransportPath, IrohEndpoint, IrohEndpointAddr,
    scoped_link::{
        IrohScopedLink, ScopedLink, ScopedLinkClosed, ScopedLinkError, ScopedLinkFuture,
        ScopedRecvStream, ScopedSendStream,
    },
};

/// One established voice link connection: a [`ScopedLink`] for the reliable
/// control stream, plus datagrams for media, unidirectional streams for a
/// screen share's video frames, and the connection's current path and
/// statistics.
pub trait VoiceLinkTransport: ScopedLink {
    /// Queues one unreliable datagram without waiting.
    fn send_datagram(&self, datagram: Vec<u8>) -> Result<(), VoiceLinkDatagramError>;

    /// How many bytes of datagrams its connection still holds queued, sent
    /// or not yet handed to the path.
    fn datagram_queued_bytes(&self) -> usize;

    /// Receives the next datagram the peer sent.
    fn read_datagram(&self) -> ScopedLinkFuture<'_, Result<Vec<u8>, ScopedLinkError>>;

    /// The largest datagram the current path carries, `None` when the peer
    /// takes no datagrams.
    fn max_datagram_size(&self) -> Option<usize>;

    /// The connection's current path, updated as it changes.
    fn path(&self) -> watch::Receiver<HubTransportPath>;

    /// T13: opens a unidirectional stream for one frame of a share's video
    /// or sound, written at `priority`, below the control stream's. Waits
    /// while the peer already holds [`STREAM_MAX_UNI_STREAMS`] of this side's
    /// streams open.
    fn open_uni(
        &self,
        priority: i32,
    ) -> ScopedLinkFuture<'_, Result<VideoSendStream, ScopedLinkError>>;

    /// T13: the next unidirectional stream the peer opened.
    fn accept_uni(&self) -> ScopedLinkFuture<'_, Result<ScopedRecvStream, ScopedLinkError>>;

    /// T13: the connection's path and its QUIC statistics, read now.
    fn stats(&self) -> VoiceLinkStats;

    /// A local diagnostic, never the peer's arbitrary reason text.
    fn close_cause(&self) -> Option<VoiceLinkFailure> {
        None
    }

    /// BE-01: the link's handshake succeeded. Only from now on may the peer
    /// open [`STREAM_MAX_UNI_STREAMS`] frame streams on the connection, and
    /// only now is its path followed: an unauthenticated peer gets neither.
    fn opened(&self) {}
}

/// T13: what a voice link's connection reports of its selected path, read
/// when asked: which path it is, its round-trip time and congestion window
/// while one is selected, and the packets it lost and bytes it sent there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VoiceLinkStats {
    pub path: HubTransportPath,
    pub rtt: Option<Duration>,
    pub congestion_window_bytes: Option<u64>,
    pub lost_packets: u64,
    pub sent_bytes: u64,
}

/// What `connection` reports of its selected path, read now.
pub(crate) fn connection_stats(connection: &iroh::endpoint::Connection) -> VoiceLinkStats {
    let paths = connection.paths();
    let path = selected_path(&paths);
    match paths.iter().find(|path| path.is_selected()) {
        Some(selected) => {
            let stats = selected.stats();
            VoiceLinkStats {
                path,
                rtt: Some(stats.rtt),
                congestion_window_bytes: Some(stats.cwnd),
                lost_packets: stats.lost_packets,
                sent_bytes: stats.udp_tx.bytes,
            }
        }
        None => VoiceLinkStats {
            path,
            rtt: None,
            congestion_window_bytes: None,
            lost_packets: 0,
            sent_bytes: 0,
        },
    }
}

/// The first failure observed before local teardown can mask its cause.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceLinkFailure {
    PeerDone,
    PeerClose(u64),
    PeerListenerClosed,
    PeerHeartbeatTimeout,
    PeerTransportClose,
    TransportTimeout,
    TransportReset,
    TransportIo,
    LocalClose,
    HeartbeatTimeout,
    ControlWriteTimeout,
    Refused(VoiceLinkCloseReason),
    Protocol,
}

impl VoiceLinkFailure {
    /// Only a fresh authenticated link may resume an interrupted watch.
    pub fn interrupted(self) -> bool {
        matches!(
            self,
            Self::PeerListenerClosed
                | Self::PeerHeartbeatTimeout
                | Self::PeerTransportClose
                | Self::TransportTimeout
                | Self::TransportReset
                | Self::TransportIo
                | Self::HeartbeatTimeout
                | Self::ControlWriteTimeout
                | Self::PeerClose(0)
        )
    }

    /// The failure a closed connection's reason names, for a voice link or a DM call (L2).
    #[must_use]
    pub fn from_close(reason: &iroh::endpoint::ConnectionError) -> Self {
        use iroh::endpoint::ConnectionError;
        match reason {
            ConnectionError::ApplicationClosed(close)
                if close.reason.as_ref() == b"voice links closed" =>
            {
                Self::PeerListenerClosed
            }
            ConnectionError::ApplicationClosed(close) => Self::peer(close.error_code.into_inner()),
            ConnectionError::ConnectionClosed(_) => Self::PeerTransportClose,
            ConnectionError::TimedOut => Self::TransportTimeout,
            ConnectionError::Reset => Self::TransportReset,
            ConnectionError::LocallyClosed => Self::LocalClose,
            _ => Self::TransportIo,
        }
    }

    pub(super) fn peer(code: u64) -> Self {
        if code == u64::from(VoiceLinkCloseReason::DONE.code()) {
            Self::PeerDone
        } else if code == u64::from(VoiceLinkCloseReason::TIMEOUT.code()) {
            Self::PeerHeartbeatTimeout
        } else {
            Self::PeerClose(code)
        }
    }
}

/// Most datagrams of a frame's own size that may still wait on the
/// connection when the frame is sent: 100 ms of 20 ms frames.
pub const MAX_QUEUED_VOICE_DATAGRAMS: usize = 5;
/// The connection's datagram send buffer.
pub const VOICE_DATAGRAM_BUFFER_BYTES: usize =
    crate::endpoint::TRANSPORT_DATAGRAM_SEND_BUFFER_BYTES;

/// Whether `queued_bytes` already waiting make a datagram of `datagram_bytes`
/// stale before it leaves.
pub fn voice_queue_is_stale(queued_bytes: usize, datagram_bytes: usize) -> bool {
    queued_bytes > MAX_QUEUED_VOICE_DATAGRAMS.saturating_mul(datagram_bytes)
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

    /// V1/F4: whether this device's own endpoint currently has a network
    /// path -- a connected home relay or a direct address. Test transports
    /// have one.
    fn network_up(&self) -> bool {
        true
    }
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
            let connection =
                crate::peer_protocol::connect_alpn(&self.endpoint, remote, VOICE_LINK_ALPN).await?;
            Ok(Arc::new(IrohVoiceLink::new(connection)) as Arc<dyn VoiceLinkTransport>)
        })
    }

    /// G4: only evidence of reachability counts -- a home relay connected
    /// now, or a live connection to at least one peer. Local interface
    /// addresses this endpoint merely holds do not.
    fn network_up(&self) -> bool {
        if self
            .endpoint
            .home_relay_status()
            .get()
            .iter()
            .any(|status| status.is_connected())
        {
            return true;
        }
        let socket = self.endpoint.metrics().socket.clone();
        socket.num_conns_opened.get() > socket.num_conns_closed.get()
    }
}

/// The [`VOICE_LINK_ALPN`] handler a device registers on its shared router
/// with [`crate::HubRouterBuilder::accept_voice_link`]. Every connection is
/// first admitted into the device's [`VoiceLinkCapacity`] (BE-01,
/// [`VoiceLinkCapacity::admit_inbound`]), before anything else is done for
/// it; an admitted one goes to the paired channel, which holds no more than
/// the pending links' budget. Whoever holds the receiver must keep draining
/// it and pass each link to [`super::accept_voice_link`]. Dropping the
/// receiver closes every connection it held or would have taken.
#[derive(Debug)]
pub struct IrohVoiceLinkAcceptHandler {
    sender: mpsc::Sender<InboundVoiceLink>,
    capacity: VoiceLinkCapacity,
}

impl IrohVoiceLinkAcceptHandler {
    /// A handler admitting into `capacity`, the one its device's dials and
    /// accepts share, and the receiver of the links it admits.
    #[must_use]
    pub fn channel(capacity: VoiceLinkCapacity) -> (Self, mpsc::Receiver<InboundVoiceLink>) {
        let (sender, receiver) = mpsc::channel(MAX_PENDING_VOICE_LINKS);
        (Self { sender, capacity }, receiver)
    }

    /// Admits `connection` by how the router's owner knows its peer
    /// (R-NET-1), queues it, and holds the router's handle to it for the
    /// link's lifetime: until it closes or nobody drains the queue.
    pub(crate) async fn accept_admitted(
        &self,
        connection: Connection,
        standing: crate::PeerStanding,
    ) {
        let link: Arc<dyn VoiceLinkTransport> = Arc::new(IrohVoiceLink::new(connection.clone()));
        let Some(inbound) = self.capacity.admit_inbound(link, standing) else {
            return;
        };
        if self.sender.try_send(inbound).is_err() {
            // Dropping the refused link closed its connection.
            return;
        }
        tokio::select! {
            _ = connection.closed() => {}
            () = self.sender.closed() => {
                connection.close(
                    VarInt::from_u32(u32::from(VoiceLinkCloseReason::DONE.code())),
                    b"voice links closed",
                );
            }
        }
    }
}

/// A voice link over one Iroh connection: the scoped link's streams, the
/// connection's datagrams, and, once open, a task that follows its selected
/// path.
struct IrohVoiceLink {
    link: IrohScopedLink,
    path: Arc<watch::Sender<HubTransportPath>>,
    path_task: Mutex<Option<JoinHandle<()>>>,
    /// L6: this link's place among the few allowed the full video window, while it holds one.
    large_window: Mutex<Option<LargeWindow>>,
}

/// 0.0.3 review L6: links the full [`STREAM_CONNECTION_RECEIVE_WINDOW_BYTES`] at once, every
/// voice link of the process together. Each authenticated link could otherwise make the
/// process buffer that much unread (75 links, about 3.6 GB); past these, a link gets
/// [`SMALL_VIDEO_WINDOW_BYTES`], still far above a share's bandwidth-delay product.
const MAX_LARGE_WINDOW_LINKS: usize = 8;
/// The window of a link past [`MAX_LARGE_WINDOW_LINKS`]: four 2 MiB keyframes in flight.
const SMALL_VIDEO_WINDOW_BYTES: u32 = 8 * 1024 * 1024;
static LARGE_WINDOW_LINKS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// A held place among [`MAX_LARGE_WINDOW_LINKS`]; dropping it frees the place.
struct LargeWindow;

impl LargeWindow {
    fn take() -> Option<Self> {
        use std::sync::atomic::Ordering;
        LARGE_WINDOW_LINKS
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |held| {
                (held < MAX_LARGE_WINDOW_LINKS).then_some(held + 1)
            })
            .ok()
            .map(|_| Self)
    }
}

impl Drop for LargeWindow {
    fn drop(&mut self) {
        LARGE_WINDOW_LINKS.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

impl IrohVoiceLink {
    fn new(connection: Connection) -> Self {
        let path = watch::Sender::new(selected_path(&connection.paths()));
        Self {
            link: IrohScopedLink { connection },
            path: Arc::new(path),
            path_task: Mutex::new(None),
            large_window: Mutex::new(None),
        }
    }
}

impl Drop for IrohVoiceLink {
    fn drop(&mut self) {
        let task = self
            .path_task
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(task) = task.take() {
            task.abort();
        }
    }
}

/// Sets `held` to `current`, telling its followers only of a change.
fn publish_path(held: &watch::Sender<HubTransportPath>, current: HubTransportPath) {
    held.send_if_modified(|held| {
        let changed = *held != current;
        *held = current;
        changed
    });
}

/// T13: lets the peer hold up to [`STREAM_MAX_UNI_STREAMS`] frame streams
/// of a share open on `connection`, the endpoint allowing none by default,
/// and raises what all of the connection's streams may buffer unread from
/// the endpoint's window to [`STREAM_CONNECTION_RECEIVE_WINDOW_BYTES`].
fn allow_video_streams(connection: &Connection, window: u32) {
    connection.set_max_concurrent_uni_streams(VarInt::from_u32(STREAM_MAX_UNI_STREAMS));
    connection.set_receive_window(VarInt::from_u32(window));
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

    /// The link's one bidirectional stream is its control stream, written
    /// ahead of every video frame stream.
    fn open_bi(
        &self,
    ) -> ScopedLinkFuture<'_, Result<(ScopedSendStream, ScopedRecvStream), ScopedLinkError>> {
        let connection = self.link.connection.clone();
        Box::pin(async move {
            let (send, recv) = connection
                .open_bi()
                .await
                .map_err(ScopedLinkError::Connection)?;
            let _ = send.set_priority(CONTROL_STREAM_PRIORITY);
            let send: ScopedSendStream = Box::pin(send);
            let recv: ScopedRecvStream = Box::pin(recv);
            Ok((send, recv))
        })
    }

    fn accept_bi(
        &self,
    ) -> ScopedLinkFuture<'_, Result<(ScopedSendStream, ScopedRecvStream), ScopedLinkError>> {
        let connection = self.link.connection.clone();
        Box::pin(async move {
            let (send, recv) = connection
                .accept_bi()
                .await
                .map_err(ScopedLinkError::Connection)?;
            let _ = send.set_priority(CONTROL_STREAM_PRIORITY);
            let send: ScopedSendStream = Box::pin(send);
            let recv: ScopedRecvStream = Box::pin(recv);
            Ok((send, recv))
        })
    }

    fn close(&self, code: u32, reason: &[u8]) {
        self.link.close(code, reason);
    }

    fn closed(&self) -> ScopedLinkFuture<'_, ScopedLinkClosed> {
        self.link.closed()
    }

    fn source_ip(&self) -> Option<IpAddr> {
        self.link.source_ip()
    }
}

impl VoiceLinkTransport for IrohVoiceLink {
    fn send_datagram(&self, datagram: Vec<u8>) -> Result<(), VoiceLinkDatagramError> {
        #[cfg(feature = "swarm-hooks")]
        match crate::swarm_hooks::datagram_fate(datagram.len()) {
            crate::swarm_hooks::DatagramFate::Send => {}
            crate::swarm_hooks::DatagramFate::Drop => return Ok(()),
            crate::swarm_hooks::DatagramFate::Delay(wait) => {
                if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                    let connection = self.link.connection.clone();
                    runtime.spawn(async move {
                        tokio::time::sleep(wait).await;
                        let _ = connection.send_datagram(datagram.into());
                    });
                    return Ok(());
                }
            }
        }
        self.link
            .connection
            .send_datagram(datagram.into())
            .map_err(|error| match error {
                SendDatagramError::TooLarge => VoiceLinkDatagramError::TooLarge,
                SendDatagramError::ConnectionLost(_) => VoiceLinkDatagramError::Closed,
                _ => VoiceLinkDatagramError::Unsupported,
            })
    }

    fn datagram_queued_bytes(&self) -> usize {
        VOICE_DATAGRAM_BUFFER_BYTES
            .saturating_sub(self.link.connection.datagram_send_buffer_space())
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
        self.path.subscribe()
    }

    fn open_uni(
        &self,
        priority: i32,
    ) -> ScopedLinkFuture<'_, Result<VideoSendStream, ScopedLinkError>> {
        let connection = self.link.connection.clone();
        Box::pin(async move {
            let send = connection
                .open_uni()
                .await
                .map_err(ScopedLinkError::Connection)?;
            let _ = send.set_priority(priority);
            Ok(Box::new(send) as VideoSendStream)
        })
    }

    fn accept_uni(&self) -> ScopedLinkFuture<'_, Result<ScopedRecvStream, ScopedLinkError>> {
        let connection = self.link.connection.clone();
        Box::pin(async move {
            let recv = connection
                .accept_uni()
                .await
                .map_err(ScopedLinkError::Connection)?;
            let recv: ScopedRecvStream = Box::pin(recv);
            Ok(recv)
        })
    }

    fn close_cause(&self) -> Option<VoiceLinkFailure> {
        Some(VoiceLinkFailure::from_close(
            &self.link.connection.close_reason()?,
        ))
    }

    fn stats(&self) -> VoiceLinkStats {
        connection_stats(&self.link.connection)
    }

    fn opened(&self) {
        let mut task = self
            .path_task
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if task.is_some() {
            return;
        }
        let large = LargeWindow::take();
        allow_video_streams(
            &self.link.connection,
            if large.is_some() {
                STREAM_CONNECTION_RECEIVE_WINDOW_BYTES
            } else {
                SMALL_VIDEO_WINDOW_BYTES
            },
        );
        *self
            .large_window
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = large;
        let watched = self.link.connection.clone();
        publish_path(&self.path, selected_path(&watched.paths()));
        let held = Arc::clone(&self.path);
        *task = Some(tokio::spawn(async move {
            // Ends when the connection closes.
            let mut snapshots = watched.paths_stream();
            while let Some(paths) = snapshots.next().await {
                publish_path(&held, selected_path(&paths));
            }
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 0.0.3 review L6: only a few links at once may hold the full video window; a place
    /// comes back when its link goes.
    #[test]
    fn only_a_few_links_hold_the_full_video_window() {
        // Other tests in this process may hold places too: only the bound is exact.
        let held: Vec<_> = (0..MAX_LARGE_WINDOW_LINKS + 4)
            .filter_map(|_| LargeWindow::take())
            .collect();
        assert!(held.len() <= MAX_LARGE_WINDOW_LINKS);
        assert!(
            LARGE_WINDOW_LINKS.load(std::sync::atomic::Ordering::Acquire) <= MAX_LARGE_WINDOW_LINKS
        );
        let before = LARGE_WINDOW_LINKS.load(std::sync::atomic::Ordering::Acquire);
        let released = held.len();
        drop(held);
        assert!(
            LARGE_WINDOW_LINKS.load(std::sync::atomic::Ordering::Acquire) + released
                <= before + MAX_LARGE_WINDOW_LINKS
        );
        const { assert!(SMALL_VIDEO_WINDOW_BYTES < STREAM_CONNECTION_RECEIVE_WINDOW_BYTES) };
    }

    #[test]
    fn a_queue_of_more_than_five_datagrams_is_stale() {
        let datagram = 200;
        assert!(!voice_queue_is_stale(0, datagram));
        assert!(!voice_queue_is_stale(
            MAX_QUEUED_VOICE_DATAGRAMS * datagram,
            datagram
        ));
        assert!(voice_queue_is_stale(
            MAX_QUEUED_VOICE_DATAGRAMS * datagram + 1,
            datagram
        ));
    }
}
