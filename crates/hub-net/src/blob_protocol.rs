use iroh::endpoint::{PathList, VarInt};
use iroh_blobs::protocol::ERR_LIMIT;
use iroh_blobs::util::{AsyncWriteSendStream, AsyncWriteSendStreamExtra};
use n0_future::StreamExt;
use std::{
    collections::BTreeMap,
    future::Future,
    io,
    pin::Pin,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll},
    time::Duration,
};
use tokio::{
    io::AsyncWrite,
    time::{Instant, Sleep},
};

use crate::resources::{HubTransportPath, SourceAddressBudget, selected_transport};

use iroh_blobs::provider::{
    StreamPair,
    events::{ClientConnected, ConnectionClosed, EventSender, HasErrorCode},
    handle_stream,
};

/// The most admitted blob transfers one provider runs at once, every peer together.
pub const MAX_CONCURRENT_BLOB_STREAMS: usize = 32;
pub(crate) const MAX_CONCURRENT_BLOB_CONNECTIONS: usize = 64;
const MAX_BLOB_STREAMS_PER_CONNECTION: usize = 8;
const BLOB_CONNECTION_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
/// What a blob connection buffers unread once accepted: a provider only reads
/// requests (a Space GET intent is about 2.2 KiB), so the endpoint's 16 MiB is
/// cut down. The window advertised in the handshake stays usable once (QUIC
/// shrinks by debt), so this bounds the steady state, not the first burst.
const BLOB_CONNECTION_RECEIVE_WINDOW_BYTES: u32 = 256 * 1024;
/// An admitted stream whose write has waited this long without the peer taking
/// a byte is reset: the peer stopped reading.
const BLOB_STREAM_WRITE_STALL: Duration = Duration::from_secs(15);
/// The window the minimum rate is judged over.
const BLOB_STREAM_RATE_WINDOW: Duration = Duration::from_secs(10);
/// The slowest a peer may take an admitted stream, judged per window.
const BLOB_STREAM_MIN_RATE_BYTES_PER_SECOND: u64 = 16 * 1024;
/// Windows in a row that may fail the minimum rate before the stream is reset.
const BLOB_STREAM_FAILED_WINDOWS: u8 = 3;
/// Serving on a relayed path takes at most 90 % of the one relay budget when
/// no call or share runs, and 70 % while a call or voice session is active
/// (P-08); [`crate::RelayBudget`] lowers it further while voice, video or
/// sync claims run and never below 64 KiB/s. The old fixed 70 % under-used
/// an idle relay.
const RELAYED_SERVE_BYTES_PER_SECOND: u64 = crate::relay_budget::RELAY_BLOB_IDLE_BYTES_PER_SECOND;
/// What relayed serving may send at once before the pace applies.
const RELAYED_SERVE_BURST_BYTES: u64 = 256 * 1024;
const BLOB_EVENT_TIMEOUT: Duration = Duration::from_secs(5);
const BLOB_PREAUTH_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_BLOB_PREAUTH_STREAMS: usize = 16;
const MAX_BLOB_PREAUTH_PER_SOURCE: usize = 4;
const MAX_BLOB_CONNECTIONS_PER_SOURCE: usize = 4;
// Endpoint ids cost nothing to mint, so the per-endpoint budgets above sit
// beside per-address ones (`SourceAddressBudget`: one direct /24 or /64, or
// every relayed source together): one place holds at most half the pre-auth
// streams, and at most a quarter of the connections (relayed: half).
const MAX_BLOB_PREAUTH_PER_ADDRESS: usize = MAX_BLOB_PREAUTH_STREAMS / 2;
const MAX_BLOB_PREAUTH_RELAYED: usize = MAX_BLOB_PREAUTH_STREAMS / 2;
const MAX_BLOB_CONNECTIONS_PER_ADDRESS: usize = MAX_CONCURRENT_BLOB_CONNECTIONS / 4;
const MAX_BLOB_CONNECTIONS_RELAYED: usize = MAX_CONCURRENT_BLOB_CONNECTIONS / 2;
/// 0.0.3 review A2: peers the router does not know through the account (strangers and peers
/// known only as Space members) hold at most three quarters of the connections and of the
/// pre-auth streams; the account's own devices and friends keep the rest, and are not charged
/// to the shared per-address bucket that every relayed stranger shares.
const MAX_BLOB_UNKNOWN_CONNECTIONS: usize = MAX_CONCURRENT_BLOB_CONNECTIONS * 3 / 4;
const MAX_BLOB_UNKNOWN_PREAUTH: usize = MAX_BLOB_PREAUTH_STREAMS * 3 / 4;
const _: () = assert!(MAX_CONCURRENT_BLOB_CONNECTIONS - MAX_BLOB_UNKNOWN_CONNECTIONS >= 16);
const _: () = assert!(MAX_BLOB_UNKNOWN_PREAUTH < MAX_BLOB_PREAUTH_STREAMS);

/// How the router knows a peer, read when its connection arrives (A2).
pub(crate) type BlobPeerStanding =
    Arc<dyn Fn(&iroh::EndpointId) -> crate::PeerStanding + Send + Sync>;

struct SourceBudget {
    connections: Arc<tokio::sync::Semaphore>,
    preauth: Arc<tokio::sync::Semaphore>,
}

type TransferGuard = (
    tokio::sync::OwnedSemaphorePermit,
    Option<tokio::sync::OwnedRwLockReadGuard<()>>,
);
/// Shared by the post-authorization EOF check and the push writer sync.
/// The upstream GET parser checks EOF once before the request hook; its
/// into_writer checks EOF again after that hook, before opening blob readers.
struct TransferAdmission {
    capacity: Arc<tokio::sync::Semaphore>,
    operations: Option<Arc<tokio::sync::RwLock<()>>>,
    guard: Option<TransferGuard>,
    ready: bool,
    admitted: Arc<AtomicBool>,
    signal: Option<tokio::sync::oneshot::Sender<()>>,
}
impl TransferAdmission {
    async fn admit(&mut self) -> io::Result<()> {
        if self.ready {
            return Ok(());
        }
        if self.guard.is_none() {
            let permit = Arc::clone(&self.capacity)
                .try_acquire_owned()
                .map_err(|_| {
                    io::Error::new(io::ErrorKind::QuotaExceeded, "blob transfer capacity")
                })?;
            self.guard = Some((permit, None));
            self.admitted.store(true, Ordering::Release);
            if let Some(signal) = self.signal.take() {
                let _ = signal.send(());
            }
        }
        // This wait is authorized maintenance/transfer lifetime, not parsing.
        if let Some(operations) = &self.operations {
            let operation = Arc::clone(operations).read_owned().await;
            self.guard.as_mut().expect("transfer permit").1 = Some(operation);
        }
        self.ready = true;
        Ok(())
    }
}

/// How long and how slowly an admitted blob stream may go before it is reset,
/// and how fast a relayed path is served. Production uses
/// [`BlobStreamLimits::DEFAULT`]; tests shorten them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlobStreamLimits {
    /// A write pending this long without a byte taken resets the stream.
    pub write_stall: Duration,
    /// The window the minimum rate is judged over.
    pub rate_window: Duration,
    /// A window fails when the peer held the writer back at least half of it
    /// and fewer than this many bytes moved.
    pub min_window_bytes: u64,
    /// Failed windows in a row that reset the stream.
    pub failed_windows: u8,
    /// The pace of all serving on relayed paths together.
    pub relayed_bytes_per_second: u64,
    /// What relayed serving may send at once before the pace applies.
    pub relayed_burst_bytes: u64,
    /// Serve every connection as if its selected path were a relay (tests).
    pub assume_relayed: bool,
}

impl BlobStreamLimits {
    pub const DEFAULT: Self = Self {
        write_stall: BLOB_STREAM_WRITE_STALL,
        rate_window: BLOB_STREAM_RATE_WINDOW,
        min_window_bytes: BLOB_STREAM_MIN_RATE_BYTES_PER_SECOND * BLOB_STREAM_RATE_WINDOW.as_secs(),
        failed_windows: BLOB_STREAM_FAILED_WINDOWS,
        relayed_bytes_per_second: RELAYED_SERVE_BYTES_PER_SECOND,
        relayed_burst_bytes: RELAYED_SERVE_BURST_BYTES,
        assume_relayed: false,
    };
}

/// One admitted stream's progress as its peer allows it: the time a write
/// waited on the peer and the bytes the peer took, per window. Time the
/// provider holds the stream back itself (relay pacing, the throttle hook, a
/// store read) is never a pending write, so it never counts against the peer.
struct StreamFlow {
    limits: BlobStreamLimits,
    window_start: Instant,
    window_bytes: u64,
    window_blocked: Duration,
    /// Since when the current write has waited on the peer, uncut by windows.
    stalled_since: Option<Instant>,
    /// Since when the current wait is not yet charged to `window_blocked`.
    blocked_mark: Option<Instant>,
    failed_in_a_row: u8,
}

impl StreamFlow {
    fn new(limits: BlobStreamLimits, now: Instant) -> Self {
        Self {
            limits,
            window_start: now,
            window_bytes: 0,
            window_blocked: Duration::ZERO,
            stalled_since: None,
            blocked_mark: None,
            failed_in_a_row: 0,
        }
    }

    /// Judges every window that ended by `now`.
    fn close_windows(&mut self, now: Instant) {
        let window = self.limits.rate_window;
        while now >= self.window_start + window {
            let end = self.window_start + window;
            if let Some(mark) = self.blocked_mark {
                self.window_blocked += end.saturating_duration_since(mark);
                self.blocked_mark = Some(end);
            }
            let failed = self.window_blocked * 2 >= window
                && self.window_bytes < self.limits.min_window_bytes;
            self.failed_in_a_row = if failed {
                self.failed_in_a_row.saturating_add(1)
            } else {
                0
            };
            self.window_start = end;
            self.window_bytes = 0;
            self.window_blocked = Duration::ZERO;
            if self.blocked_mark.is_none() && now >= self.window_start + window {
                // Idle windows (the provider held the stream back) fail
                // nothing: skip them in one step.
                let idle = now.duration_since(self.window_start).as_nanos() / window.as_nanos();
                self.window_start += window * u32::try_from(idle).unwrap_or(u32::MAX);
                self.failed_in_a_row = 0;
            }
        }
    }

    /// The peer took `bytes` at `now`.
    fn accepted(&mut self, now: Instant, bytes: usize) {
        self.close_windows(now);
        if let Some(mark) = self.blocked_mark.take() {
            self.window_blocked += now.saturating_duration_since(mark);
        }
        self.stalled_since = None;
        self.window_bytes = self.window_bytes.saturating_add(bytes as u64);
    }

    /// A write waits on the peer from `now`.
    fn blocked(&mut self, now: Instant) {
        self.close_windows(now);
        if self.stalled_since.is_none() {
            self.stalled_since = Some(now);
            self.blocked_mark = Some(now);
        }
    }

    /// Whether the peer broke a limit by `now`.
    fn violated(&mut self, now: Instant) -> bool {
        self.close_windows(now);
        self.failed_in_a_row >= self.limits.failed_windows
            || self.stalled_since.is_some_and(|since| {
                now.saturating_duration_since(since) >= self.limits.write_stall
            })
    }

    /// When a waiting write must be judged again: the stall limit or the end
    /// of the window, whichever is first.
    fn next_check(&self) -> Instant {
        let window_end = self.window_start + self.limits.rate_window;
        self.stalled_since.map_or(window_end, |since| {
            (since + self.limits.write_stall).min(window_end)
        })
    }
}

/// The pace of all serving on relayed paths together: a GCRA cursor, the time
/// by which every charged byte is paid for.
struct RelayPacer {
    bytes_per_second: u64,
    burst_bytes: u64,
    /// The one relay budget (P-08); `None` keeps a fixed test pace.
    budget: Option<crate::RelayBudget>,
    paid_until: Mutex<Option<Instant>>,
}

impl RelayPacer {
    #[cfg(any(test, feature = "test-support"))]
    fn new(limits: BlobStreamLimits) -> Self {
        Self::with_budget(limits, None)
    }

    fn with_budget(limits: BlobStreamLimits, budget: Option<crate::RelayBudget>) -> Self {
        Self {
            bytes_per_second: limits.relayed_bytes_per_second.max(1),
            burst_bytes: limits.relayed_burst_bytes,
            budget,
            paid_until: Mutex::new(None),
        }
    }

    /// The pace now: the shared budget's file share, or the fixed test pace.
    fn bytes_per_second(&self) -> u64 {
        self.budget
            .as_ref()
            .map_or(self.bytes_per_second, |budget| {
                budget.blob_bytes_per_second().max(1)
            })
    }

    fn cost(bytes: u64, bytes_per_second: u64) -> Duration {
        let nanos = u128::from(bytes) * 1_000_000_000 / u128::from(bytes_per_second);
        Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX))
    }

    /// Charges `bytes` sent at `now`; `Some` is when the next send may go.
    fn charge(&self, now: Instant, bytes: usize) -> Option<Instant> {
        let bytes_per_second = self.bytes_per_second();
        let burst = Self::cost(self.burst_bytes, bytes_per_second);
        let mut paid_until = self
            .paid_until
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let paid = paid_until.map_or(now, |paid| paid.max(now))
            + Self::cost(bytes as u64, bytes_per_second);
        *paid_until = Some(paid);
        let next = paid.checked_sub(burst)?;
        (next > now).then_some(next)
    }
}

/// Whether a connection's selected path is a relay, kept current by a watcher
/// on its path list.
#[derive(Default)]
struct ConnectionPath {
    relayed: AtomicBool,
}

fn relayed_path(paths: &PathList<'_>) -> bool {
    paths
        .iter()
        .find(|path| path.is_selected())
        .is_some_and(|path| path.is_relay())
}

type SharedAdmission = Arc<tokio::sync::Mutex<TransferAdmission>>;
struct AdmittedReader {
    inner: iroh::endpoint::RecvStream,
    eof_checks: u8,
    admission: SharedAdmission,
}
impl iroh_blobs::util::RecvStream for AdmittedReader {
    async fn recv_bytes(&mut self, len: usize) -> io::Result<bytes::Bytes> {
        iroh_blobs::util::RecvStream::recv_bytes(&mut self.inner, len).await
    }
    async fn recv_bytes_exact(&mut self, len: usize) -> io::Result<bytes::Bytes> {
        iroh_blobs::util::RecvStream::recv_bytes_exact(&mut self.inner, len).await
    }
    async fn recv_exact(&mut self, target: &mut [u8]) -> io::Result<()> {
        let result = iroh_blobs::util::RecvStream::recv_exact(&mut self.inner, target).await;
        if target.len() == 1
            && result
                .as_ref()
                .is_err_and(|error| error.kind() == io::ErrorKind::UnexpectedEof)
        {
            self.eof_checks = self.eof_checks.saturating_add(1);
            if self.eof_checks == 2 {
                self.admission.lock().await.admit().await?;
            }
        }
        result
    }
    fn stop(&mut self, code: iroh::endpoint::VarInt) -> io::Result<()> {
        self.inner.stop(code).map_err(io::Error::other)
    }
    fn id(&self) -> u64 {
        self.inner.id().index()
    }
}
struct AdmittedWriter {
    inner: iroh::endpoint::SendStream,
    admission: SharedAdmission,
    // The provider borrows StreamPair across awaits and requires a Sync writer.
    // Exclusive polling uses get_mut; no mutex guard is held across an await.
    #[expect(
        clippy::type_complexity,
        reason = "The Send admission future is held behind a Sync writer without holding a guard across await."
    )]
    pending: std::sync::Mutex<Option<Pin<Box<dyn Future<Output = io::Result<()>> + Send>>>>,
    admitted: Arc<AtomicBool>,
    ready: bool,
    limits: BlobStreamLimits,
    /// Set at the first write after admission: the peer's progress against
    /// the stream limits.
    flow: Option<StreamFlow>,
    path: Arc<ConnectionPath>,
    pacer: Arc<RelayPacer>,
    /// The relay pace's wait before the next write, held by the provider.
    pace: Option<Pin<Box<Sleep>>>,
    /// Wakes a write waiting on the peer when a limit is due.
    limit_check: Option<Pin<Box<Sleep>>>,
}
impl AdmittedWriter {
    fn poll_admit(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if self.ready {
            return Poll::Ready(Ok(()));
        }
        let pending = self
            .pending
            .get_mut()
            .map_err(|_| io::Error::other("blob admission state unavailable"))?;
        if pending.is_none() {
            let admission = Arc::clone(&self.admission);
            *pending = Some(Box::pin(
                async move { admission.lock().await.admit().await },
            ));
        }
        match pending
            .as_mut()
            .expect("admission future")
            .as_mut()
            .poll(cx)
        {
            Poll::Pending => Poll::Pending,
            Poll::Ready(result) => {
                *pending = None;
                self.ready = result.is_ok();
                Poll::Ready(result)
            }
        }
    }

    /// Resets the stream of a peer that broke a stream limit, with
    /// `ERR_LIMIT`: dropping a QUIC send stream would only finish it.
    fn limit_broken(&mut self) -> io::Error {
        let _ = self.inner.reset(ERR_LIMIT);
        self.limit_check = None;
        io::Error::new(
            io::ErrorKind::TimedOut,
            "blob stream reader stalled or too slow",
        )
    }

    fn poll_limited_write(&mut self, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        if let Some(pace) = &mut self.pace {
            std::task::ready!(pace.as_mut().poll(cx));
            self.pace = None;
        }
        let now = Instant::now();
        let limits = self.limits;
        let flow = self
            .flow
            .get_or_insert_with(|| StreamFlow::new(limits, now));
        if flow.violated(now) {
            return Poll::Ready(Err(self.limit_broken()));
        }
        match AsyncWrite::poll_write(Pin::new(&mut self.inner), cx, buf) {
            Poll::Ready(Ok(written)) => {
                if let Some(flow) = &mut self.flow {
                    flow.accepted(now, written);
                }
                self.limit_check = None;
                if self.limits.assume_relayed || self.path.relayed.load(Ordering::Relaxed) {
                    self.pace = self
                        .pacer
                        .charge(now, written)
                        .map(|next| Box::pin(tokio::time::sleep_until(next)));
                }
                Poll::Ready(Ok(written))
            }
            Poll::Ready(Err(error)) => Poll::Ready(Err(error)),
            Poll::Pending => {
                let Some(flow) = &mut self.flow else {
                    return Poll::Pending;
                };
                flow.blocked(now);
                loop {
                    let Some(flow) = &mut self.flow else {
                        return Poll::Pending;
                    };
                    if flow.violated(Instant::now()) {
                        return Poll::Ready(Err(self.limit_broken()));
                    }
                    let next = flow.next_check();
                    let check = self
                        .limit_check
                        .get_or_insert_with(|| Box::pin(tokio::time::sleep_until(next)));
                    if check.deadline() != next {
                        check.as_mut().reset(next);
                    }
                    if check.as_mut().poll(cx).is_pending() {
                        return Poll::Pending;
                    }
                }
            }
        }
    }
}
impl Drop for AdmittedWriter {
    fn drop(&mut self) {
        if !self.admitted.load(Ordering::Acquire) {
            let _ = self.inner.reset(1_u8.into());
        }
    }
}

impl AsyncWrite for AdmittedWriter {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        std::task::ready!(self.poll_admit(cx))?;
        self.poll_limited_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        std::task::ready!(self.poll_admit(cx))?;
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        std::task::ready!(self.poll_admit(cx))?;
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}
impl AsyncWriteSendStreamExtra for AdmittedWriter {
    fn inner(&mut self) -> &mut (impl AsyncWrite + Unpin + Send) {
        self
    }
    fn reset(&mut self, code: iroh::endpoint::VarInt) -> io::Result<()> {
        self.inner.reset(code).map_err(io::Error::other)
    }
    async fn stopped(&mut self) -> io::Result<Option<iroh::endpoint::VarInt>> {
        self.inner.stopped().await.map_err(io::Error::other)
    }
    fn id(&self) -> u64 {
        self.inner.id().index()
    }
}

#[derive(Clone)]
pub struct BlobProtocol {
    store: iroh_blobs::api::Store,
    events: EventSender,
    operations: Option<Arc<tokio::sync::RwLock<()>>>,
    stream_capacity: Arc<tokio::sync::Semaphore>,
    connection_capacity: Arc<tokio::sync::Semaphore>,
    preauth_capacity: Arc<tokio::sync::Semaphore>,
    sources: Arc<Mutex<BTreeMap<iroh::EndpointId, Weak<SourceBudget>>>>,
    address_connections: Arc<SourceAddressBudget>,
    address_preauth: Arc<SourceAddressBudget>,
    unknown_connections: Arc<tokio::sync::Semaphore>,
    unknown_preauth: Arc<tokio::sync::Semaphore>,
    standing: Option<BlobPeerStanding>,
    limits: BlobStreamLimits,
    relay_pacer: Arc<RelayPacer>,
}

impl BlobProtocol {
    pub(crate) fn new(
        store: iroh_blobs::api::Store,
        events: EventSender,
        operations: Option<Arc<tokio::sync::RwLock<()>>>,
        stream_capacity: Arc<tokio::sync::Semaphore>,
        connection_capacity: Arc<tokio::sync::Semaphore>,
    ) -> Self {
        Self {
            store,
            events,
            operations,
            stream_capacity,
            connection_capacity,
            preauth_capacity: Arc::new(tokio::sync::Semaphore::new(MAX_BLOB_PREAUTH_STREAMS)),
            sources: Arc::new(Mutex::new(BTreeMap::new())),
            address_connections: SourceAddressBudget::new(
                MAX_BLOB_CONNECTIONS_PER_ADDRESS,
                MAX_BLOB_CONNECTIONS_RELAYED,
                usize::MAX,
            ),
            address_preauth: SourceAddressBudget::new(
                MAX_BLOB_PREAUTH_PER_ADDRESS,
                MAX_BLOB_PREAUTH_RELAYED,
                usize::MAX,
            ),
            unknown_connections: Arc::new(tokio::sync::Semaphore::new(
                MAX_BLOB_UNKNOWN_CONNECTIONS,
            )),
            unknown_preauth: Arc::new(tokio::sync::Semaphore::new(MAX_BLOB_UNKNOWN_PREAUTH)),
            standing: None,
            limits: BlobStreamLimits::DEFAULT,
            relay_pacer: Arc::new(RelayPacer::with_budget(
                BlobStreamLimits::DEFAULT,
                Some(crate::RelayBudget::global().clone()),
            )),
        }
    }

    /// The same handler reading each peer's standing from `standing` (the router's known peers),
    /// so the account's own devices and friends keep a reserve (A2).
    #[must_use]
    pub(crate) fn with_peer_standing(mut self, standing: BlobPeerStanding) -> Self {
        self.standing = Some(standing);
        self
    }

    /// Whether `peer` is known through the account; without a standing source every peer
    /// counts as unknown (the conservative choice).
    fn known(&self, peer: &iroh::EndpointId) -> bool {
        self.standing
            .as_ref()
            .is_some_and(|standing| standing(peer) == crate::PeerStanding::Account)
    }

    /// The same handler pacing relayed blobs by `budget` instead of the process one: an endpoint
    /// with a relay client of its own (multi-account Seeder).
    #[must_use]
    pub fn with_relay_budget(mut self, budget: crate::RelayBudget) -> Self {
        self.relay_pacer = Arc::new(RelayPacer::with_budget(self.limits, Some(budget)));
        self
    }

    /// The same handler under other stream limits (tests shorten them).
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn with_stream_limits(mut self, limits: BlobStreamLimits) -> Self {
        self.limits = limits;
        self.relay_pacer = Arc::new(RelayPacer::new(limits));
        self
    }

    /// Admitted-transfer slots free right now, every peer together.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn available_transfer_slots(&self) -> usize {
        self.stream_capacity.available_permits()
    }
}

impl std::fmt::Debug for BlobProtocol {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("BlobProtocol")
    }
}

impl iroh::protocol::ProtocolHandler for BlobProtocol {
    async fn accept(
        &self,
        connection: iroh::endpoint::Connection,
    ) -> Result<(), iroh::protocol::AcceptError> {
        connection.set_receive_window(VarInt::from_u32(BLOB_CONNECTION_RECEIVE_WINDOW_BYTES));
        let Ok(_connection_capacity) = Arc::clone(&self.connection_capacity).try_acquire_owned()
        else {
            connection.close(1_u8.into(), b"blob connection capacity");
            return Ok(());
        };
        // The address this connection arrived from, `None` while relayed; kept
        // for its pre-auth streams too.
        let direct_ip = selected_transport(&connection).direct_ip;
        // A2: the account's own devices and friends are not charged to the shared address
        // buckets or the unknown share; everyone else is.
        let known = self.known(&connection.remote_id());
        let _unknown_connection = if known {
            None
        } else {
            let Ok(place) = Arc::clone(&self.unknown_connections).try_acquire_owned() else {
                connection.close(1_u8.into(), b"blob connection capacity");
                return Ok(());
            };
            Some(place)
        };
        let _address_connection = if known {
            None
        } else {
            let Some(place) = self.address_connections.try_acquire(direct_ip) else {
                connection.close(1_u8.into(), b"blob source address capacity");
                return Ok(());
            };
            Some(place)
        };
        let source_capacity = {
            let mut sources = self
                .sources
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            sources.retain(|_, capacity| capacity.strong_count() > 0);
            let entry = sources.entry(connection.remote_id()).or_default();
            match entry.upgrade() {
                Some(capacity) => capacity,
                None => {
                    let capacity = Arc::new(SourceBudget {
                        connections: Arc::new(tokio::sync::Semaphore::new(
                            MAX_BLOB_CONNECTIONS_PER_SOURCE,
                        )),
                        preauth: Arc::new(tokio::sync::Semaphore::new(MAX_BLOB_PREAUTH_PER_SOURCE)),
                    });
                    *entry = Arc::downgrade(&capacity);
                    capacity
                }
            }
        };
        let Ok(_source_connection) = Arc::clone(&source_capacity.connections).try_acquire_owned()
        else {
            connection.close(1_u8.into(), b"blob source connection capacity");
            return Ok(());
        };
        let connection_id = connection.stable_id() as u64;
        match tokio::time::timeout(
            BLOB_EVENT_TIMEOUT,
            self.events.client_connected(|| ClientConnected {
                connection_id,
                endpoint_id: Some(connection.remote_id()),
            }),
        )
        .await
        {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                connection.close(error.code(), error.reason());
                return Ok(());
            }
            Err(_) => {
                connection.close(1_u8.into(), b"blob event timeout");
                return Ok(());
            }
        }
        let path = Arc::new(ConnectionPath {
            relayed: AtomicBool::new(
                selected_transport(&connection).path == HubTransportPath::Relay,
            ),
        });
        let watched = connection.clone();
        let watched_path = Arc::clone(&path);
        let path_watch = tokio::spawn(async move {
            // Ends when the connection closes.
            let mut snapshots = watched.paths_stream();
            while let Some(paths) = snapshots.next().await {
                watched_path
                    .relayed
                    .store(relayed_path(&paths), Ordering::Relaxed);
            }
        });
        let mut streams = tokio::task::JoinSet::new();
        // NET-3: a connection idles out this long after its last admitted
        // transfer (or its start): streams that never pass the pre-auth check
        // do not keep it, so a stranger opening one now and then cannot hold
        // a connection slot for ever.
        let serving = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut idle_at = tokio::time::Instant::now() + BLOB_CONNECTION_IDLE_TIMEOUT;
        loop {
            if streams.len() >= MAX_BLOB_STREAMS_PER_CONNECTION {
                if let Some(Ok(true)) = streams.join_next().await {
                    idle_at = tokio::time::Instant::now() + BLOB_CONNECTION_IDLE_TIMEOUT;
                }
                continue;
            }
            let pair = tokio::select! {
                result = connection.accept_bi() => {
                    match result {
                        Ok(pair) => pair,
                        Err(_) => break,
                    }
                }
                Some(joined) = streams.join_next() => {
                    if matches!(joined, Ok(true)) {
                        idle_at = tokio::time::Instant::now() + BLOB_CONNECTION_IDLE_TIMEOUT;
                    }
                    continue;
                }
                () = tokio::time::sleep_until(idle_at) => {
                    if serving.load(Ordering::Acquire) > 0 {
                        idle_at = tokio::time::Instant::now() + BLOB_CONNECTION_IDLE_TIMEOUT;
                        continue;
                    }
                    connection.close(1_u8.into(), b"blob connection idle");
                    break;
                }
            };
            let (mut writer, mut reader) = pair;
            let preauth = Arc::clone(&self.preauth_capacity).try_acquire_owned();
            let source = Arc::clone(&source_capacity.preauth).try_acquire_owned();
            let (address, unknown) = if known {
                (Some(None), Some(None))
            } else {
                (
                    self.address_preauth.try_acquire(direct_ip).map(Some),
                    Arc::clone(&self.unknown_preauth)
                        .try_acquire_owned()
                        .ok()
                        .map(Some),
                )
            };
            let (Ok(preauth), Ok(source), Some(address), Some(unknown)) =
                (preauth, source, address, unknown)
            else {
                let _ = writer.reset(1_u8.into());
                let _ = reader.stop(1_u8.into());
                continue;
            };
            let (admitted, admission) = tokio::sync::oneshot::channel();
            let admitted_flag = Arc::new(AtomicBool::new(false));
            let admission_state = Arc::new(tokio::sync::Mutex::new(TransferAdmission {
                capacity: Arc::clone(&self.stream_capacity),
                operations: self.operations.clone(),
                guard: None,
                ready: false,
                admitted: Arc::clone(&admitted_flag),
                signal: Some(admitted),
            }));
            let writer = AsyncWriteSendStream::new(AdmittedWriter {
                inner: writer,
                admission: Arc::clone(&admission_state),
                pending: std::sync::Mutex::new(None),
                admitted: Arc::clone(&admitted_flag),
                ready: false,
                limits: self.limits,
                flow: None,
                path: Arc::clone(&path),
                pacer: Arc::clone(&self.relay_pacer),
                pace: None,
                limit_check: None,
            });
            let reader = AdmittedReader {
                inner: reader,
                eof_checks: 0,
                admission: admission_state,
            };
            let pair = StreamPair::new(connection_id, reader, writer, self.events.clone());
            let store = self.store.clone();
            let deadline = tokio::time::Instant::now() + BLOB_PREAUTH_TIMEOUT;
            let serving = Arc::clone(&serving);
            // Resolves to whether the stream was admitted (NET-3).
            streams.spawn(async move {
                let handler = handle_stream(pair, store);
                tokio::pin!(handler);
                tokio::select! {
                    _ = &mut handler => admitted_flag.load(Ordering::Acquire),
                    result = tokio::time::timeout_at(deadline, admission) => {
                        if matches!(result, Ok(Ok(()))) {
                            drop(preauth);
                            drop(source);
                            drop(address);
                            drop(unknown);
                            serving.fetch_add(1, Ordering::AcqRel);
                            // No time limit: the writer's stall and rate limits end
                            // a stream whose peer stops taking it.
                            let _ = handler.await;
                            serving.fetch_sub(1, Ordering::AcqRel);
                            true
                        } else {
                            false
                        }
                    }
                }
            });
        }
        while streams.join_next().await.is_some() {}
        path_watch.abort();
        let _ = tokio::time::timeout(
            BLOB_EVENT_TIMEOUT,
            self.events
                .connection_closed(|| ConnectionClosed { connection_id }),
        )
        .await;
        Ok(())
    }

    async fn shutdown(&self) {
        // FilesystemBlobStore owns shared store shutdown across router restarts.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EndpointConfig, EndpointMode, FilesystemBlobStore, HubRouterBuilder};
    use iroh_blobs::provider::events::{
        AbortReason, ConnectMode, EventMask, ProviderMessage, RequestMode, ThrottleMode,
    };
    use std::{collections::BTreeMap, net::IpAddr};

    fn short_limits() -> BlobStreamLimits {
        BlobStreamLimits {
            write_stall: Duration::from_secs(15),
            rate_window: Duration::from_secs(10),
            min_window_bytes: 160 * 1024,
            failed_windows: 3,
            ..BlobStreamLimits::DEFAULT
        }
    }

    #[test]
    fn the_default_limits_are_the_plan_numbers() {
        let limits = BlobStreamLimits::DEFAULT;
        assert_eq!(limits.write_stall, Duration::from_secs(15));
        assert_eq!(limits.rate_window, Duration::from_secs(10));
        assert_eq!(limits.min_window_bytes, 160 * 1024);
        assert_eq!(limits.failed_windows, 3);
        assert_eq!(limits.relayed_bytes_per_second, 2 * 1024 * 1024 * 9 / 10);
    }

    #[test]
    fn a_stream_fails_only_windows_the_peer_held_it_back_and_moved_little() {
        let start = Instant::now();
        let second = Duration::from_secs(1);
        let mut flow = StreamFlow::new(short_limits(), start);
        // Blocked the whole time, a little taken every 10 s: three failed
        // windows in a row break the limit, the stall limit never fires.
        for window in 0..3_u32 {
            let opened = start + second * (10 * window);
            flow.blocked(opened);
            flow.accepted(opened + second * 9, 1024);
            flow.blocked(opened + second * 9);
            assert!(!flow.violated(opened + second * 9));
        }
        assert!(flow.violated(start + second * 30));

        // The same trickle while the provider itself waits (no pending write)
        // fails nothing.
        let mut paced = StreamFlow::new(short_limits(), start);
        for tick in 0..60_u32 {
            paced.accepted(start + second * tick, 1024);
        }
        assert!(!paced.violated(start + second * 60));

        // Enough bytes in a blocked window keeps the streak at zero.
        let mut quick = StreamFlow::new(short_limits(), start);
        for window in 0..5_u32 {
            let opened = start + second * (10 * window);
            quick.blocked(opened);
            quick.accepted(opened + second * 9, 200 * 1024);
        }
        assert!(!quick.violated(start + second * 50));
    }

    #[test]
    fn a_write_pending_past_the_stall_limit_breaks_it() {
        let start = Instant::now();
        let mut flow = StreamFlow::new(short_limits(), start);
        flow.blocked(start);
        assert_eq!(flow.next_check(), start + Duration::from_secs(10));
        assert!(!flow.violated(start + Duration::from_secs(14)));
        assert!(flow.violated(start + Duration::from_secs(15)));
    }

    /// P-08: the production pacer reads the one relay budget, so a file gets
    /// 90 % at idle, 70 % while a call runs, and what a voice claim leaves.
    #[test]
    fn relayed_serving_reads_the_one_relay_budget() {
        let budget = crate::RelayBudget::default();
        let pacer = RelayPacer::with_budget(BlobStreamLimits::DEFAULT, Some(budget.clone()));
        assert_eq!(
            pacer.bytes_per_second(),
            crate::RELAY_BLOB_IDLE_BYTES_PER_SECOND
        );
        let call = budget.enter_audio_session();
        assert_eq!(
            pacer.bytes_per_second(),
            crate::RELAY_CLIENT_BYTES_PER_SECOND * crate::RELAY_BLOB_CALL_SHARE_PERCENT / 100
        );
        drop(call);
        let _voice = budget.claim(crate::RelayPriority::Voice, 1024 * 1024);
        assert_eq!(pacer.bytes_per_second(), 2 * 1024 * 1024 - 1024 * 1024);
    }

    #[test]
    fn relayed_serving_is_paced_after_its_burst() {
        let pacer = RelayPacer::new(BlobStreamLimits {
            relayed_bytes_per_second: 1024 * 1024,
            relayed_burst_bytes: 256 * 1024,
            ..BlobStreamLimits::DEFAULT
        });
        let now = Instant::now();
        assert_eq!(
            pacer.charge(now, 256 * 1024),
            None,
            "the burst goes at once"
        );
        let next = pacer
            .charge(now, 1024 * 1024)
            .expect("paced past the burst");
        assert_eq!(next, now + Duration::from_secs(1));
    }

    #[test]
    fn one_address_or_all_relayed_sources_leave_pre_auth_streams_for_others() {
        let budget = SourceAddressBudget::new(
            MAX_BLOB_PREAUTH_PER_ADDRESS,
            MAX_BLOB_PREAUTH_RELAYED,
            usize::MAX,
        );
        let one_address = Some(IpAddr::from([198, 51, 100, 7]));
        // However many endpoint ids it mints, one address gets only its share.
        let from_one_address = (0..MAX_BLOB_PREAUTH_STREAMS)
            .filter_map(|_| budget.try_acquire(one_address))
            .collect::<Vec<_>>();
        assert_eq!(from_one_address.len(), MAX_BLOB_PREAUTH_PER_ADDRESS);
        assert!(from_one_address.len() < MAX_BLOB_PREAUTH_STREAMS);
        let relayed = (0..MAX_BLOB_PREAUTH_STREAMS)
            .filter_map(|_| budget.try_acquire(None))
            .collect::<Vec<_>>();
        assert_eq!(relayed.len(), MAX_BLOB_PREAUTH_RELAYED);
        assert!(relayed.len() < MAX_BLOB_PREAUTH_STREAMS);
        assert!(
            budget
                .try_acquire(Some(IpAddr::from([203, 0, 113, 7])))
                .is_some(),
            "a different address still gets pre-auth slots"
        );
    }

    /// 0.0.3 review A2: relayed strangers and Space-only members shared one bucket with
    /// relayed friends; they now hold at most three quarters of the connections and pre-auth
    /// streams, and only a peer the router knows through the account skips those buckets.
    #[test]
    fn strangers_and_space_members_leave_a_reserve_for_friends() {
        let friend = iroh::SecretKey::from_bytes(&[1; 32]).public();
        let member = iroh::SecretKey::from_bytes(&[2; 32]).public();
        let standing: BlobPeerStanding = Arc::new(move |peer: &iroh::EndpointId| {
            if *peer == friend {
                crate::PeerStanding::Account
            } else if *peer == member {
                crate::PeerStanding::SpaceMember
            } else {
                crate::PeerStanding::Stranger
            }
        });
        let known = |peer: &iroh::EndpointId| standing(peer) == crate::PeerStanding::Account;
        assert!(known(&friend));
        assert!(
            !known(&member),
            "a Space-only member shares the unknown buckets"
        );
        assert!(!known(&iroh::SecretKey::from_bytes(&[3; 32]).public()));
    }

    #[tokio::test]
    async fn four_connections_of_incomplete_gets_leave_capacity_for_a_slow_authorized_get() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("ciphertext");
        let ciphertext = vec![0x73; 8 * 1024 * 1024];
        std::fs::write(&source, &ciphertext).unwrap();
        let store = FilesystemBlobStore::load(root.path().join("provider"))
            .await
            .unwrap();
        let stored = store
            .import_pinned_ciphertext(&source, hub_core::ids::ContentId::from_bytes([91; 32]))
            .await
            .unwrap();
        let provider = EndpointConfig::new(
            iroh::SecretKey::from_bytes(&[91; 32]),
            EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        let attacker = EndpointConfig::new(
            iroh::SecretKey::from_bytes(&[92; 32]),
            EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        let reader = EndpointConfig::new(
            iroh::SecretKey::from_bytes(&[93; 32]),
            EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        let destination = provider.addr();
        let permitted = reader.id();
        let mask = EventMask {
            connected: ConnectMode::Intercept,
            get: RequestMode::Intercept,
            throttle: ThrottleMode::Intercept,
            ..EventMask::DEFAULT
        };
        let (events, mut messages) = EventSender::channel(64, mask);
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        let observer = tokio::spawn(async move {
            let mut connections = BTreeMap::new();
            let mut started = Some(started_tx);
            let mut release = Some(release_rx);
            while let Some(event) = messages.recv().await {
                match event {
                    ProviderMessage::ClientConnected(message) => {
                        connections.insert(message.connection_id, message.endpoint_id);
                        let _ = message.tx.send(Ok(())).await;
                    }
                    ProviderMessage::GetRequestReceived(message) => {
                        let admitted =
                            connections.get(&message.inner.connection_id) == Some(&Some(permitted));
                        let _ = message
                            .tx
                            .send(if admitted {
                                Ok(())
                            } else {
                                Err(AbortReason::Permission)
                            })
                            .await;
                    }
                    ProviderMessage::Throttle(message) => {
                        if let Some(started) = started.take() {
                            let _ = started.send(());
                            if let Some(release) = release.take() {
                                let _ = release.await;
                            }
                        }
                        let _ = message.tx.send(Ok(())).await;
                    }
                    _ => {}
                }
            }
        });
        let protocol = store.protocol_with_events(events);
        let capacity = Arc::clone(&protocol.stream_capacity);
        let operations = Arc::clone(protocol.operations.as_ref().unwrap());
        let router = HubRouterBuilder::new(provider)
            .accept_blob_protocol(protocol)
            .unwrap()
            .spawn()
            .unwrap();
        let mut connections = Vec::new();
        let mut prefixes = Vec::new();
        for _ in 0..4 {
            let connection = attacker
                .connect(destination.clone(), iroh_blobs::ALPN)
                .await
                .unwrap();
            for _ in 0..8 {
                let (mut send, recv) = connection.open_bi().await.unwrap();
                // GET's type byte, no request body and no FIN. All 32 real streams
                // remain owned here; the provider must enforce its own deadline.
                let _ = send.write_all(&[0]).await;
                prefixes.push((send, recv));
            }
            connections.push(connection);
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(
            capacity.available_permits() > 0,
            "unauthorized GET prefixes consumed the global transfer budget"
        );
        let receiver_store = FilesystemBlobStore::load(root.path().join("receiver"))
            .await
            .unwrap();
        let receiver = receiver_store.clone();
        let read_endpoint = reader.clone();
        let read_destination = destination.clone();
        let maintenance = operations.write().await;
        let download = tokio::spawn(async move {
            receiver
                .download_ciphertext(
                    &read_endpoint,
                    read_destination,
                    hub_core::ids::ContentId::from_bytes([91; 32]),
                    stored.hash,
                )
                .await
        });
        tokio::time::timeout(Duration::from_secs(10), async {
            while capacity.available_permits() == MAX_CONCURRENT_BLOB_STREAMS {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_secs(4)).await;
        assert!(
            !download.is_finished(),
            "authorized maintenance wait was cut by the pre-auth deadline"
        );
        assert_eq!(
            capacity.available_permits(),
            MAX_CONCURRENT_BLOB_STREAMS - 1
        );
        drop(maintenance);
        tokio::time::timeout(Duration::from_secs(10), started_rx)
            .await
            .unwrap()
            .unwrap();
        // A valid large transfer survives longer than the absolute pre-auth window.
        tokio::time::sleep(Duration::from_secs(4)).await;
        assert!(!download.is_finished());
        assert_eq!(
            capacity.available_permits(),
            MAX_CONCURRENT_BLOB_STREAMS - 1
        );
        for (_, recv) in &mut prefixes {
            assert!(
                tokio::time::timeout(Duration::from_secs(1), recv.read_to_end(1))
                    .await
                    .unwrap()
                    .is_err(),
                "incomplete GET did not close at the pre-auth boundary"
            );
        }
        release_tx.send(()).unwrap();
        let downloaded = tokio::time::timeout(Duration::from_secs(20), download)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(downloaded, stored);
        drop(prefixes);
        for connection in connections {
            connection.close(0u8.into(), b"fixture complete");
        }
        router.shutdown().await.unwrap();
        attacker.close().await;
        reader.close().await;
        receiver_store.shutdown().await.unwrap();
        store.shutdown().await.unwrap();
        observer.abort();
        let _ = observer.await;
    }
}
