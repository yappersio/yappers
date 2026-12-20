//! The subscriber's side of a hub (`docs/design/screen-share.md`): watching
//! one publication, checking and ordering its frames, relaying them to the
//! children the publisher gives it before decoding, reporting what it sees
//! and can feed, and asking for another parent when its own leaves, stalls,
//! forges frames or is one it will not take. A screen's sound is relayed the
//! same way, then played through the voice mix (`audio.rs`) rather than
//! decoded here.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Arc,
    time::Duration,
};

use hub_core::{
    ids::AccountId,
    video_media::{
        ChildAction, ReparentReason, StreamCapacity, StreamChild, StreamControl, StreamInfo,
        StreamParent, StreamPeer, StreamProgress, StreamRefusal, StreamReparent, StreamReport,
        StreamServing, StreamSubscribe, StreamSubscribeExtensions, TrackKind, VideoDecoders,
    },
};
use tokio::{
    sync::{mpsc, oneshot},
    time::Instant,
};

use super::{
    LinkWants, ScreenShareError, ViewerEvent, ViewerFrame, ViewerNotice, WatchAsk, WatchEnd,
    WatchParent, WatchStatus, WatchTotals,
    control::ControlAsk,
    draw::DrawAsk,
    frame::ShareFrame,
    hub::ShareHub,
    receiver::{InboundFrame, OriginWindow, ReorderBuffer, Reordered},
    report::{ViewerCounters, ViewerShape, WatchKeyframeCause},
    sender::{LaneKey, Pushed},
    sharer::MAX_TEMPORAL,
    tree::Capacity,
};

const CAMERA_REORDER_BYTES: usize = 2 * 1024 * 1024;
/// A frame goes to the application only while this many places of its
/// event queue stay free for the events that are not frames.
const EVENT_HEADROOM: usize = 4;
/// How long a parent may send nothing while the stream runs before the
/// viewer asks for another.
const STALL: Duration = Duration::from_secs(2);
/// How long a watch waits for its answer before it is sent again.
const WATCH_RETRY: Duration = Duration::from_secs(5);
/// How many times a placed watch refused as full is sent again before it
/// ends: a repair that found no place yet is not a full stream.
const FULL_RETRIES: u8 = 4;
/// The wait before the first of those; each next one waits twice as long.
const FULL_RETRY_FIRST: Duration = Duration::from_secs(2);
/// How often a watch is sent before it is given up.
const WATCH_ATTEMPTS: u8 = 3;

// A busy publisher can spend ten seconds placing a viewer. If even a
// round trip exceeds the ordinary retry interval, pace retries to the
// measured path, bounded by one admission window per attempt.
fn watch_retry_interval(rtt: Option<Duration>) -> Duration {
    rtt.unwrap_or_default()
        .clamp(WATCH_RETRY, super::sharer::ADMISSION_WAIT)
}

/// Frames from one link whose signature fails before the viewer asks for
/// another parent.
const FORGED_LIMIT: u8 = 3;
/// The seconds of received bytes the stream's bitrate is measured over.
const BITRATE_WINDOW: usize = 5;
/// A relayed child's queue never holds less than this.
const MIN_QUEUE_BYTES: usize = 256 * 1024;
/// How long a placement under a relaying viewer, or a child handed to this
/// one, waits for the link between the two: in a large voice call they
/// link on demand (P-VOICE-FORWARDERS section 3.12). A watch also waits
/// this long for a link to its publisher, which a camera's viewer opens.
pub(crate) const LINK_WAIT: Duration = Duration::from_secs(5);

/// Whether the stream `info` announces carries `codec`: its sound, or a video
/// codec one of its encodings names. A codec this build does not know is
/// never announced, so a frame of a codec the watched publication did not
/// announce is dropped and relayed to nobody.
fn carries_codec(info: &StreamInfo, codec: hub_core::wire::AudioCodecProfile) -> bool {
    if codec.is_stream_audio() {
        info.sound
    } else {
        info.encodings
            .as_slice()
            .iter()
            .any(|encoding| encoding.codec == codec)
    }
}

/// The wait before a placed watch refused as full goes out again after
/// `retries` earlier tries, or `None` once [`FULL_RETRIES`] are spent.
fn full_retry_wait(retries: u8) -> Option<Duration> {
    (retries < FULL_RETRIES).then(|| FULL_RETRY_FIRST * (1_u32 << retries))
}

/// One publication this device watches.
pub(super) struct Viewer {
    pub(super) id: u64,
    pub(super) track: TrackKind,
    /// The encoding served now.
    pub(super) encoding: u8,
    /// The encoding this viewer asks for; the publisher may serve another
    /// (a camera's low one under a relay) without changing the wish.
    pub(super) wish: u8,
    /// The most temporal layers this viewer decodes.
    pub(super) max_temporal: u8,
    /// The pixel height of this viewer's tile, a hint for the publisher.
    max_height: u16,
    /// The highest H.264 level this viewer decodes; 0 means no limit.
    h264_level: u8,
    pub(super) decoder_queue: u16,
    /// Frames the decoder finished in the last report interval.
    pub(super) decoded_frames: u16,
    pub(super) sharer: StreamPeer,
    decoders: VideoDecoders,
    video: bool,
    events: mpsc::Sender<ViewerEvent>,
    info: Option<StreamInfo>,
    /// Where frames come from once placed: `Some(None)` the publisher,
    /// `Some(Some(_))` a relaying viewer.
    parent: Option<Option<StreamPeer>>,
    /// Hops from the publisher, as the placement said.
    depth: Option<u8>,
    /// The parent the last placement named, kept through a repair, to
    /// count the moves.
    last_placement: Option<Option<StreamPeer>>,
    pub(super) reorder: ReorderBuffer,
    /// Only the declared share codecs enter this map. Sound has its own
    /// sequence space; parent/key changes do not reset origins, an encoding
    /// change does.
    origins: BTreeMap<u16, OriginWindow>,
    /// The children this device relays the publication to.
    pub(super) children: BTreeSet<StreamPeer>,
    /// The link to the publisher this watch waits for before its watch goes
    /// out. A recovering screen watch keeps its deadline through placement.
    awaiting_sharer: Option<Instant>,
    /// The answer to the watch command, held while that link is missing.
    awaiting_reply: Option<oneshot::Sender<Result<(), ScreenShareError>>>,
    /// A placement under a relaying viewer this device holds no link to
    /// yet, and until when it waits for one.
    awaiting_parent: Option<(StreamParent, Instant)>,
    /// Children handed to this device before a link to them stood, by the
    /// publication's generation then, and until when each waits for one.
    awaiting_children: BTreeMap<StreamPeer, (u64, Instant)>,
    last_frame: Option<Instant>,
    highest_received: Option<u64>,
    /// The publisher's newest frame, as its progress says; taken when a
    /// keyframe is asked on it, so the next request needs fresh progress.
    progress: Option<u64>,
    /// The publisher's newest frame and the newest one handed to the
    /// application, kept for the watch's status.
    announced: Option<u64>,
    delivered: Option<u64>,
    repair_asked: Option<Instant>,
    /// A progress notice cannot extend an outage. Only a picture can.
    repair_until: Option<Instant>,
    /// How many times a "full" since the last placement sent the watch
    /// again, and when the next goes out.
    full_retries: u8,
    rewatch_at: Option<Instant>,
    watch_sent: Instant,
    watch_attempts: u8,
    received_frames: u16,
    skipped_frames: u16,
    late_frames: u16,
    received_bytes: u32,
    /// Bytes received in each of the last seconds, the newest last.
    seconds: VecDeque<u64>,
    /// What the watch counted since it started, for its status.
    totals: WatchTotals,
    capacity_sent: Option<Capacity>,
    last_keyframe_bytes: usize,
    /// The application stopped taking frames: the viewer skips to a
    /// keyframe, and asks for it only once the application has room again,
    /// so an application that is stuck costs the publisher no keyframes.
    app_behind: bool,
    /// Whether this device asked to draw on the publication, or draws.
    pub(super) draw: DrawAsk,
    /// Whether this device asked to control the publication, or controls it.
    pub(super) control: ControlAsk,
    /// What the watch counted since its last `video: viewer report`.
    counters: ViewerCounters,
}

impl Viewer {
    fn new(
        sharer: StreamPeer,
        track: TrackKind,
        decoders: VideoDecoders,
        ask: WatchAsk,
        events: mpsc::Sender<ViewerEvent>,
    ) -> Self {
        let wish = ask.encoding.unwrap_or(0);
        Self {
            id: 0,
            track,
            encoding: wish,
            wish,
            max_temporal: ask.max_temporal.min(MAX_TEMPORAL),
            max_height: ask.max_height,
            h264_level: ask.h264_level,
            decoder_queue: 0,
            decoded_frames: 0,
            sharer,
            decoders,
            video: true,
            events,
            info: None,
            parent: None,
            depth: None,
            last_placement: None,
            reorder: ReorderBuffer::new(),
            origins: BTreeMap::new(),
            children: BTreeSet::new(),
            awaiting_sharer: None,
            awaiting_reply: None,
            awaiting_parent: None,
            awaiting_children: BTreeMap::new(),
            last_frame: None,
            highest_received: None,
            progress: None,
            announced: None,
            delivered: None,
            repair_asked: None,
            repair_until: None,
            full_retries: 0,
            rewatch_at: None,
            watch_sent: Instant::now(),
            watch_attempts: 1,
            received_frames: 0,
            skipped_frames: 0,
            late_frames: 0,
            received_bytes: 0,
            seconds: VecDeque::new(),
            totals: WatchTotals::default(),
            capacity_sent: None,
            last_keyframe_bytes: 0,
            app_behind: false,
            draw: DrawAsk::default(),
            control: ControlAsk::default(),
            counters: ViewerCounters::new(Instant::now()),
        }
    }

    pub(super) fn emit(&self, event: ViewerEvent) {
        if self.events.try_send(event).is_err() {
            tracing::debug!("screen share: a viewer event was dropped");
        }
    }

    fn is_camera(&self) -> bool {
        self.track.is_camera()
    }

    /// The device whose link feeds this watch now: its relay parent, or its
    /// publisher; `None` until it is placed.
    pub(super) fn fed_by(&self) -> Option<StreamPeer> {
        self.parent.map(|parent| parent.unwrap_or(self.sharer))
    }

    pub(super) fn generation(&self) -> Option<u64> {
        self.info.as_ref().map(|info| info.generation)
    }

    pub(super) fn upload_bitrate_bps(&self) -> Option<u64> {
        self.measured_bps().filter(|bps| *bps > 0)
    }

    fn watch(&self) -> StreamControl {
        StreamControl::Subscribe {
            track: self.track,
            request: StreamSubscribe {
                encoding: self.video.then_some(self.wish),
                max_temporal: self.max_temporal.min(MAX_TEMPORAL),
                decoders: self.decoders,
                max_height: self.max_height,
                ext: StreamSubscribeExtensions {
                    h264_level: (self.h264_level != 0).then_some(self.h264_level),
                    ..Default::default()
                },
            },
        }
    }

    /// Serves `encoding` from now on. Each encoding numbers its frames from
    /// zero, so the old encoding's origin window, progress and reorder state
    /// say nothing about the new one; its first keyframe starts it.
    fn change_encoding(&mut self, encoding: u8) {
        self.encoding = encoding;
        // The new encoding may relay where the old one did not: a camera's
        // main never does. Report capacity again.
        self.capacity_sent = None;
        self.origins.clear();
        self.highest_received = None;
        self.progress = None;
        self.announced = None;
        self.delivered = None;
        self.reorder.reset();
        self.emit(ViewerEvent::Notice(ViewerNotice::CatchingUp));
    }

    /// Preserve the publication identity and replay windows, never a route,
    /// a decoder dependency or a privilege from the failed link.
    fn wait_for_relink(&mut self) -> bool {
        if !self.track.is_screen()
            || self.last_placement != Some(None)
            || self.generation().is_none()
            || !self.children.is_empty()
            || !self.awaiting_children.is_empty()
            || self.draw.wants_publisher()
            || self.control.wants_publisher()
        {
            return false;
        }
        self.parent = None;
        self.depth = None;
        self.awaiting_parent = None;
        self.repair_asked = None;
        self.rewatch_at = None;
        self.capacity_sent = None;
        self.reorder.reset();
        self.highest_received = None;
        self.progress = None;
        self.announced = None;
        self.delivered = None;
        self.last_frame = None;
        self.app_behind = false;
        self.seconds.clear();
        self.reset_interval();
        self.decoder_queue = 0;
        self.decoded_frames = 0;
        // Repeated failures before placement share one normal watch budget.
        self.awaiting_sharer
            .get_or_insert_with(|| Instant::now() + WATCH_RETRY * u32::from(WATCH_ATTEMPTS));
        self.emit(ViewerEvent::Notice(ViewerNotice::Reconnecting));
        true
    }

    /// Whether the publisher sent a frame newer than the last one handed to
    /// the application: what tells a picture that stands still because the
    /// screen does from one that is stuck.
    fn behind(&self) -> bool {
        self.video
            && self
                .announced
                .is_some_and(|announced| self.delivered.is_none_or(|got| got < announced))
    }

    fn reset_interval(&mut self) {
        self.received_frames = 0;
        self.skipped_frames = 0;
        self.late_frames = 0;
        self.received_bytes = 0;
    }

    /// The stream's bitrate as received: the busiest of the last whole
    /// seconds; `None` before one whole second passed.
    fn measured_bps(&self) -> Option<u64> {
        self.seconds
            .iter()
            .rev()
            .skip(1)
            .max()
            .map(|bytes| bytes.saturating_mul(8))
    }

    /// A relayed child's queue bound: half a second of the stream, or two
    /// keyframes.
    fn bound(&self) -> usize {
        let half_second = usize::try_from(self.measured_bps().unwrap_or(0) / 16).unwrap_or(0);
        half_second
            .max(self.last_keyframe_bytes.saturating_mul(2))
            .max(MIN_QUEUE_BYTES)
    }

    fn lane(&self) -> LaneKey {
        LaneKey::relayed(self.sharer, self.track, self.encoding)
    }

    fn count_skipped(&mut self, step: &Reordered) {
        self.skipped_frames = self.skipped_frames.saturating_add(step.skipped);
        self.late_frames = self.late_frames.saturating_add(step.late);
        let totals = &mut self.totals;
        totals.skipped_frames = totals
            .skipped_frames
            .saturating_add(u64::from(step.skipped));
        totals.late_frames = totals.late_frames.saturating_add(u64::from(step.late));
    }
}

/// One watch to start: the `Watch` command's parts, apart from where its
/// answer goes.
pub(super) struct WatchRequest {
    pub(super) id: u64,
    pub(super) sharer: StreamPeer,
    pub(super) track: TrackKind,
    pub(super) decoders: VideoDecoders,
    pub(super) ask: WatchAsk,
    pub(super) events: mpsc::Sender<ViewerEvent>,
}

impl ShareHub {
    /// Starts the watch `request` names, bounded by [`LINK_WAIT`] when this
    /// device holds no link to its publisher yet: the watch waits for it,
    /// sends its control when the link stands, and answers `reply` then or
    /// with [`ScreenShareError::SharerUnreachable`] when the wait ends. A
    /// caller that holds the link already is answered at once.
    pub(super) fn start_watch(
        &mut self,
        request: WatchRequest,
        reply: &mut Option<oneshot::Sender<Result<(), ScreenShareError>>>,
    ) -> Result<(), ScreenShareError> {
        let WatchRequest {
            id,
            sharer,
            track,
            decoders,
            ask,
            events,
        } = request;
        if sharer == self.scope.local {
            return Err(ScreenShareError::OwnStream);
        }
        if !self.stream_allowed(sharer) {
            return Err(ScreenShareError::SharerUnreachable);
        }
        if self.is_blocked(sharer) {
            return Err(ScreenShareError::Blocked);
        }
        let key = (sharer, track);
        if self.subscriptions.contains_key(&key) {
            return Err(ScreenShareError::AlreadyWatching);
        }
        let mut viewer = Viewer::new(sharer, track, decoders, ask, events);
        viewer.id = id;
        super::log::subscribe(
            super::log::track_label(track.is_camera()),
            &super::log::short_peer(sharer),
        );
        if self.link_of(sharer).is_some() {
            viewer.watch_attempts = 1;
            self.send_to(sharer, viewer.watch());
            if let Some(reply) = reply.take()
                && reply.send(Ok(())).is_err()
            {
                // The page went away before the watch started: hold nothing,
                // and the publisher stops feeding it.
                self.send_to(sharer, StreamControl::Unsubscribe { track });
                return Ok(());
            }
        } else {
            // A viewer of a camera has no link until its watch asks for one:
            // the call's link manager dials the publishers its watches need
            // (P-VOICE-FORWARDERS section 3.12).
            viewer.awaiting_sharer = Some(Instant::now() + LINK_WAIT);
            viewer.awaiting_reply = reply.take();
            viewer.watch_attempts = 0;
        }
        self.subscriptions.insert(key, viewer);
        Ok(())
    }

    fn subscription_key_of(&self, id: u64) -> Option<(StreamPeer, TrackKind)> {
        self.subscriptions
            .iter()
            .find(|(_, viewer)| viewer.id == id)
            .map(|(key, _)| *key)
    }

    /// Ends the watch with `end`: the publisher hears it, and the children
    /// this device relayed to are placed elsewhere by it.
    pub(super) fn stop_watch(&mut self, id: u64, end: WatchEnd) -> Result<(), ScreenShareError> {
        let key = self
            .subscription_key_of(id)
            .ok_or(ScreenShareError::NotWatching)?;
        self.stop_subscription_key(key, end);
        Ok(())
    }

    pub(super) fn stop_subscription_key(&mut self, key: (StreamPeer, TrackKind), end: WatchEnd) {
        let Some(viewer) = self.subscriptions.remove(&key) else {
            return;
        };
        self.finish_viewer(viewer, end);
    }

    /// Stops the focused subscription (see [`Self::with_subscription`]).
    fn stop_focused(&mut self, end: WatchEnd) -> Result<(), ScreenShareError> {
        let viewer = self.focus.take().ok_or(ScreenShareError::NotWatching)?;
        self.finish_viewer(viewer, end);
        Ok(())
    }

    fn finish_viewer(&mut self, mut viewer: Viewer, end: WatchEnd) {
        self.report_viewer(&mut viewer, true);
        super::log::watch_stop(
            super::log::track_label(viewer.track.is_camera()),
            &super::log::short_peer(viewer.sharer),
            super::log::watch_reason(end),
        );
        if viewer.control.controlling()
            && let Some(generation) = viewer.generation()
        {
            // The controller's link is going: give control back first, so
            // the sharer never waits for input that will not come.
            self.send_to(
                viewer.sharer,
                StreamControl::ControlRelease {
                    track: viewer.track,
                    generation,
                },
            );
        }
        viewer.control.release();
        self.scope.control.release_all();
        self.send_to(
            viewer.sharer,
            StreamControl::Unsubscribe {
                track: viewer.track,
            },
        );
        for child in &viewer.children {
            self.stop_lane(*child, viewer.lane());
        }
        viewer.emit(ViewerEvent::Ended(end));
    }

    pub(super) fn stop_watches(&mut self, end: WatchEnd) -> Result<(), ScreenShareError> {
        if self.subscriptions.is_empty() {
            return Err(ScreenShareError::NotWatching);
        }
        let keys: Vec<_> = self.subscriptions.keys().copied().collect();
        for key in keys {
            self.stop_subscription_key(key, end);
        }
        Ok(())
    }

    pub(super) fn with_watch<T>(
        &mut self,
        id: u64,
        action: impl FnOnce(&mut Self) -> Result<T, ScreenShareError>,
    ) -> Result<T, ScreenShareError> {
        let key = self
            .subscription_key_of(id)
            .ok_or(ScreenShareError::NotWatching)?;
        self.with_subscription(key, action)
            .ok_or(ScreenShareError::NotWatching)?
    }

    pub(super) fn set_watch_ask(&mut self, ask: WatchAsk) -> Result<(), ScreenShareError> {
        let viewer = self.focus.as_mut().ok_or(ScreenShareError::NotWatching)?;
        let video = ask.encoding.is_some();
        if let Some(encoding) = ask.encoding {
            viewer.wish = encoding;
        }
        viewer.max_temporal = ask.max_temporal.min(MAX_TEMPORAL);
        viewer.max_height = ask.max_height;
        viewer.h264_level = ask.h264_level;
        if viewer.video && !video {
            viewer.video = false;
            viewer.repair_until = None;
        } else if !viewer.video && video {
            viewer.video = true;
            // Decoding resumes at the keyframe the publisher sends.
            let mut step = Reordered::default();
            viewer.reorder.skip_to_keyframe(&mut step);
        }
        let (sharer, watch) = (viewer.sharer, viewer.watch());
        self.send_to(sharer, watch);
        Ok(())
    }

    /// The screen whose sound plays here: of the watched screens whose
    /// publication is known, the one watched last, re-chosen whenever a
    /// watch starts, ends or learns its publication. Only a screen carries
    /// sound.
    pub(super) fn watched_stream(&self) -> Option<(StreamPeer, u64)> {
        self.subscriptions
            .iter()
            .filter(|(_, viewer)| viewer.track == TrackKind::SCREEN)
            .filter_map(|((sharer, _), viewer)| Some((viewer.id, *sharer, viewer.generation()?)))
            .max_by_key(|(id, _, _)| *id)
            .map(|(_, sharer, generation)| (sharer, generation))
    }

    /// The watch as this device sees it now (see [`WatchStatus`]).
    pub(super) fn watch_status(&self) -> Result<WatchStatus, ScreenShareError> {
        let viewer = self.focus.as_ref().ok_or(ScreenShareError::NotWatching)?;
        let stats = viewer
            .parent
            .and_then(|parent| self.link_of(parent.unwrap_or(viewer.sharer)))
            .map(|link| link.carrier.stats());
        Ok(WatchStatus {
            sharer: viewer.sharer,
            track: viewer.track,
            generation: viewer.generation(),
            parent: viewer.parent.map(|parent| match parent {
                None => WatchParent::Sharer,
                Some(relay) => WatchParent::Relay(relay),
            }),
            depth: viewer.depth,
            children: viewer.children.iter().copied().collect(),
            measured_bps: viewer.measured_bps(),
            behind: viewer.behind(),
            totals: viewer.totals,
            parent_path: stats.map(|stats| stats.path),
            parent_rtt: stats.and_then(|stats| stats.rtt),
        })
    }

    /// Logs `viewer`'s `video: viewer report` of the window that ends now.
    fn report_viewer(&self, viewer: &mut Viewer, final_report: bool) {
        let stats = viewer
            .parent
            .and_then(|parent| self.link_of(parent.unwrap_or(viewer.sharer)))
            .map(|link| link.carrier.stats());
        let shape = ViewerShape {
            final_report,
            track: super::log::track_label(viewer.track.is_camera()),
            skipped_frames: viewer.totals.skipped_frames,
            late_frames: viewer.totals.late_frames,
            parent_rtt_ms: stats
                .and_then(|stats| stats.rtt)
                .map(|rtt| u32::try_from(rtt.as_millis()).unwrap_or(u32::MAX)),
            relayed: stats.is_some_and(|stats| stats.path == hub_net::HubTransportPath::Relay),
            depth: viewer.depth.unwrap_or(0),
        };
        viewer.counters.take(Instant::now(), shape).log();
    }

    /// The application asks for a keyframe: its decoder lost the chain, or
    /// its picture stands still.
    pub(super) fn viewer_wants_keyframe(&mut self) -> Result<(), ScreenShareError> {
        if self.focus.is_none() {
            return Err(ScreenShareError::NotWatching);
        }
        self.ask_keyframe(WatchKeyframeCause::Page);
        Ok(())
    }

    /// Asks the publisher for a keyframe of the focused watch; `cause` is
    /// counted for the report.
    fn ask_keyframe(&mut self, cause: WatchKeyframeCause) {
        let Some(viewer) = self.focus.as_mut() else {
            return;
        };
        let Some(generation) = viewer.generation() else {
            return;
        };
        viewer.counters.keyframe_asked(Instant::now(), cause);
        let sharer = viewer.sharer;
        let control = StreamControl::KeyframeRequest {
            track: viewer.track,
            generation,
            encoding: viewer.encoding,
        };
        self.send_to(sharer, control);
    }

    /// Asks the publisher for another parent than `parent`, saying why.
    fn ask_reparent(&mut self, parent: StreamPeer, reason: ReparentReason) {
        let Some(viewer) = self.focus.as_ref() else {
            return;
        };
        if !self.stream_allowed(viewer.sharer) {
            return;
        };
        let Some(viewer) = self.focus.as_mut() else {
            return;
        };
        let Some(generation) = viewer.generation() else {
            return;
        };
        viewer.repair_asked = Some(Instant::now());
        viewer.last_frame = Some(Instant::now());
        viewer.emit(ViewerEvent::Notice(ViewerNotice::Reconnecting));
        let sharer = viewer.sharer;
        let track = viewer.track;
        self.send_to(
            sharer,
            StreamControl::Reparent {
                track,
                reparent: StreamReparent {
                    generation,
                    parent,
                    reason,
                },
            },
        );
    }

    /// One frame a link read: checked against the watched publication and
    /// its publisher's signature, relayed to this device's children, then
    /// put in order for the decoder.
    pub(super) fn handle_focused_inbound(&mut self, inbound: InboundFrame) {
        let InboundFrame { serial, frame, .. } = inbound;
        let Some(viewer) = self.focus.as_ref() else {
            return;
        };
        let Some(generation) = viewer.generation() else {
            return;
        };
        let origin = &frame.origin;
        if origin.track != viewer.track
            || origin.generation != generation
            || origin.room_id != self.scope.room_id
            || origin.channel_id != self.scope.channel_id
            || origin.sharer_device_id != viewer.sharer.device_id
        {
            return;
        }
        let Some(sharer_key) = self
            .link_of(viewer.sharer)
            .map(|link| link.peer.signing_public_key)
        else {
            return;
        };
        let parent = viewer.parent;
        // Only the committed parent's link feeds this watch: a frame from any
        // other link is dropped before its signature costs anything.
        let Some(committed_parent) = parent.map(|parent| parent.unwrap_or(viewer.sharer)) else {
            return;
        };
        if self.peers.get(&committed_parent).copied() != Some(serial)
            || self.is_blocked(committed_parent)
            || self.is_blocked(viewer.sharer)
        {
            return;
        }
        if !frame.verify(sharer_key) {
            let Some(link) = self.links.get_mut(&serial) else {
                return;
            };
            super::log::media_error(&super::log::short_peer(link.peer.peer), "frame-signature");
            link.forged = link.forged.saturating_add(1);
            let from = link.peer.peer;
            if link.forged >= FORGED_LIMIT && parent == Some(Some(from)) {
                link.forged = 0;
                self.ask_reparent(from, ReparentReason::FORGED);
            }
            return;
        }
        let Some(info) = viewer.info.as_ref() else {
            return;
        };
        if !carries_codec(info, origin.codec) {
            return;
        }
        let sound = origin.codec.is_stream_audio();
        if !sound && origin.encoding != viewer.encoding {
            return;
        }
        let Some(viewer) = self.focus.as_mut() else {
            return;
        };
        if !sound && !viewer.reorder.admits(frame.sequence()) {
            return;
        }
        let Some(progress) = viewer
            .origins
            .entry(origin.codec.code())
            .or_default()
            .accept(frame.sequence())
        else {
            return;
        };
        if !sound && progress {
            // Deltas arriving after a lost keyframe do not restore the picture.
            if !viewer.video || frame.is_keyframe() || !viewer.reorder.waiting_for_keyframe() {
                viewer.last_frame = Some(Instant::now());
                viewer.repair_until = None;
            }
            viewer.highest_received = Some(frame.sequence());
        }
        if frame.origin.codec.is_stream_audio() {
            self.viewer_sound(&frame, generation);
            return;
        }

        // Relayed before it is decoded.
        let bound = viewer.bound();
        let sharer = viewer.sharer;
        let track = viewer.track;
        let encoding = viewer.encoding;
        let children = std::mem::take(&mut viewer.children);
        let (mut relayed, mut dropped, mut skips) = (0_u64, 0_u64, 0_u64);
        for child in &children {
            let Some(link) = self.link_of(*child) else {
                continue;
            };
            let Some(mux) = &link.mux else {
                continue;
            };
            match mux.push(LaneKey::relayed(sharer, track, encoding), &frame, bound) {
                Pushed::Queued => relayed += 1,
                Pushed::Dropped => dropped += 1,
                Pushed::StartedSkipping => {
                    link.send(StreamControl::CatchingUp {
                        track,
                        generation,
                        encoding,
                    });
                    skips += 1;
                }
            }
        }
        if skips > 0 {
            self.send_to(
                sharer,
                StreamControl::KeyframeRequest {
                    track,
                    generation,
                    encoding,
                },
            );
        }

        let Some(viewer) = self.focus.as_mut() else {
            return;
        };
        viewer.children = children;
        let now = Instant::now();
        viewer.received_frames = viewer.received_frames.saturating_add(1);
        let bytes = u32::try_from(frame.len()).unwrap_or(u32::MAX);
        viewer.received_bytes = viewer.received_bytes.saturating_add(bytes);
        let totals = &mut viewer.totals;
        totals.received_frames = totals.received_frames.saturating_add(1);
        totals.received_bytes = totals.received_bytes.saturating_add(u64::from(bytes));
        totals.relayed_frames = totals.relayed_frames.saturating_add(relayed);
        totals.relay_dropped = totals.relay_dropped.saturating_add(dropped);
        totals.relay_skips = totals.relay_skips.saturating_add(skips);
        if let Some(second) = viewer.seconds.back_mut() {
            *second = second.saturating_add(u64::from(bytes));
        } else {
            viewer.seconds.push_back(u64::from(bytes));
        }
        if frame.is_keyframe() {
            viewer.last_keyframe_bytes = frame.len();
        }
        if !viewer.video {
            return;
        }
        let mut step = viewer.reorder.push(Arc::clone(&frame), now);
        let mut cause = WatchKeyframeCause::Gap;
        if viewer.app_behind && viewer.events.capacity() > EVENT_HEADROOM {
            // Room again: the keyframe to resume at, unless this is one.
            viewer.app_behind = false;
            cause = WatchKeyframeCause::App;
            step.wants_keyframe |= step.ready.is_empty();
        }
        self.deliver(step, cause);
    }

    /// One checked frame of a screen's sound: relayed to this device's
    /// children, then played. It never waits for a keyframe, and a hidden
    /// stage plays it as a shown one does.
    fn viewer_sound(&mut self, frame: &Arc<ShareFrame>, generation: u64) {
        let hub = self.id();
        let Some(viewer) = self.focus.as_mut() else {
            return;
        };
        let bytes = u64::try_from(frame.len()).unwrap_or(u64::MAX);
        if let Some(second) = viewer.seconds.back_mut() {
            *second = second.saturating_add(bytes);
        } else {
            viewer.seconds.push_back(bytes);
        }
        let sharer = viewer.sharer;
        let lane = viewer.lane();
        let children = std::mem::take(&mut viewer.children);
        for child in &children {
            if let Some(mux) = self.link_of(*child).and_then(|link| link.mux.as_ref()) {
                mux.push_audio(lane, frame);
            }
        }
        if let Some(viewer) = self.focus.as_mut() {
            viewer.children = children;
        }
        self.stream_audio.push(hub, sharer, generation, frame);
    }

    /// Hands the frames `step` made ready to the application, in order; one
    /// the application cannot take now skips to the next keyframe, asked for
    /// once the application has room again. `cause` is why a step that wants
    /// a keyframe wants it.
    fn deliver(&mut self, step: Reordered, cause: WatchKeyframeCause) {
        let Some(viewer) = self.focus.as_mut() else {
            return;
        };
        viewer.count_skipped(&step);
        let wants_keyframe = step.wants_keyframe;
        let now = Instant::now();
        let now_unix_us = crate::audio_runtime::runtime_time_ms()
            .ok()
            .map(|ms| ms.saturating_mul(1_000));
        for frame in step.ready {
            if viewer.events.capacity() <= EVENT_HEADROOM {
                let mut skipped = Reordered::default();
                viewer.reorder.skip_to_keyframe(&mut skipped);
                viewer.count_skipped(&skipped);
                viewer.counters.app_skipped();
                viewer.app_behind = true;
                break;
            }
            let origin = frame.origin.clone();
            viewer.counters.delivered(
                now,
                frame.payload().len(),
                origin.flags.is_keyframe(),
                origin.capture_unix_us,
                now_unix_us,
            );
            viewer.delivered = viewer.delivered.max(Some(origin.sequence));
            // A picture goes out: whatever was under repair is whole again.
            // A keyframe its own followers overtook does not advance the
            // origin, so the frame's arrival alone does not tell.
            viewer.last_frame = Some(now);
            viewer.repair_until = None;
            viewer.emit(ViewerEvent::Frame(ViewerFrame {
                sequence: origin.sequence,
                keyframe: origin.flags.is_keyframe(),
                track: origin.track,
                encoding: origin.encoding,
                temporal: origin.temporal,
                capture_timestamp_us: origin.capture_timestamp_us,
                capture_unix_us: origin.capture_unix_us,
                codec: origin.codec,
                payload: frame.payload().to_vec(),
            }));
        }
        if wants_keyframe && !viewer.app_behind && viewer.generation().is_some() {
            viewer.emit(ViewerEvent::Notice(ViewerNotice::CatchingUp));
            self.ask_keyframe(cause);
        }
    }

    /// The reorder gap was not filled in time.
    pub(super) fn expire_gaps(&mut self) {
        let keys: Vec<_> = self.subscriptions.keys().copied().collect();
        for key in keys {
            let _ = self.with_subscription(key, |hub| {
                hub.expire_gap();
                Ok::<(), ScreenShareError>(())
            });
        }
    }

    fn expire_gap(&mut self) {
        let Some(viewer) = self.focus.as_mut() else {
            return;
        };
        if viewer
            .reorder
            .gap_deadline()
            .is_none_or(|due| due > Instant::now())
        {
            return;
        }
        let step = viewer.reorder.expire_gap();
        self.deliver(step, WatchKeyframeCause::Gap);
    }

    /// A lost relay triggers repair. A direct publisher watch may wait
    /// through a transport interruption while its permission still stands.
    pub(super) fn viewer_peer_gone(&mut self, peer: StreamPeer, interrupted: bool) {
        let resume = interrupted && self.stream_allowed(peer) && !self.is_blocked(peer);
        let Some(viewer) = self.focus.as_mut() else {
            return;
        };
        viewer.children.remove(&peer);
        if viewer.sharer == peer {
            if resume && viewer.wait_for_relink() {
                return;
            }
            let _ = self.stop_focused(WatchEnd::LinkLost);
            return;
        }
        if viewer.parent == Some(Some(peer)) {
            viewer.parent = None;
            viewer.depth = None;
            viewer.watch_sent = Instant::now();
            viewer.watch_attempts = 1;
            self.ask_reparent(peer, ReparentReason::PARENT_GONE);
        }
    }

    /// Accounts this device's account blocked from now on: a blocked
    /// publisher is watched no more, a blocked parent is refused, and a
    /// blocked child is handed back to the publisher.
    pub(super) fn viewer_blocked(&mut self, newly: &BTreeSet<AccountId>) {
        let Some(viewer) = self.focus.as_ref() else {
            return;
        };
        if newly.contains(&viewer.sharer.account_id) {
            let _ = self.stop_focused(WatchEnd::Blocked);
            return;
        }
        let blocked_parent = match viewer.parent {
            Some(Some(parent)) if newly.contains(&parent.account_id) => Some(parent),
            _ => None,
        };
        let children: Vec<StreamPeer> = viewer
            .children
            .iter()
            .filter(|child| newly.contains(&child.account_id))
            .copied()
            .collect();
        for child in children {
            self.refuse_child(child);
        }
        if let Some(parent) = blocked_parent {
            self.ask_reparent(parent, ReparentReason::REFUSED);
        }
    }

    /// Stops relaying to `child` and tells the publisher to place it
    /// elsewhere.
    fn refuse_child(&mut self, child: StreamPeer) {
        let Some(viewer) = self.focus.as_mut() else {
            return;
        };
        viewer.children.remove(&child);
        viewer.awaiting_children.remove(&child);
        let (sharer, generation, track, encoding) = (
            viewer.sharer,
            viewer.generation(),
            viewer.track,
            viewer.encoding,
        );
        self.stop_lane(child, LaneKey::relayed(sharer, track, encoding));
        if let Some(generation) = generation {
            self.send_to(
                sharer,
                StreamControl::Child {
                    track,
                    child: StreamChild {
                        generation,
                        child,
                        action: ChildAction::REMOVE,
                    },
                },
            );
        }
    }

    /// `from` announced the publication, or a change of it.
    pub(super) fn viewer_info(&mut self, track: TrackKind, info: StreamInfo) {
        let Some(viewer) = self.focus.as_mut() else {
            return;
        };
        if viewer.track != track {
            return;
        }
        let hash = info
            .encodings
            .as_slice()
            .iter()
            .map(|encoding| (encoding.id, encoding.codec))
            .collect::<BTreeMap<_, _>>();
        let mut other = None;
        let end = if viewer
            .generation()
            .is_some_and(|generation| generation != info.generation)
        {
            // A new publication of the same device: this watch saw the last
            // one end.
            Some(WatchEnd::StreamEnded)
        } else if viewer.track.is_camera() && info.sound {
            Some(WatchEnd::Unavailable)
        } else if !hash
            .get(&viewer.encoding)
            .is_some_and(|codec| viewer.decoders.decodes(*codec))
        {
            // The watched encoding went away or is undecodable now, but
            // another may not be: a publisher that withdraws its low encoding
            // is the case, and a newer codec can sit on the main encoding
            // later. Move to the lowest id this build decodes and ask again.
            match hash
                .iter()
                .find(|(_, codec)| viewer.decoders.decodes(**codec))
            {
                Some((encoding, _)) => {
                    other = Some(*encoding);
                    None
                }
                None => Some(WatchEnd::UnsupportedCodec),
            }
        } else {
            None
        };
        if let Some(end) = end {
            let _ = self.stop_focused(end);
            return;
        }
        if track.is_camera() {
            viewer.reorder.set_limit(CAMERA_REORDER_BYTES);
        }
        let resend = other.map(|encoding| {
            viewer.change_encoding(encoding);
            // The watched encoding went away: this is the viewer's new wish,
            // not a publisher's lowering that leaves it asking for main.
            viewer.wish = encoding;
            viewer.watch()
        });
        viewer.info = Some(info.clone());
        viewer.emit(ViewerEvent::Info(info));
        if let Some(watch) = resend {
            let sharer = viewer.sharer;
            self.send_to(sharer, watch);
        }
    }

    pub(super) fn viewer_ended(&mut self, generation: u64) {
        let ended = self.focus.as_ref().is_some_and(|viewer| {
            viewer
                .generation()
                .is_none_or(|watched| watched == generation)
        });
        if ended {
            let _ = self.stop_focused(WatchEnd::StreamEnded);
        }
    }

    pub(super) fn viewer_refused(&mut self, reason: StreamRefusal) {
        let Some(viewer) = self.focus.as_mut() else {
            return;
        };
        // A watch that was placed and lost its place in a repair: the tree
        // settles, so it asks again, later each time, before it ends.
        if reason.effective() == StreamRefusal::FULL
            && viewer.last_placement.is_some()
            && let Some(wait) = full_retry_wait(viewer.full_retries)
        {
            viewer.awaiting_sharer = None;
            viewer.full_retries += 1;
            viewer.rewatch_at = Some(Instant::now() + wait);
            viewer.parent = None;
            viewer.depth = None;
            viewer.awaiting_parent = None;
            viewer.repair_asked = None;
            tracing::info!(
                track = super::log::track_label(viewer.track.is_camera()),
                peer = %super::log::short_peer(viewer.sharer),
                attempt = viewer.full_retries,
                wait_ms = u64::try_from(wait.as_millis()).unwrap_or(u64::MAX),
                "media: placed watch refused full, watching again"
            );
            viewer.emit(ViewerEvent::Notice(ViewerNotice::Reconnecting));
            return;
        }
        super::log::refused(
            super::log::track_label(viewer.track.is_camera()),
            &super::log::short_peer(viewer.sharer),
            super::log::refusal_reason(reason),
        );
        // A refusal code this build does not know is read as UNAVAILABLE.
        let end = match reason.effective() {
            StreamRefusal::FULL => WatchEnd::Full,
            StreamRefusal::NOT_LIVE => WatchEnd::NotLive,
            StreamRefusal::UNSUPPORTED_CODEC => WatchEnd::UnsupportedCodec,
            _ => WatchEnd::Unavailable,
        };
        let _ = self.stop_focused(end);
    }

    /// The publisher placed this device: under itself, or under a relaying
    /// viewer this device refuses when a block stands between them. One it
    /// holds no link to yet waits [`LINK_WAIT`] for the link, then is
    /// refused.
    pub(super) fn viewer_parent(&mut self, parent: StreamParent) {
        let Some(viewer) = self.focus.as_ref() else {
            return;
        };
        if viewer.generation() != Some(parent.generation) {
            return;
        }
        // A depth past the tree's product limit is clamped to it; zero is no
        // placement at all and is ignored.
        if parent.depth == 0 {
            return;
        }
        // A camera served main never relays, so a relay parent cannot feed
        // it; one served low is fed like a screen viewer. Before the stream
        // info names a generation the check above ignores the control.
        if viewer.is_camera()
            && viewer.encoding == 0
            && let Some(relay) = parent.parent
        {
            self.ask_reparent(relay, ReparentReason::REFUSED);
            return;
        }
        let parent = StreamParent {
            depth: parent.depth.min(hub_core::limits::STREAM_MAX_DEPTH),
            ..parent
        };
        if let Some(relay) = parent.parent {
            if self.is_blocked(relay) {
                self.ask_reparent(relay, ReparentReason::REFUSED);
                return;
            }
            if self.link_of(relay).is_none() {
                if let Some(viewer) = self.focus.as_mut() {
                    viewer.awaiting_parent = Some((parent, Instant::now() + LINK_WAIT));
                }
                return;
            }
        }
        let Some(viewer) = self.focus.as_mut() else {
            return;
        };
        viewer.awaiting_parent = None;
        if viewer
            .last_placement
            .is_some_and(|placed| placed != parent.parent)
        {
            viewer.totals.reparents = viewer.totals.reparents.saturating_add(1);
        }
        viewer.awaiting_sharer = None;
        viewer.last_placement = Some(parent.parent);
        viewer.parent = Some(parent.parent);
        viewer.depth = Some(parent.depth);
        viewer.repair_asked = None;
        viewer.full_retries = 0;
        viewer.rewatch_at = None;
        viewer.last_frame = Some(Instant::now());
    }

    /// The publisher hands this device a child to relay to, takes one back,
    /// or pauses or resumes one.
    pub(super) fn viewer_child(&mut self, child: StreamChild) {
        let Some(viewer) = self.focus.as_ref() else {
            return;
        };
        // A camera's `main` never relays: its ADD is refused even before the
        // stream info names the publication, so two cameras never bounce a
        // Child.
        if viewer.track.is_camera() && viewer.encoding == 0 {
            if child.action == ChildAction::ADD {
                self.send_to(
                    viewer.sharer,
                    StreamControl::Child {
                        track: viewer.track,
                        child: StreamChild {
                            action: ChildAction::REMOVE,
                            ..child
                        },
                    },
                );
            }
            return;
        }
        if viewer.generation() != Some(child.generation) {
            return;
        }
        let encoding = if viewer.track.is_camera() {
            1
        } else {
            viewer.encoding
        };
        let sharer = viewer.sharer;
        let track = viewer.track;
        let lane = LaneKey::relayed(sharer, track, encoding);
        let peer = child.child;
        match child.action {
            ChildAction::ADD => {
                // A publisher hands at most the tree's fan-out of children; a
                // new one past it is refused, so its ADDs cannot grow the
                // maps or the dials.
                let full = self.focus.as_ref().is_some_and(|viewer| {
                    !viewer.children.contains(&peer)
                        && !viewer.awaiting_children.contains_key(&peer)
                        && viewer.children.len() + viewer.awaiting_children.len()
                            >= usize::from(hub_core::limits::STREAM_MAX_CHILDREN)
                });
                if full {
                    self.refuse_child(peer);
                    return;
                }
                if !self.is_blocked(peer) && self.link_of(peer).is_none() {
                    if let Some(viewer) = self.focus.as_mut() {
                        let until = Instant::now() + LINK_WAIT;
                        viewer
                            .awaiting_children
                            .insert(peer, (child.generation, until));
                    }
                    return;
                }
                if self.is_blocked(peer) || !self.start_lane(peer, lane, false) {
                    self.refuse_child(peer);
                    return;
                }
                if let Some(viewer) = self.focus.as_mut() {
                    let inserted = viewer.children.insert(peer);
                    if inserted {
                        self.prime_upload_sender(peer);
                    }
                }
            }
            ChildAction::REMOVE => {
                if let Some(viewer) = self.focus.as_mut() {
                    viewer.children.remove(&peer);
                    viewer.awaiting_children.remove(&peer);
                }
                self.stop_lane(peer, lane);
            }
            ChildAction::PAUSE | ChildAction::RESUME => {
                let paused = child.action == ChildAction::PAUSE;
                self.start_lane(peer, lane, paused);
                if !paused {
                    self.prime_upload_sender(peer);
                    self.send_to(
                        sharer,
                        StreamControl::KeyframeRequest {
                            track,
                            generation: child.generation,
                            encoding,
                        },
                    );
                }
            }
            // An action this build does not know is ignored.
            _ => {}
        }
    }

    pub(super) fn viewer_catching_up(&mut self, generation: u64, encoding: u8) {
        if let Some(viewer) = self.focus.as_ref()
            && viewer.generation() == Some(generation)
            && viewer.encoding == encoding
        {
            viewer.emit(ViewerEvent::Notice(ViewerNotice::CatchingUp));
        }
    }

    pub(super) fn viewer_progress(&mut self, progress: StreamProgress) {
        if let Some(viewer) = self.focus.as_mut()
            && viewer.generation() == Some(progress.generation)
            && viewer.encoding == progress.encoding
        {
            viewer.progress = viewer.progress.max(Some(progress.sequence));
            viewer.announced = viewer.announced.max(Some(progress.sequence));
        }
    }

    /// The publisher lowered this subscription from what it asked. The new
    /// encoding starts at a keyframe, which the publisher sends first.
    pub(super) fn viewer_serving(&mut self, serving: StreamServing) {
        let Some(viewer) = self.focus.as_mut() else {
            return;
        };
        if viewer.generation() != Some(serving.generation) {
            return;
        }
        tracing::debug!(
            reason = serving.reason,
            encoding = ?serving.encoding,
            "screen share: the publisher lowered this subscription"
        );
        viewer.emit(ViewerEvent::Serving(serving.clone()));
        match serving.encoding {
            Some(encoding) if encoding != viewer.encoding => viewer.change_encoding(encoding),
            None => {
                viewer.video = false;
                viewer.repair_until = None;
                let mut step = Reordered::default();
                viewer.reorder.skip_to_keyframe(&mut step);
            }
            _ => {}
        }
    }

    /// A link to `peer` stood: a watch waiting for its publisher sends its
    /// control and is answered, and a placement under the peer or a child
    /// waiting for it goes ahead.
    pub(super) fn viewer_link_up(&mut self, peer: StreamPeer) {
        if self
            .focus
            .as_ref()
            .is_some_and(|viewer| viewer.sharer == peer)
        {
            if self.is_blocked(peer) {
                let _ = self.stop_focused(WatchEnd::Blocked);
                return;
            }
            if !self.stream_allowed(peer) {
                let _ = self.stop_focused(WatchEnd::Unavailable);
                return;
            }
        }
        let Some(viewer) = self.focus.as_mut() else {
            return;
        };
        let started = if viewer.awaiting_sharer.is_some() && viewer.sharer == peer {
            if viewer.generation().is_none() {
                viewer.awaiting_sharer = None;
            }
            viewer.watch_sent = Instant::now();
            viewer.watch_attempts = 1;
            Some((viewer.watch(), viewer.awaiting_reply.take()))
        } else {
            None
        };
        if let Some((watch, reply)) = started {
            self.send_to(peer, watch);
            if let Some(reply) = reply
                && reply.send(Ok(())).is_err()
            {
                // The page gave up before its publisher was reachable.
                let _ = self.stop_focused(WatchEnd::Stopped);
                return;
            }
        }
        let Some(viewer) = self.focus.as_mut() else {
            return;
        };
        let parent = viewer
            .awaiting_parent
            .filter(|(placement, _)| placement.parent == Some(peer))
            .map(|(placement, _)| placement);
        let child = viewer.awaiting_children.remove(&peer);
        if let Some(parent) = parent {
            self.viewer_parent(parent);
        }
        if let Some((generation, _)) = child {
            let add = StreamChild {
                generation,
                child: peer,
                action: ChildAction::ADD,
            };
            self.viewer_child(add);
        }
    }

    /// A link to `peer` stood: every watch waiting for it goes ahead.
    pub(super) fn subscriptions_link_up(&mut self, peer: StreamPeer) {
        let keys: Vec<_> = self
            .subscriptions
            .iter()
            .filter(|(_, viewer)| {
                (viewer.awaiting_sharer.is_some() && viewer.sharer == peer)
                    || viewer.parent == Some(Some(peer))
                    || viewer
                        .awaiting_parent
                        .and_then(|(placement, _)| placement.parent)
                        == Some(peer)
                    || viewer.awaiting_children.contains_key(&peer)
            })
            .map(|(key, _)| *key)
            .collect();
        for key in keys {
            let _ = self.with_subscription(key, |hub| {
                hub.viewer_link_up(peer);
                Ok::<(), ScreenShareError>(())
            });
        }
    }

    /// One frame a link read: routed to the subscription of its publisher's
    /// device and track before it is opened any further.
    pub(super) fn receive_frame(&mut self, frame: InboundFrame) {
        let origin = &frame.frame.origin;
        let key = self
            .subscriptions
            .keys()
            .find(|(sharer, track)| {
                *track == origin.track && sharer.device_id == origin.sharer_device_id
            })
            .copied();
        if let Some(key) = key {
            let _ = self.with_subscription(key, |hub| {
                hub.handle_focused_inbound(frame);
                Ok::<(), ScreenShareError>(())
            });
        }
    }

    /// The peers every watch needs a link to beyond its publisher: its relay
    /// parent and its children, placed or waiting for their link, and the
    /// publisher while it feeds this device itself (before a placement, or a
    /// camera's direct one). A peer that feeds this device is `upstream`, one
    /// this device feeds is `downstream`: the first dials, the second waits.
    pub(super) fn subscriptions_link_wants(&self) -> LinkWants {
        let mut wants = LinkWants::default();
        for viewer in self.subscriptions.values() {
            if !self.stream_allowed(viewer.sharer) || self.is_blocked(viewer.sharer) {
                continue;
            }
            // A request to draw or to control and their frames go to the
            // publisher itself.
            if viewer.parent.flatten().is_none()
                || viewer.draw.wants_publisher()
                || viewer.control.wants_publisher()
            {
                wants.peers.insert(viewer.sharer);
                wants.upstream.insert(viewer.sharer);
            }
            for parent in viewer.parent.flatten().into_iter().chain(
                viewer
                    .awaiting_parent
                    .and_then(|(placement, _)| placement.parent),
            ) {
                wants.peers.insert(parent);
                wants.upstream.insert(parent);
            }
            for child in viewer
                .children
                .iter()
                .copied()
                .chain(viewer.awaiting_children.keys().copied())
            {
                wants.peers.insert(child);
                wants.downstream.insert(child);
            }
        }
        wants
    }

    /// A placement or a child whose link did not stand within [`LINK_WAIT`]
    /// is refused, as one with a block between them is. A watch whose
    /// publisher stayed unreachable that long is refused with
    /// [`ScreenShareError::SharerUnreachable`].
    fn expire_link_waits(&mut self) {
        let now = Instant::now();
        let Some(viewer) = self.focus.as_mut() else {
            return;
        };
        let unreachable = viewer
            .awaiting_sharer
            .filter(|until| now >= *until)
            .map(|_| {
                viewer.awaiting_sharer = None;
                viewer.awaiting_reply.take()
            });
        if let Some(reply) = unreachable {
            let end = if let Some(reply) = reply {
                let _ = reply.send(Err(ScreenShareError::SharerUnreachable));
                WatchEnd::Unavailable
            } else {
                WatchEnd::LinkLost
            };
            let _ = self.stop_focused(end);
            return;
        }
        let parent = match viewer.awaiting_parent {
            Some((placement, until)) if now >= until => {
                viewer.awaiting_parent = None;
                placement.parent
            }
            _ => None,
        };
        let children: Vec<StreamPeer> = viewer
            .awaiting_children
            .iter()
            .filter(|(_, (_, until))| now >= *until)
            .map(|(child, _)| *child)
            .collect();
        if let Some(parent) = parent {
            self.ask_reparent(parent, ReparentReason::REFUSED);
        }
        for child in children {
            self.refuse_child(child);
        }
    }

    /// The viewer's one-second check: an unanswered watch is sent again, a
    /// report and a changed capacity go to the publisher, and a stalled
    /// parent is replaced.
    pub(super) fn viewer_tick(&mut self) {
        if self
            .focus
            .as_ref()
            .is_some_and(|viewer| viewer.track.is_camera() && viewer.events.is_closed())
        {
            let _ = self.stop_focused(WatchEnd::Stopped);
            return;
        }
        self.expire_link_waits();
        let parent_rtt = self
            .focus
            .as_ref()
            .and_then(|viewer| self.link_of(viewer.fed_by().unwrap_or(viewer.sharer)))
            .and_then(|link| link.carrier.stats().rtt);
        if let Some(viewer) = self.focus.as_mut() {
            viewer.reorder.set_round_trip(parent_rtt);
        }
        let now = Instant::now();
        if let Some(mut viewer) = self.focus.take_if(|viewer| viewer.counters.due(now)) {
            self.report_viewer(&mut viewer, false);
            self.focus = Some(viewer);
        }
        let relay = self.relay;
        let budget = self.upload.budget();
        let own_reserved = self
            .own_video_reserved_bps()
            .saturating_add(self.voice_upload_bps());
        let relay_tree = self.scope.relay_tree;
        // MD-06: a relayed path prefers the base temporal layer.
        let relayed_parent = self
            .focus
            .as_ref()
            .and_then(|viewer| viewer.parent)
            .flatten()
            .and_then(|parent| self.link_of(parent))
            .is_some_and(|link| link.carrier.stats().path == hub_net::HubTransportPath::Relay);
        let Some(viewer) = self.focus.as_mut() else {
            return;
        };
        let sharer = viewer.sharer;
        if viewer.awaiting_sharer.is_some() {
            // No reports for an absent route. Subscribe on the new link.
            return;
        }
        if let Some(at) = viewer.rewatch_at {
            if now >= at {
                viewer.rewatch_at = None;
                viewer.watch_sent = now;
                viewer.watch_attempts = 1;
                let watch = viewer.watch();
                self.send_to(sharer, watch);
            }
            return;
        }
        // Info can arrive before admission. Only a committed parent (the
        // publisher or a relay) answers the subscription, including a retry.
        if viewer.parent.is_none() {
            if now.duration_since(viewer.watch_sent) < watch_retry_interval(parent_rtt) {
                return;
            }
            if viewer.watch_attempts >= WATCH_ATTEMPTS {
                let _ = self.stop_focused(WatchEnd::Unavailable);
                return;
            }
            viewer.watch_attempts += 1;
            viewer.watch_sent = now;
            let watch = viewer.watch();
            self.send_to(sharer, watch);
            return;
        }
        let Some(generation) = viewer.generation() else {
            return;
        };
        viewer.seconds.push_back(0);
        while viewer.seconds.len() > BITRATE_WINDOW + 1 {
            viewer.seconds.pop_front();
        }
        let lower_for_relay = relayed_parent && viewer.max_temporal != 0;
        if lower_for_relay {
            viewer.max_temporal = 0;
        }
        let report = StreamReport {
            generation,
            encoding: viewer.encoding,
            interval_ms: 1_000,
            received_frames: viewer.received_frames,
            skipped_frames: viewer.skipped_frames,
            late_frames: viewer.late_frames.min(viewer.received_frames),
            decoder_queue: viewer.decoder_queue,
            decoded_frames: 0,
            received_bytes: viewer.received_bytes,
            delay_ms: 0,
            frozen_ms: 0,
            ext: Default::default(),
        };
        let track = viewer.track;
        viewer.reset_interval();

        // What this device can feed: nothing until the stream is measured,
        // with relaying turned off, or in privacy mode.
        let capacity = match viewer.measured_bps() {
            Some(bitrate)
                if bitrate > 0 && relay.help_relay && !relay.privacy_mode && relay_tree =>
            {
                let children = budget.children(bitrate.max(1), own_reserved, true);
                Capacity {
                    children,
                    relayed: children,
                }
            }
            _ => Capacity::default(),
        };
        let capacity_changed = viewer.capacity_sent != Some(capacity);
        viewer.capacity_sent = Some(capacity);

        // An application that caught up on a still screen: no frame comes to
        // notice it by, and the last picture is the one it missed.
        let caught_up =
            viewer.video && viewer.app_behind && viewer.events.capacity() > EVENT_HEADROOM;
        if caught_up {
            viewer.app_behind = false;
        }
        // Progress travels on the control stream even when every video
        // frame is lost. In that case reorder never sees a gap to repair.
        let lost = viewer
            .progress
            .is_some_and(|progress| viewer.highest_received.is_none_or(|got| got < progress));
        let waiting =
            viewer.video && viewer.progress.is_some() && viewer.reorder.waiting_for_keyframe();
        let behind = lost || (waiting && viewer.parent == Some(None));
        let silent = viewer
            .last_frame
            .is_none_or(|last| now.duration_since(last) >= STALL);
        let interval = if viewer.parent == Some(None) {
            STALL.max(parent_rtt.unwrap_or_default())
        } else {
            STALL
        };
        let asked_lately = viewer
            .repair_asked
            .is_some_and(|asked| now.duration_since(asked) < interval);
        let fed = viewer.video || !viewer.children.is_empty();
        let stalled = viewer
            .parent
            .filter(|_| behind && silent && fed && !asked_lately);
        let direct = stalled == Some(None) && !viewer.app_behind && viewer.track.is_screen();
        // A relay that passes frames on is not stalled, but it cannot make
        // the keyframe this watch waits for: the request for it, or the
        // keyframe itself, was lost.
        let relayed = waiting
            && !lost
            && silent
            && !asked_lately
            && !viewer.app_behind
            && viewer.parent.flatten().is_some()
            && viewer.track.is_screen();
        let wants_keyframe = direct || relayed;
        if wants_keyframe || matches!(stalled, Some(Some(_))) {
            // One maximum admission window for this continuous stall.
            // Paused watches and quiet publishers do not initiate repairs.
            let until = viewer.repair_until.get_or_insert_with(|| {
                now + super::sharer::ADMISSION_WAIT * u32::from(WATCH_ATTEMPTS)
            });
            if now >= *until {
                let _ = self.stop_focused(WatchEnd::Unavailable);
                return;
            }
        }
        if wants_keyframe || caught_up {
            // Require fresh publisher progress before another request.
            viewer.progress = None;
            viewer.repair_asked = Some(now);
            viewer.emit(ViewerEvent::Notice(ViewerNotice::CatchingUp));
        }

        let report_parent = viewer.parent.flatten().filter(|parent| *parent != sharer);
        self.send_to(
            sharer,
            StreamControl::Report {
                track,
                report: report.clone(),
            },
        );
        if let Some(parent) = report_parent {
            // Same existing shape, current assigned parent only; old parents
            // ignore it and are never credited as clean without feedback.
            self.send_to(parent, StreamControl::Report { track, report });
        }
        if capacity_changed {
            self.send_to(
                sharer,
                StreamControl::Capacity {
                    track,
                    capacity: StreamCapacity {
                        generation,
                        children: capacity.children,
                        relayed_children: capacity.relayed,
                    },
                },
            );
        }
        if lower_for_relay && let Some(viewer) = self.focus.as_ref() {
            let watch = viewer.watch();
            self.send_to(sharer, watch);
        }
        if let Some(Some(parent)) = stalled {
            self.ask_reparent(parent, ReparentReason::STALLED);
        } else if wants_keyframe {
            self.ask_keyframe(WatchKeyframeCause::Stall);
        } else if caught_up {
            self.ask_keyframe(WatchKeyframeCause::App);
        }
    }
}

#[cfg(test)]
mod tests {
    use hub_core::{
        bounded::BoundedVec,
        video_media::{EncodingInfo, StreamInfo},
        wire::AudioCodecProfile,
    };

    use std::time::Duration;

    use super::{carries_codec, full_retry_wait};

    #[test]
    fn admission_allows_the_queue_and_a_long_round_trip_without_unbounded_waits() {
        for ms in [20, 6_400, 12_744] {
            let rtt = Duration::from_millis(ms);
            let wait = super::watch_retry_interval(Some(rtt));
            let total = wait * u32::from(super::WATCH_ATTEMPTS);
            assert!(total >= super::super::sharer::ADMISSION_WAIT + rtt);
            assert!(total <= Duration::from_secs(30));
        }
        assert_eq!(super::watch_retry_interval(None), super::WATCH_RETRY);
        assert_eq!(
            super::watch_retry_interval(Some(Duration::MAX)),
            Duration::from_secs(10)
        );
    }

    #[test]
    fn a_placed_watch_refused_full_tries_again_four_times_later_each_time() {
        let waits: Vec<_> = (0..6).map(full_retry_wait).collect();
        assert_eq!(
            waits,
            [
                Some(Duration::from_secs(2)),
                Some(Duration::from_secs(4)),
                Some(Duration::from_secs(8)),
                Some(Duration::from_secs(16)),
                None,
                None,
            ]
        );
    }

    fn info(codec: AudioCodecProfile) -> StreamInfo {
        StreamInfo {
            generation: 1,
            sound: true,
            encodings: BoundedVec::new(vec![EncodingInfo {
                id: 0,
                codec,
                width: 1_280,
                height: 720,
                fps: 30,
                bitrate_kbps: 1_500,
                temporal_layers: 0,
                ext: Default::default(),
            }])
            .expect("one encoding fits"),
            ext: Default::default(),
        }
    }

    #[test]
    fn a_viewer_takes_its_announced_codec_and_sound_and_drops_the_rest() {
        let screen = info(AudioCodecProfile::H264_ANNEXB);
        assert!(carries_codec(&screen, AudioCodecProfile::H264_ANNEXB));
        assert!(carries_codec(
            &screen,
            AudioCodecProfile::OPUS_STEREO_48K_20MS
        ));
        assert!(!carries_codec(&screen, AudioCodecProfile::VP8));
        // A later build's codec is not one this stream announced, so a
        // viewer that cannot decode it drops it.
        assert!(!carries_codec(
            &screen,
            AudioCodecProfile::from_code(77).unwrap()
        ));
        let mut silent = screen;
        silent.sound = false;
        assert!(!carries_codec(
            &silent,
            AudioCodecProfile::OPUS_STEREO_48K_20MS
        ));
    }
}
