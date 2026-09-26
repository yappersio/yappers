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
    pin::Pin,
    sync::{
        Arc, Mutex as StdMutex,
        atomic::{AtomicU64, Ordering},
    },
    task::{Context, Poll},
    time::Duration,
};

use hub_core::ids::IrohEndpointId as CoreEndpointId;
use iroh::{
    endpoint::{ConnectError, Connection, ConnectionError, VarInt},
    protocol::{AcceptError, ProtocolHandler, Router},
};
use tokio::{
    io::{AsyncRead, AsyncWrite, AsyncWriteExt},
    sync::{Mutex as TokioMutex, mpsc, watch},
};

use crate::{AuthenticatedTransportPeer, HubTransportPath, IrohEndpoint, IrohEndpointAddr};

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
    /// The underlying Iroh connection failed after it was established.
    #[error("iroh connection failed: {0}")]
    Connection(#[from] ConnectionError),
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

    /// Closes the link with an application error code and reason.
    fn close(&self, code: u32, reason: &[u8]);

    /// Resolves once the link has closed, for any reason.
    fn closed(&self) -> ScopedLinkFuture<'_, ScopedLinkClosed>;

    /// Plan slice S44b: the path this link runs on and its round-trip time,
    /// read now. `None`, the default, for a link that cannot tell.
    fn transport(&self) -> Option<ScopedLinkTransport> {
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
            let connection = self
                .endpoint
                .connect(remote, alpn)
                .await
                .map_err(ScopedLinkError::Connect)?;
            Ok(Arc::new(IrohScopedLink { connection }) as Arc<dyn ScopedLink>)
        })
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
    receiver: TokioMutex<mpsc::UnboundedReceiver<Arc<dyn ScopedLink>>>,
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
    sender: mpsc::UnboundedSender<Arc<dyn ScopedLink>>,
}

impl IrohScopedAcceptHandler {
    /// Builds a fresh handler together with the channel receiver its
    /// accepted links are delivered on. A dropped receiver makes every future
    /// `accept` call fail its `send` and let the connection close naturally
    /// -- see [`ProtocolHandler::accept`]'s own implementation below. A
    /// receiver kept alive but never read does not: every accepted link
    /// queues, its connection held open and unanswered, so a dialer waits out
    /// its own deadline. Whoever holds the receiver must keep draining it.
    #[must_use]
    pub fn channel() -> (Self, mpsc::UnboundedReceiver<Arc<dyn ScopedLink>>) {
        let (sender, receiver) = mpsc::unbounded_channel();
        (Self { sender }, receiver)
    }
}

impl ProtocolHandler for IrohScopedAcceptHandler {
    async fn accept(&self, connection: Connection) -> Result<(), AcceptError> {
        let link: Arc<dyn ScopedLink> = Arc::new(IrohScopedLink {
            connection: connection.clone(),
        });
        if self.sender.send(link).is_err() {
            // No listener is waiting; let the connection close naturally.
            return Ok(());
        }
        // Keep this router task alive for the connection's whole lifetime.
        // Once `accept()` returns, Iroh drops its clone of the connection,
        // which would otherwise close it out from under the link we just
        // handed to the listener's caller.
        let _ = connection.closed().await;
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
}

/// One write on a [`MemoryNetwork`] stream, as its write tap sees it
/// ([`MemoryNetwork::with_write_tap`]).
#[derive(Clone, Copy, Debug)]
pub struct MemoryStreamWrite<'a> {
    /// The endpoint that wrote.
    pub writer: CoreEndpointId,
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
    payload: (ScopedSendStream, ScopedRecvStream),
}

impl<W> MemoryVisibilityStream<W> {
    fn new(
        inner: W,
        shared: Arc<MemoryLinkShared>,
        side: MemoryLinkSide,
        payload: (ScopedSendStream, ScopedRecvStream),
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

impl<W: AsyncWrite + Unpin> AsyncWrite for MemoryVisibilityStream<W> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let result = Pin::new(&mut self.inner).poll_write(cx, buf);
        if let Poll::Ready(Ok(written)) = &result {
            if *written > 0 {
                self.reveal_now();
            }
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
/// undelayed half would at once.
struct MemoryDelayedWrite {
    delay: Duration,
    chunks: mpsc::UnboundedSender<DelayedChunk>,
    finished: bool,
}

impl MemoryDelayedWrite {
    /// Delays `inner` by `delay`, spawning its delivery task on the current
    /// tokio runtime.
    fn spawn(inner: tokio::io::WriteHalf<tokio::io::DuplexStream>, delay: Duration) -> Self {
        let (chunks, queued) = mpsc::unbounded_channel();
        tokio::spawn(deliver_delayed(inner, queued));
        Self {
            delay,
            chunks,
            finished: false,
        }
    }

    /// Queues `bytes`, due `delay` from now; a broken pipe once the stream
    /// is finished or its delivery task has ended on a failed write.
    fn queue(&self, bytes: Option<Vec<u8>>) -> std::io::Result<()> {
        let broken = || std::io::Error::from(std::io::ErrorKind::BrokenPipe);
        if self.finished {
            return Err(broken());
        }
        let chunk = DelayedChunk {
            due: tokio::time::Instant::now() + self.delay,
            bytes,
        };
        self.chunks.send(chunk).map_err(|_| broken())
    }
}

impl AsyncWrite for MemoryDelayedWrite {
    fn poll_write(
        self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        if buf.is_empty() {
            return Poll::Ready(Ok(0));
        }
        Poll::Ready(self.queue(Some(buf.to_vec())).map(|()| buf.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        if self.finished {
            return Poll::Ready(Ok(()));
        }
        let queued = self.queue(None);
        self.finished = true;
        Poll::Ready(queued)
    }
}

/// A delayed stream direction's delivery task: writes each queued chunk to
/// `inner` once it is due, in order, finishing `inner` at a queued finish.
/// Ends once every sender is gone and the queue is drained, or on the first
/// failed write, which fails every later write of its sender.
async fn deliver_delayed(
    mut inner: tokio::io::WriteHalf<tokio::io::DuplexStream>,
    mut queued: mpsc::UnboundedReceiver<DelayedChunk>,
) {
    while let Some(chunk) = queued.recv().await {
        tokio::time::sleep_until(chunk.due).await;
        let delivered = match chunk.bytes {
            Some(bytes) => inner.write_all(&bytes).await,
            None => inner.shutdown().await,
        };
        if delivered.is_err() {
            return;
        }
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
            if let Some(closed) = self.shared.closed_snapshot() {
                return Err(ScopedLinkError::Closed { code: closed.code });
            }
            let (local_read, local_write, remote_read, remote_write) =
                memory_duplex_pair(self.shared.knobs.buffer_bytes);
            let stream = self.shared.next_stream.fetch_add(1, Ordering::Relaxed);
            let (local, remote) = self.endpoints();
            let local_write = self.shared.send_half(local_write, local, stream);
            let remote_send = self.shared.send_half(remote_write, remote, stream);
            let remote_recv: ScopedRecvStream = Box::pin(remote_read);
            // The peer must not see this stream yet: it becomes visible on
            // the opener's first non-empty write or shutdown, not here. See
            // `MemoryVisibilityStream`.
            let visible_send = MemoryVisibilityStream::new(
                local_write,
                self.shared.clone(),
                self.side,
                (remote_send, remote_recv),
            );
            let local_send: ScopedSendStream = Box::pin(visible_send);
            let local_recv: ScopedRecvStream = Box::pin(local_read);
            Ok((local_send, local_recv))
        })
    }

    fn accept_bi(
        &self,
    ) -> ScopedLinkFuture<'_, Result<(ScopedSendStream, ScopedRecvStream), ScopedLinkError>> {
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

    /// `write`, the half `writer` writes stream `stream` of this link with,
    /// behind this link's delay and write tap, if it has them.
    fn send_half(
        &self,
        write: tokio::io::WriteHalf<tokio::io::DuplexStream>,
        writer: CoreEndpointId,
        stream: u64,
    ) -> ScopedSendStream {
        let send: ScopedSendStream = match self.knobs.delay {
            Some(delay) => Box::pin(MemoryDelayedWrite::spawn(write, delay)),
            None => Box::pin(write),
        };
        match &self.knobs.tap {
            Some(tap) => Box::pin(MemoryTappedWrite {
                inner: send,
                tap: Arc::clone(tap),
                writer,
                link: self.ends.link,
                stream,
            }),
            None => send,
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
    sender: StdMutex<Option<mpsc::UnboundedSender<(ScopedSendStream, ScopedRecvStream)>>>,
    receiver: TokioMutex<mpsc::UnboundedReceiver<(ScopedSendStream, ScopedRecvStream)>>,
}

impl MemoryStreamChannel {
    fn new() -> Self {
        let (sender, receiver) = mpsc::unbounded_channel();
        Self {
            sender: StdMutex::new(Some(sender)),
            receiver: TokioMutex::new(receiver),
        }
    }

    fn try_send(&self, item: (ScopedSendStream, ScopedRecvStream)) -> bool {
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

    async fn recv(&self) -> Option<(ScopedSendStream, ScopedRecvStream)> {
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
