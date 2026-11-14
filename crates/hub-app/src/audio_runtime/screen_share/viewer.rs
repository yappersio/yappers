//! The viewer's side of a hub (`docs/design/screen-share.md`): watching a
//! stream, checking and ordering its frames, relaying them to the children
//! the sharer gives it before decoding, reporting what it sees and can feed,
//! and asking for another parent when its own leaves, stalls, forges frames
//! or is one it will not take. The stream's sound is relayed the same way,
//! then played through the voice mix (`audio.rs`) rather than decoded here.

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
use tokio::{sync::mpsc, time::Instant};

use super::{
    ScreenShareError, ViewerEvent, ViewerFrame, ViewerNotice, WatchEnd, WatchParent, WatchStatus,
    WatchTotals,
    frame::ShareFrame,
    hub::ShareHub,
    rate::relayed_children_for,
    receiver::{InboundFrame, OriginWindow, ReorderBuffer, Reordered},
    sender::Pushed,
    tree::Capacity,
};

const CAMERA_REORDER_BYTES: usize = 2 * 1024 * 1024;
/// A camera frame, at most: wide headroom over a 720p keyframe, and it bounds the
/// memory one camera tile's queues can pin.
pub(super) const CAMERA_FRAME_MAX_BYTES: usize = 512 * 1024;
/// A frame goes to the application only while this many places of its
/// event queue stay free for the events that are not frames.
const EVENT_HEADROOM: usize = 4;
/// How long a parent may send nothing while the stream runs before the
/// viewer asks for another.
const STALL: Duration = Duration::from_secs(2);
/// How long a watch waits for its answer before it is sent again.
const WATCH_RETRY: Duration = Duration::from_secs(5);
/// How often a watch is sent before it is given up.
const WATCH_ATTEMPTS: u8 = 3;
/// Frames from one link whose signature fails before the viewer asks for
/// another parent.
const FORGED_LIMIT: u8 = 3;
/// The seconds of received bytes the stream's bitrate is measured over.
const BITRATE_WINDOW: usize = 5;
/// A relayed child's queue never holds less than this.
const MIN_QUEUE_BYTES: usize = 256 * 1024;
/// How long a placement under a relaying viewer, or a child handed to this
/// one, waits for the link between the two: in a large voice call they
/// link on demand (P-VOICE-FORWARDERS section 3.12).
const LINK_WAIT: Duration = Duration::from_secs(5);

/// Whether the stream `info` announces carries `codec`: its sound, or the
/// video codec of its main encoding. A codec this build does not know is
/// never the announced one, so a viewer drops such a frame while a relay
/// still forwards it.
fn carries_codec(info: &StreamInfo, codec: hub_core::wire::AudioCodecProfile) -> bool {
    if codec.is_stream_audio() {
        info.sound
    } else {
        info.codec() == Some(codec)
    }
}

/// The stream this device watches.
pub(super) struct Viewer {
    pub(super) id: u64,
    pub(super) camera: bool,
    /// M2: the subscription's track; today one camera or one screen.
    pub(super) track: TrackKind,
    pub(super) decoder_queue: u16,
    pub(super) sharer: StreamPeer,
    decoders: VideoDecoders,
    video: bool,
    events: mpsc::Sender<ViewerEvent>,
    info: Option<StreamInfo>,
    /// Where frames come from once placed: `Some(None)` the sharer,
    /// `Some(Some(_))` a relaying viewer.
    parent: Option<Option<StreamPeer>>,
    /// Hops from the sharer, as the placement said.
    depth: Option<u8>,
    /// The parent the last placement named, kept through a repair, to
    /// count the moves.
    last_placement: Option<Option<StreamPeer>>,
    pub(super) reorder: ReorderBuffer,
    /// Only the two declared video codecs and stereo sound enter this map.
    /// Sound has its own sequence space; parent/key changes do not reset origins.
    origins: BTreeMap<u16, OriginWindow>,
    /// The children this device relays the stream to.
    pub(super) children: BTreeSet<StreamPeer>,
    /// A placement under a relaying viewer this device holds no link to
    /// yet, and until when it waits for one.
    awaiting_parent: Option<(StreamParent, Instant)>,
    /// Children handed to this device before a link to them stood, by the
    /// share's generation then, and until when each waits for one.
    awaiting_children: BTreeMap<StreamPeer, (u64, Instant)>,
    last_frame: Option<Instant>,
    highest_received: Option<u64>,
    /// The sharer's newest frame, as its progress says.
    progress: Option<u64>,
    reparent_asked: Option<Instant>,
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
    /// so an application that is stuck costs the sharer no keyframes.
    app_behind: bool,
}

impl Viewer {
    fn new(sharer: StreamPeer, decoders: VideoDecoders, events: mpsc::Sender<ViewerEvent>) -> Self {
        Self {
            id: 0,
            camera: false,
            track: TrackKind::SCREEN,
            decoder_queue: 0,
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
            awaiting_parent: None,
            awaiting_children: BTreeMap::new(),
            last_frame: None,
            highest_received: None,
            progress: None,
            reparent_asked: None,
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
        }
    }

    fn emit(&self, event: ViewerEvent) {
        if self.events.try_send(event).is_err() {
            tracing::debug!("screen share: a viewer event was dropped");
        }
    }

    fn is_camera(&self) -> bool {
        // M2: the subscription's track says it; today's shim keeps the watch
        // command's flag.
        self.camera || self.track == TrackKind::CAMERA
    }

    fn generation(&self) -> Option<u64> {
        self.info.as_ref().map(|info| info.generation)
    }

    pub(super) fn upload_generation_for_child(&self, peer: StreamPeer) -> Option<u64> {
        self.children
            .contains(&peer)
            .then(|| self.generation())
            .flatten()
    }

    pub(super) fn upload_bitrate_bps(&self) -> Option<u64> {
        self.measured_bps().filter(|bps| *bps > 0)
    }

    fn watch(&self) -> StreamControl {
        StreamControl::Subscribe {
            track: self.track,
            request: StreamSubscribe {
                // M2: the viewer picks the encoding and temporal layer; the
                // shim keeps today's one encoding, video or paused.
                encoding: self.video.then_some(0),
                max_temporal: 0,
                decoders: self.decoders,
                // M4: the page's probe reports the tile size and H.264 level.
                max_height: 0,
                ext: StreamSubscribeExtensions::default(),
            },
        }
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

impl ShareHub {
    pub(super) fn start_watch(
        &mut self,
        camera: bool,
        sharer: StreamPeer,
        decoders: VideoDecoders,
        events: mpsc::Sender<ViewerEvent>,
    ) -> Result<(), ScreenShareError> {
        if sharer == self.scope.local {
            return Err(ScreenShareError::OwnStream);
        }
        if !self.stream_allowed(sharer) {
            return Err(ScreenShareError::SharerUnreachable);
        }
        if self.is_blocked(sharer) {
            return Err(ScreenShareError::Blocked);
        }
        if self.link_of(sharer).is_none() {
            return Err(ScreenShareError::SharerUnreachable);
        }
        if let Some(viewer) = &self.viewer {
            if viewer.sharer == sharer {
                return Err(ScreenShareError::AlreadyWatching);
            }
            let _ = self.stop_watch(WatchEnd::Stopped);
        }
        let mut viewer = Viewer::new(sharer, decoders, events);
        viewer.camera = camera;
        viewer.track = if camera {
            TrackKind::CAMERA
        } else {
            TrackKind::SCREEN
        };
        super::log::subscribe(
            super::log::track_label(viewer.camera),
            &super::log::short_peer(sharer),
        );
        self.send_to(sharer, viewer.watch());
        self.viewer = Some(viewer);
        Ok(())
    }

    /// Ends the watch with `end`: the sharer hears it, and the children this
    /// device relayed to are placed elsewhere by it.
    pub(super) fn stop_watch(&mut self, end: WatchEnd) -> Result<(), ScreenShareError> {
        let viewer = self.viewer.take().ok_or(ScreenShareError::NotWatching)?;
        super::log::watch_stop(
            super::log::track_label(viewer.camera),
            &super::log::short_peer(viewer.sharer),
            super::log::watch_reason(end),
        );
        self.send_to(
            viewer.sharer,
            StreamControl::Unsubscribe {
                track: viewer.track,
            },
        );
        for child in &viewer.children {
            if let Some(link) = self.link_of_mut(*child) {
                link.relay_sender = None;
            }
        }
        viewer.emit(ViewerEvent::Ended(end));
        Ok(())
    }

    pub(super) fn set_watch_video(&mut self, video: bool) -> Result<(), ScreenShareError> {
        let viewer = self.viewer.as_mut().ok_or(ScreenShareError::NotWatching)?;
        if viewer.video == video {
            return Ok(());
        }
        viewer.video = video;
        if video {
            // Decoding resumes at the keyframe the sharer sends.
            let mut step = Reordered::default();
            viewer.reorder.skip_to_keyframe(&mut step);
        }
        let (sharer, watch) = (viewer.sharer, viewer.watch());
        self.send_to(sharer, watch);
        Ok(())
    }

    /// The sharer and share this device watches, once the share is known.
    pub(super) fn watched_stream(&self) -> Option<(StreamPeer, u64)> {
        let viewer = self.viewer.as_ref()?;
        Some((viewer.sharer, viewer.generation()?))
    }

    /// The watch as this device sees it now (see [`WatchStatus`]).
    pub(super) fn watch_status(&self) -> Result<WatchStatus, ScreenShareError> {
        let viewer = self.viewer.as_ref().ok_or(ScreenShareError::NotWatching)?;
        let stats = viewer
            .parent
            .and_then(|parent| self.link_of(parent.unwrap_or(viewer.sharer)))
            .map(|link| link.carrier.stats());
        Ok(WatchStatus {
            sharer: viewer.sharer,
            generation: viewer.generation(),
            parent: viewer.parent.map(|parent| match parent {
                None => WatchParent::Sharer,
                Some(relay) => WatchParent::Relay(relay),
            }),
            depth: viewer.depth,
            children: viewer.children.iter().copied().collect(),
            measured_bps: viewer.measured_bps(),
            totals: viewer.totals,
            parent_path: stats.map(|stats| stats.path),
            parent_rtt: stats.and_then(|stats| stats.rtt),
        })
    }

    pub(super) fn viewer_wants_keyframe(&mut self) -> Result<(), ScreenShareError> {
        let viewer = self.viewer.as_ref().ok_or(ScreenShareError::NotWatching)?;
        if let Some(generation) = viewer.generation() {
            self.send_to(
                viewer.sharer,
                StreamControl::KeyframeRequest {
                    track: viewer.track,
                    generation,
                    encoding: 0,
                },
            );
        }
        Ok(())
    }

    /// Asks the sharer for another parent than `parent`, saying why.
    fn ask_reparent(&mut self, parent: StreamPeer, reason: ReparentReason) {
        let Some(sharer) = self.viewer.as_ref().map(|viewer| viewer.sharer) else {
            return;
        };
        if !self.stream_allowed(sharer) {
            return;
        }
        let Some(viewer) = self.viewer.as_mut() else {
            return;
        };
        let Some(generation) = viewer.generation() else {
            return;
        };
        viewer.reparent_asked = Some(Instant::now());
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

    /// One frame a link read: checked against the watched share and its
    /// sharer's signature, relayed to this device's children, then put in
    /// order for the decoder.
    pub(super) fn handle_inbound(&mut self, inbound: InboundFrame) {
        let InboundFrame { serial, frame } = inbound;
        let Some(viewer) = self.viewer.as_ref() else {
            return;
        };
        if viewer.is_camera() && frame.len() > CAMERA_FRAME_MAX_BYTES {
            return;
        }
        let Some(generation) = viewer.generation() else {
            return;
        };
        let origin = &frame.origin;
        if origin.generation != generation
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
        let Some(committed_parent) = parent.map(|parent| parent.unwrap_or(viewer.sharer)) else {
            return;
        };
        if self.peers.get(&committed_parent).copied() != Some(serial)
            || self.is_blocked(committed_parent)
            || self.is_blocked(viewer.sharer)
        {
            return;
        }
        let Some(info) = viewer.info.as_ref() else {
            return;
        };
        if !carries_codec(info, origin.codec) {
            return;
        }
        let sound = origin.codec.is_stream_audio();
        let Some(viewer) = self.viewer.as_mut() else {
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
            viewer.last_frame = Some(Instant::now());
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
        let children: Vec<StreamPeer> = viewer.children.iter().copied().collect();
        let (mut relayed, mut dropped, mut skips) = (0_u64, 0_u64, 0_u64);
        for child in children {
            let Some(link) = self.link_of(child) else {
                continue;
            };
            let Some(sender) = &link.relay_sender else {
                continue;
            };
            match sender.push(&frame, bound) {
                Pushed::Queued => relayed += 1,
                Pushed::Dropped => dropped += 1,
                Pushed::StartedSkipping => {
                    link.send(StreamControl::CatchingUp {
                        track,
                        generation,
                        encoding: 0,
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
                    encoding: 0,
                },
            );
        }

        let Some(viewer) = self.viewer.as_mut() else {
            return;
        };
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
        if viewer.app_behind && viewer.events.capacity() > EVENT_HEADROOM {
            // Room again: the keyframe to resume at, unless this is one.
            viewer.app_behind = false;
            step.wants_keyframe |= step.ready.is_empty();
        }
        self.deliver(step);
    }

    /// One checked frame of the stream's sound: relayed to this device's
    /// children, then played. It never waits for a keyframe, and a hidden
    /// stage plays it as a shown one does.
    fn viewer_sound(&mut self, frame: &Arc<ShareFrame>, generation: u64) {
        let hub = self.id();
        let Some(viewer) = self.viewer.as_mut() else {
            return;
        };
        let bytes = u64::try_from(frame.len()).unwrap_or(u64::MAX);
        if let Some(second) = viewer.seconds.back_mut() {
            *second = second.saturating_add(bytes);
        } else {
            viewer.seconds.push_back(bytes);
        }
        let sharer = viewer.sharer;
        let children: Vec<StreamPeer> = viewer.children.iter().copied().collect();
        for child in children {
            if let Some(sender) = self
                .link_of(child)
                .and_then(|link| link.relay_sender.as_ref())
            {
                sender.push_audio(frame);
            }
        }
        self.stream_audio.push(hub, sharer, generation, frame);
    }

    /// Hands the frames `step` made ready to the application, in order; one
    /// the application cannot take now skips to the next keyframe, asked for
    /// once the application has room again.
    fn deliver(&mut self, step: Reordered) {
        let Some(viewer) = self.viewer.as_mut() else {
            return;
        };
        viewer.count_skipped(&step);
        let wants_keyframe = step.wants_keyframe;
        for frame in step.ready {
            if viewer.events.capacity() <= EVENT_HEADROOM {
                let mut skipped = Reordered::default();
                viewer.reorder.skip_to_keyframe(&mut skipped);
                viewer.count_skipped(&skipped);
                viewer.app_behind = true;
                break;
            }
            let origin = frame.origin.clone();
            viewer.emit(ViewerEvent::Frame(ViewerFrame {
                sequence: origin.sequence,
                keyframe: origin.flags.is_keyframe(),
                capture_timestamp_us: origin.capture_timestamp_us,
                codec: origin.codec,
                payload: frame.payload().to_vec(),
            }));
        }
        if wants_keyframe
            && !viewer.app_behind
            && let Some(generation) = viewer.generation()
        {
            viewer.emit(ViewerEvent::Notice(ViewerNotice::CatchingUp));
            let sharer = viewer.sharer;
            let track = viewer.track;
            self.send_to(
                sharer,
                StreamControl::KeyframeRequest {
                    track,
                    generation,
                    encoding: 0,
                },
            );
        }
    }

    /// The reorder gap was not filled in time.
    pub(super) fn expire_gap(&mut self) {
        let Some(viewer) = self.viewer.as_mut() else {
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
        self.deliver(step);
    }

    /// `peer`'s link is gone: the watch ends with it when it is the sharer,
    /// and repairs when it is the parent.
    pub(super) fn viewer_peer_gone(&mut self, peer: StreamPeer) {
        let Some(viewer) = self.viewer.as_mut() else {
            return;
        };
        viewer.children.remove(&peer);
        if viewer.sharer == peer {
            if let Some(viewer) = self.viewer.take() {
                viewer.emit(ViewerEvent::Ended(WatchEnd::LinkLost));
            }
            return;
        }
        if viewer.parent == Some(Some(peer)) {
            viewer.parent = None;
            viewer.depth = None;
            self.ask_reparent(peer, ReparentReason::PARENT_GONE);
        }
    }

    /// Accounts this device's account blocked from now on: a blocked sharer
    /// is watched no more, a blocked parent is refused, and a blocked child
    /// is handed back to the sharer.
    pub(super) fn viewer_blocked(&mut self, newly: &BTreeSet<AccountId>) {
        let Some(viewer) = self.viewer.as_ref() else {
            return;
        };
        if newly.contains(&viewer.sharer.account_id) {
            let _ = self.stop_watch(WatchEnd::Blocked);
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

    /// Stops relaying to `child` and tells the sharer to place it elsewhere.
    fn refuse_child(&mut self, child: StreamPeer) {
        let Some(viewer) = self.viewer.as_mut() else {
            return;
        };
        viewer.children.remove(&child);
        viewer.awaiting_children.remove(&child);
        let (sharer, generation, track) = (viewer.sharer, viewer.generation(), viewer.track);
        if let Some(link) = self.link_of_mut(child) {
            link.relay_sender = None;
        }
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

    /// `from` announced its stream, or a change of it.
    pub(super) fn viewer_info(&mut self, from: StreamPeer, track: TrackKind, info: StreamInfo) {
        if !self.stream_allowed(from) {
            return;
        }
        let Some(viewer) = self.viewer.as_mut() else {
            return;
        };
        if viewer.sharer != from {
            return;
        }
        if viewer.track != track {
            // M2: a subscription names its track. The shim keeps today's
            // behaviour, where a screen watch learned a camera from its Info.
            if viewer.camera || !(track.is_camera() || track.is_screen()) {
                return;
            }
            viewer.track = track;
            viewer.camera = track.is_camera();
        }
        if viewer
            .generation()
            .is_some_and(|generation| generation != info.generation)
        {
            // A new share of the same device: this watch saw the last one end.
            if let Some(viewer) = self.viewer.take() {
                viewer.emit(ViewerEvent::Ended(WatchEnd::StreamEnded));
            }
            return;
        }
        if viewer.camera && (track != TrackKind::CAMERA || info.sound) {
            let _ = self.stop_watch(WatchEnd::Unavailable);
            return;
        }
        if !info
            .codec()
            .is_some_and(|codec| viewer.decoders.decodes(codec))
        {
            let _ = self.stop_watch(WatchEnd::UnsupportedCodec);
            return;
        }
        if track == TrackKind::CAMERA {
            viewer.reorder.set_limit(CAMERA_REORDER_BYTES);
        }
        viewer.info = Some(info.clone());
        viewer.emit(ViewerEvent::Info(info));
    }

    pub(super) fn viewer_ended(&mut self, from: StreamPeer, track: TrackKind, generation: u64) {
        let ended = self.viewer.as_ref().is_some_and(|viewer| {
            viewer.sharer == from
                && viewer.track == track
                && viewer
                    .generation()
                    .is_none_or(|watched| watched == generation)
        });
        if ended && let Some(viewer) = self.viewer.take() {
            for child in &viewer.children {
                if let Some(link) = self.link_of_mut(*child) {
                    link.relay_sender = None;
                }
            }
            viewer.emit(ViewerEvent::Ended(WatchEnd::StreamEnded));
        }
    }

    pub(super) fn viewer_refused(
        &mut self,
        from: StreamPeer,
        track: TrackKind,
        reason: StreamRefusal,
    ) {
        let Some(viewer) = self
            .viewer
            .as_ref()
            .filter(|viewer| viewer.sharer == from && viewer.track == track)
        else {
            return;
        };
        super::log::refused(
            super::log::track_label(viewer.camera),
            &super::log::short_peer(from),
            super::log::refusal_reason(reason),
        );
        // A refusal code this build does not know is read as UNAVAILABLE.
        let end = match reason.effective() {
            StreamRefusal::FULL => WatchEnd::Full,
            StreamRefusal::NOT_LIVE => WatchEnd::NotLive,
            StreamRefusal::UNSUPPORTED_CODEC => WatchEnd::UnsupportedCodec,
            _ => WatchEnd::Unavailable,
        };
        // The Stop drops this device from a sharer that still queues or holds it.
        let _ = self.stop_watch(end);
    }

    /// The sharer placed this device: under itself, or under a relaying
    /// viewer this device refuses when a block stands between them. One it
    /// holds no link to yet waits [`LINK_WAIT`] for the link, then is
    /// refused.
    pub(super) fn viewer_parent(
        &mut self,
        from: StreamPeer,
        track: TrackKind,
        parent: StreamParent,
    ) {
        if !self.stream_allowed(from) {
            return;
        }
        let Some(viewer) = self.viewer.as_ref() else {
            return;
        };
        if viewer.sharer != from || viewer.track != track {
            return;
        }
        if viewer.is_camera() && (parent.parent.is_some() || parent.depth != 1) {
            let _ = self.stop_watch(WatchEnd::Unavailable);
            return;
        }
        if viewer.generation() != Some(parent.generation) {
            return;
        }
        // A depth past the tree's product limit is clamped to it; zero is no
        // placement at all and is ignored.
        if parent.depth == 0 {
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
                if let Some(viewer) = self.viewer.as_mut() {
                    viewer.awaiting_parent = Some((parent, Instant::now() + LINK_WAIT));
                }
                return;
            }
        }
        let Some(viewer) = self.viewer.as_mut() else {
            return;
        };
        viewer.awaiting_parent = None;
        if viewer
            .last_placement
            .is_some_and(|placed| placed != parent.parent)
        {
            viewer.totals.reparents = viewer.totals.reparents.saturating_add(1);
        }
        viewer.last_placement = Some(parent.parent);
        viewer.parent = Some(parent.parent);
        viewer.depth = Some(parent.depth);
        viewer.reparent_asked = None;
        viewer.last_frame = Some(Instant::now());
    }

    /// The sharer hands this device a child to relay to, takes one back, or
    /// pauses or resumes one.
    pub(super) fn viewer_child(&mut self, from: StreamPeer, track: TrackKind, child: StreamChild) {
        if !self.stream_allowed(from) {
            return;
        }
        let Some(viewer) = self.viewer.as_ref() else {
            return;
        };
        if viewer.sharer != from || viewer.track != track {
            return;
        }
        if viewer.is_camera() {
            // A camera never relays: an ADD is refused (naming the sharer's share even before
            // Info), anything else is ignored, so two cameras never bounce a Child.
            if child.action == ChildAction::ADD {
                let refusal = StreamChild {
                    action: ChildAction::REMOVE,
                    ..child
                };
                self.send_to(
                    from,
                    StreamControl::Child {
                        track,
                        child: refusal,
                    },
                );
            }
            return;
        }
        if viewer.generation() != Some(child.generation) {
            return;
        }
        let peer = child.child;
        match child.action {
            ChildAction::ADD => {
                // Code review P5 #6: a sharer hands at most the tree's fan-out of children; a
                // new one past it is refused, so its ADDs cannot grow the maps or the dials.
                let full = self.viewer.as_ref().is_some_and(|viewer| {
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
                    if let Some(viewer) = self.viewer.as_mut() {
                        let until = Instant::now() + LINK_WAIT;
                        viewer
                            .awaiting_children
                            .insert(peer, (child.generation, until));
                    }
                    return;
                }
                if self.is_blocked(peer) || !self.start_sender(peer, true, false) {
                    self.refuse_child(peer);
                    return;
                }
                if let Some(viewer) = self.viewer.as_mut() {
                    let inserted = viewer.children.insert(peer);
                    if inserted {
                        self.prime_upload_sender(peer, true);
                    }
                }
            }
            ChildAction::REMOVE => {
                if let Some(viewer) = self.viewer.as_mut() {
                    viewer.children.remove(&peer);
                    viewer.awaiting_children.remove(&peer);
                }
                if let Some(link) = self.link_of_mut(peer) {
                    link.relay_sender = None;
                }
            }
            ChildAction::PAUSE | ChildAction::RESUME => {
                let paused = child.action == ChildAction::PAUSE;
                if let Some(sender) = self
                    .link_of(peer)
                    .and_then(|link| link.relay_sender.as_ref())
                {
                    sender.set_paused(paused);
                }
                if !paused {
                    self.prime_upload_sender(peer, true);
                    self.send_to(
                        from,
                        StreamControl::KeyframeRequest {
                            track,
                            generation: child.generation,
                            encoding: 0,
                        },
                    );
                }
            }
            // An action this build does not know is ignored.
            _ => {}
        }
    }

    pub(super) fn viewer_catching_up(&mut self, track: TrackKind, generation: u64, _encoding: u8) {
        if let Some(viewer) = self.viewer.as_ref()
            && viewer.track == track
            && viewer.generation() == Some(generation)
        {
            viewer.emit(ViewerEvent::Notice(ViewerNotice::CatchingUp));
        }
    }

    pub(super) fn viewer_progress(
        &mut self,
        from: StreamPeer,
        track: TrackKind,
        progress: StreamProgress,
    ) {
        if let Some(viewer) = self.viewer.as_mut()
            && viewer.sharer == from
            && viewer.track == track
            && viewer.generation() == Some(progress.generation)
        {
            viewer.progress = viewer.progress.max(Some(progress.sequence));
        }
    }

    /// The publisher lowered this subscription from what it asked. M3: the
    /// viewer follows the encoding and asks for the keyframe it starts at.
    pub(super) fn viewer_serving(
        &mut self,
        from: StreamPeer,
        track: TrackKind,
        serving: StreamServing,
    ) {
        if self
            .viewer
            .as_ref()
            .is_some_and(|viewer| viewer.sharer == from && viewer.track == track)
        {
            tracing::debug!(
                reason = serving.reason,
                encoding = ?serving.encoding,
                "screen share: the publisher lowered this subscription"
            );
        }
    }

    /// A link to `peer` stood: a placement under it or a child waiting for
    /// it goes ahead.
    pub(super) fn viewer_link_up(&mut self, peer: StreamPeer) {
        let Some(viewer) = self.viewer.as_mut() else {
            return;
        };
        let sharer = viewer.sharer;
        let track = viewer.track;
        let parent = viewer
            .awaiting_parent
            .filter(|(placement, _)| placement.parent == Some(peer))
            .map(|(placement, _)| placement);
        let child = viewer.awaiting_children.remove(&peer);
        if let Some(parent) = parent {
            self.viewer_parent(sharer, track, parent);
        }
        if let Some((generation, _)) = child {
            let add = StreamChild {
                generation,
                child: peer,
                action: ChildAction::ADD,
            };
            self.viewer_child(sharer, track, add);
        }
    }

    /// The peers the watch needs a link to beyond the sharer, which every
    /// participant of a large call links to while it shares: its relay
    /// parent and its children, placed or waiting for their link.
    pub(super) fn viewer_link_wants(&self) -> BTreeSet<StreamPeer> {
        let mut wanted: BTreeSet<_> = self
            .prepared_cameras
            .iter()
            .copied()
            .chain(self.cameras.keys().copied())
            .filter(|peer| self.stream_allowed(*peer) && !self.is_blocked(*peer))
            .collect();
        let Some(viewer) = self.viewer.as_ref() else {
            return wanted;
        };
        wanted.extend(
            viewer
                .parent
                .flatten()
                .into_iter()
                .chain(
                    viewer
                        .awaiting_parent
                        .and_then(|(placement, _)| placement.parent),
                )
                .chain(viewer.children.iter().copied())
                .chain(viewer.awaiting_children.keys().copied()),
        );
        wanted
    }

    /// A placement or a child whose link did not stand within [`LINK_WAIT`]
    /// is refused, as one with a block between them is.
    fn expire_link_waits(&mut self) {
        let now = Instant::now();
        let Some(viewer) = self.viewer.as_mut() else {
            return;
        };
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
    /// report and a changed capacity go to the sharer, and a stalled parent
    /// is replaced.
    pub(super) fn viewer_tick(&mut self) {
        if self
            .viewer
            .as_ref()
            .is_some_and(|v| v.camera && v.events.is_closed())
        {
            let _ = self.stop_watch(WatchEnd::Stopped);
            return;
        }
        self.expire_link_waits();
        let now = Instant::now();
        let relay = self.relay;
        let budget = self.upload.budget();
        let own_reserved = self
            .own_video_reserved_bps()
            .saturating_add(self.voice_upload_bps());
        let voice_relay = self.voice_relay_bps();
        let relay_tree = self.scope.relay_tree;
        let Some(viewer) = self.viewer.as_mut() else {
            return;
        };
        let sharer = viewer.sharer;
        let Some(generation) = viewer.generation() else {
            if now.duration_since(viewer.watch_sent) < WATCH_RETRY {
                return;
            }
            if viewer.watch_attempts >= WATCH_ATTEMPTS {
                let _ = self.stop_watch(WatchEnd::Unavailable);
                return;
            }
            viewer.watch_attempts += 1;
            viewer.watch_sent = now;
            let watch = viewer.watch();
            self.send_to(sharer, watch);
            return;
        };

        viewer.seconds.push_back(0);
        while viewer.seconds.len() > BITRATE_WINDOW + 1 {
            viewer.seconds.pop_front();
        }
        let report = StreamReport {
            generation,
            encoding: 0,
            interval_ms: 1_000,
            received_frames: viewer.received_frames,
            skipped_frames: viewer.skipped_frames,
            late_frames: viewer.late_frames.min(viewer.received_frames),
            decoder_queue: viewer.decoder_queue,
            decoded_frames: 0,
            received_bytes: viewer.received_bytes,
            // M3: the viewer's playout floor and freeze counter report here.
            delay_ms: 0,
            frozen_ms: 0,
            ext: Default::default(),
        };
        let track = viewer.track;
        viewer.received_frames = 0;
        viewer.skipped_frames = 0;
        viewer.late_frames = 0;
        viewer.received_bytes = 0;

        // What this device can feed: nothing until the stream is measured,
        // with relaying turned off, or in privacy mode.
        let capacity = match viewer.measured_bps() {
            Some(bitrate)
                if bitrate > 0
                    && relay.help_relay
                    && !relay.privacy_mode
                    && relay_tree
                    && !viewer.is_camera() =>
            {
                let children = budget.children(bitrate.max(1), own_reserved, true);
                Capacity {
                    children,
                    relayed: relayed_children_for(bitrate.max(1), voice_relay).min(children),
                }
            }
            _ => Capacity::default(),
        };
        let capacity_changed = viewer.capacity_sent != Some(capacity);
        viewer.capacity_sent = Some(capacity);

        // A relaying parent that sent nothing for a while the stream ran.
        let behind = viewer
            .progress
            .is_some_and(|progress| viewer.highest_received.is_none_or(|got| got < progress));
        let silent = viewer
            .last_frame
            .is_none_or(|last| now.duration_since(last) >= STALL);
        let asked_lately = viewer
            .reparent_asked
            .is_some_and(|asked| now.duration_since(asked) < STALL);
        let fed = viewer.video || !viewer.children.is_empty();
        let stalled = match viewer.parent {
            Some(Some(parent)) if behind && silent && fed => Some(parent),
            _ => None,
        };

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
        if let Some(parent) = stalled
            && !asked_lately
        {
            self.ask_reparent(parent, ReparentReason::STALLED);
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

    use super::carries_codec;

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
        // A later build's codec is not the one this stream announced, so a
        // viewer that cannot decode it drops it (a relay forwards it).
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
