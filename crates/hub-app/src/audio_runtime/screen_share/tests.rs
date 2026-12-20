//! Screen sharing between share hubs over in-process carriers, on a paused
//! clock. Each test device is a runtime serving its own view of one call and
//! linked to the others by pairs of memory carriers: a carrier's controls go
//! straight to the other device's inbox, its frames on in-memory streams. A
//! test can cut a link, stall it (every frame on it is lost), block it
//! (opening a frame's stream never completes), show it relayed, or make it a
//! long path: each frame's stream arrives a one-way delay after it opens,
//! and at most `STREAM_MAX_UNI_STREAMS` of them are open at once, each
//! giving its place back a one-way delay after its reader is done, as the
//! far end's QUIC stream credit does. A "raw" peer is played by the test
//! itself, to send what no honest device sends.
//!
//! The encoder is synthetic: a task that pushes frames at a frame rate, a
//! keyframe first and then only when the share asks for one or dropped a
//! frame, and logs what the share tells it. So is the sound: a tone pushed
//! every 20 ms, and a viewer's mix that takes the stream's sound every 20 ms
//! as a voice session does.

mod control;
mod draw;
mod freeze;
mod upload_capacity;

use std::{
    collections::{BTreeMap, BTreeSet},
    pin::Pin,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    task::{Context, Poll},
    time::Duration,
};

use hub_audio::{PlayoutSource, StreamAudioEncoder};
use hub_core::{
    ids::{AccountId, AudioSessionId, RoomChannelId, RoomId},
    limits::STREAM_MAX_UNI_STREAMS,
    video_media::{
        EncryptedVideoFrame, ReparentReason, SignedVideoFrame, StreamChild, StreamControl,
        StreamInfo, StreamParent, StreamPeer, StreamProgress, StreamSubscribe,
        StreamSubscribeExtensions, TrackKind, VideoDecoders,
    },
    voice_state::VoiceJoinId,
    wire::AudioCodecProfile,
};
use hub_crypto::{DeviceKeyBundle, OsEntropy};
use hub_net::{
    HubTransportPath, ScopedRecvStream,
    voice_link::{VideoSend, VideoSendStream, VoiceLinkStats, write_video_frame},
};
use tokio::{
    io::{AsyncRead, AsyncWrite, DuplexStream, ReadBuf},
    runtime::Handle,
    sync::{Mutex as TokioMutex, OwnedSemaphorePermit, Semaphore, mpsc, watch},
    task::JoinHandle,
    time::{Instant, MissedTickBehavior, interval, sleep, timeout},
};

use super::{
    EncodedVideoFrame, EncoderTargets, LiveViewer, PushOutcome, RelaySettings, ScreenShareError,
    ScreenShareRuntime, ScreenShareState, ShareBestFor, ShareEnd, ShareFrameRate, ShareQuality,
    ShareResolution, ShareScope, ShareScopeKey, ShareSettings, SharerEvent, SharerNotice,
    StreamAudioFrame, StreamSettings, ViewerEvent, ViewerFrame, ViewerNotice, WatchAsk, WatchEnd,
    WatchParent, WatchSession,
    carrier::{CarrierError, CarrierFuture, CarrierPeer, FrameLane, StreamCarrier, StreamInbox},
    frame::ShareFrame,
    keys::{LinkKeys, VideoSealer},
};
use crate::audio_runtime::runtime_time_ms;

const ROOM: RoomId = RoomId::from_bytes([0x51; 32]);
const CHANNEL: RoomChannelId = RoomChannelId::from_bytes([0x52; 32]);
/// Most tests exercise the screen track unless they say camera.
const TRACK: hub_core::video_media::TrackKind = hub_core::video_media::TrackKind::SCREEN;

fn info_control(track: hub_core::video_media::TrackKind, info: StreamInfo) -> StreamControl {
    StreamControl::Info { track, info }
}
fn parent_control(track: hub_core::video_media::TrackKind, parent: StreamParent) -> StreamControl {
    StreamControl::Parent { track, parent }
}
fn child_control(track: hub_core::video_media::TrackKind, child: StreamChild) -> StreamControl {
    StreamControl::Child { track, child }
}
fn progress_control(
    track: hub_core::video_media::TrackKind,
    progress: StreamProgress,
) -> StreamControl {
    StreamControl::Progress { track, progress }
}

fn stream_info(generation: u64, sound: bool) -> StreamInfo {
    StreamInfo {
        generation,
        sound,
        encodings: hub_core::bounded::BoundedVec::new(vec![hub_core::video_media::EncodingInfo {
            id: 0,
            codec: AudioCodecProfile::H264_ANNEXB,
            width: 1_280,
            height: 720,
            fps: 30,
            bitrate_kbps: 2_500,
            temporal_layers: 0,
            ext: Default::default(),
        }])
        .unwrap(),
        ext: Default::default(),
    }
}
/// Bound on waiting for what a share delivers.
const BOUND: Duration = Duration::from_secs(30);
/// An upload that feeds eight children of any test stream.
const WIDE_UPLOAD: u64 = 100_000_000;
/// An upload that feeds one 1080p30 child directly.
const NARROW_UPLOAD: u64 = 4_000_000;

static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn relay(upload_estimate_bps: u64) -> RelaySettings {
    RelaySettings {
        help_relay: true,
        privacy_mode: false,
        upload_estimate_bps,
    }
}

fn settings(codec: AudioCodecProfile) -> ShareSettings {
    ShareSettings {
        quality: ShareQuality {
            resolution: ShareResolution::P1080,
            frame_rate: ShareFrameRate::Fps30,
            best_for: ShareBestFor::Motion,
        },
        stream: StreamSettings {
            codec,
            width: 1_920,
            height: 1_080,
            fps: 30,
            audio: false,
            source: hub_core::video_media::TrackKind::SCREEN,
            low: false,
        },
    }
}

/// A camera share whose encoder makes the low encoding or only the main one.
fn camera_settings(low: bool) -> ShareSettings {
    let mut settings = settings(AudioCodecProfile::H264_ANNEXB);
    settings.quality.resolution = ShareResolution::P720;
    settings.stream.source = hub_core::video_media::TrackKind::CAMERA;
    settings.stream.low = low;
    settings
}

/// Pushes `count` camera frames of `encoding`, one every millisecond, with a
/// keyframe where `keyframe` says the sequence is one.
async fn push_camera_frames(
    node: &Node,
    encoding: u8,
    first: u64,
    count: u64,
    payload: u8,
    keyframe: impl Fn(u64) -> bool,
) {
    for sequence in first..first + count {
        let frame = EncodedVideoFrame {
            track: TrackKind::CAMERA,
            encoding,
            temporal: 0,
            keyframe: keyframe(sequence),
            capture_timestamp_us: sequence,
            capture_unix_us: 0,
            codec: AudioCodecProfile::H264_ANNEXB,
            payload: vec![payload; 1_000],
        };
        let _ = node.runtime.push_frame(frame).expect("the camera is live");
        sleep(Duration::from_millis(1)).await;
    }
}

fn both() -> VideoDecoders {
    VideoDecoders::H264_ANNEXB | VideoDecoders::VP8
}

fn subscribe_control(track: TrackKind) -> StreamControl {
    StreamControl::Subscribe {
        track,
        request: StreamSubscribe {
            encoding: Some(0),
            max_temporal: 0,
            decoders: both(),
            max_height: 0,
            ext: StreamSubscribeExtensions::default(),
        },
    }
}

/// Where a memory end's controls go.
enum Sink {
    Pending,
    Hub(StreamInbox),
    Raw(mpsc::UnboundedSender<StreamControl>),
}

/// How the frames a memory end sends fare.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Flow {
    Open,
    /// Every frame is lost on the way.
    Stalled,
    /// Opening a frame's stream never completes.
    Blocked,
}

/// One device's end of a memory link (see the module doc).
struct MemoryEnd {
    peer: CarrierPeer,
    session: AudioSessionId,
    sink: Mutex<Sink>,
    streams_out: mpsc::UnboundedSender<ScopedRecvStream>,
    streams_in: TokioMutex<mpsc::UnboundedReceiver<ScopedRecvStream>>,
    flow: Mutex<Flow>,
    path: Mutex<HubTransportPath>,
    long_path: Mutex<Option<LongPath>>,
    down: AtomicBool,
    /// Every stream control this end sent, as it went out.
    sent: Mutex<Vec<StreamControl>>,
}

/// A memory end's long path (see the module doc).
#[derive(Clone)]
struct LongPath {
    one_way: Duration,
    /// The places the far end lets this end's frame streams hold.
    places: Arc<Semaphore>,
}

impl MemoryEnd {
    /// The two ends of one link between `a` and `b`: `a`'s, then `b`'s.
    fn pair(a: CarrierPeer, b: CarrierPeer) -> (Arc<Self>, Arc<Self>) {
        let session = NEXT_SESSION.fetch_add(1, Ordering::Relaxed);
        let mut session_bytes = [0x77_u8; 16];
        session_bytes[..8].copy_from_slice(&session.to_le_bytes());
        let session = AudioSessionId::from_bytes(session_bytes);
        let (a_out, b_in) = mpsc::unbounded_channel();
        let (b_out, a_in) = mpsc::unbounded_channel();
        let end = |peer, streams_out, streams_in| {
            Arc::new(Self {
                peer,
                session,
                sink: Mutex::new(Sink::Pending),
                streams_out,
                streams_in: TokioMutex::new(streams_in),
                flow: Mutex::new(Flow::Open),
                path: Mutex::new(HubTransportPath::Direct),
                long_path: Mutex::new(None),
                down: AtomicBool::new(false),
                sent: Mutex::new(Vec::new()),
            })
        };
        (end(b, a_out, a_in), end(a, b_out, b_in))
    }

    fn set_flow(&self, flow: Flow) {
        *lock(&self.flow) = flow;
    }

    fn set_path(&self, path: HubTransportPath) {
        *lock(&self.path) = path;
    }

    /// Every stream control this end sent, in order.
    fn sent_controls(&self) -> Vec<StreamControl> {
        lock(&self.sent).clone()
    }

    /// Sends `control` into the peer's hub, as this end's link would.
    fn deliver(&self, control: StreamControl) {
        if let Sink::Hub(inbox) = &*lock(&self.sink) {
            inbox.deliver(control);
        }
    }

    /// Sends this end's frame streams over a long path of `one_way` delay.
    fn set_long_path(&self, one_way: Duration) {
        *lock(&self.long_path) = Some(LongPath {
            one_way,
            places: Arc::new(Semaphore::new(STREAM_MAX_UNI_STREAMS as usize)),
        });
    }
}

impl StreamCarrier for MemoryEnd {
    fn peer(&self) -> CarrierPeer {
        self.peer
    }

    fn video_session_id(&self) -> AudioSessionId {
        self.session
    }

    fn send_control(&self, control: StreamControl) -> CarrierFuture<'_, Result<(), CarrierError>> {
        lock(&self.sent).push(control.clone());
        let sent = !self.down.load(Ordering::Acquire)
            && match &*lock(&self.sink) {
                Sink::Pending => true,
                Sink::Hub(inbox) => {
                    inbox.deliver(control);
                    true
                }
                Sink::Raw(raw) => raw.send(control).is_ok(),
            };
        Box::pin(async move {
            if sent {
                Ok(())
            } else {
                Err(CarrierError::ControlClosed)
            }
        })
    }

    fn send_video_key(
        &self,
        grant: hub_core::audio_media::SignedMediaKeyGrant,
    ) -> CarrierFuture<'_, Result<(), CarrierError>> {
        let sent = !self.down.load(Ordering::Acquire)
            && match &*lock(&self.sink) {
                Sink::Pending => true,
                Sink::Hub(inbox) => {
                    inbox.deliver_video_key(grant);
                    true
                }
                Sink::Raw(_) => false,
            };
        Box::pin(async move {
            if sent {
                Ok(())
            } else {
                Err(CarrierError::ControlClosed)
            }
        })
    }

    /// Every stream's bytes go at once, whatever its lane.
    fn open_frame_stream(
        &self,
        _lane: FrameLane,
    ) -> CarrierFuture<'_, Result<VideoSendStream, CarrierError>> {
        Box::pin(async move {
            if self.down.load(Ordering::Acquire) {
                return Err(CarrierError::ControlClosed);
            }
            let flow = *lock(&self.flow);
            match flow {
                Flow::Blocked => {
                    std::future::pending::<Result<VideoSendStream, CarrierError>>().await
                }
                Flow::Stalled => Ok(Box::new(TestSend(None)) as VideoSendStream),
                Flow::Open => {
                    let (write, read) = tokio::io::duplex(1 << 20);
                    let long_path = lock(&self.long_path).clone();
                    match long_path {
                        None => {
                            let read: ScopedRecvStream = Box::pin(read);
                            self.streams_out
                                .send(read)
                                .map_err(|_| CarrierError::ControlClosed)?;
                        }
                        Some(LongPath { one_way, places }) => {
                            let place = places
                                .acquire_owned()
                                .await
                                .map_err(|_| CarrierError::ControlClosed)?;
                            let read: ScopedRecvStream = Box::pin(DistantRecv {
                                inner: read,
                                place: Some(place),
                                one_way,
                            });
                            let streams_out = self.streams_out.clone();
                            tokio::spawn(async move {
                                sleep(one_way).await;
                                let _ = streams_out.send(read);
                            });
                        }
                    }
                    Ok(Box::new(TestSend(Some(write))) as VideoSendStream)
                }
            }
        })
    }

    fn accept_frame_stream(&self) -> CarrierFuture<'_, Result<ScopedRecvStream, CarrierError>> {
        Box::pin(async move {
            self.streams_in
                .lock()
                .await
                .recv()
                .await
                .ok_or(CarrierError::ControlClosed)
        })
    }

    fn stats(&self) -> VoiceLinkStats {
        VoiceLinkStats {
            path: *lock(&self.path),
            rtt: Some(Duration::from_millis(20)),
            congestion_window_bytes: None,
            lost_packets: 0,
            sent_bytes: 0,
        }
    }
}

/// The reading end of a frame's stream over a long path: it gives its
/// stream's place back a one-way delay after it is dropped.
struct DistantRecv {
    inner: DuplexStream,
    place: Option<OwnedSemaphorePermit>,
    one_way: Duration,
}

impl AsyncRead for DistantRecv {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_read(cx, buf)
    }
}

impl Drop for DistantRecv {
    fn drop(&mut self) {
        let place = self.place.take();
        let one_way = self.one_way;
        // Without a runtime, as one shuts down, the place goes back at once.
        if let Ok(runtime) = Handle::try_current() {
            runtime.spawn(async move {
                sleep(one_way).await;
                drop(place);
            });
        }
    }
}

/// A frame's stream on a memory link; `None` fails writes with BrokenPipe.
struct TestSend(Option<DuplexStream>);

fn broken_pipe() -> std::io::Error {
    std::io::Error::from(std::io::ErrorKind::BrokenPipe)
}

impl AsyncWrite for TestSend {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        match &mut self.get_mut().0 {
            Some(inner) => Pin::new(inner).poll_write(cx, buf),
            None => Poll::Ready(Err(broken_pipe())),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match &mut self.get_mut().0 {
            Some(inner) => Pin::new(inner).poll_flush(cx),
            None => Poll::Ready(Err(broken_pipe())),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match &mut self.get_mut().0 {
            Some(inner) => Pin::new(inner).poll_shutdown(cx),
            None => Poll::Ready(Err(broken_pipe())),
        }
    }
}

impl VideoSend for TestSend {
    fn reset(&mut self) {
        self.0 = None;
    }
}

/// One test device: a runtime serving its view of the call.
struct Node {
    runtime: Arc<ScreenShareRuntime>,
    device: Arc<DeviceKeyBundle>,
    peer: StreamPeer,
    key: ShareScopeKey,
    /// Its link to each peer: the link's number at its hub, and its end.
    links: Mutex<BTreeMap<StreamPeer, (u64, Arc<MemoryEnd>)>>,
    /// The linked peers whose current channel mask holds `STREAM`, as the
    /// voice manager hands them over (P-ROLE-PERMISSIONS-2): every linked
    /// peer, as every member of these calls may go live.
    streams: Mutex<BTreeSet<StreamPeer>>,
}

impl Node {
    fn new(index: u8, relay: RelaySettings) -> Self {
        Self::build(index, relay, None)
    }

    /// A device whose share can be controlled: its monitor is 1,000 x 500 at
    /// (100, 200), and its injection lands in the returned fake.
    fn new_controlled(index: u8, relay: RelaySettings) -> (Self, Arc<super::FakeInjector>) {
        let (node, injector, _) = Self::new_controlled_with_idle(index, relay);
        (node, injector)
    }

    /// A controllable device, with the fake local-input clock too, so a test
    /// can see when the hardware hooks are live.
    fn new_controlled_with_idle(
        index: u8,
        relay: RelaySettings,
    ) -> (Self, Arc<super::FakeInjector>, Arc<super::FakeIdle>) {
        let injector = Arc::new(super::FakeInjector::new());
        let windows = Arc::new(super::FakeWindows::default());
        let idle = Arc::new(super::FakeIdle::default());
        let node = Self::build(
            index,
            relay,
            Some((
                Arc::clone(&injector),
                Arc::clone(&windows),
                Arc::clone(&idle),
            )),
        );
        node.runtime.control().set_monitor(Some(super::MonitorRect {
            x: 100,
            y: 200,
            width: 1_000,
            height: 500,
        }));
        (node, injector, idle)
    }

    fn build(
        index: u8,
        relay: RelaySettings,
        control: Option<(
            Arc<super::FakeInjector>,
            Arc<super::FakeWindows>,
            Arc<super::FakeIdle>,
        )>,
    ) -> Self {
        let device = Arc::new(DeviceKeyBundle::generate(1, &mut OsEntropy).expect("a device"));
        let mark = index.wrapping_add(1);
        let peer = StreamPeer {
            account_id: AccountId::from_bytes([mark; 32]),
            device_id: device.device_id(),
        };
        let key = ShareScopeKey::Space {
            room_id: ROOM,
            channel_id: CHANNEL,
            join_id: VoiceJoinId::from_bytes([mark; 16]),
        };
        let runtime = Arc::new(ScreenShareRuntime::default());
        if let Some((injector, windows, idle)) = control {
            runtime.set_control_backend(injector, windows, idle);
        }
        runtime.set_relay_settings(relay);
        runtime.enter(ShareScope {
            key,
            local: peer,
            device: Arc::clone(&device),
            room_id: ROOM,
            channel_id: CHANNEL,
            relay_tree: true,
            may_share: true,
            on_live: Arc::new(|_| {}),
            control: Arc::new(super::RemoteControl::unsupported()),
        });
        Self {
            runtime,
            device,
            peer,
            key,
            links: Mutex::new(BTreeMap::new()),
            streams: Mutex::new(BTreeSet::new()),
        }
    }

    /// Links to `peer` as the voice manager does: `peer`'s standing may
    /// stream in the channel, so its stream is watched and relayed.
    fn link_streamer(&self, peer: StreamPeer) {
        let mut streams = lock(&self.streams);
        streams.insert(peer);
        self.runtime
            .set_stream_permissions(self.key, streams.clone());
    }

    fn carrier_peer(&self) -> CarrierPeer {
        carrier_peer(self.peer, &self.device)
    }

    /// This device's end of its link to `peer`.
    fn end_to(&self, peer: &Node) -> Arc<MemoryEnd> {
        Arc::clone(&lock(&self.links)[&peer.peer].1)
    }

    fn state(&self) -> ScreenShareState {
        self.runtime.state.borrow().clone()
    }

    fn block(&self, blocked: &[&Node]) {
        let accounts: BTreeSet<AccountId> =
            blocked.iter().map(|node| node.peer.account_id).collect();
        self.runtime.set_blocked(self.key, accounts);
    }

    async fn watch(&self, sharer: &Node) -> WatchSession {
        self.watch_track(sharer, TrackKind::SCREEN).await
    }

    async fn watch_track(&self, sharer: &Node, track: TrackKind) -> WatchSession {
        self.runtime
            .watch(sharer.peer, track, both(), WatchAsk::MAIN)
            .await
            .expect("the watch starts")
    }

    async fn watch_track_asking(
        &self,
        sharer: &Node,
        track: TrackKind,
        ask: WatchAsk,
    ) -> WatchSession {
        self.runtime
            .watch(sharer.peer, track, both(), ask)
            .await
            .expect("the watch starts")
    }
}

fn carrier_peer(peer: StreamPeer, device: &DeviceKeyBundle) -> CarrierPeer {
    CarrierPeer {
        peer,
        device_generation: device.generation(),
        signing_public_key: device.signing_key().public_key(),
        encryption_public_key: device.encryption_key().public_key(),
    }
}

/// Links `a` and `b`.
fn connect(a: &Node, b: &Node) {
    let (a_end, b_end) = MemoryEnd::pair(a.carrier_peer(), b.carrier_peer());
    let a_carrier: Arc<dyn StreamCarrier> = a_end.clone();
    let b_carrier: Arc<dyn StreamCarrier> = b_end.clone();
    let (a_serial, a_inbox) = a
        .runtime
        .attach_link(a.key, a_carrier, false)
        .expect("A serves its call");
    let (b_serial, b_inbox) = b
        .runtime
        .attach_link(b.key, b_carrier, false)
        .expect("B serves its call");
    *lock(&a_end.sink) = Sink::Hub(b_inbox);
    *lock(&b_end.sink) = Sink::Hub(a_inbox);
    lock(&a.links).insert(b.peer, (a_serial, a_end));
    lock(&b.links).insert(a.peer, (b_serial, b_end));
    a.link_streamer(b.peer);
    b.link_streamer(a.peer);
}

/// Links every pair of `nodes`.
fn mesh(nodes: &[&Node]) {
    for (index, a) in nodes.iter().enumerate() {
        for b in &nodes[index + 1..] {
            connect(a, b);
        }
    }
}

/// Cuts the link between `a` and `b`, as a leave, kick or revoke does.
fn disconnect(a: &Node, b: &Node) {
    cut_link(a, b, false);
}

fn cut_link(a: &Node, b: &Node, interrupted: bool) {
    for (node, other) in [(a, b), (b, a)] {
        if let Some((serial, end)) = lock(&node.links).remove(&other.peer) {
            end.down.store(true, Ordering::Release);
            if interrupted {
                node.runtime.interrupt_link(node.key, serial);
            } else {
                node.runtime.detach_link(node.key, serial);
            }
        }
    }
}

/// `node` leaves the call: every link of it is cut.
fn leave(node: &Node, everyone: &[&Node]) {
    for other in everyone {
        if other.peer != node.peer {
            disconnect(node, other);
        }
    }
}

/// What a synthetic encoder was told.
#[derive(Default)]
struct EncoderLog {
    keyframes_wanted: usize,
    targets: Vec<EncoderTargets>,
    notices: Vec<SharerNotice>,
    /// How many audience lists the share sent.
    viewer_lists: usize,
    /// Every drawers list the share sent, and every stroke it showed.
    drawers: Vec<super::Drawers>,
    strokes: Vec<super::DrawnStroke>,
    /// Every control state the share sent and every control end.
    controls: Vec<(super::Controls, super::ControlAvailability)>,
    control_ends: Vec<super::ControlEnd>,
    control_blocked: Vec<super::ControlBlocked>,
    ended: Option<ShareEnd>,
}

/// A synthetic encoder (see the module doc).
struct Encoder {
    log: Arc<Mutex<EncoderLog>>,
    /// Moves at every event the share sends it.
    events_seen: watch::Receiver<u64>,
    _task: JoinHandle<()>,
}

impl Encoder {
    /// Pushes `bytes`-byte frames at `fps` into `node`'s share, whose events
    /// are `events`.
    fn start(node: &Node, events: mpsc::Receiver<SharerEvent>, fps: u64, bytes: usize) -> Self {
        Self::spawn(node, events, fps, bytes, None, None)
    }

    /// A synthetic encoder for `track`, beside any other publication.
    fn start_track(
        node: &Node,
        events: mpsc::Receiver<SharerEvent>,
        fps: u64,
        bytes: usize,
        track: TrackKind,
    ) -> Self {
        Self::spawn(node, events, fps, bytes, None, Some(track))
    }

    /// As [`Self::start`], and a keyframe every `keyframe_every` frames too,
    /// as a real encoder's keyframe interval makes.
    fn with_keyframe_every(
        node: &Node,
        events: mpsc::Receiver<SharerEvent>,
        fps: u64,
        bytes: usize,
        keyframe_every: u64,
    ) -> Self {
        Self::spawn(node, events, fps, bytes, Some(keyframe_every), None)
    }

    fn spawn(
        node: &Node,
        mut events: mpsc::Receiver<SharerEvent>,
        fps: u64,
        bytes: usize,
        keyframe_every: Option<u64>,
        track: Option<TrackKind>,
    ) -> Self {
        let runtime = Arc::clone(&node.runtime);
        let track = track.unwrap_or_else(|| {
            node.state()
                .live
                .keys()
                .next()
                .copied()
                .unwrap_or(TrackKind::SCREEN)
        });
        let log = Arc::new(Mutex::new(EncoderLog::default()));
        let written = Arc::clone(&log);
        let (seen, events_seen) = watch::channel(0_u64);
        let task = tokio::spawn(async move {
            let mut ticks = interval(Duration::from_millis(1_000 / fps));
            ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
            let mut keyframe = true;
            let mut captured = 0_u64;
            loop {
                tokio::select! {
                    event = events.recv() => {
                        let Some(event) = event else {
                            return;
                        };
                        let ended = {
                            let mut log = lock(&written);
                            match event {
                                SharerEvent::KeyframeWanted { .. } => {
                                    log.keyframes_wanted += 1;
                                    keyframe = true;
                                }
                                SharerEvent::Targets(targets) => log.targets.push(targets),
                                SharerEvent::Notice(notice) => log.notices.push(notice),
                                SharerEvent::Viewers(_) => log.viewer_lists += 1,
                                SharerEvent::Drawers(drawers) => log.drawers.push(drawers),
                                SharerEvent::Stroke(stroke) => log.strokes.push(stroke),
                                SharerEvent::Controls {
                                    controls,
                                    availability,
                                } => log.controls.push((controls, availability)),
                                SharerEvent::ControlEnded(reason) => log.control_ends.push(reason),
                                SharerEvent::ControlBlocked(reason) => {
                                    log.control_blocked.push(reason);
                                }
                                SharerEvent::Ended(end) => log.ended = Some(end),
                            }
                            log.ended.is_some()
                        };
                        seen.send_modify(|count| *count += 1);
                        if ended {
                            return;
                        }
                    }
                    _ = ticks.tick() => {
                        captured += 1;
                        if keyframe_every.is_some_and(|every| captured.is_multiple_of(every)) {
                            keyframe = true;
                        }
                        let frame = EncodedVideoFrame {
                            track,
                            encoding: 0,
                            temporal: 0,
                            keyframe,
                            capture_timestamp_us: captured,
                            capture_unix_us: 0,
                            codec: AudioCodecProfile::H264_ANNEXB,
                            payload: vec![0x5a; bytes],
                        };
                        match runtime.push_frame(frame) {
                            Ok(PushOutcome::Accepted) => keyframe = false,
                            Ok(PushOutcome::Dropped) => keyframe = true,
                            Err(_) => {}
                        }
                    }
                }
            }
        });
        Self {
            log,
            events_seen,
            _task: task,
        }
    }

    fn keyframes_wanted(&self) -> usize {
        lock(&self.log).keyframes_wanted
    }

    fn ended(&self) -> Option<ShareEnd> {
        lock(&self.log).ended
    }

    fn noticed(&self, notice: SharerNotice) -> bool {
        lock(&self.log).notices.contains(&notice)
    }

    fn bitrate(&self) -> Option<u32> {
        lock(&self.log)
            .targets
            .last()
            .map(|targets| targets.bitrate_bps)
    }

    fn resolution(&self) -> Option<ShareResolution> {
        lock(&self.log)
            .targets
            .last()
            .map(|targets| targets.resolution)
    }
}

/// `node` goes live, a 30 fps encoder of `bytes`-byte frames behind it.
async fn go_live(node: &Node, bytes: usize) -> (u64, Encoder) {
    go_live_at(node, 30, bytes).await
}

async fn go_live_at(node: &Node, fps: u64, bytes: usize) -> (u64, Encoder) {
    go_live_track_at(node, TrackKind::SCREEN, fps, bytes).await
}

/// `node` goes live on `track`, a 30 fps encoder of `bytes`-byte frames
/// behind it.
async fn go_live_track(node: &Node, track: TrackKind, bytes: usize) -> (u64, Encoder) {
    go_live_track_at(node, track, 30, bytes).await
}

async fn go_live_track_at(node: &Node, track: TrackKind, fps: u64, bytes: usize) -> (u64, Encoder) {
    let mut settings = settings(AudioCodecProfile::H264_ANNEXB);
    settings.stream.source = track;
    settings.stream.low = track.is_camera();
    let share = node
        .runtime
        .start(settings)
        .await
        .expect("the share starts");
    let encoder = Encoder::start_track(node, share.events, fps, bytes, track);
    (share.generation, encoder)
}

/// Events a watch read by [`keeping_up`] holds for the test.
const KEPT_EVENTS: usize = 4_096;

/// `watch` read as its events come, as an application that keeps up with
/// its stream does; the test reads them from the returned session at its
/// own pace. An application that stops reading makes its viewer skip to a
/// keyframe, which a test counting keyframes must not see.
fn keeping_up(mut watch: WatchSession) -> WatchSession {
    let (kept, events) = mpsc::channel(KEPT_EVENTS);
    tokio::spawn(async move {
        while let Some(event) = watch.events.recv().await {
            if kept.send(event).await.is_err() {
                return;
            }
        }
    });
    WatchSession {
        id: watch.id,
        sharer: watch.sharer,
        events,
    }
}

async fn next_event(watch: &mut WatchSession) -> ViewerEvent {
    timeout(BOUND, watch.events.recv())
        .await
        .expect("an event in time")
        .expect("the watch runs")
}

/// The next frame `watch` decodes.
async fn next_frame(watch: &mut WatchSession) -> ViewerFrame {
    loop {
        match next_event(watch).await {
            ViewerEvent::Frame(frame) => return frame,
            ViewerEvent::Ended(end) => panic!("the watch ended: {end:?}"),
            ViewerEvent::Info(_)
            | ViewerEvent::Notice(_)
            | ViewerEvent::Serving(_)
            | ViewerEvent::Draw(_)
            | ViewerEvent::Stroke(_)
            | ViewerEvent::Control(_) => {}
        }
    }
}

/// Waits until `watch` hears it is catching up on another encoding.
async fn catching_up(watch: &mut WatchSession) {
    loop {
        match next_event(watch).await {
            ViewerEvent::Notice(ViewerNotice::CatchingUp) => return,
            ViewerEvent::Ended(end) => panic!("the watch ended: {end:?}"),
            _ => {}
        }
    }
}

/// The next keyframe `watch` decodes after `sequence`.
async fn keyframe_after(watch: &mut WatchSession, sequence: u64) -> ViewerFrame {
    loop {
        let frame = next_frame(watch).await;
        if frame.keyframe && frame.sequence > sequence {
            return frame;
        }
    }
}

/// How `watch` ends.
async fn ended(watch: &mut WatchSession) -> WatchEnd {
    loop {
        if let ViewerEvent::Ended(end) = next_event(watch).await {
            return end;
        }
    }
}

/// Whether `watch` gets `notice` before it ends or the bound passes.
async fn notified(watch: &mut WatchSession, notice: ViewerNotice) -> bool {
    loop {
        match next_event(watch).await {
            ViewerEvent::Notice(got) if got == notice => return true,
            ViewerEvent::Ended(_) => return false,
            _ => {}
        }
    }
}

/// Waits until `node`'s state satisfies `done`.
async fn until_state(node: &Node, done: impl Fn(&ScreenShareState) -> bool) {
    let mut state = node.runtime.state.subscribe();
    timeout(BOUND, state.wait_for(|value| done(value)))
        .await
        .expect("the state in time")
        .expect("the state follows");
}

/// Waits until `encoder` satisfies `done`, looking again at each event the
/// share sends it.
async fn until_encoder(encoder: &Encoder, done: impl Fn(&Encoder) -> bool) {
    let mut seen = encoder.events_seen.clone();
    timeout(BOUND, async {
        while !done(encoder) {
            seen.changed().await.expect("the encoder runs");
        }
    })
    .await
    .unwrap_or_else(|error| {
        panic!(
            "the encoder saw it in time: {error}; current bitrate {:?}; targets {:?}",
            encoder.bitrate(),
            lock(&encoder.log).targets
        )
    });
}

/// Where the share in `state` placed `viewer`, if it did.
fn placement_in(state: &ScreenShareState, viewer: &Node) -> Option<LiveViewer> {
    state
        .live
        .get(&TRACK)?
        .viewers
        .iter()
        .copied()
        .find(|live| live.peer == viewer.peer)
}

/// Where `sharer` placed `viewer` now.
fn placement(sharer: &Node, viewer: &Node) -> Option<LiveViewer> {
    placement_in(&sharer.state(), viewer)
}

fn placed_in(state: &ScreenShareState, viewer: &Node, parent: Option<&Node>, depth: u8) -> bool {
    placement_in(state, viewer)
        == Some(LiveViewer {
            peer: viewer.peer,
            parent: parent.map(|node| node.peer),
            depth,
        })
}

/// A share's watcher, what waited dropped: its next frames come in order.
async fn in_order(watch: &mut WatchSession, count: usize) {
    while watch.events.try_recv().is_ok() {}
    let mut last = next_frame(watch).await.sequence;
    for _ in 0..count {
        let frame = next_frame(watch).await;
        assert_eq!(
            frame.sequence,
            last + 1,
            "frames come in order, none missing"
        );
        last = frame.sequence;
    }
}

#[tokio::test(start_paused = true)]
async fn a_viewer_gets_the_stream_in_order_from_a_keyframe_within_a_second() {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let viewer = Node::new(1, relay(WIDE_UPLOAD));
    connect(&sharer, &viewer);
    let (generation, _encoder) = go_live(&sharer, 2_000).await;
    // The share runs a while before anyone watches; its peers hear of it.
    sleep(Duration::from_secs(2)).await;
    until_state(&viewer, |state| {
        state
            .streams
            .get(&(sharer.peer, TRACK))
            .is_some_and(|info| info.generation == generation)
    })
    .await;

    let asked = Instant::now();
    let mut watch = viewer.watch(&sharer).await;
    match next_event(&mut watch).await {
        ViewerEvent::Info(info) => {
            assert_eq!(info.generation, generation);
            assert_eq!(info.codec(), Some(AudioCodecProfile::H264_ANNEXB));
            assert_eq!(
                (info.width(), info.height(), info.fps()),
                (Some(1_920), Some(1_080), Some(30))
            );
        }
        other => panic!("the stream info comes first, not {other:?}"),
    }
    let first = next_frame(&mut watch).await;
    assert!(first.keyframe, "a viewer starts at a keyframe");
    assert!(asked.elapsed() <= Duration::from_secs(1));
    assert_eq!(first.codec, AudioCodecProfile::H264_ANNEXB);
    assert_eq!(first.payload, vec![0x5a; 2_000]);
    in_order(&mut watch, 30).await;

    until_state(&sharer, |state| {
        state.live.get(&TRACK).is_some_and(|live| {
            live.viewers
                == [LiveViewer {
                    peer: viewer.peer,
                    parent: None,
                    depth: 1,
                }]
        })
    })
    .await;
    assert!(viewer.state().watching.contains(&(sharer.peer, TRACK)));
}

#[tokio::test(start_paused = true)]
async fn a_camera_share_is_announced_and_watched_as_a_camera() {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let viewer = Node::new(1, relay(WIDE_UPLOAD));
    connect(&sharer, &viewer);
    let camera = camera_settings(true);
    let share = sharer
        .runtime
        .start(camera)
        .await
        .expect("the camera starts");
    let _encoder = Encoder::start(&sharer, share.events, 15, 1_000);
    until_state(&viewer, |state| {
        state
            .streams
            .get(&(sharer.peer, hub_core::video_media::TrackKind::CAMERA))
            .is_some_and(|info| info.generation == share.generation)
    })
    .await;
    let mut watch = viewer.watch_track(&sharer, TrackKind::CAMERA).await;
    match next_event(&mut watch).await {
        ViewerEvent::Info(info) => assert_eq!(info.generation, share.generation),
        other => panic!("the stream info comes first, not {other:?}"),
    }
    assert!(next_frame(&mut watch).await.keyframe);
}

#[tokio::test(start_paused = true)]
async fn a_camera_main_follows_the_tallest_tile() {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let small = Node::new(1, relay(WIDE_UPLOAD));
    let tall = Node::new(2, relay(WIDE_UPLOAD));
    connect(&sharer, &small);
    connect(&sharer, &tall);
    let share = sharer
        .runtime
        .start(camera_settings(true))
        .await
        .expect("the camera starts");
    let encoder = Encoder::start(&sharer, share.events, 15, 1_000);
    until_encoder(&encoder, |encoder| {
        encoder.resolution() == Some(ShareResolution::P720)
    })
    .await;

    // A small tile lowers the main encoding to 640 x 360 at half its 600 kbit/s
    // target.
    let mut small_watch = small
        .watch_track_asking(
            &sharer,
            TrackKind::CAMERA,
            WatchAsk {
                max_height: 360,
                ..WatchAsk::MAIN
            },
        )
        .await;
    assert!(matches!(
        next_event(&mut small_watch).await,
        ViewerEvent::Info(_)
    ));
    until_encoder(&encoder, |encoder| {
        encoder.resolution() == Some(ShareResolution::P360)
    })
    .await;
    assert_eq!(encoder.bitrate(), Some(300_000));

    // A tall tile asks for 720p again; the change waits for the ten-second
    // size-change limit.
    let mut tall_watch = tall
        .watch_track_asking(
            &sharer,
            TrackKind::CAMERA,
            WatchAsk {
                max_height: 720,
                ..WatchAsk::MAIN
            },
        )
        .await;
    assert!(matches!(
        next_event(&mut tall_watch).await,
        ViewerEvent::Info(_)
    ));
    sleep(Duration::from_secs(10)).await;
    until_encoder(&encoder, |encoder| {
        encoder.resolution() == Some(ShareResolution::P720)
    })
    .await;
    assert_eq!(encoder.bitrate(), Some(1_250_000));
}

#[tokio::test(start_paused = true)]
async fn a_camera_without_low_serves_main_until_full_and_never_names_encoding_one() {
    // One main encoding for small tiles fits, at 240 kbit/s after every step
    // down; a second does not, even after the raises ten clean seconds bring.
    let sharer = Node::new(0, relay(400_000));
    let viewers: Vec<Node> = (1..=2)
        .map(|index| Node::new(index, relay(WIDE_UPLOAD)))
        .collect();
    for viewer in &viewers {
        connect(&sharer, viewer);
    }
    let share = sharer
        .runtime
        .start(camera_settings(false))
        .await
        .expect("the camera starts");
    let _encoder = Encoder::start(&sharer, share.events, 15, 1_000);
    until_state(&viewers[0], |state| {
        state
            .streams
            .get(&(sharer.peer, TrackKind::CAMERA))
            .is_some_and(|info| info.generation == share.generation)
    })
    .await;
    let info = viewers[0]
        .state()
        .streams
        .get(&(sharer.peer, TrackKind::CAMERA))
        .cloned()
        .expect("the camera is announced");
    let ids: Vec<u8> = info
        .encodings
        .as_slice()
        .iter()
        .map(|encoding| encoding.id)
        .collect();
    assert_eq!(
        ids,
        [0],
        "a camera without low names only its main encoding"
    );

    let mut first = keeping_up(viewers[0].watch_track(&sharer, TrackKind::CAMERA).await);
    next_frame(&mut first).await;
    let mut second = viewers[1].watch_track(&sharer, TrackKind::CAMERA).await;
    let end = timeout(BOUND, async {
        loop {
            match next_event(&mut second).await {
                ViewerEvent::Ended(end) => return end,
                ViewerEvent::Frame(_) => panic!("a viewer past the main capacity is not served"),
                _ => {}
            }
        }
    })
    .await
    .expect("the queue answers in time");
    assert_eq!(
        end,
        WatchEnd::Full,
        "a viewer past the main capacity is refused FULL"
    );
    in_order(&mut first, 10).await;
    for viewer in &viewers {
        assert!(
            !sharer
                .end_to(viewer)
                .sent_controls()
                .iter()
                .any(|control| matches!(
                    control,
                    StreamControl::Serving { serving, .. }
                        if serving.encoding == Some(1)
                )),
            "no viewer is served an encoding the publisher does not make"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_camera_without_low_serves_one_viewer_below_the_main_bitrate() {
    let sharer = Node::new(0, relay(1_000_000));
    let viewer = Node::new(1, relay(WIDE_UPLOAD));
    connect(&sharer, &viewer);
    let share = sharer
        .runtime
        .start(camera_settings(false))
        .await
        .expect("the camera starts");
    let _encoder = Encoder::start(&sharer, share.events, 15, 1_000);
    let mut watch = viewer.watch_track(&sharer, TrackKind::CAMERA).await;
    match next_event(&mut watch).await {
        ViewerEvent::Info(info) => assert!(
            info.encodings
                .as_slice()
                .iter()
                .all(|encoding| encoding.id == 0),
            "only the main encoding is announced"
        ),
        other => panic!("the stream info comes first, not {other:?}"),
    }
    next_frame(&mut watch).await;
    assert!(
        !viewer
            .end_to(&sharer)
            .sent_controls()
            .iter()
            .any(|control| matches!(
                control,
                StreamControl::Serving { serving, .. } if serving.encoding == Some(1)
            )),
        "the only viewer gets main"
    );
}

fn camera_subscribe(encoding: u8) -> StreamControl {
    StreamControl::Subscribe {
        track: TrackKind::CAMERA,
        request: StreamSubscribe {
            encoding: Some(encoding),
            max_temporal: 0,
            decoders: both(),
            max_height: 0,
            ext: StreamSubscribeExtensions::default(),
        },
    }
}

#[tokio::test(start_paused = true)]
async fn an_encoding_switch_resets_the_viewers_origin_window_and_reorder_state() {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let viewer = Node::new(1, relay(WIDE_UPLOAD));
    connect(&sharer, &viewer);
    let share = sharer
        .runtime
        .start(camera_settings(true))
        .await
        .expect("the camera starts");
    let _events = share.events;
    let mut watch = viewer.watch_track(&sharer, TrackKind::CAMERA).await;
    assert!(matches!(next_event(&mut watch).await, ViewerEvent::Info(_)));
    until_state(&sharer, |state| {
        state
            .live
            .get(&TrackKind::CAMERA)
            .is_some_and(|live| live.viewers.len() == 1)
    })
    .await;

    // Main runs to sequence 500 while the viewer watches it.
    let mut latest = 0;
    tokio::join!(
        push_camera_frames(&sharer, 0, 0, 500, 0x11, |sequence| {
            sequence.is_multiple_of(30)
        }),
        async {
            while latest < 499 {
                latest = next_frame(&mut watch).await.sequence;
            }
        }
    );

    // Low runs to sequence 200 on the publisher, which serves none of it yet.
    push_camera_frames(&sharer, 1, 0, 200, 0x22, |sequence| {
        sequence.is_multiple_of(30)
    })
    .await;
    viewer.end_to(&sharer).deliver(camera_subscribe(1));
    catching_up(&mut watch).await;

    // The first low keyframe and its followers reach the viewer, though low
    // numbers its frames from zero again.
    tokio::join!(
        push_camera_frames(&sharer, 1, 200, 30, 0x22, |sequence| sequence == 200),
        async {
            let first = next_frame(&mut watch).await;
            assert_eq!(first.sequence, 200);
            assert!(first.keyframe);
            in_order(&mut watch, 10).await;
            let mut latest = 210;
            while latest < 229 {
                latest = next_frame(&mut watch).await.sequence;
            }
        }
    );

    // And back to main, which numbers its frames from 500, not from low's.
    viewer.end_to(&sharer).deliver(camera_subscribe(0));
    catching_up(&mut watch).await;
    tokio::join!(
        push_camera_frames(&sharer, 0, 500, 30, 0x11, |sequence| sequence == 500),
        async {
            let first = next_frame(&mut watch).await;
            assert_eq!(first.sequence, 500);
            assert!(first.keyframe);
            in_order(&mut watch, 10).await;
        }
    );
}

#[tokio::test(start_paused = true)]
async fn a_low_encoding_cannot_be_withdrawn_within_a_generation() {
    let publisher = Node::new(0, relay(WIDE_UPLOAD));
    let viewer = Node::new(1, relay(WIDE_UPLOAD));
    connect(&publisher, &viewer);
    let share = publisher
        .runtime
        .start(camera_settings(true))
        .await
        .expect("the camera starts");
    let _events = share.events;
    let mut watch = viewer.watch_track(&publisher, TrackKind::CAMERA).await;
    assert!(matches!(next_event(&mut watch).await, ViewerEvent::Info(_)));
    until_state(&publisher, |state| {
        state
            .live
            .get(&TrackKind::CAMERA)
            .is_some_and(|live| live.viewers.len() == 1)
    })
    .await;

    // The viewer watches the low encoding.
    viewer.end_to(&publisher).deliver(camera_subscribe(1));
    catching_up(&mut watch).await;
    push_camera_frames(&publisher, 1, 0, 1, 0x22, |_| true).await;
    assert_eq!(next_frame(&mut watch).await.payload, vec![0x22; 1_000]);

    // The publisher cannot withdraw the low encoding within the same
    // generation: that would leave every low viewer and its lane where they
    // were.
    assert_eq!(
        publisher
            .runtime
            .update_share(TrackKind::CAMERA, share.generation, camera_settings(false))
            .await,
        Err(ScreenShareError::InvalidSettings)
    );
    assert_eq!(
        publisher
            .state()
            .live
            .get(&TrackKind::CAMERA)
            .map(|live| live.settings.stream.low),
        Some(true),
        "the publication keeps both encodings"
    );

    // The viewer's low watch never ended: low frames still reach it.
    tokio::join!(
        push_camera_frames(&publisher, 1, 1, 1, 0x22, |_| true),
        async {
            assert_eq!(next_frame(&mut watch).await.payload, vec![0x22; 1_000]);
        }
    );
}

#[tokio::test(start_paused = true)]
async fn a_low_camera_viewer_relays_low_frames_and_never_main() {
    let publisher = Node::new(0, relay(300_000));
    let low_viewer = Node::new(1, relay(WIDE_UPLOAD));
    let child = Node::new(2, relay(WIDE_UPLOAD));
    mesh(&[&publisher, &low_viewer, &child]);
    let share = publisher
        .runtime
        .start(camera_settings(true))
        .await
        .expect("the camera starts");
    let _events = share.events;
    let mut low_watch = low_viewer.watch_track(&publisher, TrackKind::CAMERA).await;
    assert!(matches!(
        next_event(&mut low_watch).await,
        ViewerEvent::Info(_)
    ));
    until_state(&publisher, |state| {
        state
            .live
            .get(&TrackKind::CAMERA)
            .is_some_and(|live| live.viewers.len() == 1)
    })
    .await;

    // The publisher lowers the only viewer to low; it measures the stream
    // and reports the places it can relay.
    low_viewer.end_to(&publisher).deliver(camera_subscribe(1));
    catching_up(&mut low_watch).await;
    push_camera_frames(&publisher, 1, 0, 60, 0x22, |sequence| {
        sequence.is_multiple_of(15)
    })
    .await;
    push_camera_frames(&publisher, 0, 0, 60, 0x11, |sequence| {
        sequence.is_multiple_of(15)
    })
    .await;
    sleep(Duration::from_secs(3)).await;

    let mut child_watch = child.watch_track(&publisher, TrackKind::CAMERA).await;
    assert!(matches!(
        next_event(&mut child_watch).await,
        ViewerEvent::Info(_)
    ));
    until_state(&publisher, |state| {
        state.live.get(&TrackKind::CAMERA).is_some_and(|live| {
            live.viewers
                .iter()
                .any(|viewer| viewer.peer == child.peer && viewer.parent == Some(low_viewer.peer))
        })
    })
    .await;

    let mut first = None;
    tokio::join!(
        push_camera_frames(&publisher, 1, 100, 30, 0x22, |sequence| sequence == 100),
        async {
            first = Some(next_frame(&mut child_watch).await);
        }
    );
    let first = first.expect("a low frame reaches the child");
    assert_eq!(first.payload, vec![0x22; 1_000]);
    for _ in 0..5 {
        let frame = next_frame(&mut child_watch).await;
        assert_eq!(
            frame.payload,
            vec![0x22; 1_000],
            "the child gets low frames through its parent, never main"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_camera_viewer_fed_by_a_relay_that_leaves_takes_the_freed_publisher_place() {
    // The publisher's upload has one low place; the first viewer takes it
    // and relays; the second is placed under it. When the relay leaves the
    // call, its child gets the publisher's place within a few seconds and
    // its picture goes on, never stranded.
    let publisher = Node::new(0, relay(300_000));
    let relayer = Node::new(1, relay(WIDE_UPLOAD));
    let child = Node::new(2, relay(WIDE_UPLOAD));
    let everyone = [&publisher, &relayer, &child];
    mesh(&everyone);
    let share = publisher
        .runtime
        .start(camera_settings(true))
        .await
        .expect("the camera starts");
    let _events = share.events;
    let mut relayer_watch = relayer.watch_track(&publisher, TrackKind::CAMERA).await;
    assert!(matches!(
        next_event(&mut relayer_watch).await,
        ViewerEvent::Info(_)
    ));
    relayer.end_to(&publisher).deliver(camera_subscribe(1));
    catching_up(&mut relayer_watch).await;
    push_camera_frames(&publisher, 1, 0, 60, 0x22, |sequence| {
        sequence.is_multiple_of(15)
    })
    .await;
    sleep(Duration::from_secs(3)).await;

    let mut child_watch = child.watch_track(&publisher, TrackKind::CAMERA).await;
    assert!(matches!(
        next_event(&mut child_watch).await,
        ViewerEvent::Info(_)
    ));
    until_state(&publisher, |state| {
        state.live.get(&TrackKind::CAMERA).is_some_and(|live| {
            live.viewers
                .iter()
                .any(|viewer| viewer.peer == child.peer && viewer.parent == Some(relayer.peer))
        })
    })
    .await;

    leave(&relayer, &everyone);
    let left = Instant::now();
    until_state(&publisher, |state| {
        state.live.get(&TrackKind::CAMERA).is_some_and(|live| {
            live.viewers.len() == 1
                && live
                    .viewers
                    .iter()
                    .any(|viewer| viewer.peer == child.peer && viewer.parent.is_none())
        })
    })
    .await;
    assert!(
        left.elapsed() <= Duration::from_secs(3),
        "re-placed after {:?}",
        left.elapsed()
    );
    let mut resumed = None;
    tokio::join!(
        push_camera_frames(&publisher, 1, 100, 30, 0x22, |sequence| sequence == 100),
        async {
            resumed = Some(next_frame(&mut child_watch).await);
        }
    );
    assert_eq!(
        resumed.expect("the child's picture goes on").payload,
        vec![0x22; 1_000]
    );
}

#[tokio::test(start_paused = true)]
async fn a_second_camera_viewer_past_the_main_capacity_is_served_low_not_refused() {
    // The upload carries one 720p main lane (80% of 2 Mbit/s over 1.25
    // Mbit/s) and nothing more at main: the second viewer asking for main
    // is served the low encoding by the publisher itself, never refused as
    // full.
    let publisher = Node::new(0, relay(2_000_000));
    let viewers: Vec<Node> = (1..=2).map(|index| Node::new(index, no_relay())).collect();
    for viewer in &viewers {
        connect(&publisher, viewer);
    }
    let share = publisher
        .runtime
        .start(camera_settings(true))
        .await
        .expect("the camera starts");
    let _events = share.events;
    // Tall tiles keep the main encoding at 720p.
    let tall = WatchAsk {
        max_height: 720,
        ..WatchAsk::MAIN
    };
    let mut first = viewers[0]
        .watch_track_asking(&publisher, TrackKind::CAMERA, tall)
        .await;
    assert!(matches!(next_event(&mut first).await, ViewerEvent::Info(_)));
    let mut second = viewers[1]
        .watch_track_asking(&publisher, TrackKind::CAMERA, tall)
        .await;
    assert!(matches!(
        next_event(&mut second).await,
        ViewerEvent::Info(_)
    ));
    until_state(&publisher, |state| {
        state.live.get(&TrackKind::CAMERA).is_some_and(|live| {
            live.viewers.len() == 2 && live.viewers.iter().all(|viewer| viewer.parent.is_none())
        })
    })
    .await;
    assert!(
        publisher
            .end_to(&viewers[1])
            .sent_controls()
            .iter()
            .any(|control| matches!(
                control,
                StreamControl::Serving { serving, .. } if serving.encoding == Some(1)
            )),
        "the second viewer is served low"
    );
    tokio::time::advance(Duration::from_secs(11)).await;
    let mut low = None;
    tokio::join!(
        push_camera_frames(&publisher, 1, 0, 30, 0x22, |sequence| sequence == 0),
        async {
            low = Some(next_frame(&mut second).await);
        }
    );
    assert_eq!(low.expect("a low frame").payload, vec![0x22; 1_000]);
}

#[tokio::test(start_paused = true)]
async fn eight_live_viewers_with_capacity_eight_get_frames_within_depth_three() {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let viewers: Vec<Node> = (1..=8)
        .map(|index| Node::new(index, relay(WIDE_UPLOAD)))
        .collect();
    let mut everyone: Vec<&Node> = vec![&sharer];
    everyone.extend(viewers.iter());
    mesh(&everyone);
    let (_, _encoder) = go_live_at(&sharer, 10, 500).await;

    // Eight join first and measure the stream; they are the sharer's own.
    let mut watches = Vec::new();
    for viewer in &viewers[..8] {
        watches.push(viewer.watch(&sharer).await);
    }
    for watch in &mut watches {
        next_frame(watch).await;
    }
    until_state(&sharer, |state| {
        state
            .live
            .get(&TRACK)
            .is_some_and(|live| live.viewers.len() == 8)
    })
    .await;
    let state = sharer.state();
    let live = state.live.get(&TRACK).expect("the share is live");
    let direct = live
        .viewers
        .iter()
        .filter(|viewer| viewer.parent.is_none())
        .count();
    assert_eq!(direct, 8);
    for viewer in &live.viewers {
        assert!(viewer.depth <= 3, "{viewer:?} is too deep");
    }
    for watch in &mut watches {
        in_order(watch, 5).await;
    }
}

/// A viewer that relays nothing: its stage takes no children.
fn no_relay() -> RelaySettings {
    RelaySettings {
        help_relay: false,
        ..relay(WIDE_UPLOAD)
    }
}

/// How a watch begins, read as its events come: when its first frame or
/// its end came, and which.
fn first_outcome(watch: WatchSession) -> JoinHandle<(Instant, Result<u64, WatchEnd>)> {
    tokio::spawn(async move {
        let mut watch = watch;
        loop {
            match timeout(BOUND, watch.events.recv()).await {
                Ok(Some(ViewerEvent::Frame(frame))) => return (Instant::now(), Ok(frame.sequence)),
                Ok(Some(ViewerEvent::Ended(end))) => return (Instant::now(), Err(end)),
                Ok(Some(
                    ViewerEvent::Info(_)
                    | ViewerEvent::Notice(_)
                    | ViewerEvent::Serving(_)
                    | ViewerEvent::Draw(_)
                    | ViewerEvent::Stroke(_)
                    | ViewerEvent::Control(_),
                )) => {}
                Ok(None) => panic!("the watch went away without an end"),
                Err(_) => panic!("neither a frame nor an end in time"),
            }
        }
    })
}

/// Every viewer of `viewers` watches `sharer` in the same instant; returns
/// how each watch began, in order, and when they all asked.
async fn herd(sharer: &Node, viewers: &[Node]) -> (Instant, Vec<(Instant, Result<u64, WatchEnd>)>) {
    let asked = Instant::now();
    let mut outcomes = Vec::new();
    for viewer in viewers {
        outcomes.push(first_outcome(viewer.watch(sharer).await));
    }
    let mut began = Vec::new();
    for outcome in outcomes {
        began.push(outcome.await.expect("the watch is read"));
    }
    (asked, began)
}

#[tokio::test(start_paused = true)]
async fn ten_viewers_watching_at_once_before_any_capacity_report_are_all_placed() {
    let sharer = Node::new(0, RelaySettings::default());
    let viewers: Vec<Node> = (1..=10)
        .map(|index| Node::new(index, relay(WIDE_UPLOAD)))
        .collect();
    let mut everyone: Vec<&Node> = vec![&sharer];
    everyone.extend(viewers.iter());
    mesh(&everyone);
    let share = sharer
        .runtime
        .start(settings(AudioCodecProfile::H264_ANNEXB))
        .await
        .expect("the share starts");
    // A real encoder sends a regular keyframe; a joining viewer of a large
    // audience waits for it (MD-11).
    let _encoder = Encoder::with_keyframe_every(&sharer, share.events, 30, 1_000, 30);

    // Nobody measured the stream yet, so no viewer offers a place: the
    // ones the sharer cannot feed itself wait for one rather than hear
    // "full".
    let (asked, began) = herd(&sharer, &viewers).await;
    for (index, (at, outcome)) in began.iter().enumerate() {
        assert!(
            outcome.is_ok(),
            "viewer {} began with {outcome:?}",
            index + 1
        );
        assert!(
            at.duration_since(asked) <= Duration::from_secs(10),
            "viewer {} waited {:?}",
            index + 1,
            at.duration_since(asked)
        );
    }
    until_state(&sharer, |state| {
        state
            .live
            .get(&TRACK)
            .is_some_and(|live| live.viewers.len() == 10)
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_herd_of_watches_tells_the_publisher_its_audience_at_most_once_a_second() {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let viewers: Vec<Node> = (1..=6).map(|index| Node::new(index, no_relay())).collect();
    let mut everyone: Vec<&Node> = vec![&sharer];
    everyone.extend(viewers.iter());
    mesh(&everyone);
    let (_, encoder) = go_live(&sharer, 1_000).await;
    let (asked, began) = herd(&sharer, &viewers).await;
    assert!(began.iter().all(|(_, outcome)| outcome.is_ok()));
    until_state(&sharer, |state| {
        state
            .live
            .get(&TRACK)
            .is_some_and(|live| live.viewers.len() == viewers.len())
    })
    .await;
    sleep(Duration::from_secs(1)).await;
    let seconds = asked.elapsed().as_secs() + 1;
    let lists = lock(&encoder.log).viewer_lists;
    assert!(
        u64::try_from(lists).unwrap() <= seconds,
        "{lists} audience lists in {seconds} s"
    );
}

#[tokio::test(start_paused = true)]
async fn a_restarted_share_takes_back_a_viewer_rewatching_at_once() {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let viewer = Node::new(1, relay(WIDE_UPLOAD));
    connect(&sharer, &viewer);
    let (_, _encoder) = go_live(&sharer, 1_000).await;
    let mut watch = viewer.watch(&sharer).await;
    next_frame(&mut watch).await;

    sharer
        .runtime
        .stop(TrackKind::SCREEN, ShareEnd::Stopped)
        .await
        .expect("the share stops");
    assert_eq!(ended(&mut watch).await, WatchEnd::StreamEnded);
    let (generation, _restarted) = go_live(&sharer, 1_000).await;
    until_state(&viewer, |state| {
        state
            .streams
            .get(&(sharer.peer, TRACK))
            .is_some_and(|info| info.generation == generation)
    })
    .await;
    let mut watch = viewer.watch(&sharer).await;
    next_frame(&mut watch).await;
}

#[tokio::test(start_paused = true)]
async fn a_viewer_no_node_can_place_waits_its_bounded_time_before_full() {
    // Queue timing needs the original eight-slot budget, independently of
    // the conservative cold default used before upload has been measured.
    let sharer = Node::new(0, relay(10_000_000));
    let viewers: Vec<Node> = (1..=10).map(|index| Node::new(index, no_relay())).collect();
    for viewer in &viewers {
        connect(&sharer, viewer);
    }
    let (_, _encoder) = go_live(&sharer, 1_000).await;

    // At the 40% admission floor the 10 Mbit/s upload feeds four directly,
    // and nobody relays: the rest wait in vain.
    let (asked, began) = herd(&sharer, &viewers).await;
    let placed = began.iter().filter(|(_, outcome)| outcome.is_ok()).count();
    assert_eq!(placed, 4);
    let refused: Vec<Duration> = began
        .iter()
        .filter(|(_, outcome)| *outcome == Err(WatchEnd::Full))
        .map(|(at, _)| at.duration_since(asked))
        .collect();
    assert_eq!(refused.len(), 6, "{began:?}");
    for waited in refused {
        assert!(
            (Duration::from_secs(5)..=Duration::from_secs(15)).contains(&waited),
            "refused after {waited:?}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_full_admission_queue_refuses_the_overflow_at_once() {
    let sharer = Node::new(0, relay(10_000_000));
    let viewers: Vec<Node> = (1..=50).map(|index| Node::new(index, no_relay())).collect();
    for viewer in &viewers {
        connect(&sharer, viewer);
    }
    let (_, _encoder) = go_live(&sharer, 1_000).await;

    // Four are fed; of the 46 others, the queue holds what it can and
    // refuses the rest at once, and the ones it held hear "full" after
    // their wait.
    let (asked, began) = herd(&sharer, &viewers).await;
    let placed = began.iter().filter(|(_, outcome)| outcome.is_ok()).count();
    assert_eq!(placed, 4);
    let refused: Vec<Duration> = began
        .iter()
        .filter(|(_, outcome)| *outcome == Err(WatchEnd::Full))
        .map(|(at, _)| at.duration_since(asked))
        .collect();
    assert_eq!(refused.len(), 46, "{began:?}");
    assert!(
        refused
            .iter()
            .any(|waited| *waited <= Duration::from_secs(1)),
        "an overflow is refused at once"
    );
    assert!(
        refused
            .iter()
            .any(|waited| *waited >= Duration::from_secs(5)),
        "a queued viewer waits before it is refused"
    );
}

#[tokio::test(start_paused = true)]
async fn a_relaying_viewer_leaving_reparents_its_children_with_one_keyframe() {
    let sharer = Node::new(0, relay(NARROW_UPLOAD));
    let relayer = Node::new(1, relay(WIDE_UPLOAD));
    let first = Node::new(2, relay(WIDE_UPLOAD));
    let second = Node::new(3, relay(WIDE_UPLOAD));
    let everyone = [&sharer, &relayer, &first, &second];
    mesh(&everyone);
    let (_, encoder) = go_live(&sharer, 1_000).await;

    let mut relayer_watch = keeping_up(relayer.watch(&sharer).await);
    next_frame(&mut relayer_watch).await;
    sleep(Duration::from_secs(3)).await;
    let mut first_watch = keeping_up(first.watch(&sharer).await);
    next_frame(&mut first_watch).await;
    sleep(Duration::from_secs(3)).await;
    let mut second_watch = keeping_up(second.watch(&sharer).await);
    let last = next_frame(&mut second_watch).await.sequence;
    until_state(&sharer, |state| {
        placed_in(state, &first, Some(&relayer), 2) && placement_in(state, &second).is_some()
    })
    .await;
    assert_eq!(
        placement(&sharer, &second).and_then(|live| live.parent),
        Some(relayer.peer),
        "the sharer's one place is the relayer's"
    );

    let wanted = encoder.keyframes_wanted();
    leave(&relayer, &everyone);
    // Both keep watching, each with its subtree, from one new keyframe.
    until_state(&sharer, |state| {
        state.live.get(&TRACK).is_some_and(|live| {
            live.viewers.len() == 2
                && live
                    .viewers
                    .iter()
                    .all(|viewer| viewer.parent != Some(relayer.peer))
        })
    })
    .await;
    let resumed = keyframe_after(&mut second_watch, last).await;
    keyframe_after(&mut first_watch, last).await;
    in_order(&mut second_watch, 10).await;
    sleep(Duration::from_secs(2)).await;
    assert_eq!(
        encoder.keyframes_wanted(),
        wanted + 1,
        "one keyframe serves both"
    );
    assert!(resumed.sequence > last);
}

#[tokio::test(start_paused = true)]
async fn a_relaying_viewers_status_names_its_parent_and_child_and_its_counters_move() {
    let sharer = Node::new(0, relay(NARROW_UPLOAD));
    let relayer = Node::new(1, relay(WIDE_UPLOAD));
    let child = Node::new(2, relay(WIDE_UPLOAD));
    mesh(&[&sharer, &relayer, &child]);
    assert_eq!(
        child.runtime.watch_status(0).await,
        Err(ScreenShareError::NotWatching),
        "a device that watches nothing has no status"
    );
    let (generation, _encoder) = go_live(&sharer, 1_000).await;
    let mut relayer_watch = keeping_up(relayer.watch(&sharer).await);
    next_frame(&mut relayer_watch).await;
    sleep(Duration::from_secs(3)).await;
    let mut child_watch = keeping_up(child.watch(&sharer).await);
    next_frame(&mut child_watch).await;
    until_state(&sharer, |state| placed_in(state, &child, Some(&relayer), 2)).await;
    sleep(Duration::from_secs(2)).await;

    let relaying = relayer
        .runtime
        .watch_status(relayer_watch.id)
        .await
        .expect("the relayer watches");
    assert_eq!(relaying.sharer, sharer.peer);
    assert_eq!(relaying.generation, Some(generation));
    assert_eq!(relaying.parent, Some(WatchParent::Sharer));
    assert_eq!(relaying.depth, Some(1));
    assert_eq!(relaying.children, [child.peer]);
    assert!(relaying.measured_bps.is_some_and(|bps| bps > 0));
    assert!(relaying.totals.received_frames > 0);
    assert!(relaying.totals.relayed_frames > 0, "it passes frames on");
    assert_eq!(relaying.parent_path, Some(HubTransportPath::Direct));
    assert_eq!(relaying.parent_rtt, Some(Duration::from_millis(20)));

    let relayed = child
        .runtime
        .watch_status(child_watch.id)
        .await
        .expect("the child watches");
    assert_eq!(relayed.parent, Some(WatchParent::Relay(relayer.peer)));
    assert_eq!(relayed.depth, Some(2));
    assert!(relayed.children.is_empty());
    assert_eq!(relayed.totals.reparents, 0);
    assert_eq!(relayed.totals.relayed_frames, 0);
    sleep(Duration::from_secs(1)).await;
    let later = child
        .runtime
        .watch_status(child_watch.id)
        .await
        .expect("the child watches");
    assert!(later.totals.received_frames > relayed.totals.received_frames);
    assert!(later.totals.received_bytes > relayed.totals.received_bytes);

    child
        .runtime
        .unwatch(child_watch.id, WatchEnd::Stopped)
        .await
        .expect("it stops");
    assert_eq!(
        child.runtime.watch_status(child_watch.id).await,
        Err(ScreenShareError::NotWatching)
    );
}

#[tokio::test(start_paused = true)]
async fn a_viewer_placed_anew_counts_the_move_in_its_status() {
    let sharer = Node::new(0, relay(NARROW_UPLOAD));
    let relayer = Node::new(1, relay(WIDE_UPLOAD));
    let child = Node::new(2, relay(WIDE_UPLOAD));
    let everyone = [&sharer, &relayer, &child];
    mesh(&everyone);
    let (_, _encoder) = go_live(&sharer, 1_000).await;
    let mut relayer_watch = keeping_up(relayer.watch(&sharer).await);
    next_frame(&mut relayer_watch).await;
    sleep(Duration::from_secs(3)).await;
    let mut child_watch = keeping_up(child.watch(&sharer).await);
    let last = next_frame(&mut child_watch).await.sequence;
    until_state(&sharer, |state| placed_in(state, &child, Some(&relayer), 2)).await;

    leave(&relayer, &everyone);
    until_state(&sharer, |state| placed_in(state, &child, None, 1)).await;
    keyframe_after(&mut child_watch, last).await;
    // The placement reaches the child on its own control stream.
    let status = timeout(BOUND, async {
        loop {
            let status = child
                .runtime
                .watch_status(child_watch.id)
                .await
                .expect("the child watches");
            if status.parent == Some(WatchParent::Sharer) {
                return status;
            }
            sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("placed under the sharer in time");
    assert_eq!(status.depth, Some(1));
    assert_eq!(status.totals.reparents, 1);
}

#[tokio::test(start_paused = true)]
async fn progress_without_a_picture_does_not_restart_the_repair_budget() {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let viewer = Node::new(1, relay(WIDE_UPLOAD));
    connect(&sharer, &viewer);
    sharer.end_to(&viewer).set_flow(Flow::Stalled);
    let (_, _encoder) = go_live(&sharer, 1_000).await;
    let mut watch = viewer.watch(&sharer).await;
    let end = timeout(Duration::from_secs(40), ended(&mut watch))
        .await
        .expect("control progress alone must not renew every keyframe request");
    assert_eq!(end, WatchEnd::Unavailable);
    let requests = viewer
        .end_to(&sharer)
        .sent_controls()
        .iter()
        .filter(|control| matches!(control, StreamControl::KeyframeRequest { .. }))
        .count();
    assert!((1..=15).contains(&requests));
}

#[tokio::test(start_paused = true)]
async fn a_direct_watch_recovers_when_every_initial_frame_was_lost() {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let viewer = Node::new(1, relay(WIDE_UPLOAD));
    connect(&sharer, &viewer);
    sharer.end_to(&viewer).set_flow(Flow::Stalled);
    let (_, _encoder) = go_live(&sharer, 1_000).await;
    let mut watch = viewer.watch(&sharer).await;
    until_state(&sharer, |state| placed_in(state, &viewer, None, 1)).await;
    // The control path still reports progress, but the viewer has no frame
    // from which to detect a gap. The encoder has no periodic keyframes.
    sleep(Duration::from_secs(5)).await;
    let requests = viewer
        .end_to(&sharer)
        .sent_controls()
        .iter()
        .filter(|control| matches!(control, StreamControl::KeyframeRequest { .. }))
        .count();
    assert!(
        (1..=2).contains(&requests),
        "{requests} requests in five seconds"
    );
    sharer.end_to(&viewer).set_flow(Flow::Open);
    assert!(next_frame(&mut watch).await.keyframe);
    in_order(&mut watch, 5).await;
}

#[tokio::test(start_paused = true)]
async fn a_stalled_parent_is_replaced_within_three_seconds() {
    // The sharer feeds one child directly; a free place of its own would
    // lift the child out from under the relayer before it stalls.
    let sharer = Node::new(0, relay(NARROW_UPLOAD));
    let relayer = Node::new(1, relay(WIDE_UPLOAD));
    let child = Node::new(2, relay(WIDE_UPLOAD));
    let spare = Node::new(3, relay(WIDE_UPLOAD));
    mesh(&[&sharer, &relayer, &child, &spare]);
    let (_, _encoder) = go_live(&sharer, 1_000).await;
    let mut relayer_watch = relayer.watch(&sharer).await;
    next_frame(&mut relayer_watch).await;
    sleep(Duration::from_secs(3)).await;
    let mut child_watch = child.watch(&sharer).await;
    let last = next_frame(&mut child_watch).await.sequence;
    until_state(&sharer, |state| placed_in(state, &child, Some(&relayer), 2)).await;
    // Another relaying viewer under the relayer: the child's other parent.
    let mut spare_watch = keeping_up(spare.watch(&sharer).await);
    next_frame(&mut spare_watch).await;
    until_state(&sharer, |state| placed_in(state, &spare, Some(&relayer), 2)).await;

    // The relayer stops passing frames on, its link still up.
    relayer.end_to(&child).set_flow(Flow::Stalled);
    let stalled = Instant::now();
    until_state(&sharer, |state| {
        placement_in(state, &child).is_some_and(|live| live.parent != Some(relayer.peer))
    })
    .await;
    assert!(
        stalled.elapsed() <= Duration::from_secs(3),
        "replaced after {:?}",
        stalled.elapsed()
    );
    assert!(notified(&mut child_watch, ViewerNotice::Reconnecting).await);
    keyframe_after(&mut child_watch, last).await;
    in_order(&mut child_watch, 10).await;
}

/// A viewer that plays the sharer or a relaying viewer by hand: the test
/// reads what the device sends it and sends it what it likes.
struct RawPeer {
    device: Arc<DeviceKeyBundle>,
    peer: StreamPeer,
}

impl RawPeer {
    fn new(index: u8) -> Self {
        let device = Arc::new(DeviceKeyBundle::generate(1, &mut OsEntropy).expect("a device"));
        let peer = StreamPeer {
            account_id: AccountId::from_bytes([index.wrapping_add(1); 32]),
            device_id: device.device_id(),
        };
        Self { device, peer }
    }
}

/// A raw peer's link to a device.
struct RawLink {
    /// Where the raw peer's controls to the device go.
    inbox: StreamInbox,
    /// What the device sends the raw peer.
    controls: mpsc::UnboundedReceiver<StreamControl>,
    /// The raw peer's end, which opens frame streams to the device.
    end: Arc<MemoryEnd>,
}

impl RawLink {
    async fn next_control(&mut self) -> StreamControl {
        timeout(BOUND, self.controls.recv())
            .await
            .expect("a control in time")
            .expect("the link runs")
    }

    async fn send_frame(&self, frame: &EncryptedVideoFrame) {
        let mut stream = self
            .end
            .open_frame_stream(FrameLane::Video)
            .await
            .expect("a stream");
        write_video_frame(&mut stream, frame)
            .await
            .expect("the frame is written");
    }
}

fn connect_raw(node: &Node, raw: &RawPeer) -> RawLink {
    let (node_end, raw_end) =
        MemoryEnd::pair(node.carrier_peer(), carrier_peer(raw.peer, &raw.device));
    let node_carrier: Arc<dyn StreamCarrier> = node_end.clone();
    let (serial, inbox) = node
        .runtime
        .attach_link(node.key, node_carrier, false)
        .expect("the device serves its call");
    let (to_raw, controls) = mpsc::unbounded_channel();
    *lock(&node_end.sink) = Sink::Raw(to_raw);
    lock(&node.links).insert(raw.peer, (serial, node_end));
    node.link_streamer(raw.peer);
    RawLink {
        inbox,
        controls,
        end: raw_end,
    }
}

#[tokio::test(start_paused = true)]
async fn stream_info_without_a_placement_cannot_keep_a_watch_waiting_forever() {
    for displaced in [false, true] {
        let viewer = Node::new(1, relay(WIDE_UPLOAD));
        let sharer = RawPeer::new(0);
        let mut link = connect_raw(&viewer, &sharer);
        let mut watch = viewer
            .runtime
            .watch(sharer.peer, TRACK, both(), WatchAsk::MAIN)
            .await
            .unwrap();
        assert!(matches!(
            link.next_control().await,
            StreamControl::Subscribe { .. }
        ));
        link.inbox
            .deliver(info_control(TRACK, stream_info(79, false)));
        if displaced {
            link.inbox.deliver(parent_control(
                TRACK,
                StreamParent {
                    generation: 79,
                    parent: None,
                    depth: 1,
                },
            ));
            link.inbox.deliver(StreamControl::Refused {
                track: TRACK,
                reason: hub_core::video_media::StreamRefusal::FULL,
            });
        }
        let end = timeout(Duration::from_secs(25), ended(&mut watch))
            .await
            .expect("metadata is not a placement and a silent retry must expire");
        assert_eq!(end, WatchEnd::Unavailable);
        let mut retries = 0;
        while let Ok(control) = link.controls.try_recv() {
            if matches!(control, StreamControl::Subscribe { .. }) {
                retries += 1;
            }
        }
        assert_eq!(retries, if displaced { 3 } else { 2 });
    }
}

#[tokio::test(start_paused = true)]
async fn resealed_origin_replay_cannot_forward_refresh_stall_or_poison_parent_admission() {
    use hub_core::video_media::{ChildAction, StreamChild, StreamProgress};
    let viewer = Node::new(1, relay(WIDE_UPLOAD));
    let sharer = RawPeer::new(0);
    let parent = RawPeer::new(2);
    let child = RawPeer::new(3);
    let stranger = RawPeer::new(4);
    let mut to_sharer = connect_raw(&viewer, &sharer);
    let to_parent = connect_raw(&viewer, &parent);
    let to_child = connect_raw(&viewer, &child);
    let to_stranger = connect_raw(&viewer, &stranger);
    let mut watch = viewer
        .runtime
        .watch(sharer.peer, TrackKind::SCREEN, both(), WatchAsk::MAIN)
        .await
        .unwrap();
    assert!(matches!(
        to_sharer.next_control().await,
        StreamControl::Subscribe { .. }
    ));
    let generation = 79;
    to_sharer
        .inbox
        .deliver(info_control(TRACK, stream_info(generation, true)));
    to_sharer.inbox.deliver(parent_control(
        TRACK,
        StreamParent {
            generation,
            parent: Some(parent.peer),
            depth: 2,
        },
    ));
    to_sharer.inbox.deliver(child_control(
        TRACK,
        StreamChild {
            generation,
            child: child.peer,
            action: ChildAction::ADD,
        },
    ));
    let keys = |peer: &RawPeer, link: &RawLink| LinkKeys {
        local_device: Arc::clone(&peer.device),
        local_account_id: peer.peer.account_id,
        peer: viewer.carrier_peer(),
        session_id: link.end.session,
        room_id: ROOM,
        channel_id: CHANNEL,
    };
    let (mut parent_sealer, parent_grant) =
        VideoSealer::new(keys(&parent, &to_parent), 1, runtime_time_ms().unwrap()).unwrap();
    let (mut stranger_sealer, stranger_grant) =
        VideoSealer::new(keys(&stranger, &to_stranger), 1, runtime_time_ms().unwrap()).unwrap();
    to_parent.inbox.deliver_video_key(parent_grant);
    to_stranger.inbox.deliver_video_key(stranger_grant);
    let video = |sequence, keyframe| {
        ShareFrame::sign(
            &sharer.device,
            (ROOM, CHANNEL),
            TRACK,
            generation,
            0,
            0,
            sequence,
            if keyframe {
                sequence
            } else {
                sequence.saturating_sub(1)
            },
            EncodedVideoFrame {
                track: TrackKind::SCREEN,
                encoding: 0,
                temporal: 0,
                keyframe,
                capture_timestamp_us: 1 + sequence * 33_333,
                capture_unix_us: 0,
                codec: AudioCodecProfile::H264_ANNEXB,
                payload: vec![0x33; 100],
            },
        )
        .unwrap()
    };
    let first = video(0, true);
    to_parent
        .send_frame(&parent_sealer.seal(&first, Instant::now()).unwrap())
        .await;
    assert_eq!(next_frame(&mut watch).await.sequence, 0);
    let second = video(1, false);
    // Authentic inner media from a non-parent must not consume its origin id.
    to_stranger
        .send_frame(&stranger_sealer.seal(&second, Instant::now()).unwrap())
        .await;
    sleep(Duration::from_millis(50)).await;
    assert_eq!(
        viewer
            .runtime
            .watch_status(watch.id)
            .await
            .unwrap()
            .totals
            .received_frames,
        1
    );
    to_parent
        .send_frame(&parent_sealer.seal(&second, Instant::now()).unwrap())
        .await;
    assert_eq!(next_frame(&mut watch).await.sequence, 1);
    let tone = StreamAudioEncoder::new()
        .unwrap()
        .encode(&tone_frame(0))
        .unwrap();
    let sound = ShareFrame::sign(
        &sharer.device,
        (ROOM, CHANNEL),
        TRACK,
        generation,
        0,
        0,
        0,
        0,
        EncodedVideoFrame {
            track: TrackKind::SCREEN,
            encoding: 0,
            temporal: 0,
            keyframe: false,
            capture_timestamp_us: 1,
            capture_unix_us: 0,
            codec: AudioCodecProfile::OPUS_STEREO_48K_20MS,
            payload: tone,
        },
    )
    .unwrap();
    // Sound origin 0 is independent of already received video origins 0 and 1.
    to_parent
        .send_frame(&parent_sealer.seal(&sound, Instant::now()).unwrap())
        .await;
    sleep(Duration::from_millis(100)).await;
    let mut uploaded = to_child.end.streams_in.lock().await;
    let mut initial_upload = 0;
    while uploaded.try_recv().is_ok() {
        initial_upload += 1;
    }
    assert_eq!(
        initial_upload, 3,
        "two video frames and one independent sound frame reach the child"
    );
    let baseline = viewer.runtime.watch_status(watch.id).await.unwrap().totals;
    assert_eq!(baseline.received_frames, 2);
    assert_eq!(baseline.relayed_frames, 2);
    let stalled = Instant::now();
    to_sharer.inbox.deliver(progress_control(
        TRACK,
        StreamProgress {
            generation,
            encoding: 0,
            sequence: 2,
        },
    ));
    for _ in 0..10 {
        // Each seal uses a new hop sequence, while the valid signed origins repeat.
        to_parent
            .send_frame(&parent_sealer.seal(&first, Instant::now()).unwrap())
            .await;
        to_parent
            .send_frame(&parent_sealer.seal(&sound, Instant::now()).unwrap())
            .await;
        sleep(Duration::from_millis(250)).await;
    }
    let after = viewer.runtime.watch_status(watch.id).await.unwrap().totals;
    assert_eq!(after.received_frames, baseline.received_frames);
    assert_eq!(after.received_bytes, baseline.received_bytes);
    assert_eq!(after.relayed_frames, baseline.relayed_frames);
    assert!(
        uploaded.try_recv().is_err(),
        "replayed inner origins never upload to the child"
    );
    while let Ok(event) = watch.events.try_recv() {
        assert!(
            !matches!(event, ViewerEvent::Frame(_)),
            "the old keyframe is not decoded again"
        );
    }
    loop {
        if let StreamControl::Reparent {
            reparent: request, ..
        } = to_sharer.next_control().await
        {
            assert_eq!(request.parent, parent.peer);
            assert_eq!(request.reason, ReparentReason::STALLED);
            break;
        }
    }
    assert!(
        stalled.elapsed() <= Duration::from_secs(3),
        "authenticated replay cannot postpone the real stall deadline"
    );
    let replacement = RawPeer::new(5);
    to_sharer.inbox.deliver(parent_control(
        TRACK,
        StreamParent {
            generation,
            parent: Some(replacement.peer),
            depth: 2,
        },
    ));
    sleep(Duration::from_millis(50)).await;
    let during_wait = video(2, false);
    to_parent
        .send_frame(&parent_sealer.seal(&during_wait, Instant::now()).unwrap())
        .await;
    assert_eq!(
        next_frame(&mut watch).await.sequence,
        2,
        "old committed parent stays valid while replacement has no link"
    );
    let to_replacement = connect_raw(&viewer, &replacement);
    let (mut replacement_sealer, grant) = VideoSealer::new(
        keys(&replacement, &to_replacement),
        1,
        runtime_time_ms().unwrap(),
    )
    .unwrap();
    to_replacement.inbox.deliver_video_key(grant);
    sleep(Duration::from_millis(50)).await;
    assert_eq!(
        viewer.runtime.watch_status(watch.id).await.unwrap().parent,
        Some(WatchParent::Relay(replacement.peer))
    );
    let after_handoff = video(3, false);
    to_parent
        .send_frame(&parent_sealer.seal(&after_handoff, Instant::now()).unwrap())
        .await;
    sleep(Duration::from_millis(50)).await;
    assert_eq!(
        viewer
            .runtime
            .watch_status(watch.id)
            .await
            .unwrap()
            .totals
            .received_frames,
        3,
        "old parent loses admission exactly at handoff"
    );
    to_replacement
        .send_frame(
            &replacement_sealer
                .seal(&after_handoff, Instant::now())
                .unwrap(),
        )
        .await;
    assert_eq!(
        next_frame(&mut watch).await.sequence,
        3,
        "the old parent's rejection did not poison the new parent's origin window"
    );
}

#[tokio::test(start_paused = true)]
async fn a_changed_frame_is_dropped_and_its_relay_left() {
    let viewer = Node::new(1, relay(WIDE_UPLOAD));
    let sharer = RawPeer::new(0);
    let forger = RawPeer::new(2);
    let mut to_sharer = connect_raw(&viewer, &sharer);
    let to_forger = connect_raw(&viewer, &forger);

    let mut watch = viewer
        .runtime
        .watch(sharer.peer, TrackKind::SCREEN, both(), WatchAsk::MAIN)
        .await
        .expect("the watch starts");
    assert!(matches!(
        to_sharer.next_control().await,
        StreamControl::Subscribe { .. }
    ));
    let generation = 77;
    to_sharer
        .inbox
        .deliver(info_control(TRACK, stream_info(generation, false)));
    to_sharer.inbox.deliver(parent_control(
        TRACK,
        StreamParent {
            generation,
            parent: Some(forger.peer),
            depth: 2,
        },
    ));

    // The forger keys its link and relays one genuine keyframe.
    let keys = LinkKeys {
        local_device: Arc::clone(&forger.device),
        local_account_id: forger.peer.account_id,
        peer: viewer.carrier_peer(),
        session_id: to_forger.end.session,
        room_id: ROOM,
        channel_id: CHANNEL,
    };
    let (mut sealer, grant) =
        VideoSealer::new(keys, 1, runtime_time_ms().expect("a clock")).expect("a video key");
    to_forger.inbox.deliver_video_key(grant);
    let encoded = |keyframe| EncodedVideoFrame {
        track: TrackKind::SCREEN,
        encoding: 0,
        temporal: 0,
        keyframe,
        capture_timestamp_us: 5,
        capture_unix_us: 0,
        codec: AudioCodecProfile::H264_ANNEXB,
        payload: vec![0x33; 100],
    };
    let scope = (ROOM, CHANNEL);
    let genuine = ShareFrame::sign(
        &sharer.device,
        scope,
        TRACK,
        generation,
        0,
        0,
        0,
        0,
        encoded(true),
    )
    .expect("the sharer signs");
    to_forger
        .send_frame(&sealer.seal(&genuine, Instant::now()).expect("sealed"))
        .await;
    assert!(matches!(next_event(&mut watch).await, ViewerEvent::Info(_)));
    let frame = next_frame(&mut watch).await;
    assert_eq!((frame.sequence, frame.keyframe), (0, true));

    // Then frames whose signed origin it changed: none reaches the decoder,
    // and after three the viewer asks for another parent.
    for sequence in 1..=3 {
        let signed = ShareFrame::sign(
            &sharer.device,
            scope,
            TRACK,
            generation,
            0,
            0,
            sequence,
            sequence.saturating_sub(1),
            encoded(false),
        )
        .expect("the sharer signs");
        let mut changed = SignedVideoFrame::decode(&signed.plaintext).expect("a signed frame");
        changed.origin.capture_timestamp_us += 1;
        let forged = ShareFrame::parse(changed.encode().expect("encoded")).expect("parsed");
        to_forger
            .send_frame(&sealer.seal(&forged, Instant::now()).expect("sealed"))
            .await;
    }
    loop {
        if let StreamControl::Reparent { reparent, .. } = to_sharer.next_control().await {
            assert_eq!(reparent.generation, generation);
            assert_eq!(reparent.parent, forger.peer);
            assert_eq!(reparent.reason, ReparentReason::FORGED);
            break;
        }
    }
    while let Ok(event) = watch.events.try_recv() {
        assert!(
            !matches!(event, ViewerEvent::Frame(_)),
            "a changed frame was decoded"
        );
    }
}

/// A frame whose AAD names a codec this build does not know seals and opens at
/// its hop, and the viewer drops it instead of playing it: a later codec is
/// not this build's to decode, and its frames do not end the watch.
#[tokio::test(start_paused = true)]
async fn a_frame_whose_aad_names_an_unknown_codec_is_dropped_and_the_watch_goes_on() {
    let viewer = Node::new(1, relay(WIDE_UPLOAD));
    let sharer = RawPeer::new(0);
    let mut to_sharer = connect_raw(&viewer, &sharer);

    let mut watch = viewer
        .runtime
        .watch(sharer.peer, TrackKind::SCREEN, both(), WatchAsk::MAIN)
        .await
        .expect("the watch starts");
    assert!(matches!(
        to_sharer.next_control().await,
        StreamControl::Subscribe { .. }
    ));
    let generation = 91;
    to_sharer
        .inbox
        .deliver(info_control(TRACK, stream_info(generation, false)));
    assert!(matches!(next_event(&mut watch).await, ViewerEvent::Info(_)));
    to_sharer.inbox.deliver(parent_control(
        TRACK,
        StreamParent {
            generation,
            parent: None,
            depth: 1,
        },
    ));

    let keys = LinkKeys {
        local_device: Arc::clone(&sharer.device),
        local_account_id: sharer.peer.account_id,
        peer: viewer.carrier_peer(),
        session_id: to_sharer.end.session,
        room_id: ROOM,
        channel_id: CHANNEL,
    };
    let (mut sealer, grant) =
        VideoSealer::new(keys, 1, runtime_time_ms().expect("a clock")).expect("a video key");
    to_sharer.inbox.deliver_video_key(grant);
    let signed = |codec: AudioCodecProfile, sequence: u64| {
        ShareFrame::sign(
            &sharer.device,
            (ROOM, CHANNEL),
            TRACK,
            generation,
            0,
            0,
            sequence,
            sequence,
            EncodedVideoFrame {
                track: TrackKind::SCREEN,
                encoding: 0,
                temporal: 0,
                keyframe: true,
                capture_timestamp_us: 1 + sequence,
                capture_unix_us: 0,
                codec,
                payload: vec![0x44; 100],
            },
        )
        .expect("the sharer signs")
    };

    let future = AudioCodecProfile::from_code(77).expect("an open codec code");
    assert!(!future.is_known());
    to_sharer
        .send_frame(
            &sealer
                .seal(&signed(future, 0), Instant::now())
                .expect("the AAD of an unknown codec seals"),
        )
        .await;
    sleep(Duration::from_millis(50)).await;
    assert_eq!(
        viewer
            .runtime
            .watch_status(watch.id)
            .await
            .expect("the watch runs")
            .totals
            .received_frames,
        0,
        "an unknown codec never reaches the viewer"
    );
    while let Ok(event) = watch.events.try_recv() {
        assert!(
            !matches!(event, ViewerEvent::Frame(_) | ViewerEvent::Ended(_)),
            "an unknown codec plays nothing and ends nothing: {event:?}"
        );
    }

    // The announced codec still plays on the same watch: the receiver dropped
    // one frame, it did not end the call.
    to_sharer
        .send_frame(
            &sealer
                .seal(&signed(AudioCodecProfile::H264_ANNEXB, 0), Instant::now())
                .expect("sealed"),
        )
        .await;
    let played = next_frame(&mut watch).await;
    assert_eq!(played.sequence, 0);
    assert_eq!(played.codec, AudioCodecProfile::H264_ANNEXB);
}

#[tokio::test(start_paused = true)]
async fn privacy_mode_viewers_feed_no_children() {
    let sharer = Node::new(0, relay(5_000_000));
    let private = Node::new(
        1,
        RelaySettings {
            privacy_mode: true,
            ..relay(WIDE_UPLOAD)
        },
    );
    let open = Node::new(2, relay(WIDE_UPLOAD));
    mesh(&[&sharer, &private, &open]);
    let (_, encoder) = go_live(&sharer, 1_000).await;
    let mut private_watch = private.watch(&sharer).await;
    next_frame(&mut private_watch).await;
    sleep(Duration::from_secs(3)).await;

    // The sharer's one place is taken and the private viewer feeds nobody:
    // the sharer lowers its bitrate for a second place of its own.
    let mut open_watch = open.watch(&sharer).await;
    next_frame(&mut open_watch).await;
    until_state(&sharer, |state| placed_in(state, &open, None, 1)).await;
    assert!(placed_in(&sharer.state(), &private, None, 1));
    assert!(encoder.bitrate().is_some_and(|bitrate| bitrate < 2_500_000));
}

#[tokio::test(start_paused = true)]
async fn blocks_keep_blocked_pairs_apart_in_the_tree() {
    // The upload feeds one 1080p30 child at the start and two after the
    // admission step-down to 40 %.
    let sharer = Node::new(0, relay(5_000_000));
    let relayer = Node::new(1, relay(WIDE_UPLOAD));
    let blocker = Node::new(2, relay(WIDE_UPLOAD));
    let blocked = Node::new(3, relay(WIDE_UPLOAD));
    mesh(&[&sharer, &relayer, &blocker, &blocked]);
    let (_, _encoder) = go_live(&sharer, 1_000).await;
    let mut relayer_watch = relayer.watch(&sharer).await;
    next_frame(&mut relayer_watch).await;
    sleep(Duration::from_secs(3)).await;

    // A viewer that blocked the only relaying viewer refuses it as parent.
    blocker.block(&[&relayer]);
    let mut blocker_watch = blocker.watch(&sharer).await;
    next_frame(&mut blocker_watch).await;
    until_state(&sharer, |state| {
        placement_in(state, &blocker).is_some_and(|live| live.parent != Some(relayer.peer))
    })
    .await;
    sleep(Duration::from_secs(3)).await;
    assert!(placement(&sharer, &blocker).is_some_and(|live| live.parent != Some(relayer.peer)));

    // A relaying viewer that blocked a viewer hands it back.
    relayer.block(&[&blocked]);
    let mut blocked_watch = blocked.watch(&sharer).await;
    next_frame(&mut blocked_watch).await;
    sleep(Duration::from_secs(2)).await;
    assert!(
        placement(&sharer, &blocked).is_some_and(|live| live.parent != Some(relayer.peer)),
        "{:?}",
        placement(&sharer, &blocked)
    );
    in_order(&mut blocked_watch, 5).await;
}

#[tokio::test(start_paused = true)]
async fn the_bitrate_steps_down_before_a_watch_is_refused_full() {
    // An upload that feeds one child at the start and two at the floor.
    let sharer = Node::new(0, relay(5_000_000));
    let no_relay = RelaySettings {
        help_relay: false,
        ..relay(WIDE_UPLOAD)
    };
    let viewers: Vec<Node> = (1..=3).map(|index| Node::new(index, no_relay)).collect();
    let mut everyone: Vec<&Node> = vec![&sharer];
    everyone.extend(viewers.iter());
    mesh(&everyone);
    let (_, encoder) = go_live(&sharer, 1_000).await;

    let mut first = keeping_up(viewers[0].watch(&sharer).await);
    next_frame(&mut first).await;
    assert_eq!(encoder.bitrate(), Some(2_250_000));
    let mut second = keeping_up(viewers[1].watch(&sharer).await);
    next_frame(&mut second).await;
    until_encoder(&encoder, |encoder| encoder.bitrate() == Some(1_800_000)).await;

    let mut third = viewers[2].watch(&sharer).await;
    assert_eq!(ended(&mut third).await, WatchEnd::Full);
    let state = sharer.state();
    let live = state.live.get(&TRACK).expect("still live");
    assert_eq!(live.viewers.len(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_path_turning_relayed_lowers_the_quality_with_a_notice() {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let no_relay = RelaySettings {
        help_relay: false,
        ..relay(WIDE_UPLOAD)
    };
    let viewers: Vec<Node> = (1..=3).map(|index| Node::new(index, no_relay)).collect();
    for viewer in &viewers {
        connect(&sharer, viewer);
    }
    let (_, encoder) = go_live(&sharer, 1_000).await;
    let mut watches = Vec::new();
    for viewer in &viewers {
        let mut watch = viewer.watch(&sharer).await;
        next_frame(&mut watch).await;
        watches.push(watch);
    }
    for viewer in &viewers {
        sharer.end_to(viewer).set_path(HubTransportPath::Relay);
    }
    until_encoder(&encoder, |encoder| {
        encoder.noticed(SharerNotice::RelayBudget)
    })
    .await;
    assert!(encoder.bitrate().is_some_and(|bitrate| bitrate < 2_500_000));
    for watch in &mut watches {
        in_order(watch, 5).await;
    }
}

#[tokio::test(start_paused = true)]
async fn a_path_staying_relayed_lowers_the_bitrate_once_and_lets_it_climb() {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let viewer = Node::new(
        1,
        RelaySettings {
            help_relay: false,
            ..relay(WIDE_UPLOAD)
        },
    );
    connect(&sharer, &viewer);
    let (_, encoder) = go_live(&sharer, 1_000).await;
    let mut watch = viewer.watch(&sharer).await;
    next_frame(&mut watch).await;
    tokio::spawn(async move { while watch.events.recv().await.is_some() {} });
    sharer.end_to(&viewer).set_path(HubTransportPath::Relay);
    until_encoder(&encoder, |encoder| {
        encoder.noticed(SharerNotice::RelayBudget)
    })
    .await;
    let lowered = encoder.bitrate().expect("a bitrate");
    sleep(Duration::from_secs(12)).await;
    let notices = lock(&encoder.log)
        .notices
        .iter()
        .filter(|notice| **notice == SharerNotice::RelayBudget)
        .count();
    assert_eq!(notices, 1, "one lowering for one turn to a relayed path");
    assert!(
        encoder.bitrate().is_some_and(|bitrate| bitrate > lowered),
        "a healthy relayed path climbs back: {:?} after {lowered}",
        encoder.bitrate()
    );
}

#[tokio::test(start_paused = true)]
async fn a_blocked_account_is_refused_as_unavailable() {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let viewer = Node::new(1, relay(WIDE_UPLOAD));
    connect(&sharer, &viewer);
    let (_, _encoder) = go_live(&sharer, 1_000).await;

    sharer.block(&[&viewer]);
    let mut refused = viewer.watch(&sharer).await;
    assert_eq!(ended(&mut refused).await, WatchEnd::Unavailable);

    sharer.block(&[]);
    let mut watch = viewer.watch(&sharer).await;
    next_frame(&mut watch).await;
    // A block that lands mid-watch ends it the same way.
    sharer.block(&[&viewer]);
    assert_eq!(ended(&mut watch).await, WatchEnd::Unavailable);
    until_state(&sharer, |state| {
        state
            .live
            .get(&TRACK)
            .is_some_and(|live| live.viewers.is_empty())
    })
    .await;

    // A viewer never watches an account it blocked.
    sharer.block(&[]);
    viewer.block(&[&sharer]);
    sleep(Duration::from_millis(10)).await;
    assert_eq!(
        viewer
            .runtime
            .watch(sharer.peer, TrackKind::SCREEN, both(), WatchAsk::MAIN)
            .await
            .err(),
        Some(ScreenShareError::Blocked)
    );
    viewer.block(&[]);
    let mut watch = viewer.watch(&sharer).await;
    next_frame(&mut watch).await;
    viewer.block(&[&sharer]);
    assert_eq!(ended(&mut watch).await, WatchEnd::Blocked);
}

#[tokio::test(start_paused = true)]
async fn stopping_the_share_ends_every_watch_and_a_late_watch_is_refused() {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let first = Node::new(1, relay(WIDE_UPLOAD));
    let second = Node::new(2, relay(WIDE_UPLOAD));
    mesh(&[&sharer, &first, &second]);
    let (_, encoder) = go_live(&sharer, 1_000).await;
    let mut first_watch = first.watch(&sharer).await;
    let mut second_watch = second.watch(&sharer).await;
    next_frame(&mut first_watch).await;
    next_frame(&mut second_watch).await;

    sharer
        .runtime
        .stop(TrackKind::SCREEN, ShareEnd::Stopped)
        .await
        .expect("the share stops");
    assert_eq!(ended(&mut first_watch).await, WatchEnd::StreamEnded);
    assert_eq!(ended(&mut second_watch).await, WatchEnd::StreamEnded);
    until_encoder(&encoder, |encoder| {
        encoder.ended() == Some(ShareEnd::Stopped)
    })
    .await;
    assert!(sharer.state().live.is_empty());
    until_state(&first, |state| {
        state.streams.is_empty() && state.watching.is_empty()
    })
    .await;
    // A second stop does nothing; a late watch hears the share is over.
    assert_eq!(
        sharer
            .runtime
            .stop(TrackKind::SCREEN, ShareEnd::Stopped)
            .await,
        Err(ScreenShareError::NotLive)
    );
    let mut late = first.watch(&sharer).await;
    assert_eq!(ended(&mut late).await, WatchEnd::NotLive);
}

#[tokio::test(start_paused = true)]
async fn a_transport_blip_resumes_the_same_watch_on_a_fresh_keyframe() {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let viewer = Node::new(1, relay(WIDE_UPLOAD));
    connect(&sharer, &viewer);
    let (_, _encoder) = go_live(&sharer, 1_000).await;
    let mut watch = viewer.watch(&sharer).await;
    let last = next_frame(&mut watch).await.sequence;
    cut_link(&sharer, &viewer, true);
    assert!(notified(&mut watch, ViewerNotice::Reconnecting).await);
    // The measured relink took almost seven seconds.
    tokio::time::advance(Duration::from_secs(7)).await;
    connect(&sharer, &viewer);
    let first = next_frame(&mut watch).await;
    assert!(first.keyframe && first.sequence > last);
    in_order(&mut watch, 5).await;
}

#[tokio::test(start_paused = true)]
async fn an_interrupted_watch_expires_or_stops_on_block_or_permission_loss() {
    for end in [WatchEnd::LinkLost, WatchEnd::Blocked, WatchEnd::Unavailable] {
        let sharer = Node::new(0, relay(WIDE_UPLOAD));
        let viewer = Node::new(1, relay(WIDE_UPLOAD));
        connect(&sharer, &viewer);
        let (_, _encoder) = go_live(&sharer, 1_000).await;
        let mut watch = viewer.watch(&sharer).await;
        next_frame(&mut watch).await;
        cut_link(&sharer, &viewer, true);
        assert!(notified(&mut watch, ViewerNotice::Reconnecting).await);
        match end {
            WatchEnd::Blocked => viewer.block(&[&sharer]),
            WatchEnd::Unavailable => viewer
                .runtime
                .set_stream_permissions(viewer.key, BTreeSet::new()),
            _ => tokio::time::advance(Duration::from_secs(16)).await,
        }
        assert_eq!(ended(&mut watch).await, end);
    }
}

#[tokio::test(start_paused = true)]
async fn a_lost_link_ends_the_watch_and_leaves_the_share() {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let viewer = Node::new(1, relay(WIDE_UPLOAD));
    connect(&sharer, &viewer);
    let (_, _encoder) = go_live(&sharer, 1_000).await;
    let mut watch = viewer.watch(&sharer).await;
    next_frame(&mut watch).await;
    disconnect(&sharer, &viewer);
    assert_eq!(ended(&mut watch).await, WatchEnd::LinkLost);
    until_state(&sharer, |state| {
        state
            .live
            .get(&TRACK)
            .is_some_and(|live| live.viewers.is_empty())
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_listen_standing_ends_the_share_and_refuses_a_new_one() {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let viewer = Node::new(1, relay(WIDE_UPLOAD));
    connect(&sharer, &viewer);
    let (_, encoder) = go_live(&sharer, 1_000).await;
    let mut watch = viewer.watch(&sharer).await;
    next_frame(&mut watch).await;

    sharer.runtime.set_may_share(sharer.key, false);
    until_encoder(&encoder, |encoder| {
        encoder.ended() == Some(ShareEnd::ListenStanding)
    })
    .await;
    assert_eq!(ended(&mut watch).await, WatchEnd::StreamEnded);
    assert_eq!(
        sharer
            .runtime
            .start(settings(AudioCodecProfile::H264_ANNEXB))
            .await
            .err(),
        Some(ScreenShareError::NoSpeakStanding)
    );
    sharer.runtime.set_may_share(sharer.key, true);
    let (_, _again) = go_live(&sharer, 1_000).await;
}

#[tokio::test(start_paused = true)]
async fn locking_the_app_stops_the_share_and_the_watch() {
    let device = Node::new(0, relay(WIDE_UPLOAD));
    let viewer = Node::new(1, relay(WIDE_UPLOAD));
    let other = Node::new(2, relay(WIDE_UPLOAD));
    mesh(&[&device, &viewer, &other]);
    let (_, encoder) = go_live(&device, 1_000).await;
    let (_, _other_encoder) = go_live(&other, 1_000).await;
    let mut viewer_watch = viewer.watch(&device).await;
    next_frame(&mut viewer_watch).await;
    let mut device_watch = device.watch(&other).await;
    next_frame(&mut device_watch).await;

    let stopped = device.runtime.lock_stop().await;
    assert!(stopped.share && stopped.watch);
    assert_eq!(ended(&mut device_watch).await, WatchEnd::AppLocked);
    assert_eq!(ended(&mut viewer_watch).await, WatchEnd::StreamEnded);
    until_encoder(&encoder, |encoder| {
        encoder.ended() == Some(ShareEnd::AppLocked)
    })
    .await;
    let again = device.runtime.lock_stop().await;
    assert!(!again.share && !again.watch);
}

#[tokio::test(start_paused = true)]
async fn a_viewer_that_cannot_decode_the_stream_is_refused() {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let viewer = Node::new(1, relay(WIDE_UPLOAD));
    connect(&sharer, &viewer);
    let (generation, _encoder) = go_live(&sharer, 1_000).await;
    let mut vp8_only = viewer
        .runtime
        .watch(
            sharer.peer,
            TrackKind::SCREEN,
            VideoDecoders::VP8,
            WatchAsk::MAIN,
        )
        .await
        .expect("the watch starts");
    assert_eq!(ended(&mut vp8_only).await, WatchEnd::UnsupportedCodec);

    // A codec change mid-watch the viewer cannot decode ends it too.
    let mut h264_only = viewer
        .runtime
        .watch(
            sharer.peer,
            TrackKind::SCREEN,
            VideoDecoders::H264_ANNEXB,
            WatchAsk::MAIN,
        )
        .await
        .expect("the watch starts");
    next_frame(&mut h264_only).await;
    sharer
        .runtime
        .update_share(
            TrackKind::SCREEN,
            generation,
            settings(AudioCodecProfile::VP8),
        )
        .await
        .expect("the share changes");
    assert_eq!(ended(&mut h264_only).await, WatchEnd::UnsupportedCodec);
}

#[tokio::test(start_paused = true)]
async fn a_second_start_or_watch_is_the_same_action_and_nonsense_is_refused() {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let viewer = Node::new(1, relay(WIDE_UPLOAD));
    let stranger = Node::new(2, relay(WIDE_UPLOAD));
    connect(&sharer, &viewer);
    let (_, _encoder) = go_live(&sharer, 1_000).await;
    assert_eq!(
        sharer
            .runtime
            .start(settings(AudioCodecProfile::H264_ANNEXB))
            .await
            .err(),
        Some(ScreenShareError::AlreadyLive)
    );
    let mut watch = viewer.watch(&sharer).await;
    assert_eq!(
        viewer
            .runtime
            .watch(sharer.peer, TrackKind::SCREEN, both(), WatchAsk::MAIN)
            .await
            .err(),
        Some(ScreenShareError::AlreadyWatching)
    );
    next_frame(&mut watch).await;
    assert_eq!(
        sharer
            .runtime
            .watch(sharer.peer, TrackKind::SCREEN, both(), WatchAsk::MAIN)
            .await
            .err(),
        Some(ScreenShareError::OwnStream)
    );
    assert_eq!(
        viewer
            .runtime
            .watch(stranger.peer, TrackKind::SCREEN, both(), WatchAsk::MAIN)
            .await
            .err(),
        Some(ScreenShareError::SharerUnreachable)
    );
    let invalid = EncodedVideoFrame {
        track: TrackKind::SCREEN,
        encoding: 0,
        temporal: 0,
        keyframe: true,
        capture_timestamp_us: 1,
        capture_unix_us: 0,
        codec: AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS,
        payload: vec![1],
    };
    assert_eq!(
        sharer.runtime.push_frame(invalid).err(),
        Some(ScreenShareError::InvalidFrame)
    );
    let outside = ScreenShareRuntime::default();
    assert_eq!(
        outside
            .start(settings(AudioCodecProfile::H264_ANNEXB))
            .await
            .err(),
        Some(ScreenShareError::NotInCall)
    );
}

#[tokio::test(start_paused = true)]
async fn a_link_that_cannot_keep_up_skips_to_a_keyframe_and_the_encoder_slows() {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let viewer = Node::new(1, relay(WIDE_UPLOAD));
    connect(&sharer, &viewer);
    let (_, encoder) = go_live(&sharer, 10_000).await;
    let mut watch = viewer.watch(&sharer).await;
    let last = next_frame(&mut watch).await.sequence;

    // The link takes nothing more: the queue fills, the viewer skips to a
    // keyframe, and the only viewer's lag lowers the quality.
    sharer.end_to(&viewer).set_flow(Flow::Blocked);
    until_encoder(&encoder, |encoder| {
        encoder.noticed(SharerNotice::PathPressure)
    })
    .await;
    assert!(encoder.bitrate().is_some_and(|bitrate| bitrate < 2_500_000));

    // The link recovers: the viewer picks up again at a keyframe.
    sharer.end_to(&viewer).set_flow(Flow::Open);
    keyframe_after(&mut watch, last).await;
    in_order(&mut watch, 10).await;
}

#[tokio::test(start_paused = true)]
async fn a_hidden_stage_pauses_the_video_until_it_shows_again_from_a_keyframe() {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let viewer = Node::new(1, relay(WIDE_UPLOAD));
    connect(&sharer, &viewer);
    let (_, _encoder) = go_live(&sharer, 1_000).await;
    let mut watch = viewer.watch(&sharer).await;
    let last = next_frame(&mut watch).await.sequence;

    viewer
        .runtime
        .set_watch_ask(
            watch.id,
            WatchAsk {
                encoding: None,
                ..WatchAsk::MAIN
            },
        )
        .await
        .expect("the video pauses");
    sleep(Duration::from_millis(500)).await;
    while watch.events.try_recv().is_ok() {}
    sleep(Duration::from_secs(2)).await;
    while let Ok(event) = watch.events.try_recv() {
        assert!(
            !matches!(event, ViewerEvent::Frame(_)),
            "a hidden stage decodes nothing"
        );
    }
    viewer
        .runtime
        .set_watch_ask(watch.id, WatchAsk::MAIN)
        .await
        .expect("the video resumes");
    let resumed = next_frame(&mut watch).await;
    assert!(resumed.keyframe && resumed.sequence > last);
}

#[tokio::test(start_paused = true)]
async fn subscriptions_are_independent_per_publication() {
    let first = Node::new(0, relay(WIDE_UPLOAD));
    let second = Node::new(1, relay(WIDE_UPLOAD));
    let viewer = Node::new(2, relay(WIDE_UPLOAD));
    mesh(&[&first, &second, &viewer]);
    let (_, _first_encoder) = go_live(&first, 1_000).await;
    let (_, _second_encoder) = go_live(&second, 1_000).await;
    let mut first_watch = viewer.watch(&first).await;
    next_frame(&mut first_watch).await;
    let mut second_watch = viewer.watch(&second).await;
    next_frame(&mut second_watch).await;
    // Both subscriptions stand side by side.
    assert!(viewer.state().watching.contains(&(first.peer, TRACK)));
    assert!(viewer.state().watching.contains(&(second.peer, TRACK)));
    viewer
        .runtime
        .unwatch(first_watch.id, WatchEnd::Stopped)
        .await
        .expect("unwatch");
    assert_eq!(ended(&mut first_watch).await, WatchEnd::Stopped);
    // Stopping one leaves the other's stream running.
    next_frame(&mut second_watch).await;
    until_state(&first, |state| {
        state
            .live
            .get(&TRACK)
            .is_some_and(|live| live.viewers.is_empty())
    })
    .await;
    assert!(viewer.state().watching.contains(&(second.peer, TRACK)));
}

#[tokio::test(start_paused = true)]
async fn one_device_publishes_and_watches_both_tracks_for_three_minutes() {
    let a = Node::new(0, relay(WIDE_UPLOAD));
    let b = Node::new(1, relay(WIDE_UPLOAD));
    connect(&a, &b);
    let (_, _camera_a) = go_live_track(&a, TrackKind::CAMERA, 1_000).await;
    let (screen_a, _screen_encoder_a) = go_live_track(&a, TrackKind::SCREEN, 1_000).await;
    let (_, _camera_b) = go_live_track(&b, TrackKind::CAMERA, 1_000).await;
    let (_, _screen_encoder_b) = go_live_track(&b, TrackKind::SCREEN, 1_000).await;
    let mut a_camera = a.watch_track(&b, TrackKind::CAMERA).await;
    let mut a_screen = a.watch_track(&b, TrackKind::SCREEN).await;
    let mut b_camera = b.watch_track(&a, TrackKind::CAMERA).await;
    let mut b_screen = b.watch_track(&a, TrackKind::SCREEN).await;
    for watch in [&mut a_camera, &mut a_screen, &mut b_camera, &mut b_screen] {
        next_frame(watch).await;
    }

    // Three minutes, two key rotations: both publications and both
    // subscriptions on each device stay up.
    sleep(Duration::from_secs(180)).await;
    for watch in [&mut a_camera, &mut a_screen, &mut b_camera, &mut b_screen] {
        next_frame(watch).await;
    }
    for node in [&a, &b] {
        let state = node.state();
        assert!(state.live.contains_key(&TrackKind::CAMERA), "{state:?}");
        assert!(state.live.contains_key(&TrackKind::SCREEN), "{state:?}");
        assert!(state.watching.contains(&(a.peer, TrackKind::CAMERA)) || node.peer == a.peer);
        assert!(state.watching.contains(&(b.peer, TrackKind::CAMERA)) || node.peer == b.peer);
        assert!(state.watching.contains(&(a.peer, TrackKind::SCREEN)) || node.peer == a.peer);
        assert!(state.watching.contains(&(b.peer, TrackKind::SCREEN)) || node.peer == b.peer);
    }

    // The peer stops and starts its other track; the subscription to this
    // one is untouched and keeps delivering.
    a.runtime
        .stop(TrackKind::SCREEN, ShareEnd::Stopped)
        .await
        .expect("the screen stops");
    sleep(Duration::from_secs(2)).await;
    next_frame(&mut b_camera).await;
    let (_, _restarted) = go_live_track(&a, TrackKind::SCREEN, 1_000).await;
    sleep(Duration::from_secs(2)).await;
    next_frame(&mut b_camera).await;
    assert!(b.state().watching.contains(&(a.peer, TrackKind::CAMERA)));
    assert!(b.state().live.contains_key(&TrackKind::CAMERA));
    let _ = screen_a;
}

#[tokio::test(start_paused = true)]
async fn moving_to_another_call_ends_the_share_and_its_watch() {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let viewer = Node::new(1, relay(WIDE_UPLOAD));
    connect(&sharer, &viewer);
    let (_, encoder) = go_live(&sharer, 1_000).await;
    let mut watch = viewer.watch(&sharer).await;
    next_frame(&mut watch).await;

    sharer.runtime.enter(ShareScope {
        key: ShareScopeKey::Space {
            room_id: ROOM,
            channel_id: RoomChannelId::from_bytes([0x53; 32]),
            join_id: VoiceJoinId::from_bytes([0x99; 16]),
        },
        local: sharer.peer,
        device: Arc::clone(&sharer.device),
        room_id: ROOM,
        channel_id: RoomChannelId::from_bytes([0x53; 32]),
        relay_tree: true,
        may_share: true,
        on_live: Arc::new(|_| {}),
        control: Arc::new(super::RemoteControl::unsupported()),
    });
    until_encoder(&encoder, |encoder| {
        encoder.ended() == Some(ShareEnd::CallLeft)
    })
    .await;
    assert_eq!(ended(&mut watch).await, WatchEnd::StreamEnded);
    assert_eq!(sharer.state(), ScreenShareState::default());
}

// -- The share's sound --

/// Samples of one stereo 20 ms sound frame.
const SOUND_SAMPLES: usize = 1_920;

fn with_sound(codec: AudioCodecProfile) -> ShareSettings {
    let mut settings = settings(codec);
    settings.stream.audio = true;
    settings
}

/// `node` goes live with sound, a 30 fps encoder of `bytes`-byte frames
/// behind it.
async fn go_live_with_sound(node: &Node, bytes: usize) -> (u64, Encoder) {
    let share = node
        .runtime
        .start(with_sound(AudioCodecProfile::H264_ANNEXB))
        .await
        .expect("the share starts");
    let encoder = Encoder::start(node, share.events, 30, bytes);
    (share.generation, encoder)
}

/// Frame `index` of a 440 Hz tone, the same in both channels.
fn tone_frame(index: u64) -> Vec<i16> {
    let first = index * 960;
    (0..960_u64)
        .flat_map(|offset| {
            let seconds = (first + offset) as f32 / 48_000.0;
            let sample = (f32::sin(seconds * 440.0 * std::f32::consts::TAU) * 12_000.0) as i16;
            [sample, sample]
        })
        .collect()
}

fn sound_frame(index: u64) -> StreamAudioFrame {
    StreamAudioFrame::new(tone_frame(index), 1 + index * 20_000).expect("a sound frame")
}

/// What the system plays on a test device: a tone, or digital silence,
/// pushed into its share every 20 ms on the capture's clock.
struct SoundSource {
    silent: Arc<AtomicBool>,
    /// Frames the share took.
    accepted: Arc<AtomicU64>,
    task: JoinHandle<()>,
}

impl SoundSource {
    fn start(node: &Node) -> Self {
        let runtime = Arc::clone(&node.runtime);
        let silent = Arc::new(AtomicBool::new(false));
        let quiet = Arc::clone(&silent);
        let accepted = Arc::new(AtomicU64::new(0));
        let taken = Arc::clone(&accepted);
        let task = tokio::spawn(async move {
            let mut ticks = interval(Duration::from_millis(20));
            let mut captured = 0_u64;
            loop {
                ticks.tick().await;
                let frame = if quiet.load(Ordering::Acquire) {
                    StreamAudioFrame::new(vec![0; SOUND_SAMPLES], 1 + captured * 20_000)
                        .expect("a sound frame")
                } else {
                    sound_frame(captured)
                };
                if runtime.push_audio(frame) == Ok(PushOutcome::Accepted) {
                    taken.fetch_add(1, Ordering::Relaxed);
                }
                captured += 1;
            }
        });
        Self {
            silent,
            accepted,
            task,
        }
    }

    fn set_silent(&self, silent: bool) {
        self.silent.store(silent, Ordering::Release);
    }

    /// Stops the capture; returns how many frames the share took.
    fn stop(&self) -> u64 {
        self.task.abort();
        self.accepted.load(Ordering::Relaxed)
    }
}

/// A voice session's mix on a test device: every 20 ms it takes the watched
/// stream's sound, as the session does, and counts the frames it played and
/// those it heard the tone in.
struct Mix {
    counts: watch::Receiver<(u64, u64)>,
    _task: JoinHandle<()>,
}

impl Mix {
    fn start(node: &Node) -> Self {
        let output = node.runtime.stream_audio();
        let (counts, seen) = watch::channel((0_u64, 0_u64));
        let task = tokio::spawn(async move {
            let mut ticks = interval(Duration::from_millis(20));
            loop {
                ticks.tick().await;
                if let Some(pcm) = output.next_frame() {
                    assert_eq!(pcm.len(), 960, "the mix takes one channel");
                    let loud = pcm.iter().any(|sample| sample.unsigned_abs() > 1_000);
                    counts.send_modify(|(played, heard)| {
                        *played += 1;
                        *heard += u64::from(loud);
                    });
                }
            }
        });
        Self {
            counts: seen,
            _task: task,
        }
    }

    /// Frames the mix played so far.
    fn played(&self) -> u64 {
        self.counts.borrow().0
    }

    /// Waits until the mix heard the tone in `frames` more frames.
    async fn hears(&self, frames: u64) {
        let mut counts = self.counts.clone();
        let from = counts.borrow().1;
        timeout(BOUND, counts.wait_for(|(_, heard)| *heard >= from + frames))
            .await
            .expect("the tone in time")
            .expect("the mix runs");
    }
}

#[tokio::test(start_paused = true)]
async fn a_shares_sound_plays_in_the_viewers_mix_while_its_stage_is_hidden() {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let viewer = Node::new(1, relay(WIDE_UPLOAD));
    connect(&sharer, &viewer);
    let (_, _encoder) = go_live_with_sound(&sharer, 1_000).await;
    let _sound = SoundSource::start(&sharer);
    let mix = Mix::start(&viewer);
    let mut watch = keeping_up(viewer.watch(&sharer).await);
    match next_event(&mut watch).await {
        ViewerEvent::Info(info) => assert!(info.sound, "the stream says it has sound"),
        other => panic!("the stream info comes first, not {other:?}"),
    }
    mix.hears(10).await;

    // A hidden stage pauses the video, never the sound.
    viewer
        .runtime
        .set_watch_ask(
            watch.id,
            WatchAsk {
                encoding: None,
                ..WatchAsk::MAIN
            },
        )
        .await
        .expect("the video pauses");
    sleep(Duration::from_secs(1)).await;
    mix.hears(25).await;

    // The app lock stops the watch, and its sound at once.
    let stopped = viewer.runtime.lock_stop().await;
    assert!(stopped.watch);
    assert!(!viewer.runtime.stream_audio.is_playing());
}

#[tokio::test(start_paused = true)]
async fn the_newest_watched_screen_plays_its_sound_whatever_the_peer_order() {
    let viewer = Node::new(0, relay(WIDE_UPLOAD));
    let first = Node::new(1, relay(WIDE_UPLOAD));
    let second = Node::new(2, relay(WIDE_UPLOAD));
    mesh(&[&viewer, &first, &second]);
    assert!(first.peer < second.peer, "the silent share sorts first");
    let (_, _silent) = go_live(&first, 1_000).await;
    let (_, _loud) = go_live_with_sound(&second, 1_000).await;
    let _sound = SoundSource::start(&second);
    let mix = Mix::start(&viewer);
    let mut silent_watch = keeping_up(viewer.watch(&first).await);
    next_frame(&mut silent_watch).await;
    let mut loud_watch = keeping_up(viewer.watch(&second).await);
    next_frame(&mut loud_watch).await;
    mix.hears(10).await;
}

#[tokio::test(start_paused = true)]
async fn sound_goes_out_only_while_the_share_carries_it_and_silence_is_not_sent() {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let viewer = Node::new(1, relay(WIDE_UPLOAD));
    connect(&sharer, &viewer);
    let (generation, _encoder) = go_live(&sharer, 1_000).await;
    let sound = SoundSource::start(&sharer);
    let mix = Mix::start(&viewer);
    let mut watch = keeping_up(viewer.watch(&sharer).await);
    next_frame(&mut watch).await;
    sleep(Duration::from_secs(1)).await;
    assert_eq!(mix.played(), 0, "a share without sound sends none");

    // Sound turned on while live: the viewer hears it.
    sharer
        .runtime
        .update_share(
            TrackKind::SCREEN,
            generation,
            with_sound(AudioCodecProfile::H264_ANNEXB),
        )
        .await
        .expect("the share changes");
    mix.hears(10).await;

    // Digital silence is not sent: once what played fades, nothing plays.
    sound.set_silent(true);
    sleep(Duration::from_millis(500)).await;
    let played = mix.played();
    sleep(Duration::from_secs(1)).await;
    assert_eq!(mix.played(), played, "silence costs nothing on the wire");

    // The sound comes back at once after the pause.
    sound.set_silent(false);
    mix.hears(10).await;

    // Turned off, nothing more goes out.
    sharer
        .runtime
        .update_share(
            TrackKind::SCREEN,
            generation,
            settings(AudioCodecProfile::H264_ANNEXB),
        )
        .await
        .expect("the share changes");
    // NetEq conceals what it still holds before it falls silent: a stream's buffer keeps up
    // to a second.
    sleep(Duration::from_secs(1)).await;
    let played = mix.played();
    sleep(Duration::from_secs(1)).await;
    assert_eq!(mix.played(), played);

    // Recreating the encoder in the same generation must not reuse old frame numbers.
    sharer
        .runtime
        .update_share(
            TrackKind::SCREEN,
            generation,
            with_sound(AudioCodecProfile::H264_ANNEXB),
        )
        .await
        .expect("sound resumes");
    timeout(Duration::from_millis(500), mix.hears(5))
        .await
        .expect("the recreated encoder's frames play immediately");
}

#[tokio::test(start_paused = true)]
async fn a_relaying_viewer_passes_the_sound_on() {
    let sharer = Node::new(0, relay(NARROW_UPLOAD));
    let relayer = Node::new(1, relay(WIDE_UPLOAD));
    let child = Node::new(2, relay(WIDE_UPLOAD));
    mesh(&[&sharer, &relayer, &child]);
    let (_, _encoder) = go_live_with_sound(&sharer, 1_000).await;
    let _sound = SoundSource::start(&sharer);
    let mut relayer_watch = keeping_up(relayer.watch(&sharer).await);
    next_frame(&mut relayer_watch).await;
    sleep(Duration::from_secs(3)).await;

    let mix = Mix::start(&child);
    let mut child_watch = keeping_up(child.watch(&sharer).await);
    next_frame(&mut child_watch).await;
    until_state(&sharer, |state| placed_in(state, &child, Some(&relayer), 2)).await;
    mix.hears(25).await;
    assert!(placed_in(&sharer.state(), &child, Some(&relayer), 2));
}

#[tokio::test(start_paused = true)]
async fn a_capture_that_outruns_the_share_is_dropped_not_queued() {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let (_, _encoder) = go_live_with_sound(&sharer, 1_000).await;
    // Nothing yields between the pushes: the hub takes eight, 160 ms.
    let accepted = (0..20)
        .map(|index| sharer.runtime.push_audio(sound_frame(index)))
        .filter(|outcome| *outcome == Ok(PushOutcome::Accepted))
        .count();
    assert_eq!(accepted, 8);

    assert_eq!(
        StreamAudioFrame::new(vec![0; 960], 1).err(),
        Some(ScreenShareError::InvalidFrame),
        "a mono frame is no stereo frame"
    );
    assert_eq!(
        StreamAudioFrame::new(vec![0; SOUND_SAMPLES], 0).err(),
        Some(ScreenShareError::InvalidFrame)
    );
    let outside = ScreenShareRuntime::default();
    assert_eq!(
        outside.push_audio(sound_frame(0)).err(),
        Some(ScreenShareError::NotInCall)
    );
}

#[tokio::test(start_paused = true)]
async fn a_links_sound_lane_keeps_the_newest_500_ms_even_while_paused() {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let viewer = Node::new(1, relay(WIDE_UPLOAD));
    let (end, _viewer_end) = MemoryEnd::pair(sharer.carrier_peer(), viewer.carrier_peer());
    end.set_flow(Flow::Blocked);
    let keys = LinkKeys {
        local_device: Arc::clone(&sharer.device),
        local_account_id: sharer.peer.account_id,
        peer: viewer.carrier_peer(),
        session_id: end.session,
        room_id: ROOM,
        channel_id: CHANNEL,
    };
    let (sealer, _grant) =
        VideoSealer::new(keys, 1, runtime_time_ms().expect("a clock")).expect("a video key");
    let (controls, _controls) = mpsc::channel(8);
    let carrier: Arc<dyn StreamCarrier> = end.clone();
    let sender = super::sender::LinkMux::spawn(
        carrier,
        sealer,
        Arc::new(std::sync::atomic::AtomicU32::new(2)),
        controls,
    );
    sender.set_paused(super::sender::LaneKey::own(TRACK, 0), false);
    let sound = |sequence: u64| {
        let encoded = EncodedVideoFrame {
            track: TrackKind::SCREEN,
            encoding: 0,
            temporal: 0,
            keyframe: false,
            capture_timestamp_us: 1 + sequence * 20_000,
            capture_unix_us: 0,
            codec: AudioCodecProfile::OPUS_STEREO_48K_20MS,
            payload: vec![0x11; 200],
        };
        Arc::new(
            ShareFrame::sign(
                &sharer.device,
                (ROOM, CHANNEL),
                TRACK,
                7,
                0,
                0,
                sequence,
                sequence,
                encoded,
            )
            .expect("the sharer signs"),
        )
    };

    for sequence in 0..40 {
        sender.push_audio(super::sender::LaneKey::own(TRACK, 0), &sound(sequence));
    }
    assert_eq!(
        sender.sound_waiting(super::sender::LaneKey::own(TRACK, 0)),
        (15..40).collect::<Vec<u64>>()
    );
    // The 25 waiting go into flight and stay there: the link takes nothing.
    sleep(Duration::from_millis(100)).await;
    for sequence in 40..80 {
        sender.push_audio(super::sender::LaneKey::own(TRACK, 0), &sound(sequence));
    }
    assert_eq!(
        sender.sound_waiting(super::sender::LaneKey::own(TRACK, 0)),
        (55..80).collect::<Vec<u64>>()
    );
    // A hidden stage pauses the video only.
    sender.set_paused(super::sender::LaneKey::own(TRACK, 0), true);
    assert_eq!(
        sender.sound_waiting(super::sender::LaneKey::own(TRACK, 0)),
        (55..80).collect::<Vec<u64>>()
    );
}

#[tokio::test(start_paused = true)]
async fn a_sound_frame_its_sharer_did_not_sign_is_never_played() {
    let viewer = Node::new(1, relay(WIDE_UPLOAD));
    let sharer = RawPeer::new(0);
    let mut to_sharer = connect_raw(&viewer, &sharer);
    let _watch = keeping_up(
        viewer
            .runtime
            .watch(sharer.peer, TrackKind::SCREEN, both(), WatchAsk::MAIN)
            .await
            .expect("the watch starts"),
    );
    assert!(matches!(
        to_sharer.next_control().await,
        StreamControl::Subscribe { .. }
    ));
    let generation = 78;
    to_sharer
        .inbox
        .deliver(info_control(TRACK, stream_info(generation, true)));
    to_sharer.inbox.deliver(parent_control(
        TRACK,
        StreamParent {
            generation,
            parent: None,
            depth: 1,
        },
    ));
    let keys = LinkKeys {
        local_device: Arc::clone(&sharer.device),
        local_account_id: sharer.peer.account_id,
        peer: viewer.carrier_peer(),
        session_id: to_sharer.end.session,
        room_id: ROOM,
        channel_id: CHANNEL,
    };
    let (mut sealer, grant) =
        VideoSealer::new(keys, 1, runtime_time_ms().expect("a clock")).expect("a video key");
    to_sharer.inbox.deliver_video_key(grant);
    let tone = StreamAudioEncoder::new()
        .expect("an encoder")
        .encode(&tone_frame(0))
        .expect("a packet");
    let signed = |sequence: u64| {
        let encoded = EncodedVideoFrame {
            track: TrackKind::SCREEN,
            encoding: 0,
            temporal: 0,
            keyframe: false,
            capture_timestamp_us: 1 + sequence * 20_000,
            capture_unix_us: 0,
            codec: AudioCodecProfile::OPUS_STEREO_48K_20MS,
            payload: tone.clone(),
        };
        ShareFrame::sign(
            &sharer.device,
            (ROOM, CHANNEL),
            TRACK,
            generation,
            0,
            0,
            sequence,
            sequence,
            encoded,
        )
        .expect("the sharer signs")
    };
    let output = viewer.runtime.stream_audio();

    // Frames whose signed origin was changed on the way never queue.
    for sequence in 0..3 {
        let mut changed = SignedVideoFrame::decode(&signed(sequence).plaintext).expect("signed");
        changed.origin.capture_timestamp_us += 1;
        let forged = ShareFrame::parse(changed.encode().expect("encoded")).expect("parsed");
        to_sharer
            .send_frame(&sealer.seal(&forged, Instant::now()).expect("sealed"))
            .await;
    }
    sleep(Duration::from_millis(100)).await;
    assert!(output.is_playing(), "the watch's sound is set to play");
    for _ in 0..6 {
        assert_eq!(output.next_frame(), None, "a forged frame was queued");
    }

    // A genuine one plays once the buffer has waited its turn.
    to_sharer
        .send_frame(&sealer.seal(&signed(3), Instant::now()).expect("sealed"))
        .await;
    sleep(Duration::from_millis(100)).await;
    // It plays as decoded audio, then NetEq conceals the silence after it.
    let played = (0..10)
        .filter(|_| output.next_played() == Some(PlayoutSource::Packet))
        .count();
    assert_eq!(played, 1);
}

/// What a viewer's mix played of a share's sound, tick by tick: how each
/// 20 ms tick played, or nothing.
struct PlayoutTrace {
    ticks: Arc<Mutex<Vec<Option<PlayoutSource>>>>,
    _task: JoinHandle<()>,
}

impl PlayoutTrace {
    fn start(node: &Node) -> Self {
        let output = node.runtime.stream_audio();
        let ticks = Arc::new(Mutex::new(Vec::new()));
        let traced = Arc::clone(&ticks);
        let task = tokio::spawn(async move {
            let mut clock = interval(Duration::from_millis(20));
            loop {
                clock.tick().await;
                let played = output.next_played();
                lock(&traced).push(played);
            }
        });
        Self { ticks, _task: task }
    }

    /// Waits until a tick played a frame of the stream.
    async fn first_heard(&self) {
        let heard = || {
            lock(&self.ticks)
                .iter()
                .any(|tick| matches!(tick, Some(PlayoutSource::Packet)))
        };
        timeout(BOUND, async {
            while !heard() {
                sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .expect("the sound in time");
    }
}

/// What a viewer heard of a share's sound over a long path.
struct HeardSound {
    /// Sound frames the share took.
    sent: u64,
    /// Ticks from the first that played decoded sound to the last.
    span_ticks: u64,
    /// Of those, the ticks that played decoded sound, not concealment.
    decoded_ticks: u64,
    /// The most ticks in a row, within the span, that played no decoded
    /// sound.
    longest_gap_ticks: usize,
}

/// A 30 fps share with sound and a keyframe a second, watched for ten
/// seconds over a link of `rtt` round trip whose far end gives its stream
/// credit back half a round trip after reading each stream.
async fn sound_over_a_long_path(rtt: Duration) -> HeardSound {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let viewer = Node::new(1, relay(WIDE_UPLOAD));
    connect(&sharer, &viewer);
    sharer.end_to(&viewer).set_long_path(rtt / 2);
    viewer.end_to(&sharer).set_long_path(rtt / 2);
    let share = sharer
        .runtime
        .start(with_sound(AudioCodecProfile::H264_ANNEXB))
        .await
        .expect("the share starts");
    let _encoder = Encoder::with_keyframe_every(&sharer, share.events, 30, 20_000, 30);
    let sound = SoundSource::start(&sharer);
    let trace = PlayoutTrace::start(&viewer);
    let _watch = keeping_up(viewer.watch(&sharer).await);
    trace.first_heard().await;
    sleep(Duration::from_secs(10)).await;
    let taken = sound.stop();
    // Whatever is still on its way plays out.
    sleep(Duration::from_secs(2)).await;

    let playing: Vec<bool> = lock(&trace.ticks)
        .iter()
        .map(|tick| {
            matches!(
                tick,
                Some(
                    PlayoutSource::Packet | PlayoutSource::Accelerated | PlayoutSource::Decelerated
                )
            )
        })
        .collect();
    let first_tick = playing
        .iter()
        .position(|tick| *tick)
        .expect("a frame played");
    let last_tick = playing
        .iter()
        .rposition(|tick| *tick)
        .expect("a frame played");
    let span = &playing[first_tick..=last_tick];
    let longest_gap_ticks = span
        .split(|tick| *tick)
        .map(<[bool]>::len)
        .max()
        .unwrap_or(0);
    HeardSound {
        sent: taken,
        span_ticks: u64::try_from(span.len()).expect("a count"),
        decoded_ticks: u64::try_from(span.iter().filter(|tick| **tick).count()).expect("a count"),
        longest_gap_ticks,
    }
}

fn assert_heard_whole(heard: &HeardSound) {
    assert!(
        heard.decoded_ticks * 100 >= heard.span_ticks * 98,
        "the viewer played decoded sound in {} of {} ticks",
        heard.decoded_ticks,
        heard.span_ticks
    );
    assert!(
        heard.longest_gap_ticks * 20 <= 60,
        "the sound stopped for {} ms",
        heard.longest_gap_ticks * 20
    );
}

#[tokio::test(start_paused = true)]
async fn a_shares_sound_plays_whole_over_a_300_ms_round_trip_with_a_keyframe_a_second() {
    let heard = sound_over_a_long_path(Duration::from_millis(300)).await;
    assert!(
        heard.sent >= 490,
        "only {} sound frames went out",
        heard.sent
    );
    assert_heard_whole(&heard);
}

#[tokio::test(start_paused = true)]
async fn a_shares_sound_plays_whole_over_a_600_ms_round_trip() {
    // 50 sound and 30 video streams a second, each holding its place a round
    // trip: about 48 at once, past what the peer allowed before.
    let heard = sound_over_a_long_path(Duration::from_millis(600)).await;
    assert!(
        heard.sent >= 490,
        "only {} sound frames went out",
        heard.sent
    );
    assert_heard_whole(&heard);
}

#[tokio::test(start_paused = true)]
async fn an_old_capture_update_cannot_change_a_replacement_share() {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let old = sharer
        .runtime
        .start(settings(AudioCodecProfile::H264_ANNEXB))
        .await
        .unwrap();
    sharer
        .runtime
        .stop(TrackKind::SCREEN, ShareEnd::Stopped)
        .await
        .unwrap();
    let current = sharer
        .runtime
        .start(settings(AudioCodecProfile::VP8))
        .await
        .unwrap();
    let before = sharer.state();
    let mut replacement_settings = with_sound(AudioCodecProfile::H264_ANNEXB);
    replacement_settings.quality.resolution = ShareResolution::P720;
    assert_eq!(
        sharer
            .runtime
            .update_share(TrackKind::SCREEN, old.generation, replacement_settings)
            .await,
        Err(ScreenShareError::NotLive)
    );
    assert_eq!(
        sharer.state(),
        before,
        "stale updates mutate no settings or targets"
    );
    sharer
        .runtime
        .update_share(TrackKind::SCREEN, current.generation, replacement_settings)
        .await
        .unwrap();
    assert_eq!(
        sharer.state().live.get(&TRACK).unwrap().settings,
        replacement_settings
    );
}

#[tokio::test(start_paused = true)]
async fn a_control_of_an_unknown_track_is_ignored() {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let unknown = RawPeer::new(1);
    let known = RawPeer::new(2);
    let unknown_link = connect_raw(&sharer, &unknown);
    let known_link = connect_raw(&sharer, &known);
    let (_generation, _encoder) = go_live(&sharer, 1_000).await;
    unknown_link
        .inbox
        .deliver(subscribe_control(TrackKind::from_code(0x40).unwrap()));
    known_link.inbox.deliver(subscribe_control(TRACK));
    until_state(&sharer, |state| {
        state
            .live
            .get(&TRACK)
            .is_some_and(|live| live.viewers.iter().any(|viewer| viewer.peer == known.peer))
    })
    .await;
    let state = sharer.state();
    let viewers = state
        .live
        .get(&TRACK)
        .expect("the share still runs")
        .viewers
        .clone();
    assert!(
        viewers.iter().all(|viewer| viewer.peer != unknown.peer),
        "the unknown track started no watch"
    );
}

/// A linked peer that watches nothing asks no keyframe of the share: only a
/// viewer in its tree does.
#[tokio::test(start_paused = true)]
async fn a_peer_outside_the_tree_asks_no_keyframe() {
    let sharer = Node::new(0, relay(WIDE_UPLOAD));
    let outsider = RawPeer::new(4);
    let to_outsider = connect_raw(&sharer, &outsider);
    let (generation, encoder) = go_live(&sharer, 1_000).await;
    sleep(Duration::from_secs(3)).await;
    let wanted = encoder.keyframes_wanted();
    for _ in 0..10 {
        to_outsider.inbox.deliver(StreamControl::KeyframeRequest {
            track: TRACK,
            generation,
            encoding: 0,
        });
        sleep(Duration::from_secs(3)).await;
    }
    assert_eq!(
        encoder.keyframes_wanted(),
        wanted,
        "a peer outside the tree asks no keyframe"
    );
}
