//! Transport seam for the scoped room protocol (plan R4).
//!
//! [`ScopedLink`] and its dialer/listener counterparts let session code be
//! written once and run either over an in-memory network with a paused
//! tokio clock in non-critical tests ([`MemoryNetwork`]), or over real Iroh
//! in production ([`IrohScopedDialer`] / [`IrohScopedListener`]).
//! [`IrohScopedDialer`] dials through no `HubProtocol`/`HubRouterBuilder`
//! seam at all (see that type's own doc); on the accept side,
//! [`IrohScopedListener`] still spawns its own dedicated `Router` for
//! standalone use (tests, or a process with no other Hub protocol to
//! share an endpoint with), while [`IrohScopedAcceptHandler::channel`] is
//! the lower-level constructor a caller that owns the shared production
//! router registers directly through
//! [`crate::HubRouterBuilder::accept_raw`], so the scoped protocol never
//! competes with another `Router` for the same endpoint's accept loop.
//!
//! Both implementations hand out the same authenticated remote identity
//! type used throughout this crate, [`AuthenticatedTransportPeer`], and the
//! same boxed stream types, so a caller holding an `Arc<dyn ScopedLink>`
//! cannot tell which transport it is driving.

use std::{
    collections::{HashMap, HashSet},
    future::Future,
    net::IpAddr,
    pin::Pin,
    sync::{
        Arc, Mutex as StdMutex,
        atomic::{AtomicU64, Ordering},
    },
    task::{Context, Poll, Waker, ready},
    time::Duration,
};

use hub_core::{
    frame::{FRAME_HEADER_LEN, FrameHeader},
    ids::IrohEndpointId as CoreEndpointId,
    room_scoped_session::RoomScopedCloseCode,
};
use iroh::{
    TransportAddr,
    endpoint::{ConnectError, Connection, ConnectionError, VarInt},
    protocol::{AcceptError, ProtocolHandler, Router},
};
use tokio::{
    io::{AsyncRead, AsyncWrite, AsyncWriteExt, ReadBuf},
    sync::{Mutex as TokioMutex, mpsc, watch},
};

use crate::{AuthenticatedTransportPeer, HubTransportPath, IrohEndpoint, IrohEndpointAddr};

mod stream_control;
pub use stream_control::{
    ScopedControlledRecv, ScopedControlledRecvStream, ScopedControlledSend,
    ScopedControlledSendStream, ScopedStreamReset, scoped_stream_reset_code,
};

/// A boxed, `Send` future returned by the object-safe transport-seam traits.
///
/// Native `async fn` in traits is not object-safe, and [`ScopedLink`] must
/// support `Arc<dyn ScopedLink>` so the same session code can hold either
/// transport. Every trait method here therefore returns this boxed future
/// instead.
pub type ScopedLinkFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A scoped link's outbound half, boxed so both transports share one type.
pub type ScopedSendStream = Pin<Box<dyn AsyncWrite + Send + Unpin>>;
/// A scoped link's inbound half, boxed so both transports share one type.
pub type ScopedRecvStream = Pin<Box<dyn AsyncRead + Send + Unpin>>;

/// Terminal state of a [`ScopedLink`] once it has closed, for any reason.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedLinkClosed {
    pub code: u32,
    pub reason: Vec<u8>,
}

/// Plan slice S44b (ADR 0055 owner decision 81): the transport path a
/// [`ScopedLink`] runs on and its round-trip time, as the link reports them
/// at the moment it is asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedLinkTransport {
    pub path: HubTransportPath,
    /// The path's current round-trip time estimate in whole milliseconds;
    /// `None` while the link has none.
    pub rtt_ms: Option<u32>,
}

/// Failure modes shared by every [`ScopedLink`], [`ScopedDialer`] and
/// [`ScopedListener`] implementation.
#[derive(Debug, thiserror::Error)]
pub enum ScopedLinkError {
    /// The dialer and the requested remote are on opposite sides of an
    /// active [`MemoryNetwork::partition`].
    #[error("scoped link is partitioned from its remote")]
    Partitioned,
    /// The link is closed; further stream operations are not possible.
    #[error("scoped link closed with code {code}")]
    Closed { code: u32 },
    /// Only the next stream was refused by bounded resource admission; the link remains usable.
    #[error("scoped link stream was refused by resource admission")]
    StreamRefused,
    /// A generic stream on this link failed at the byte-transport layer.
    #[error("scoped link stream io failed: {0}")]
    Io(#[from] std::io::Error),
    /// The TLS exporter could not derive secret material for this link.
    #[error("scoped link TLS exporter secret is unavailable")]
    ExporterUnavailable,
    /// No listener is registered for the dialed endpoint and ALPN.
    #[error("no scoped listener is reachable for the requested endpoint and ALPN")]
    Unreachable,
    /// The listener has stopped accepting new links.
    #[error("scoped listener is no longer accepting links")]
    ListenerClosed,
    /// Establishing the underlying Iroh connection failed.
    #[error("iroh connect failed: {0}")]
    Connect(#[from] ConnectError),
    /// The remote refused the dialed ALPN in the handshake (D7). A confirmed
    /// refusal blocks dials for a while, and a retry then answers this again
    /// without dialing (see `PeerLacksProtocol::retry_after`).
    #[error(transparent)]
    PeerLacksProtocol(#[from] crate::PeerLacksProtocol),
    /// The underlying Iroh connection failed after it was established.
    #[error("iroh connection failed: {0}")]
    Connection(#[from] ConnectionError),
}

impl From<crate::AlpnConnectError> for ScopedLinkError {
    fn from(error: crate::AlpnConnectError) -> Self {
        match error {
            crate::AlpnConnectError::PeerLacksProtocol(refusal) => Self::PeerLacksProtocol(refusal),
            crate::AlpnConnectError::Connect(error) => Self::Connect(error),
            // Scoped links never use the blob pool, which is the only source
            // of this error.
            crate::AlpnConnectError::PoolFull => Self::Unreachable,
        }
    }
}

/// One established scoped-protocol transport connection.
///
/// Implementations wrap either a real Iroh [`Connection`] or an in-memory
/// double. Every method mirrors the corresponding `HubConnection` behaviour
/// (see `crate::resources`) closely enough that session code does not need
/// to know which one it holds.
pub trait ScopedLink: Send + Sync {
    /// Authenticated identity of the peer at the other end of this link.
    fn remote(&self) -> AuthenticatedTransportPeer;

    /// Derives secret material bound to this link, its `label` and its
    /// `context`. Both ends of one link produce identical bytes for the
    /// same `label`/`context`; different links never do.
    fn export_secret(&self, label: &[u8], context: &[u8]) -> Result<[u8; 32], ScopedLinkError>;

    /// Opens a new bidirectional stream.
    fn open_bi(
        &self,
    ) -> ScopedLinkFuture<'_, Result<(ScopedSendStream, ScopedRecvStream), ScopedLinkError>>;

    /// Accepts the next bidirectional stream opened by the peer.
    fn accept_bi(
        &self,
    ) -> ScopedLinkFuture<'_, Result<(ScopedSendStream, ScopedRecvStream), ScopedLinkError>>;

    /// Opens a stream with optional per-direction reset support. The default
    /// preserves transport adapters that only implement byte streams.
    fn open_bi_controlled(
        &self,
    ) -> ScopedLinkFuture<
        '_,
        Result<(ScopedControlledSendStream, ScopedControlledRecvStream), ScopedLinkError>,
    > {
        Box::pin(async move { self.open_bi().await.map(stream_control::without_controls) })
    }

    /// Accepts a stream with optional per-direction reset support.
    fn accept_bi_controlled(
        &self,
    ) -> ScopedLinkFuture<
        '_,
        Result<(ScopedControlledSendStream, ScopedControlledRecvStream), ScopedLinkError>,
    > {
        Box::pin(async move { self.accept_bi().await.map(stream_control::without_controls) })
    }

    /// Closes the link with an application error code and reason.
    fn close(&self, code: u32, reason: &[u8]);

    /// Resolves once the link has closed, for any reason.
    fn closed(&self) -> ScopedLinkFuture<'_, ScopedLinkClosed>;

    /// Plan slice S44b: the path this link runs on and its round-trip time,
    /// read now. `None`, the default, for a link that cannot tell.
    fn transport(&self) -> Option<ScopedLinkTransport> {
        None
    }

    /// The peer's IP address, a load-shedding key only (never authority):
    /// `None`, the default, for a link through a relay or one that cannot tell.
    fn source_ip(&self) -> Option<IpAddr> {
        None
    }
}

/// Establishes outbound [`ScopedLink`]s.
pub trait ScopedDialer: Send + Sync {
    /// Dials `remote` over `alpn`, returning the established link.
    fn dial<'a>(
        &'a self,
        remote: IrohEndpointAddr,
        alpn: &'a [u8],
    ) -> ScopedLinkFuture<'a, Result<Arc<dyn ScopedLink>, ScopedLinkError>>;

    /// M-06: whether `remote`, as a stranger's link names it, may be dialed with nobody
    /// asking ([`crate::may_dial_unasked`]): every direct address public and every relay one
    /// of the build's own. A dialer bound to an endpoint widens that to the relays its user
    /// chose.
    fn may_dial_unasked(&self, remote: &IrohEndpointAddr) -> bool {
        let bundled = crate::relays::default_relay_map();
        crate::may_dial_unasked(remote, |relay| bundled.contains(relay))
    }
}

/// Accepts inbound [`ScopedLink`]s.
pub trait ScopedListener: Send + Sync {
    /// Accepts the next inbound link.
    fn accept(&self) -> ScopedLinkFuture<'_, Result<Arc<dyn ScopedLink>, ScopedLinkError>>;
}

// ---------------------------------------------------------------------
// Iroh implementation.
// ---------------------------------------------------------------------

/// Dials [`ScopedLink`]s over a real Iroh [`IrohEndpoint`].
///
/// This does not go through [`crate::resources::HubDialer`]: that type is
/// keyed by [`crate::HubProtocol`], which has no scoped-protocol variant
/// yet, and applies resource bounds this early slice does not need.
#[derive(Clone)]
pub struct IrohScopedDialer {
    endpoint: IrohEndpoint,
}

impl IrohScopedDialer {
    #[must_use]
    pub fn new(endpoint: IrohEndpoint) -> Self {
        Self { endpoint }
    }
}

impl ScopedDialer for IrohScopedDialer {
    fn dial<'a>(
        &'a self,
        remote: IrohEndpointAddr,
        alpn: &'a [u8],
    ) -> ScopedLinkFuture<'a, Result<Arc<dyn ScopedLink>, ScopedLinkError>> {
        Box::pin(async move {
            let connection =
                crate::peer_protocol::connect_alpn(&self.endpoint, remote, alpn).await?;
            Ok(Arc::new(IrohScopedLink { connection }) as Arc<dyn ScopedLink>)
        })
    }

    fn may_dial_unasked(&self, remote: &IrohEndpointAddr) -> bool {
        let local = self.endpoint.id();
        crate::may_dial_unasked(remote, |relay| crate::relays::is_chosen_relay(local, relay))
    }
}

/// Accepts [`ScopedLink`]s over a real Iroh endpoint on one ALPN.
///
/// Internally this spawns its own single-protocol [`Router`], separate from
/// the production router built by [`crate::HubRouterBuilder`]. A caller that
/// instead owns the shared production router (`hub-app`'s
/// `AccountProtocolServer`, via [`crate::HubRouterBuilder::accept_raw`])
/// builds [`IrohScopedAcceptHandler::channel`] directly instead of going
/// through this type, registering the same handler on that shared router so
/// only one task ever drives the endpoint's accept loop.
pub struct IrohScopedListener {
    receiver: TokioMutex<mpsc::Receiver<Arc<dyn ScopedLink>>>,
    _router: Router,
}

impl IrohScopedListener {
    /// Binds a listener for `alpn` on `endpoint`, consuming it the same way
    /// [`Router::builder`] does.
    #[must_use]
    pub fn bind(endpoint: IrohEndpoint, alpn: &[u8]) -> Self {
        let (handler, receiver) = IrohScopedAcceptHandler::channel();
        let router = Router::builder(endpoint).accept(alpn, handler).spawn();
        Self {
            receiver: TokioMutex::new(receiver),
            _router: router,
        }
    }
}

impl ScopedListener for IrohScopedListener {
    fn accept(&self) -> ScopedLinkFuture<'_, Result<Arc<dyn ScopedLink>, ScopedLinkError>> {
        Box::pin(async move {
            let mut receiver = self.receiver.lock().await;
            receiver.recv().await.ok_or(ScopedLinkError::ListenerClosed)
        })
    }
}

/// An Iroh [`ProtocolHandler`] that hands every accepted connection to its
/// paired channel as a [`ScopedLink`]. [`Self::channel`] is the seam a
/// caller with its own `Router`/endpoint accept loop (production's shared
/// [`crate::HubRouterBuilder`]) registers directly, so the scoped protocol
/// never needs a second, competing accept loop on the same endpoint;
/// [`IrohScopedListener::bind`] uses the exact same constructor for its own,
/// dedicated `Router`.
#[derive(Debug)]
pub struct IrohScopedAcceptHandler {
    sender: mpsc::Sender<Arc<dyn ScopedLink>>,
}

const MAX_QUEUED_SCOPED_LINKS: usize = 64;

impl IrohScopedAcceptHandler {
    /// Builds a fresh handler together with the channel receiver its
    /// accepted links are delivered on. The bounded backlog lets a consumer
    /// start after its router. Overflow and a dropped consumer explicitly
    /// close transports, including links the consumer has not read yet.
    #[must_use]
    pub fn channel() -> (Self, mpsc::Receiver<Arc<dyn ScopedLink>>) {
        let (sender, receiver) = mpsc::channel(MAX_QUEUED_SCOPED_LINKS);
        (Self { sender }, receiver)
    }

    fn queue_link(&self, link: Arc<dyn ScopedLink>) -> bool {
        match self.sender.try_send(link) {
            Ok(()) => true,
            Err(error) => {
                error.into_inner().close(
                    u32::from(RoomScopedCloseCode::BUSY.code()),
                    b"scoped listener unavailable",
                );
                false
            }
        }
    }
}

impl ProtocolHandler for IrohScopedAcceptHandler {
    async fn accept(&self, connection: Connection) -> Result<(), AcceptError> {
        let link: Arc<dyn ScopedLink> = Arc::new(IrohScopedLink {
            connection: connection.clone(),
        });
        if !self.queue_link(link) {
            return Ok(());
        }
        // Keep this router task alive for the connection's whole lifetime.
        // Once `accept()` returns, Iroh drops its clone of the connection,
        // which would otherwise close it out from under the link we just
        // handed to the listener's caller.
        tokio::select! {
            _ = connection.closed() => {},
            () = self.sender.closed() => {
                connection.close(
                    VarInt::from_u32(u32::from(RoomScopedCloseCode::BUSY.code())),
                    b"scoped listener closed",
                );
            }
        }
        Ok(())
    }
}

/// A scoped link over one Iroh connection, and the stream half of an Iroh
/// voice link (`crate::voice_link`), which adds datagrams and its path.
pub(crate) struct IrohScopedLink {
    pub(crate) connection: Connection,
}

impl ScopedLink for IrohScopedLink {
    fn remote(&self) -> AuthenticatedTransportPeer {
        AuthenticatedTransportPeer::from_endpoint_id(CoreEndpointId::from_bytes(
            *self.connection.remote_id().as_bytes(),
        ))
    }

    fn export_secret(&self, label: &[u8], context: &[u8]) -> Result<[u8; 32], ScopedLinkError> {
        let mut secret = [0_u8; 32];
        self.connection
            .export_keying_material(&mut secret, label, context)
            .map_err(|_| ScopedLinkError::ExporterUnavailable)?;
        Ok(secret)
    }

    fn open_bi(
        &self,
    ) -> ScopedLinkFuture<'_, Result<(ScopedSendStream, ScopedRecvStream), ScopedLinkError>> {
        let connection = self.connection.clone();
        Box::pin(async move {
            let (send, recv) = connection
                .open_bi()
                .await
                .map_err(ScopedLinkError::Connection)?;
            let send: ScopedSendStream = Box::pin(send);
            let recv: ScopedRecvStream = Box::pin(recv);
            Ok((send, recv))
        })
    }

    fn accept_bi(
        &self,
    ) -> ScopedLinkFuture<'_, Result<(ScopedSendStream, ScopedRecvStream), ScopedLinkError>> {
        let connection = self.connection.clone();
        Box::pin(async move {
            let (send, recv) = connection
                .accept_bi()
                .await
                .map_err(ScopedLinkError::Connection)?;
            let send: ScopedSendStream = Box::pin(send);
            let recv: ScopedRecvStream = Box::pin(recv);
            Ok((send, recv))
        })
    }

    fn close(&self, code: u32, reason: &[u8]) {
        self.connection.close(VarInt::from_u32(code), reason);
    }

    fn closed(&self) -> ScopedLinkFuture<'_, ScopedLinkClosed> {
        let connection = self.connection.clone();
        Box::pin(async move { scoped_link_closed_from_connection_error(connection.closed().await) })
    }

    /// Direct when the connection's selected path is an IP path, relayed
    /// when it runs through a relay, unknown while no path is selected; the
    /// RTT is the selected path's current estimate.
    fn transport(&self) -> Option<ScopedLinkTransport> {
        let paths = self.connection.paths();
        let selected = paths.iter().find(|path| path.is_selected());
        let path = match &selected {
            Some(path) if path.is_ip() => HubTransportPath::Direct,
            Some(path) if path.is_relay() => HubTransportPath::Relay,
            _ => HubTransportPath::Unknown,
        };
        let rtt_ms = selected
            .and_then(|path| self.connection.rtt(path.id()))
            .map(|rtt| u32::try_from(rtt.as_millis()).unwrap_or(u32::MAX));
        Some(ScopedLinkTransport { path, rtt_ms })
    }

    /// The remote IP of the selected path, else of any direct path the
    /// connection holds; `None` while it runs through a relay alone.
    fn source_ip(&self) -> Option<IpAddr> {
        let paths = self.connection.paths();
        let ip = |address: &TransportAddr| match address {
            TransportAddr::Ip(address) => Some(address.ip()),
            _ => None,
        };
        paths
            .iter()
            .find(|path| path.is_selected())
            .and_then(|path| ip(path.remote_addr()))
            .or_else(|| paths.iter().find_map(|path| ip(path.remote_addr())))
    }
}

fn scoped_link_closed_from_connection_error(error: ConnectionError) -> ScopedLinkClosed {
    match error {
        ConnectionError::ApplicationClosed(close) => ScopedLinkClosed {
            code: u32::try_from(close.error_code.into_inner()).unwrap_or(u32::MAX),
            reason: close.reason.to_vec(),
        },
        other => ScopedLinkClosed {
            code: 0,
            reason: other.to_string().into_bytes(),
        },
    }
}

// ---------------------------------------------------------------------
// In-memory implementation.
// ---------------------------------------------------------------------

const MEMORY_EXPORTER_DOMAIN: &[u8] = b"hub-net/scoped-link/memory-network/v1";
/// Per-direction duplex buffer size used when a [`MemoryNetwork`] was built
/// with [`MemoryNetwork::new`] rather than [`MemoryNetwork::with_stream_window`]
/// (ADR 0055 plan slice S26): large enough that no write any test has ever
/// made against this seam could fill it, so the default stays exactly what
/// every test written before this slice already depends on -- a write of
/// any realistic size completes without blocking.
const MEMORY_STREAM_UNBOUNDED_WINDOW_BYTES: usize = usize::MAX;
const MEMORY_PARTITION_CLOSE_CODE: u32 = 1;
const MEMORY_PARTITION_CLOSE_REASON: &[u8] = b"partitioned";
const MEMORY_RESTART_CLOSE_CODE: u32 = 2;
const MEMORY_RESTART_CLOSE_REASON: &[u8] = b"restarted";
/// How many reads a second a throttled reader
/// ([`MemoryNetwork::throttle_reads`]) spreads its rate over.
const MEMORY_THROTTLE_READS_PER_SECOND: u64 = 20;

/// In-memory transport double for the scoped-protocol seam (plan R4).
///
/// Endpoints are identified by the same [`hub_core::ids::IrohEndpointId`]
/// used over real Iroh. Every dialed link gets a per-link exporter secret
/// derived deterministically from a monotonic sequence rather than a random
/// source, so tests stay reproducible; different links always derive
/// different secrets. [`Self::partition`] fails future dials between a pair
/// and force-closes links already open between them; [`Self::heal`] only
/// re-enables new dials, it does not resurrect links a partition closed.
///
/// [`Self::new`] models no flow control at all: a write of any size
/// completes without blocking. That gap is exactly why ADR 0055 plan slice
/// S26's bidirectional sync-loop deadlock (both peers writing without ever
/// reading, until real QUIC's own bounded per-stream receive window backs
/// both writes up) went unseen by every in-memory test and was only found
/// against a real socket, intermittently. [`Self::with_stream_window`] opts
/// a whole network into a bounded per-stream byte budget instead, modeled
/// closely enough on real QUIC flow control to reproduce that same deadlock
/// deterministically; see that constructor's own doc.
///
/// Two more test-only knobs (ADR 0055 plan slice M11g, the B1 measurement)
/// apply to every link the network's dialers dial: [`Self::with_link_delay`]
/// holds every byte written on a stream back by a fixed one-way delay, and
/// [`Self::with_write_tap`] shows a caller every write, by writer and
/// stream.
///
/// The G2 scale and durability harness (plan gate G2) adds more test-only
/// knobs, none of which changes anything while unset:
/// [`Self::with_link_jitter`] and [`Self::with_link_loss`] impair every
/// stream direction, drawing from a deterministic sequence per direction
/// ([`Self::with_draw_seed`]); [`Self::throttle_reads`] makes one endpoint a
/// slow reader; [`Self::partition_between`] and [`Self::heal_between`] split
/// and rejoin two sets of endpoints; [`Self::restart_links`] drops every
/// link of one endpoint the way a process that dies does; and
/// [`Self::link_counts`] reports the links dialed and still open.
#[derive(Clone, Default)]
pub struct MemoryNetwork {
    state: Arc<StdMutex<MemoryNetworkState>>,
    /// `None` (the [`Self::new`] default) means
    /// [`MEMORY_STREAM_UNBOUNDED_WINDOW_BYTES`]; `Some` (set only by
    /// [`Self::with_stream_window`]) is the exact per-direction byte budget
    /// every stream this network's links open will enforce. ADR 0055 plan
    /// slice S26.
    window_bytes: Option<usize>,
    /// The one-way delay every stream write takes to reach its reader, set
    /// by [`Self::with_link_delay`]; `None` delivers at once.
    link_delay: Option<Duration>,
    /// What every stream write is shown to, set by [`Self::with_write_tap`].
    write_tap: Option<MemoryWriteTap>,
    /// Plan gate G2: the most extra delay one write takes on top of
    /// `link_delay`, set by [`Self::with_link_jitter`].
    link_jitter: Option<Duration>,
    /// Plan gate G2: how frames are lost, set by [`Self::with_link_loss`].
    link_loss: Option<MemoryLinkLoss>,
    /// Plan gate G2: what every stream direction's draws start from, set by
    /// [`Self::with_draw_seed`].
    draw_seed: u64,
}

/// Plan gate G2: how a [`MemoryNetwork`] loses frames
/// ([`MemoryNetwork::with_link_loss`]). Each stream direction follows its
/// frames -- a [`FRAME_HEADER_LEN`]-byte header naming the body's length,
/// then the body -- and draws once per frame whether it is lost, so a loss
/// never splits a frame and the stream stays framed. A stream whose bytes
/// are not frames loses nothing once its first header fails to decode.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MemoryLinkLoss {
    /// The chance, from `0.0` to `1.0`, that one frame is lost.
    pub probability: f64,
    /// What a lost frame does.
    pub effect: MemoryLossEffect,
}

/// What a lost frame does ([`MemoryLinkLoss`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryLossEffect {
    /// The frame never reaches its reader, and the stream stays open. No
    /// real QUIC stream does this -- it retransmits whatever it keeps open
    /// -- so this is stricter than any network the product runs on.
    Drop,
    /// The frame reaches its reader this much later than the line's delay,
    /// and whatever was written after it on its stream waits behind it:
    /// how a QUIC stream retransmits a lost packet, head-of-line blocking
    /// included.
    Retransmit(Duration),
}

/// One write on a [`MemoryNetwork`] stream, as its write tap sees it
/// ([`MemoryNetwork::with_write_tap`]).
#[derive(Clone, Copy, Debug)]
pub struct MemoryStreamWrite<'a> {
    /// The endpoint that wrote.
    pub writer: CoreEndpointId,
    /// The endpoint at the stream's other end, which reads what was written.
    pub reader: CoreEndpointId,
    /// The link the stream belongs to, unique within its network.
    pub link: u64,
    /// The stream's index on its link, in the order the link's streams were
    /// opened: `0` is the first stream either end opened. Both directions
    /// of one stream share it.
    pub stream: u64,
    /// The bytes the write took, in the order they reach the reader.
    pub bytes: &'a [u8],
}

/// A [`MemoryNetwork`] write tap: called on the writing task, inside the
/// write, for every write that took at least one byte, so it must be cheap
/// and must never block.
pub type MemoryWriteTap = Arc<dyn Fn(MemoryStreamWrite<'_>) + Send + Sync>;

#[derive(Default)]
struct MemoryNetworkState {
    listeners: HashMap<(CoreEndpointId, Vec<u8>), mpsc::UnboundedSender<Arc<MemoryScopedLink>>>,
    partitioned: HashSet<(CoreEndpointId, CoreEndpointId)>,
    links: HashMap<(CoreEndpointId, CoreEndpointId), Vec<Arc<MemoryLinkShared>>>,
    /// What links between a pair report as their transport, set by
    /// [`MemoryNetwork::set_transport`].
    transports: HashMap<(CoreEndpointId, CoreEndpointId), ScopedLinkTransport>,
    /// Plan gate G2: the bytes a second each throttled endpoint reads, set
    /// by [`MemoryNetwork::throttle_reads`].
    read_rates: HashMap<CoreEndpointId, u64>,
    sequence: u64,
}

impl MemoryNetwork {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// ADR 0055 plan slice S26: builds a network whose every dialed link
    /// bounds each stream direction to `window_bytes` of unread data, the
    /// way a real QUIC stream's own receive window does (`hub_net`'s own
    /// transport config leaves `noq`'s default in place, about 1.19 MiB --
    /// see `hub-app`'s `real_iroh_tests.rs`, whose `FLOW_CONTROL_MESSAGE_COUNT`
    /// derives that figure). A writer that gets more than `window_bytes`
    /// ahead of its reader waits: a genuine `Poll::Pending` on
    /// `tokio::io::duplex`'s own internal buffer, woken the instant the
    /// reader drains any of it, never a sleep-poll, so it holds exactly
    /// under a paused clock too -- see [`memory_duplex_pair`]'s own doc for
    /// exactly where this is applied.
    ///
    /// [`Self::new`] leaves every stream at
    /// [`MEMORY_STREAM_UNBOUNDED_WINDOW_BYTES`] instead, so no test written
    /// before this slice is affected; a test reaches for this constructor
    /// specifically to make a real flow-control stall reproduce every time,
    /// deterministically, rather than only against a real socket.
    #[must_use]
    pub fn with_stream_window(window_bytes: usize) -> Self {
        Self {
            window_bytes: Some(window_bytes),
            ..Self::default()
        }
    }

    /// ADR 0055 plan slice M11g: holds every byte written on a stream of a
    /// link this network's dialers dial back by `delay` before its reader
    /// can read it, in both directions, the way a real link's one-way
    /// latency does. A write still returns at once: each stream direction
    /// gets a delivery task that hands the reader every write, in order,
    /// once `delay` has passed since it was made, finishing the stream the
    /// same way. The wait is a tokio sleep, so it runs on a paused clock as
    /// well as in real time. What waits on the line is not bounded: with
    /// [`Self::with_stream_window`] too, the window bounds only what has
    /// reached the reader unread.
    #[must_use]
    pub fn with_link_delay(mut self, delay: Duration) -> Self {
        self.link_delay = Some(delay);
        self
    }

    /// ADR 0055 plan slice M11g: shows `tap` every write on a stream of a
    /// link this network's dialers dial -- the writer, the stream and the
    /// bytes -- at the moment it is written, before any
    /// [`Self::with_link_delay`] holds it back. A measurement counts what
    /// each device sends with it.
    #[must_use]
    pub fn with_write_tap(mut self, tap: MemoryWriteTap) -> Self {
        self.write_tap = Some(tap);
        self
    }

    /// Plan gate G2: holds every write on a stream of a link this network's
    /// dialers dial back by a further random delay of up to `jitter`, drawn
    /// per write, on top of [`Self::with_link_delay`]'s. A stream stays in
    /// order: a write drawn a shorter delay than the one before it waits
    /// behind it, as bytes on one QUIC stream do.
    #[must_use]
    pub fn with_link_jitter(mut self, jitter: Duration) -> Self {
        self.link_jitter = Some(jitter);
        self
    }

    /// Plan gate G2: loses frames on every stream of a link this network's
    /// dialers dial, as `loss` says ([`MemoryLinkLoss`]).
    #[must_use]
    pub fn with_link_loss(mut self, loss: MemoryLinkLoss) -> Self {
        self.link_loss = Some(loss);
        self
    }

    /// Plan gate G2: seeds the draws of [`Self::with_link_jitter`] and
    /// [`Self::with_link_loss`] (`0` when never set). Each stream direction
    /// draws its own sequence, derived from `seed`, its link's number, its
    /// stream's index and its writer, so the same seed and the same dials
    /// in the same order draw the same losses.
    #[must_use]
    pub fn with_draw_seed(mut self, seed: u64) -> Self {
        self.draw_seed = seed;
        self
    }

    /// Plan gate G2: makes `endpoint` read every stream of a link dialed
    /// from now on at no more than `bytes_per_second`, a slow receiver. Its
    /// writers then back up: into [`Self::with_stream_window`]'s window, and
    /// with [`Self::with_link_delay`], jitter or loss also on the line,
    /// which then holds at most that window's bytes toward it.
    pub fn throttle_reads(&self, endpoint: CoreEndpointId, bytes_per_second: u64) {
        self.lock_state()
            .read_rates
            .insert(endpoint, bytes_per_second.max(1));
    }

    /// Plan gate G2: [`Self::partition`] of every pair with one endpoint in
    /// `a` and the other in `b`.
    pub fn partition_between(&self, a: &[CoreEndpointId], b: &[CoreEndpointId]) {
        for left in a {
            for right in b {
                self.partition(*left, *right);
            }
        }
    }

    /// Plan gate G2: [`Self::heal`] of every pair with one endpoint in `a`
    /// and the other in `b`.
    pub fn heal_between(&self, a: &[CoreEndpointId], b: &[CoreEndpointId]) {
        for left in a {
            for right in b {
                self.heal(*left, *right);
            }
        }
    }

    /// Plan gate G2: force-closes every open link with `endpoint` at either
    /// end, the way a process that dies takes its connections with it. New
    /// dials are not refused: `endpoint` comes back by listening and
    /// dialing again, and until it listens again a dial to it finds no
    /// listener.
    pub fn restart_links(&self, endpoint: CoreEndpointId) {
        let links: Vec<Arc<MemoryLinkShared>> = {
            let state = self.lock_state();
            state
                .links
                .iter()
                .filter(|((a, b), _)| *a == endpoint || *b == endpoint)
                .flat_map(|(_, links)| links.iter().cloned())
                .collect()
        };
        for shared in links {
            shared.close(
                MEMORY_RESTART_CLOSE_CODE,
                MEMORY_RESTART_CLOSE_REASON.to_vec(),
            );
        }
    }

    /// Plan gate G2: how many links this network's dialers have dialed so
    /// far, and how many of them neither end has closed yet.
    #[must_use]
    pub fn link_counts(&self) -> (u64, usize) {
        let state = self.lock_state();
        let open = state
            .links
            .values()
            .flatten()
            .filter(|shared| shared.closed_snapshot().is_none())
            .count();
        (state.sequence, open)
    }

    /// Registers a listener for `local` accepting `alpn`. Registering again
    /// for the same pair replaces the previous listener, the same way
    /// re-binding an Iroh ALPN handler would.
    #[must_use]
    pub fn listen(&self, local: CoreEndpointId, alpn: &[u8]) -> Arc<MemoryScopedListener> {
        let (sender, receiver) = mpsc::unbounded_channel();
        self.lock_state()
            .listeners
            .insert((local, alpn.to_vec()), sender);
        Arc::new(MemoryScopedListener {
            receiver: TokioMutex::new(receiver),
        })
    }

    /// Returns a dialer that presents as `local` when connecting out.
    #[must_use]
    pub fn dialer(&self, local: CoreEndpointId) -> Arc<MemoryScopedDialer> {
        Arc::new(MemoryScopedDialer {
            local,
            network: self.clone(),
        })
    }

    /// Fails future dials between `a` and `b` and force-closes links
    /// already open between them.
    pub fn partition(&self, a: CoreEndpointId, b: CoreEndpointId) {
        let pair = normalize_pair(a, b);
        let links = {
            let mut state = self.lock_state();
            state.partitioned.insert(pair);
            state.links.get(&pair).cloned().unwrap_or_default()
        };
        for shared in links {
            shared.close(
                MEMORY_PARTITION_CLOSE_CODE,
                MEMORY_PARTITION_CLOSE_REASON.to_vec(),
            );
        }
    }

    /// Allows new dials between `a` and `b` again. Links a partition closed
    /// stay closed.
    pub fn heal(&self, a: CoreEndpointId, b: CoreEndpointId) {
        let pair = normalize_pair(a, b);
        self.lock_state().partitioned.remove(&pair);
    }

    /// Plan slice S44b: makes every link between `a` and `b`, and every later
    /// one, report `transport` from [`ScopedLink::transport`], at both ends.
    /// A link between a pair this was never called for reports `None`.
    pub fn set_transport(
        &self,
        a: CoreEndpointId,
        b: CoreEndpointId,
        transport: ScopedLinkTransport,
    ) {
        let pair = normalize_pair(a, b);
        let links = {
            let mut state = self.lock_state();
            state.transports.insert(pair, transport);
            state.links.get(&pair).cloned().unwrap_or_default()
        };
        for shared in links {
            *shared.lock_transport() = Some(transport);
        }
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, MemoryNetworkState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// This network's configured per-direction stream byte budget (ADR 0055
    /// plan slice S26): [`Self::with_stream_window`]'s value, or
    /// [`MEMORY_STREAM_UNBOUNDED_WINDOW_BYTES`] when this network was built
    /// with [`Self::new`] instead.
    fn stream_buffer_bytes(&self) -> usize {
        self.window_bytes
            .unwrap_or(MEMORY_STREAM_UNBOUNDED_WINDOW_BYTES)
    }

    fn connect(
        &self,
        local: CoreEndpointId,
        remote: CoreEndpointId,
        alpn: &[u8],
    ) -> Result<Arc<dyn ScopedLink>, ScopedLinkError> {
        let pair = normalize_pair(local, remote);
        let (listener, shared) = {
            let mut state = self.lock_state();
            if state.partitioned.contains(&pair) {
                return Err(ScopedLinkError::Partitioned);
            }
            let listener = state
                .listeners
                .get(&(remote, alpn.to_vec()))
                .cloned()
                .ok_or(ScopedLinkError::Unreachable)?;
            state.sequence += 1;
            let shared = Arc::new(MemoryLinkShared::new(
                derive_link_secret(local, remote, state.sequence),
                MemoryLinkEnds {
                    link: state.sequence,
                    dialer: local,
                    acceptor: remote,
                },
                MemoryStreamKnobs {
                    buffer_bytes: self.stream_buffer_bytes(),
                    delay: self.link_delay,
                    tap: self.write_tap.clone(),
                    jitter: self.link_jitter,
                    loss: self.link_loss,
                    draw_seed: self.draw_seed,
                    dialer_read_rate: state.read_rates.get(&local).copied(),
                    acceptor_read_rate: state.read_rates.get(&remote).copied(),
                },
                state.transports.get(&pair).copied(),
            ));
            state.links.entry(pair).or_default().push(shared.clone());
            (listener, shared)
        };
        let dialer_peer = AuthenticatedTransportPeer::from_endpoint_id(local);
        let acceptor_peer = AuthenticatedTransportPeer::from_endpoint_id(remote);
        let dialer_link = Arc::new(MemoryScopedLink {
            shared: shared.clone(),
            remote: acceptor_peer,
            side: MemoryLinkSide::Dialer,
        });
        let acceptor_link = Arc::new(MemoryScopedLink {
            shared,
            remote: dialer_peer,
            side: MemoryLinkSide::Acceptor,
        });
        listener
            .send(acceptor_link)
            .map_err(|_| ScopedLinkError::Unreachable)?;
        Ok(dialer_link as Arc<dyn ScopedLink>)
    }
}

/// Dials [`ScopedLink`]s over a [`MemoryNetwork`]. Constructed with
/// [`MemoryNetwork::dialer`].
pub struct MemoryScopedDialer {
    local: CoreEndpointId,
    network: MemoryNetwork,
}

impl ScopedDialer for MemoryScopedDialer {
    fn dial<'a>(
        &'a self,
        remote: IrohEndpointAddr,
        alpn: &'a [u8],
    ) -> ScopedLinkFuture<'a, Result<Arc<dyn ScopedLink>, ScopedLinkError>> {
        Box::pin(async move {
            let remote_id = CoreEndpointId::from_bytes(*remote.id.as_bytes());
            self.network.connect(self.local, remote_id, alpn)
        })
    }
}

/// Accepts [`ScopedLink`]s over a [`MemoryNetwork`]. Constructed with
/// [`MemoryNetwork::listen`].
pub struct MemoryScopedListener {
    receiver: TokioMutex<mpsc::UnboundedReceiver<Arc<MemoryScopedLink>>>,
}

impl ScopedListener for MemoryScopedListener {
    fn accept(&self) -> ScopedLinkFuture<'_, Result<Arc<dyn ScopedLink>, ScopedLinkError>> {
        Box::pin(async move {
            let mut receiver = self.receiver.lock().await;
            receiver
                .recv()
                .await
                .map(|link| link as Arc<dyn ScopedLink>)
                .ok_or(ScopedLinkError::ListenerClosed)
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MemoryLinkSide {
    Dialer,
    Acceptor,
}

/// Wraps a memory link's local send half so the peer only learns the
/// corresponding stream exists once data actually moves on it, mirroring
/// real Iroh.
///
/// `open_bi` only reserves a local stream id there too
/// (`noq::connection::poll_open` allocates it from the local stream budget
/// with no network I/O); the peer becomes aware of a stream only once a
/// STREAM frame for it actually arrives. That happens either because the
/// opener wrote a non-empty chunk, or because the opener finished (or
/// dropped, which implicitly finishes) the send half:
/// `noq::send_stream::SendStream::finish` still wakes the connection to
/// transmit the finish state even when nothing was ever written, so an
/// empty, immediately-finished stream still reaches the peer. This wrapper
/// reveals the queued stream to the peer's `accept_bi` on whichever of
/// those happens first: the first successful non-empty write, or a
/// shutdown.
struct MemoryVisibilityStream<W> {
    inner: W,
    reveal: Option<PendingReveal>,
}

/// The peer-visible half of a stream, held back until a
/// [`MemoryVisibilityStream`] reveals it.
struct PendingReveal {
    shared: Arc<MemoryLinkShared>,
    side: MemoryLinkSide,
    payload: (ScopedControlledSendStream, ScopedControlledRecvStream),
}

impl<W> MemoryVisibilityStream<W> {
    fn new(
        inner: W,
        shared: Arc<MemoryLinkShared>,
        side: MemoryLinkSide,
        payload: (ScopedControlledSendStream, ScopedControlledRecvStream),
    ) -> Self {
        Self {
            inner,
            reveal: Some(PendingReveal {
                shared,
                side,
                payload,
            }),
        }
    }

    /// Hands the held-back stream to the peer's accept queue, at most
    /// once. A link that has already closed simply drops it: there is no
    /// queue left to reveal it to.
    fn reveal_now(&mut self) {
        let Some(reveal) = self.reveal.take() else {
            return;
        };
        let channel = match reveal.side {
            MemoryLinkSide::Dialer => &reveal.shared.dialer_opened,
            MemoryLinkSide::Acceptor => &reveal.shared.acceptor_opened,
        };
        let _ = channel.try_send(reveal.payload);
    }
}

impl<W> Drop for MemoryVisibilityStream<W> {
    /// Matches `noq::send_stream::SendStream`, which implicitly finishes an
    /// unfinished, unreset stream on drop: a stream that is opened and then
    /// simply dropped still reveals itself to the peer as an empty,
    /// immediately-finished stream, exactly as an explicit `poll_shutdown`
    /// would.
    fn drop(&mut self) {
        self.reveal_now();
    }
}

impl ScopedControlledSend for MemoryVisibilityStream<ScopedControlledSendStream> {
    fn reset(&mut self, code: u32) -> std::io::Result<()> {
        self.reveal_now();
        self.inner.as_mut().get_mut().reset(code)
    }
}

impl<W: AsyncWrite + Unpin> AsyncWrite for MemoryVisibilityStream<W> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let result = Pin::new(&mut self.inner).poll_write(cx, buf);
        if let Poll::Ready(Ok(written)) = &result
            && *written > 0
        {
            self.reveal_now();
        }
        result
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        let result = Pin::new(&mut self.inner).poll_shutdown(cx);
        if result.is_ready() {
            self.reveal_now();
        }
        result
    }
}

/// A stream's send half that shows every write its network's write tap
/// (`MemoryNetwork::with_write_tap`) as it is made.
struct MemoryTappedWrite {
    inner: ScopedSendStream,
    tap: MemoryWriteTap,
    writer: CoreEndpointId,
    reader: CoreEndpointId,
    link: u64,
    stream: u64,
}

impl AsyncWrite for MemoryTappedWrite {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let result = self.inner.as_mut().poll_write(cx, buf);
        if let Poll::Ready(Ok(written)) = &result
            && *written > 0
        {
            (self.tap)(MemoryStreamWrite {
                writer: self.writer,
                reader: self.reader,
                link: self.link,
                stream: self.stream,
                bytes: &buf[..*written],
            });
        }
        result
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        self.inner.as_mut().poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        self.inner.as_mut().poll_shutdown(cx)
    }
}

/// One write, or the finish, waiting on a delayed stream direction until
/// `due`; see `MemoryNetwork::with_link_delay`.
struct DelayedChunk {
    due: tokio::time::Instant,
    /// `None` finishes the stream.
    bytes: Option<Vec<u8>>,
}

/// A stream's send half that holds every write back by a fixed delay (see
/// `MemoryNetwork::with_link_delay`): a write is queued, stamped with when
/// it is due, and returns at once; [`deliver_delayed`] hands it to the
/// reader's side once it is due. Dropping this half lets the delivery task
/// finish what is queued and then drop the inner half, as dropping an
/// undelayed half would at once. Plan gate G2 adds, per write, what
/// `impairment` draws -- jitter, and loss -- and, toward a throttled reader,
/// `flight`: a write waits while the line already holds its budget.
struct MemoryDelayedWrite {
    delay: Duration,
    chunks: mpsc::UnboundedSender<DelayedChunk>,
    finished: bool,
    impairment: Option<MemoryImpairment>,
    flight: Option<Arc<MemoryFlight>>,
}

impl MemoryDelayedWrite {
    /// Delays `inner` by `delay` plus whatever `impairment` draws, bounded
    /// by `flight`, spawning its delivery task on the current tokio runtime.
    fn spawn(
        inner: tokio::io::WriteHalf<tokio::io::DuplexStream>,
        delay: Duration,
        impairment: Option<MemoryImpairment>,
        flight: Option<Arc<MemoryFlight>>,
    ) -> Self {
        let (chunks, queued) = mpsc::unbounded_channel();
        tokio::spawn(deliver_delayed(inner, queued, flight.clone()));
        Self {
            delay,
            chunks,
            finished: false,
            impairment,
            flight,
        }
    }

    /// Queues `bytes`, due `delay` and `extra` from now; a broken pipe once
    /// the stream is finished or its delivery task has ended on a failed
    /// write.
    fn queue(&self, bytes: Option<Vec<u8>>, extra: Duration) -> std::io::Result<()> {
        if self.finished {
            return Err(broken_pipe());
        }
        let chunk = DelayedChunk {
            due: tokio::time::Instant::now() + self.delay + extra,
            bytes,
        };
        self.chunks.send(chunk).map_err(|_| broken_pipe())
    }
}

fn broken_pipe() -> std::io::Error {
    std::io::Error::from(std::io::ErrorKind::BrokenPipe)
}

impl AsyncWrite for MemoryDelayedWrite {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        if buf.is_empty() {
            return Poll::Ready(Ok(0));
        }
        let this = self.get_mut();
        if this.finished {
            return Poll::Ready(Err(broken_pipe()));
        }
        // Reserved before anything is drawn, so a write that waits here
        // draws nothing until it goes.
        if let Some(flight) = &this.flight {
            ready!(flight.poll_reserve(cx, buf.len()));
        }
        let (bytes, extra) = match &mut this.impairment {
            Some(impairment) => impairment.pass(buf),
            None => (buf.to_vec(), Duration::ZERO),
        };
        let travels = bytes.len();
        let queued = if travels == 0 {
            Ok(())
        } else {
            this.queue(Some(bytes), extra)
        };
        if let Some(flight) = &this.flight {
            let never_travel = if queued.is_ok() {
                buf.len() - travels
            } else {
                buf.len()
            };
            flight.release(never_travel);
        }
        Poll::Ready(queued.map(|()| buf.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        if self.finished {
            return Poll::Ready(Ok(()));
        }
        let queued = self.queue(None, Duration::ZERO);
        self.finished = true;
        Poll::Ready(queued)
    }
}

/// A delayed stream direction's delivery task: writes each queued chunk to
/// `inner` once it is due, in order, finishing `inner` at a queued finish,
/// and frees each chunk's bytes of `flight` once written. Ends once every
/// sender is gone and the queue is drained, or on the first failed write,
/// which fails every later write of its sender; either way `flight` stops
/// holding writes back.
async fn deliver_delayed(
    mut inner: tokio::io::WriteHalf<tokio::io::DuplexStream>,
    mut queued: mpsc::UnboundedReceiver<DelayedChunk>,
    flight: Option<Arc<MemoryFlight>>,
) {
    while let Some(chunk) = queued.recv().await {
        tokio::time::sleep_until(chunk.due).await;
        let delivered = match &chunk.bytes {
            Some(bytes) => inner.write_all(bytes).await,
            None => inner.shutdown().await,
        };
        if delivered.is_err() {
            break;
        }
        if let (Some(flight), Some(bytes)) = (&flight, &chunk.bytes) {
            flight.release(bytes.len());
        }
    }
    if let Some(flight) = &flight {
        flight.close();
    }
}

/// Plan gate G2: the bytes on one delayed stream direction's line toward a
/// throttled reader ([`MemoryNetwork::throttle_reads`]), at most `budget`.
struct MemoryFlight {
    budget: usize,
    state: StdMutex<MemoryFlightState>,
}

#[derive(Default)]
struct MemoryFlightState {
    bytes: usize,
    /// The writer waiting for room, if one is.
    waker: Option<Waker>,
    /// Set once the delivery task has ended: nothing waits any more.
    closed: bool,
}

impl MemoryFlight {
    fn new(budget: usize) -> Self {
        Self {
            budget,
            state: StdMutex::new(MemoryFlightState::default()),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, MemoryFlightState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Reserves `len` bytes of the line, or waits while it holds the budget
    /// already. A write larger than the whole budget goes once the line is
    /// empty.
    fn poll_reserve(&self, cx: &mut Context<'_>, len: usize) -> Poll<()> {
        let mut state = self.lock();
        if !state.closed && state.bytes > 0 && state.bytes.saturating_add(len) > self.budget {
            state.waker = Some(cx.waker().clone());
            return Poll::Pending;
        }
        state.bytes = state.bytes.saturating_add(len);
        Poll::Ready(())
    }

    /// Frees `len` bytes of the line, waking a waiting writer.
    fn release(&self, len: usize) {
        if len == 0 {
            return;
        }
        let waker = {
            let mut state = self.lock();
            state.bytes = state.bytes.saturating_sub(len);
            state.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    /// Stops holding writes back for good, waking a waiting writer.
    fn close(&self) {
        let waker = {
            let mut state = self.lock();
            state.closed = true;
            state.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

/// Plan gate G2: what one stream direction draws for its writes --
/// [`MemoryNetwork::with_link_jitter`]'s jitter and
/// [`MemoryNetwork::with_link_loss`]'s loss.
struct MemoryImpairment {
    draws: MemoryDraws,
    jitter: Option<Duration>,
    loss: Option<MemoryLinkLoss>,
    frames: MemoryFrameLoss,
}

impl MemoryImpairment {
    /// What of `buf` travels, and how much later than the line's delay:
    /// the bytes of a frame lost with [`MemoryLossEffect::Drop`] are left
    /// out, a write carrying bytes of a frame lost with
    /// [`MemoryLossEffect::Retransmit`] takes its penalty, and every write
    /// takes a jitter draw.
    fn pass(&mut self, buf: &[u8]) -> (Vec<u8>, Duration) {
        let mut extra = Duration::ZERO;
        let bytes = match self.loss {
            None => buf.to_vec(),
            Some(loss) => {
                let probability = loss.probability;
                let mut kept = Vec::with_capacity(buf.len());
                let mut lost_any = false;
                let mut rest = buf;
                while !rest.is_empty() {
                    let (take, lost) = self.frames.segment(rest, &mut self.draws, probability);
                    lost_any |= lost;
                    if !(lost && matches!(loss.effect, MemoryLossEffect::Drop)) {
                        kept.extend_from_slice(&rest[..take]);
                    }
                    rest = &rest[take..];
                }
                if lost_any && let MemoryLossEffect::Retransmit(penalty) = loss.effect {
                    extra += penalty;
                }
                kept
            }
        };
        if let Some(jitter) = self.jitter {
            extra += jitter.mul_f64(self.draws.unit());
        }
        (bytes, extra)
    }
}

/// Plan gate G2: where one stream direction's bytes stand in its frames,
/// and whether the current frame is lost ([`MemoryLinkLoss`]).
#[derive(Default)]
struct MemoryFrameLoss {
    /// The current frame's header bytes so far, while it is incomplete.
    header: Vec<u8>,
    /// Body bytes of the current frame still to come; `None` while its
    /// header is.
    body_left: Option<usize>,
    /// Whether the current frame is lost, drawn at its first byte.
    lost: bool,
    /// Set once a header does not decode: the stream carries no frames,
    /// and nothing after it is lost.
    unframed: bool,
}

impl MemoryFrameLoss {
    /// How many of `bytes`, the next ones written, belong to the current
    /// frame, and whether it is lost; draws a new frame's loss from `draws`
    /// with `probability` at its first byte. Always at least one byte.
    fn segment(
        &mut self,
        bytes: &[u8],
        draws: &mut MemoryDraws,
        probability: f64,
    ) -> (usize, bool) {
        if self.unframed {
            return (bytes.len(), false);
        }
        if let Some(left) = self.body_left {
            let take = left.min(bytes.len());
            self.body_left = (left > take).then_some(left - take);
            return (take, self.lost);
        }
        if self.header.is_empty() {
            self.lost = draws.chance(probability);
        }
        let take = (FRAME_HEADER_LEN - self.header.len()).min(bytes.len());
        self.header.extend_from_slice(&bytes[..take]);
        let lost = self.lost;
        if self.header.len() == FRAME_HEADER_LEN {
            match FrameHeader::decode(&self.header) {
                Ok(header) => {
                    let body_len = usize::try_from(header.body_len()).unwrap_or(usize::MAX);
                    self.body_left = (body_len > 0).then_some(body_len);
                }
                Err(_) => self.unframed = true,
            }
            self.header.clear();
        }
        (take, lost)
    }
}

/// Plan gate G2: one stream direction's deterministic draws, a SplitMix64
/// sequence.
struct MemoryDraws(u64);

impl MemoryDraws {
    fn draw(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        mixed ^ (mixed >> 31)
    }

    /// A draw from `0.0` up to, not including, `1.0`.
    fn unit(&mut self) -> f64 {
        (self.draw() >> 11) as f64 / (1_u64 << 53) as f64
    }

    /// Whether an event of chance `probability` happens.
    fn chance(&mut self, probability: f64) -> bool {
        self.unit() < probability
    }
}

/// Plan gate G2: a stream's receive half that reads at no more than
/// `bytes_per_second` ([`MemoryNetwork::throttle_reads`]): each read takes
/// at most a [`MEMORY_THROTTLE_READS_PER_SECOND`]th of a second's bytes,
/// and the next waits as long as those bytes take at the rate.
struct MemoryThrottledRead {
    inner: ScopedRecvStream,
    bytes_per_second: u64,
    /// The wait before the next read, while one runs.
    pause: Option<Pin<Box<tokio::time::Sleep>>>,
    /// What one read lands in before it is handed on.
    scratch: Vec<u8>,
}

impl AsyncRead for MemoryThrottledRead {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let this = self.get_mut();
        if let Some(pause) = &mut this.pause {
            ready!(pause.as_mut().poll(cx));
            this.pause = None;
        }
        let slice = this.bytes_per_second / MEMORY_THROTTLE_READS_PER_SECOND;
        let slice = usize::try_from(slice).unwrap_or(usize::MAX).max(1);
        let want = slice.min(buf.remaining());
        if want == 0 {
            return Poll::Ready(Ok(()));
        }
        this.scratch.resize(want, 0);
        let mut limited = ReadBuf::new(&mut this.scratch[..want]);
        ready!(this.inner.as_mut().poll_read(cx, &mut limited))?;
        let read = limited.filled().len();
        buf.put_slice(limited.filled());
        if read > 0 {
            let read = u128::try_from(read).unwrap_or(u128::MAX);
            let nanos = read.saturating_mul(1_000_000_000) / u128::from(this.bytes_per_second);
            let pause = Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX));
            this.pause = Some(Box::pin(tokio::time::sleep(pause)));
        }
        Poll::Ready(Ok(()))
    }
}

struct MemoryScopedLink {
    shared: Arc<MemoryLinkShared>,
    remote: AuthenticatedTransportPeer,
    side: MemoryLinkSide,
}

impl MemoryScopedLink {
    fn incoming(&self) -> &MemoryStreamChannel {
        match self.side {
            MemoryLinkSide::Dialer => &self.shared.acceptor_opened,
            MemoryLinkSide::Acceptor => &self.shared.dialer_opened,
        }
    }

    /// This end's endpoint and the peer's.
    fn endpoints(&self) -> (CoreEndpointId, CoreEndpointId) {
        let ends = &self.shared.ends;
        match self.side {
            MemoryLinkSide::Dialer => (ends.dialer, ends.acceptor),
            MemoryLinkSide::Acceptor => (ends.acceptor, ends.dialer),
        }
    }
}

impl ScopedLink for MemoryScopedLink {
    fn remote(&self) -> AuthenticatedTransportPeer {
        self.remote
    }

    fn export_secret(&self, label: &[u8], context: &[u8]) -> Result<[u8; 32], ScopedLinkError> {
        Ok(derive_export_secret(
            &self.shared.link_secret,
            label,
            context,
        ))
    }

    fn open_bi(
        &self,
    ) -> ScopedLinkFuture<'_, Result<(ScopedSendStream, ScopedRecvStream), ScopedLinkError>> {
        Box::pin(async move {
            self.open_bi_controlled()
                .await
                .map(stream_control::without_types)
        })
    }

    fn open_bi_controlled(
        &self,
    ) -> ScopedLinkFuture<
        '_,
        Result<(ScopedControlledSendStream, ScopedControlledRecvStream), ScopedLinkError>,
    > {
        Box::pin(async move {
            if let Some(closed) = self.shared.closed_snapshot() {
                return Err(ScopedLinkError::Closed { code: closed.code });
            }
            let (local_read, local_write, remote_read, remote_write) =
                memory_duplex_pair(self.shared.knobs.buffer_bytes);
            let stream = self.shared.next_stream.fetch_add(1, Ordering::Relaxed);
            let (local, remote) = self.endpoints();
            let local_write = self.shared.send_half(local_write, local, stream);
            let remote_send = self.shared.send_half(remote_write, remote, stream);
            let remote_recv = self.shared.recv_half(remote_read, remote);
            let local_recv = self.shared.recv_half(local_read, local);
            let (local_write, remote_recv) =
                stream_control::memory_direction(local_write, remote_recv);
            let (remote_send, local_recv) =
                stream_control::memory_direction(remote_send, local_recv);
            // The peer must not see this stream yet: it becomes visible on
            // the opener's first non-empty write or shutdown, not here. See
            // `MemoryVisibilityStream`.
            let visible_send = MemoryVisibilityStream::new(
                local_write,
                self.shared.clone(),
                self.side,
                (remote_send, remote_recv),
            );
            let local_send: ScopedControlledSendStream = Box::pin(visible_send);
            Ok((local_send, local_recv))
        })
    }

    fn accept_bi(
        &self,
    ) -> ScopedLinkFuture<'_, Result<(ScopedSendStream, ScopedRecvStream), ScopedLinkError>> {
        Box::pin(async move {
            self.accept_bi_controlled()
                .await
                .map(stream_control::without_types)
        })
    }

    fn accept_bi_controlled(
        &self,
    ) -> ScopedLinkFuture<
        '_,
        Result<(ScopedControlledSendStream, ScopedControlledRecvStream), ScopedLinkError>,
    > {
        Box::pin(async move {
            if let Some(closed) = self.shared.closed_snapshot() {
                return Err(ScopedLinkError::Closed { code: closed.code });
            }
            match self.incoming().recv().await {
                Some(pair) => Ok(pair),
                None => {
                    let code = self
                        .shared
                        .closed_snapshot()
                        .map_or(0, |closed| closed.code);
                    Err(ScopedLinkError::Closed { code })
                }
            }
        })
    }

    fn close(&self, code: u32, reason: &[u8]) {
        self.shared.close(code, reason.to_vec());
    }

    fn closed(&self) -> ScopedLinkFuture<'_, ScopedLinkClosed> {
        Box::pin(async move { self.shared.closed().await })
    }

    /// What [`MemoryNetwork::set_transport`] last set for this link's pair.
    fn transport(&self) -> Option<ScopedLinkTransport> {
        *self.shared.lock_transport()
    }
}

/// State shared by the two [`MemoryScopedLink`] ends of one dialed link.
struct MemoryLinkShared {
    link_secret: [u8; 32],
    closed_tx: watch::Sender<Option<ScopedLinkClosed>>,
    dialer_opened: MemoryStreamChannel,
    acceptor_opened: MemoryStreamChannel,
    ends: MemoryLinkEnds,
    knobs: MemoryStreamKnobs,
    /// The index the next stream opened on this link gets.
    next_stream: AtomicU64,
    /// What both ends report from [`ScopedLink::transport`]; see
    /// `MemoryNetwork::set_transport`.
    transport: StdMutex<Option<ScopedLinkTransport>>,
}

/// Which link one [`MemoryLinkShared`] is, and the endpoints at its ends.
struct MemoryLinkEnds {
    /// The link's number within its network.
    link: u64,
    dialer: CoreEndpointId,
    acceptor: CoreEndpointId,
}

/// How every stream [`MemoryScopedLink::open_bi`] creates on one link is
/// built. Resolved once, from the dialing network's own knobs, and then
/// fixed for the link's whole lifetime, the same way `link_secret` is
/// resolved once and then shared by both ends.
struct MemoryStreamKnobs {
    /// ADR 0055 plan slice S26: the per-direction duplex buffer size -- see
    /// `MemoryNetwork::with_stream_window`'s own doc -- from the network's
    /// own `stream_buffer_bytes()`.
    buffer_bytes: usize,
    /// ADR 0055 plan slice M11g: see `MemoryNetwork::with_link_delay`.
    delay: Option<Duration>,
    /// ADR 0055 plan slice M11g: see `MemoryNetwork::with_write_tap`.
    tap: Option<MemoryWriteTap>,
    /// Plan gate G2: see `MemoryNetwork::with_link_jitter`.
    jitter: Option<Duration>,
    /// Plan gate G2: see `MemoryNetwork::with_link_loss`.
    loss: Option<MemoryLinkLoss>,
    /// Plan gate G2: see `MemoryNetwork::with_draw_seed`.
    draw_seed: u64,
    /// Plan gate G2: what the dialer and the acceptor read a second, if
    /// throttled; see `MemoryNetwork::throttle_reads`.
    dialer_read_rate: Option<u64>,
    acceptor_read_rate: Option<u64>,
}

impl MemoryLinkShared {
    fn new(
        link_secret: [u8; 32],
        ends: MemoryLinkEnds,
        knobs: MemoryStreamKnobs,
        transport: Option<ScopedLinkTransport>,
    ) -> Self {
        let (closed_tx, _closed_rx) = watch::channel::<Option<ScopedLinkClosed>>(None);
        Self {
            link_secret,
            closed_tx,
            dialer_opened: MemoryStreamChannel::new(),
            acceptor_opened: MemoryStreamChannel::new(),
            ends,
            knobs,
            next_stream: AtomicU64::new(0),
            transport: StdMutex::new(transport),
        }
    }

    fn lock_transport(&self) -> std::sync::MutexGuard<'_, Option<ScopedLinkTransport>> {
        self.transport
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The endpoint at the other end of this link from `end`.
    fn other_end(&self, end: CoreEndpointId) -> CoreEndpointId {
        if end == self.ends.dialer {
            self.ends.acceptor
        } else {
            self.ends.dialer
        }
    }

    /// What `reader` reads a second on this link, if it is throttled.
    fn read_rate(&self, reader: CoreEndpointId) -> Option<u64> {
        if reader == self.ends.dialer {
            self.knobs.dialer_read_rate
        } else {
            self.knobs.acceptor_read_rate
        }
    }

    /// `write`, the half `writer` writes stream `stream` of this link with,
    /// behind this link's delay, jitter, loss and write tap, if it has them.
    fn send_half(
        &self,
        write: tokio::io::WriteHalf<tokio::io::DuplexStream>,
        writer: CoreEndpointId,
        stream: u64,
    ) -> ScopedSendStream {
        let reader = self.other_end(writer);
        let knobs = &self.knobs;
        let impairment = if knobs.jitter.is_some() || knobs.loss.is_some() {
            let seed = derive_draw_seed(knobs.draw_seed, self.ends.link, stream, writer);
            Some(MemoryImpairment {
                draws: MemoryDraws(seed),
                jitter: knobs.jitter,
                loss: knobs.loss,
                frames: MemoryFrameLoss::default(),
            })
        } else {
            None
        };
        let send: ScopedSendStream = if knobs.delay.is_some() || impairment.is_some() {
            let flight = self
                .read_rate(reader)
                .map(|_| Arc::new(MemoryFlight::new(knobs.buffer_bytes)));
            let delay = knobs.delay.unwrap_or_default();
            Box::pin(MemoryDelayedWrite::spawn(write, delay, impairment, flight))
        } else {
            Box::pin(write)
        };
        match &knobs.tap {
            Some(tap) => Box::pin(MemoryTappedWrite {
                inner: send,
                tap: Arc::clone(tap),
                writer,
                reader,
                link: self.ends.link,
                stream,
            }),
            None => send,
        }
    }

    /// `read`, the half `reader` reads a stream of this link with, throttled
    /// if `reader` is ([`MemoryNetwork::throttle_reads`]).
    fn recv_half(
        &self,
        read: tokio::io::ReadHalf<tokio::io::DuplexStream>,
        reader: CoreEndpointId,
    ) -> ScopedRecvStream {
        match self.read_rate(reader) {
            Some(bytes_per_second) => Box::pin(MemoryThrottledRead {
                inner: Box::pin(read),
                bytes_per_second,
                pause: None,
                scratch: Vec::new(),
            }),
            None => Box::pin(read),
        }
    }

    fn closed_snapshot(&self) -> Option<ScopedLinkClosed> {
        self.closed_tx.borrow().clone()
    }

    /// Records the link as closed, unless an earlier close already won, and
    /// stops both stream channels from admitting new streams.
    fn close(&self, code: u32, reason: Vec<u8>) {
        self.closed_tx.send_if_modified(|current| {
            if current.is_some() {
                return false;
            }
            *current = Some(ScopedLinkClosed { code, reason });
            true
        });
        self.dialer_opened.close();
        self.acceptor_opened.close();
    }

    async fn closed(&self) -> ScopedLinkClosed {
        let mut receiver = self.closed_tx.subscribe();
        loop {
            if let Some(closed) = receiver.borrow_and_update().clone() {
                return closed;
            }
            if receiver.changed().await.is_err() {
                return ScopedLinkClosed {
                    code: 0,
                    reason: Vec::new(),
                };
            }
        }
    }
}

/// One direction's queue of streams opened by one side, awaiting accept by
/// the other. Clearing `sender` is what makes an already-blocked
/// `accept_bi` wake up with a closed error: dropping the last sender wakes
/// a pending `recv` with `None`, the same as a real peer going away.
struct MemoryStreamChannel {
    sender: StdMutex<
        Option<mpsc::UnboundedSender<(ScopedControlledSendStream, ScopedControlledRecvStream)>>,
    >,
    receiver: TokioMutex<
        mpsc::UnboundedReceiver<(ScopedControlledSendStream, ScopedControlledRecvStream)>,
    >,
}

impl MemoryStreamChannel {
    fn new() -> Self {
        let (sender, receiver) = mpsc::unbounded_channel();
        Self {
            sender: StdMutex::new(Some(sender)),
            receiver: TokioMutex::new(receiver),
        }
    }

    fn try_send(&self, item: (ScopedControlledSendStream, ScopedControlledRecvStream)) -> bool {
        let sender = self
            .sender
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match sender.as_ref() {
            Some(sender) => sender.send(item).is_ok(),
            None => false,
        }
    }

    fn close(&self) {
        let mut sender = self
            .sender
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *sender = None;
    }

    async fn recv(&self) -> Option<(ScopedControlledSendStream, ScopedControlledRecvStream)> {
        let mut receiver = self.receiver.lock().await;
        receiver.recv().await
    }
}

pub(crate) fn normalize_pair(
    a: CoreEndpointId,
    b: CoreEndpointId,
) -> (CoreEndpointId, CoreEndpointId) {
    if a <= b { (a, b) } else { (b, a) }
}

/// Builds one bidirectional in-memory stream pair, each direction bounded
/// to `buffer_bytes` of unread data before a write to it returns
/// `Poll::Pending` (ADR 0055 plan slice S26) -- see
/// `MemoryNetwork::with_stream_window`'s own doc for what that models and
/// why the wait it produces is safe under a paused clock.
fn memory_duplex_pair(
    buffer_bytes: usize,
) -> (
    tokio::io::ReadHalf<tokio::io::DuplexStream>,
    tokio::io::WriteHalf<tokio::io::DuplexStream>,
    tokio::io::ReadHalf<tokio::io::DuplexStream>,
    tokio::io::WriteHalf<tokio::io::DuplexStream>,
) {
    let (local, remote) = tokio::io::duplex(buffer_bytes);
    let (local_read, local_write) = tokio::io::split(local);
    let (remote_read, remote_write) = tokio::io::split(remote);
    (local_read, local_write, remote_read, remote_write)
}

fn derive_link_secret(a: CoreEndpointId, b: CoreEndpointId, sequence: u64) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(MEMORY_EXPORTER_DOMAIN);
    hasher.update(b"link-secret");
    hasher.update(a.as_bytes());
    hasher.update(b.as_bytes());
    hasher.update(&sequence.to_le_bytes());
    *hasher.finalize().as_bytes()
}

/// Plan gate G2: where one stream direction's draws start
/// (`MemoryNetwork::with_draw_seed`).
fn derive_draw_seed(seed: u64, link: u64, stream: u64, writer: CoreEndpointId) -> u64 {
    let mut hasher = blake3::Hasher::new();
    hasher.update(MEMORY_EXPORTER_DOMAIN);
    hasher.update(b"draw-seed");
    hasher.update(&seed.to_le_bytes());
    hasher.update(&link.to_le_bytes());
    hasher.update(&stream.to_le_bytes());
    hasher.update(writer.as_bytes());
    let mut start = [0_u8; 8];
    start.copy_from_slice(&hasher.finalize().as_bytes()[..8]);
    u64::from_le_bytes(start)
}

fn derive_export_secret(link_secret: &[u8; 32], label: &[u8], context: &[u8]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(MEMORY_EXPORTER_DOMAIN);
    hasher.update(b"export-secret");
    hasher.update(link_secret);
    hasher.update(&(label.len() as u64).to_le_bytes());
    hasher.update(label);
    hasher.update(&(context.len() as u64).to_le_bytes());
    hasher.update(context);
    *hasher.finalize().as_bytes()
}

#[cfg(test)]
mod inbound_queue_tests {
    use super::*;

    #[tokio::test]
    async fn scoped_accept_backlog_overflow_and_missing_consumer_close_transports() {
        let network = MemoryNetwork::new();
        let public = iroh::SecretKey::from_bytes(&[77; 32]).public();
        let server_id = CoreEndpointId::from_bytes(*public.as_bytes());
        let listener = network.listen(server_id, b"queue-test");
        let dialer = network.dialer(CoreEndpointId::from_bytes([78; 32]));
        let (handler, mut receiver) = IrohScopedAcceptHandler::channel();
        let mut held = Vec::new();
        for _ in 0..MAX_QUEUED_SCOPED_LINKS {
            let client = dialer
                .dial(IrohEndpointAddr::new(public), b"queue-test")
                .await
                .unwrap();
            let accepted = listener.accept().await.unwrap();
            assert!(handler.queue_link(accepted));
            held.push(client);
        }
        assert_eq!(receiver.len(), MAX_QUEUED_SCOPED_LINKS);
        let overflow = dialer
            .dial(IrohEndpointAddr::new(public), b"queue-test")
            .await
            .unwrap();
        assert!(!handler.queue_link(listener.accept().await.unwrap()));
        let closed = tokio::time::timeout(Duration::from_secs(1), overflow.closed())
            .await
            .unwrap();
        assert_eq!(closed.code, u32::from(RoomScopedCloseCode::BUSY.code()));
        while let Ok(link) = receiver.try_recv() {
            link.close(0, b"test complete");
        }
        drop(receiver);
        let without_consumer = dialer
            .dial(IrohEndpointAddr::new(public), b"queue-test")
            .await
            .unwrap();
        assert!(!handler.queue_link(listener.accept().await.unwrap()));
        let closed = tokio::time::timeout(Duration::from_secs(1), without_consumer.closed())
            .await
            .unwrap();
        assert_eq!(closed.code, u32::from(RoomScopedCloseCode::BUSY.code()));
        drop(held);
    }
}

#[cfg(test)]
mod g2_knob_tests {
    //! Plan gate G2: the draws behind `MemoryNetwork`'s jitter and loss
    //! knobs, write by write, with no network.

    use std::time::Duration;

    use hub_core::{
        frame::{FRAME_HEADER_LEN, FrameHeader},
        message::MessageType,
    };

    use super::{MemoryDraws, MemoryFrameLoss, MemoryImpairment, MemoryLinkLoss, MemoryLossEffect};

    /// An impairment with `loss` alone, drawing from `seed`.
    fn lossy(loss: MemoryLinkLoss, seed: u64) -> MemoryImpairment {
        MemoryImpairment {
            draws: MemoryDraws(seed),
            jitter: None,
            loss: Some(loss),
            frames: MemoryFrameLoss::default(),
        }
    }

    /// `count` frames with distinct bodies, each as its header and then its
    /// body, the two writes `write_frame_generic` makes of one.
    fn frame_writes(count: usize) -> Vec<(Vec<u8>, Vec<u8>)> {
        (0..count)
            .map(|index| {
                let body = format!("frame {index}").into_bytes();
                let header =
                    FrameHeader::new(MessageType::Receipt, body.len()).expect("frame header");
                (header.encode().to_vec(), body)
            })
            .collect()
    }

    /// The body of every frame of `stream`, which holds whole frames only.
    fn bodies(mut stream: &[u8]) -> Vec<Vec<u8>> {
        let mut bodies = Vec::new();
        while !stream.is_empty() {
            let header = FrameHeader::decode(stream).expect("the stream stays framed");
            let body_len = usize::try_from(header.body_len()).expect("a small body");
            let end = FRAME_HEADER_LEN + body_len;
            bodies.push(stream[FRAME_HEADER_LEN..end].to_vec());
            stream = &stream[end..];
        }
        bodies
    }

    #[test]
    fn dropped_frames_leave_whole_frames_in_order() {
        let writes = frame_writes(200);
        let loss = MemoryLinkLoss {
            probability: 0.3,
            effect: MemoryLossEffect::Drop,
        };
        let mut impairment = lossy(loss, 7);
        let mut delivered = Vec::new();
        for (header, body) in &writes {
            for write in [header, body] {
                let (kept, extra) = impairment.pass(write);
                assert_eq!(extra, Duration::ZERO, "a dropped frame is never late");
                delivered.extend_from_slice(&kept);
            }
        }
        let arrived = bodies(&delivered);
        assert!(
            arrived.len() > 100 && arrived.len() < 190,
            "about 30% of 200 frames are lost, yet {} arrived",
            arrived.len()
        );
        let mut sent = writes.iter().map(|(_, body)| body);
        for body in &arrived {
            assert!(
                sent.any(|candidate| candidate == body),
                "frames arrive whole and in order"
            );
        }
    }

    #[test]
    fn retransmitted_frames_arrive_whole_and_late() {
        let stream: Vec<u8> = frame_writes(3)
            .into_iter()
            .flat_map(|(header, body)| header.into_iter().chain(body))
            .collect();
        let penalty = Duration::from_millis(125);
        let always = MemoryLinkLoss {
            probability: 1.0,
            effect: MemoryLossEffect::Retransmit(penalty),
        };
        assert_eq!(lossy(always, 7).pass(&stream), (stream.clone(), penalty));
        let never = MemoryLinkLoss {
            probability: 0.0,
            ..always
        };
        assert_eq!(lossy(never, 7).pass(&stream), (stream, Duration::ZERO));
    }

    #[test]
    fn draws_repeat_for_one_seed_and_differ_across_seeds() {
        let sequence = |seed| {
            let mut draws = MemoryDraws(seed);
            (0..8).map(|_| draws.draw()).collect::<Vec<u64>>()
        };
        assert_eq!(sequence(1), sequence(1));
        assert_ne!(sequence(1), sequence(2));
        let mut draws = MemoryDraws(3);
        assert!((0..1_000).all(|_| (0.0..1.0).contains(&draws.unit())));
    }
}
