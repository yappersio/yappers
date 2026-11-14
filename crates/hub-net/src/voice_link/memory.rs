//! In-memory voice link transport for tests: the scoped link's
//! [`MemoryNetwork`] for streams, plus per-link datagram queues, (T13) video
//! frame streams, and a path, round-trip time, upload rate and video loss a
//! test sets.

use std::{
    collections::HashMap,
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex as StdMutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    task::{Context, Poll, ready},
    time::Duration,
};

use hub_core::{
    ids::IrohEndpointId as CoreEndpointId, limits::STREAM_MAX_UNI_STREAMS,
    voice_link::VOICE_LINK_ALPN,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, DuplexStream, ReadBuf},
    sync::{Mutex as TokioMutex, OwnedSemaphorePermit, Semaphore, mpsc, watch},
    time::{Instant, Sleep, sleep_until},
};

use super::{
    transport::{VoiceLinkDatagramError, VoiceLinkDialer, VoiceLinkStats, VoiceLinkTransport},
    video::{VideoSend, VideoSendStream},
};
use crate::{
    AuthenticatedTransportPeer, HubTransportPath, IrohEndpointAddr,
    scoped_link::{
        MemoryNetwork, MemoryScopedListener, ScopedDialer, ScopedLink, ScopedLinkClosed,
        ScopedLinkError, ScopedLinkFuture, ScopedListener, ScopedRecvStream, ScopedSendStream,
        normalize_pair,
    },
};

/// The largest datagram a memory voice link carries, about what a real
/// path's MTU leaves for one.
pub const MEMORY_VOICE_LINK_DATAGRAM_BYTES: usize = 1_200;
/// Datagrams queued per direction before new ones are dropped, as a real
/// connection drops what its receiver does not read in time.
const MEMORY_VOICE_LINK_DATAGRAM_QUEUE: usize = 256;
/// What one video frame stream buffers unread before its writer waits, about
/// a real QUIC stream's receive window.
const MEMORY_VIDEO_STREAM_WINDOW_BYTES: usize = 1024 * 1024;
/// The most one write on a video stream of a throttled endpoint takes at once.
const MEMORY_UPLOAD_CHUNK_BYTES: usize = 16 * 1024;

/// In-memory transport double for voice links. Streams run over an inner
/// [`MemoryNetwork`]; every link also gets two bounded datagram queues, two
/// directions of video frame streams, each allowing
/// [`STREAM_MAX_UNI_STREAMS`] open at once, and a path,
/// [`HubTransportPath::Direct`] unless [`Self::set_path`] says otherwise for
/// its pair of endpoints. [`Self::throttle_uploads`] makes an endpoint's
/// video streams leave it no faster than a rate, as an upload's bottleneck
/// does; its datagrams pass at once, as QUIC writes datagrams first.
/// [`Self::lose_video_streams`] loses every so many video streams of a pair,
/// and [`Self::set_rtt`] sets the round-trip time its links report.
#[derive(Clone, Default)]
pub struct MemoryVoiceNetwork {
    streams: MemoryNetwork,
    state: Arc<StdMutex<MemoryVoiceState>>,
    /// Serializes dials, so each dial takes exactly the acceptor end its own
    /// stream link queued at the listener.
    dials: Arc<TokioMutex<()>>,
}

#[derive(Default)]
struct MemoryVoiceState {
    listeners: HashMap<CoreEndpointId, MemoryVoiceListenerEntry>,
    links: HashMap<(CoreEndpointId, CoreEndpointId), Vec<Arc<MemoryVoiceShared>>>,
    paths: HashMap<(CoreEndpointId, CoreEndpointId), HubTransportPath>,
    rtts: HashMap<(CoreEndpointId, CoreEndpointId), Duration>,
    /// Datagram bytes a pair's links report as still queued.
    queued_datagrams: HashMap<(CoreEndpointId, CoreEndpointId), usize>,
    /// Every so many video streams of a pair are lost.
    video_losses: HashMap<(CoreEndpointId, CoreEndpointId), u64>,
    uploads: HashMap<CoreEndpointId, Arc<MemoryUpload>>,
    /// G4: this network's dialers report no path, as when the device is
    /// offline past a deadline.
    network_down: bool,
}

#[derive(Clone)]
struct MemoryVoiceListenerEntry {
    streams: Arc<MemoryScopedListener>,
    links: mpsc::UnboundedSender<Arc<dyn VoiceLinkTransport>>,
}

impl MemoryVoiceNetwork {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Accepts voice links for `local`, replacing an earlier listener.
    #[must_use]
    pub fn listen(&self, local: CoreEndpointId) -> MemoryVoiceLinkListener {
        let streams = self.streams.listen(local, VOICE_LINK_ALPN);
        let (links, receiver) = mpsc::unbounded_channel();
        self.lock_state()
            .listeners
            .insert(local, MemoryVoiceListenerEntry { streams, links });
        MemoryVoiceLinkListener {
            receiver: TokioMutex::new(receiver),
        }
    }

    /// A dialer that presents as `local`.
    #[must_use]
    pub fn dialer(&self, local: CoreEndpointId) -> Arc<MemoryVoiceLinkDialer> {
        Arc::new(MemoryVoiceLinkDialer {
            local,
            network: self.clone(),
        })
    }

    /// G4: this network's dialers report `up`; false when this device has no
    /// network path, as in an outage past the linkless deadline.
    pub fn set_network_up(&self, up: bool) {
        self.lock_state().network_down = !up;
    }

    /// Moves every link between `a` and `b`, and every later one, onto
    /// `path`.
    pub fn set_path(&self, a: CoreEndpointId, b: CoreEndpointId, path: HubTransportPath) {
        let pair = normalize_pair(a, b);
        let links = {
            let mut state = self.lock_state();
            state.paths.insert(pair, path);
            state.links.get(&pair).cloned().unwrap_or_default()
        };
        for shared in links {
            shared.path.send_if_modified(|held| {
                let changed = *held != path;
                *held = path;
                changed
            });
        }
    }

    /// T13: every link between `a` and `b`, now and later, reports `rtt` as
    /// its round-trip time.
    pub fn set_rtt(&self, a: CoreEndpointId, b: CoreEndpointId, rtt: Duration) {
        self.lock_state().rtts.insert(normalize_pair(a, b), rtt);
    }

    /// Sets how many datagram bytes every link between `a` and `b`, now and
    /// later, reports as still queued on its connection.
    pub fn set_queued_datagram_bytes(&self, a: CoreEndpointId, b: CoreEndpointId, bytes: usize) {
        let pair = normalize_pair(a, b);
        let links = {
            let mut state = self.lock_state();
            state.queued_datagrams.insert(pair, bytes);
            state.links.get(&pair).cloned().unwrap_or_default()
        };
        for shared in links {
            shared.queued_datagram_bytes.store(bytes, Ordering::Release);
        }
    }

    /// T13: every `every`th video stream either side of a link between `a`
    /// and `b` opens from now on is lost: its reader's read fails as a reset
    /// stream's does. `0` loses none.
    pub fn lose_video_streams(&self, a: CoreEndpointId, b: CoreEndpointId, every: u64) {
        self.lock_state()
            .video_losses
            .insert(normalize_pair(a, b), every);
    }

    /// T13: the video streams `endpoint` writes, on every link, leave it at
    /// no more than `bytes_per_second` together, a slow upload. Its datagrams
    /// are not held back.
    pub fn throttle_uploads(&self, endpoint: CoreEndpointId, bytes_per_second: u64) {
        self.lock_state().uploads.insert(
            endpoint,
            Arc::new(MemoryUpload {
                bytes_per_second: bytes_per_second.max(1),
                next_free: StdMutex::new(Instant::now()),
            }),
        );
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, MemoryVoiceState> {
        lock(&self.state)
    }

    async fn connect(
        &self,
        local: CoreEndpointId,
        remote: IrohEndpointAddr,
    ) -> Result<Arc<dyn VoiceLinkTransport>, ScopedLinkError> {
        let _dialing = self.dials.lock().await;
        let remote_id = CoreEndpointId::from_bytes(*remote.id.as_bytes());
        let listener = self
            .lock_state()
            .listeners
            .get(&remote_id)
            .cloned()
            .ok_or(ScopedLinkError::Unreachable)?;
        let dialer_streams = self
            .streams
            .dialer(local)
            .dial(remote, VOICE_LINK_ALPN)
            .await?;
        let acceptor_streams = listener.streams.accept().await?;
        let pair = normalize_pair(local, remote_id);
        let shared = {
            let mut state = self.lock_state();
            let path = state
                .paths
                .get(&pair)
                .copied()
                .unwrap_or(HubTransportPath::Direct);
            let queued = state.queued_datagrams.get(&pair).copied().unwrap_or(0);
            let shared = Arc::new(MemoryVoiceShared::new(path, queued));
            state.links.entry(pair).or_default().push(shared.clone());
            shared
        };
        let acceptor: Arc<dyn VoiceLinkTransport> = Arc::new(MemoryVoiceLink {
            streams: acceptor_streams,
            shared: shared.clone(),
            side: MemoryVoiceSide::Acceptor,
            local: remote_id,
            remote: local,
            network: Arc::clone(&self.state),
        });
        listener
            .links
            .send(acceptor)
            .map_err(|_| ScopedLinkError::Unreachable)?;
        Ok(Arc::new(MemoryVoiceLink {
            streams: dialer_streams,
            shared,
            side: MemoryVoiceSide::Dialer,
            local,
            remote: remote_id,
            network: Arc::clone(&self.state),
        }))
    }
}

fn lock<T>(mutex: &StdMutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Dials voice links over a [`MemoryVoiceNetwork`].
pub struct MemoryVoiceLinkDialer {
    local: CoreEndpointId,
    network: MemoryVoiceNetwork,
}

impl VoiceLinkDialer for MemoryVoiceLinkDialer {
    fn dial(
        &self,
        remote: IrohEndpointAddr,
    ) -> ScopedLinkFuture<'_, Result<Arc<dyn VoiceLinkTransport>, ScopedLinkError>> {
        Box::pin(self.network.connect(self.local, remote))
    }

    fn network_up(&self) -> bool {
        !self.network.lock_state().network_down
    }
}

/// Accepts voice links over a [`MemoryVoiceNetwork`].
pub struct MemoryVoiceLinkListener {
    receiver: TokioMutex<mpsc::UnboundedReceiver<Arc<dyn VoiceLinkTransport>>>,
}

impl MemoryVoiceLinkListener {
    /// The next inbound link.
    pub async fn accept(&self) -> Result<Arc<dyn VoiceLinkTransport>, ScopedLinkError> {
        self.receiver
            .lock()
            .await
            .recv()
            .await
            .ok_or(ScopedLinkError::ListenerClosed)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MemoryVoiceSide {
    Dialer,
    Acceptor,
}

/// What both ends of one memory voice link share.
struct MemoryVoiceShared {
    path: watch::Sender<HubTransportPath>,
    queued_datagram_bytes: AtomicUsize,
    to_dialer: MemoryDatagrams,
    to_acceptor: MemoryDatagrams,
    video_to_dialer: MemoryVideoStreams,
    video_to_acceptor: MemoryVideoStreams,
    closed: AtomicBool,
}

impl MemoryVoiceShared {
    fn new(path: HubTransportPath, queued_datagram_bytes: usize) -> Self {
        Self {
            path: watch::Sender::new(path),
            queued_datagram_bytes: AtomicUsize::new(queued_datagram_bytes),
            to_dialer: MemoryDatagrams::new(),
            to_acceptor: MemoryDatagrams::new(),
            video_to_dialer: MemoryVideoStreams::new(),
            video_to_acceptor: MemoryVideoStreams::new(),
            closed: AtomicBool::new(false),
        }
    }
}

/// One direction's bounded datagram queue.
struct MemoryDatagrams {
    sender: mpsc::Sender<Vec<u8>>,
    receiver: TokioMutex<mpsc::Receiver<Vec<u8>>>,
}

impl MemoryDatagrams {
    fn new() -> Self {
        let (sender, receiver) = mpsc::channel(MEMORY_VOICE_LINK_DATAGRAM_QUEUE);
        Self {
            sender,
            receiver: TokioMutex::new(receiver),
        }
    }
}

/// One direction's video frame streams: at most [`STREAM_MAX_UNI_STREAMS`]
/// open at once, as the receiver's QUIC stream limit allows, each giving
/// its place back as its reader drops it.
struct MemoryVideoStreams {
    places: Arc<Semaphore>,
    sender: mpsc::UnboundedSender<ScopedRecvStream>,
    receiver: TokioMutex<mpsc::UnboundedReceiver<ScopedRecvStream>>,
    opened: AtomicU64,
    lost: AtomicU64,
    sent_bytes: Arc<AtomicU64>,
}

impl MemoryVideoStreams {
    fn new() -> Self {
        let (sender, receiver) = mpsc::unbounded_channel();
        Self {
            places: Arc::new(Semaphore::new(STREAM_MAX_UNI_STREAMS as usize)),
            sender,
            receiver: TokioMutex::new(receiver),
            opened: AtomicU64::new(0),
            lost: AtomicU64::new(0),
            sent_bytes: Arc::new(AtomicU64::new(0)),
        }
    }
}

/// One endpoint's throttled upload ([`MemoryVoiceNetwork::throttle_uploads`]):
/// when the bytes reserved so far have all left it.
struct MemoryUpload {
    bytes_per_second: u64,
    next_free: StdMutex<Instant>,
}

impl MemoryUpload {
    /// Reserves `len` bytes of the upload; they have left it at the returned
    /// time.
    fn reserve(&self, len: usize) -> Instant {
        let mut next_free = lock(&self.next_free);
        let start = (*next_free).max(Instant::now());
        let nanos = u128::try_from(len)
            .unwrap_or(u128::MAX)
            .saturating_mul(1_000_000_000)
            / u128::from(self.bytes_per_second);
        let done = start + Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX));
        *next_free = done;
        done
    }
}

struct MemoryVoiceLink {
    streams: Arc<dyn ScopedLink>,
    shared: Arc<MemoryVoiceShared>,
    side: MemoryVoiceSide,
    local: CoreEndpointId,
    remote: CoreEndpointId,
    network: Arc<StdMutex<MemoryVoiceState>>,
}

impl MemoryVoiceLink {
    fn outgoing(&self) -> &MemoryDatagrams {
        match self.side {
            MemoryVoiceSide::Dialer => &self.shared.to_acceptor,
            MemoryVoiceSide::Acceptor => &self.shared.to_dialer,
        }
    }

    fn incoming(&self) -> &MemoryDatagrams {
        match self.side {
            MemoryVoiceSide::Dialer => &self.shared.to_dialer,
            MemoryVoiceSide::Acceptor => &self.shared.to_acceptor,
        }
    }

    fn outgoing_video(&self) -> &MemoryVideoStreams {
        match self.side {
            MemoryVoiceSide::Dialer => &self.shared.video_to_acceptor,
            MemoryVoiceSide::Acceptor => &self.shared.video_to_dialer,
        }
    }

    fn incoming_video(&self) -> &MemoryVideoStreams {
        match self.side {
            MemoryVoiceSide::Dialer => &self.shared.video_to_dialer,
            MemoryVoiceSide::Acceptor => &self.shared.video_to_acceptor,
        }
    }

    fn closed_error(&self) -> Option<ScopedLinkError> {
        self.shared
            .closed
            .load(Ordering::Acquire)
            .then_some(ScopedLinkError::Closed { code: 0 })
    }

    async fn open_video(&self) -> Result<VideoSendStream, ScopedLinkError> {
        if let Some(error) = self.closed_error() {
            return Err(error);
        }
        let outgoing = self.outgoing_video();
        let place = tokio::select! {
            biased;
            closed = self.streams.closed() => {
                return Err(ScopedLinkError::Closed { code: closed.code });
            }
            place = Arc::clone(&outgoing.places).acquire_owned() => {
                place.map_err(|_| ScopedLinkError::Closed { code: 0 })?
            }
        };
        let (loss, upload) = {
            let network = lock(&self.network);
            let pair = normalize_pair(self.local, self.remote);
            (
                network.video_losses.get(&pair).copied().unwrap_or(0),
                network.uploads.get(&self.local).cloned(),
            )
        };
        let opened = outgoing.opened.fetch_add(1, Ordering::Relaxed) + 1;
        let reset = Arc::new(AtomicBool::new(false));
        if loss > 0 && opened.is_multiple_of(loss) {
            outgoing.lost.fetch_add(1, Ordering::Relaxed);
            reset.store(true, Ordering::Release);
        }
        let (write, read) = tokio::io::duplex(MEMORY_VIDEO_STREAM_WINDOW_BYTES);
        let recv: ScopedRecvStream = Box::pin(MemoryVideoRecv {
            inner: read,
            reset: Arc::clone(&reset),
            _place: place,
        });
        outgoing
            .sender
            .send(recv)
            .map_err(|_| ScopedLinkError::Closed { code: 0 })?;
        Ok(Box::new(MemoryVideoSend {
            inner: Some(write),
            reset,
            upload,
            granted: None,
            sent_bytes: Arc::clone(&outgoing.sent_bytes),
        }))
    }
}

impl ScopedLink for MemoryVoiceLink {
    fn remote(&self) -> AuthenticatedTransportPeer {
        self.streams.remote()
    }

    fn export_secret(&self, label: &[u8], context: &[u8]) -> Result<[u8; 32], ScopedLinkError> {
        self.streams.export_secret(label, context)
    }

    fn open_bi(
        &self,
    ) -> ScopedLinkFuture<'_, Result<(ScopedSendStream, ScopedRecvStream), ScopedLinkError>> {
        self.streams.open_bi()
    }

    fn accept_bi(
        &self,
    ) -> ScopedLinkFuture<'_, Result<(ScopedSendStream, ScopedRecvStream), ScopedLinkError>> {
        self.streams.accept_bi()
    }

    fn close(&self, code: u32, reason: &[u8]) {
        self.shared.closed.store(true, Ordering::Release);
        self.shared.video_to_dialer.places.close();
        self.shared.video_to_acceptor.places.close();
        self.streams.close(code, reason);
    }

    fn closed(&self) -> ScopedLinkFuture<'_, ScopedLinkClosed> {
        self.streams.closed()
    }
}

impl VoiceLinkTransport for MemoryVoiceLink {
    fn send_datagram(&self, datagram: Vec<u8>) -> Result<(), VoiceLinkDatagramError> {
        if self.shared.closed.load(Ordering::Acquire) {
            return Err(VoiceLinkDatagramError::Closed);
        }
        if datagram.len() > MEMORY_VOICE_LINK_DATAGRAM_BYTES {
            return Err(VoiceLinkDatagramError::TooLarge);
        }
        match self.outgoing().sender.try_send(datagram) {
            // A full queue drops the datagram, as a congested path would.
            Ok(()) | Err(mpsc::error::TrySendError::Full(_)) => Ok(()),
            Err(mpsc::error::TrySendError::Closed(_)) => Err(VoiceLinkDatagramError::Closed),
        }
    }

    fn datagram_queued_bytes(&self) -> usize {
        self.shared.queued_datagram_bytes.load(Ordering::Acquire)
    }

    fn read_datagram(&self) -> ScopedLinkFuture<'_, Result<Vec<u8>, ScopedLinkError>> {
        Box::pin(async move {
            let mut receiver = self.incoming().receiver.lock().await;
            tokio::select! {
                biased;
                datagram = receiver.recv() => datagram.ok_or(ScopedLinkError::Closed { code: 0 }),
                closed = self.streams.closed() => {
                    Err(ScopedLinkError::Closed { code: closed.code })
                }
            }
        })
    }

    fn max_datagram_size(&self) -> Option<usize> {
        Some(MEMORY_VOICE_LINK_DATAGRAM_BYTES)
    }

    fn path(&self) -> watch::Receiver<HubTransportPath> {
        self.shared.path.subscribe()
    }

    /// Every stream's bytes go at once, whatever its priority.
    fn open_uni(
        &self,
        _priority: i32,
    ) -> ScopedLinkFuture<'_, Result<VideoSendStream, ScopedLinkError>> {
        Box::pin(self.open_video())
    }

    fn accept_uni(&self) -> ScopedLinkFuture<'_, Result<ScopedRecvStream, ScopedLinkError>> {
        Box::pin(async move {
            let mut receiver = self.incoming_video().receiver.lock().await;
            tokio::select! {
                biased;
                stream = receiver.recv() => stream.ok_or(ScopedLinkError::Closed { code: 0 }),
                closed = self.streams.closed() => {
                    Err(ScopedLinkError::Closed { code: closed.code })
                }
            }
        })
    }

    fn stats(&self) -> VoiceLinkStats {
        let rtt = lock(&self.network)
            .rtts
            .get(&normalize_pair(self.local, self.remote))
            .copied();
        let outgoing = self.outgoing_video();
        VoiceLinkStats {
            path: *self.shared.path.borrow(),
            rtt,
            congestion_window_bytes: None,
            lost_packets: outgoing.lost.load(Ordering::Relaxed),
            sent_bytes: outgoing.sent_bytes.load(Ordering::Relaxed),
        }
    }
}

/// The writing half of one memory video stream: at its endpoint's upload
/// rate when throttled, and reset by dropping its half with the reset flag
/// set, which fails the reader.
struct MemoryVideoSend {
    /// `None` once reset.
    inner: Option<DuplexStream>,
    reset: Arc<AtomicBool>,
    upload: Option<Arc<MemoryUpload>>,
    /// The upload's grant for the write in progress: when its bytes have
    /// left, and how many.
    granted: Option<(Pin<Box<Sleep>>, usize)>,
    sent_bytes: Arc<AtomicU64>,
}

fn broken_pipe() -> std::io::Error {
    std::io::Error::from(std::io::ErrorKind::BrokenPipe)
}

impl AsyncWrite for MemoryVideoSend {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let this = self.get_mut();
        if buf.is_empty() {
            return Poll::Ready(Ok(0));
        }
        let Some(inner) = this.inner.as_mut() else {
            return Poll::Ready(Err(broken_pipe()));
        };
        let mut len = buf.len();
        if let Some(upload) = &this.upload {
            if this.granted.is_none() {
                let chunk = len.min(MEMORY_UPLOAD_CHUNK_BYTES);
                let due = upload.reserve(chunk);
                this.granted = Some((Box::pin(sleep_until(due)), chunk));
            }
            if let Some((sleep, chunk)) = this.granted.as_mut() {
                ready!(sleep.as_mut().poll(cx));
                len = len.min(*chunk);
            }
        }
        let written = ready!(Pin::new(inner).poll_write(cx, &buf[..len]))?;
        this.granted = None;
        this.sent_bytes.fetch_add(
            u64::try_from(written).unwrap_or(u64::MAX),
            Ordering::Relaxed,
        );
        Poll::Ready(Ok(written))
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut().inner.as_mut() {
            Some(inner) => Pin::new(inner).poll_flush(cx),
            None => Poll::Ready(Err(broken_pipe())),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut().inner.as_mut() {
            Some(inner) => Pin::new(inner).poll_shutdown(cx),
            None => Poll::Ready(Err(broken_pipe())),
        }
    }
}

impl VideoSend for MemoryVideoSend {
    fn reset(&mut self) {
        self.reset.store(true, Ordering::Release);
        self.inner = None;
    }
}

/// The reading half of one memory video stream: it fails once its stream
/// was reset or lost, and gives its stream's place back when dropped.
struct MemoryVideoRecv {
    inner: DuplexStream,
    reset: Arc<AtomicBool>,
    _place: OwnedSemaphorePermit,
}

fn reset_error() -> std::io::Error {
    std::io::Error::from(std::io::ErrorKind::ConnectionReset)
}

impl AsyncRead for MemoryVideoRecv {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let this = self.get_mut();
        if this.reset.load(Ordering::Acquire) {
            return Poll::Ready(Err(reset_error()));
        }
        let before = buf.filled().len();
        ready!(Pin::new(&mut this.inner).poll_read(cx, buf))?;
        if buf.filled().len() == before && this.reset.load(Ordering::Acquire) {
            return Poll::Ready(Err(reset_error()));
        }
        Poll::Ready(Ok(()))
    }
}
