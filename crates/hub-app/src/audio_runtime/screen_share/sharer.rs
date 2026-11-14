//! The sharer's side of a hub (`docs/design/screen-share.md`): going live,
//! signing and fanning out each frame of video and sound, admitting and
//! placing viewers, repairing the tree, and adapting to what the sharer's own
//! children keep up with.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Arc,
    time::Duration,
};

use hub_core::{
    bounded::BoundedVec,
    ids::AccountId,
    video_media::{
        ChildAction, EncodingInfo, ReparentReason, StreamCapacity, StreamChild, StreamControl,
        StreamInfo, StreamParent, StreamPeer, StreamProgress, StreamRefusal, StreamReparent,
        StreamReport, StreamSubscribe, TrackKind, VideoDecoders,
    },
};
use hub_crypto::{EntropySource, OsEntropy};
use hub_net::{HubTransportPath, voice_link::VoiceLinkStats};
use tokio::{sync::mpsc, time::Instant};

use super::{
    EncodedVideoFrame, ScreenShareError, ShareEnd, ShareSettings, SharerEvent, SharerNotice,
    audio::{ShareAudio, StreamAudioFrame},
    frame::ShareFrame,
    hub::ShareHub,
    rate::{
        KeyframeLimiter, LinkReading, LinkSample, RateChange, RateControl, relayed_children_for,
    },
    sender::Pushed,
    tree::{Capacity, Placement, RelayTree},
    upload_estimate::UploadBudget,
    viewer::CAMERA_FRAME_MAX_BYTES,
};

/// A queue never holds less than this, whatever the bitrate.
const MIN_QUEUE_BYTES: usize = 256 * 1024;
/// How many viewers wait for a place at most; one more is refused as full
/// at once.
const ADMISSION_QUEUE: usize = 16;
/// How long a viewer waits for a place before it is refused as full: less
/// than the viewer's own wait for an answer to its watch.
const ADMISSION_WAIT: Duration = Duration::from_secs(10);
const CAMERA_VIEWERS: u8 = 4;

/// A viewer in the admission queue: no node had a place for it yet.
struct Queued {
    viewer: StreamPeer,
    decoders: VideoDecoders,
    paused: bool,
    since: Instant,
}

/// This device's live share.
pub(super) struct Sharer {
    pub(super) generation: u64,
    pub(super) settings: ShareSettings,
    events: mpsc::Sender<SharerEvent>,
    next_sequence: u64,
    pub(super) rate: RateControl,
    pub(super) keyframes: KeyframeLimiter,
    pub(super) tree: RelayTree,
    last_keyframe_bytes: usize,
    /// The last sequence a progress control named.
    progress_sent: Option<u64>,
    viewers_shown: Vec<StreamPeer>,
    /// Each viewer's decoders.
    decoders: BTreeMap<StreamPeer, VideoDecoders>,
    /// The viewers whose stage is hidden.
    paused: BTreeSet<StreamPeer>,
    /// The sharer's children that reported skipped frames since the last
    /// check.
    lagging: BTreeSet<StreamPeer>,
    /// Each of the sharer's children's links as last read, which the next
    /// reading is measured against.
    links: BTreeMap<StreamPeer, LinkSample>,
    /// The share's sound, while it carries sound.
    audio: Option<ShareAudio>,
    /// Audio numbering lasts for the generation, even while its encoder is off.
    next_audio_sequence: u64,
    /// The viewers waiting for a place, the oldest first.
    queue: VecDeque<Queued>,
}

impl Sharer {
    fn is_camera(&self) -> bool {
        self.settings.stream.source.is_camera()
    }

    /// M2: the publication's track; today's one-stream share has one.
    pub(super) const fn track(&self) -> TrackKind {
        self.settings.stream.source
    }

    pub(super) fn info(&self) -> StreamInfo {
        let stream = self.settings.stream;
        StreamInfo {
            generation: self.generation,
            sound: stream.audio,
            // M2: the camera lists main and low encodings from its two
            // encoders, and the screen one.
            encodings: BoundedVec::new(vec![EncodingInfo {
                id: 0,
                codec: stream.codec,
                width: stream.width,
                height: stream.height,
                fps: stream.fps,
                bitrate_kbps: u16::try_from(self.rate.bitrate_bps() / 1_000).unwrap_or(u16::MAX),
                temporal_layers: 0,
                ext: Default::default(),
            }])
            .expect("one encoding fits"),
            ext: Default::default(),
        }
    }

    fn emit(&self, event: SharerEvent) {
        if self.events.try_send(event).is_err() {
            tracing::debug!("screen share: a sharer event was dropped");
        }
    }

    /// A link's queue bound: half a second of the bitrate, or two keyframes.
    fn bound(&self) -> usize {
        let half_second = usize::try_from(self.rate.bitrate_bps() / 16).unwrap_or(usize::MAX);
        half_second
            .max(self.last_keyframe_bytes.saturating_mul(2))
            .max(MIN_QUEUE_BYTES)
    }
}

/// What the sharer's upload carries before its own children: the video it
/// relays of another share, and the voice it forwards in a large call,
/// which spends its relay budget first too (P-VOICE-FORWARDERS section
/// 3.12).
#[derive(Clone, Copy)]
struct Reserved {
    upload_bps: u64,
    voice_relay_bps: u64,
}

/// The sharer's own capacity at `bitrate_bps`: what its upload feeds, at
/// least one child.
fn root_capacity(
    bitrate_bps: u32,
    budget: UploadBudget,
    reserved: Reserved,
    camera: bool,
) -> Capacity {
    let bitrate = u64::from(bitrate_bps);
    let available = budget.children(bitrate, reserved.upload_bps, false).max(1);
    let children = if camera {
        available.min(CAMERA_VIEWERS)
    } else {
        available
    };
    Capacity {
        children,
        relayed: relayed_children_for(bitrate, reserved.voice_relay_bps).min(children),
    }
}

/// A random share generation, never zero.
fn fresh_generation() -> u64 {
    let mut bytes = [0_u8; 8];
    if OsEntropy.fill(&mut bytes).is_err() {
        return 1;
    }
    u64::from_le_bytes(bytes).max(1)
}

impl ShareHub {
    /// M2: the one publication today's shim serves; a hub then has a map.
    pub(super) fn share_track(&self) -> TrackKind {
        self.sharer
            .as_ref()
            .map_or(TrackKind::SCREEN, Sharer::track)
    }

    fn root_reserved(&self) -> Reserved {
        Reserved {
            upload_bps: self
                .relay_video_reserved_bps()
                .saturating_add(self.voice_upload_bps()),
            voice_relay_bps: self.voice_relay_bps(),
        }
    }

    pub(super) fn start_share(
        &mut self,
        settings: ShareSettings,
        events: mpsc::Sender<SharerEvent>,
    ) -> Result<u64, ScreenShareError> {
        if self.sharer.is_some() {
            return Err(ScreenShareError::AlreadyLive);
        }
        if !self.may_share {
            return Err(ScreenShareError::NoSpeakStanding);
        }
        let generation = fresh_generation();
        let rate = RateControl::new(settings.quality);
        let bitrate = rate.bitrate_bps();
        let track = super::log::track_label(settings.stream.source.is_camera());
        super::log::local_start(track, track);
        let sharer = Sharer {
            generation,
            settings,
            events,
            next_sequence: 0,
            tree: RelayTree::new(
                root_capacity(
                    bitrate,
                    self.upload.budget(),
                    self.root_reserved(),
                    settings.stream.source.is_camera(),
                ),
                bitrate,
            ),
            rate,
            keyframes: KeyframeLimiter::default(),
            last_keyframe_bytes: 0,
            progress_sent: None,
            viewers_shown: Vec::new(),
            decoders: BTreeMap::new(),
            paused: BTreeSet::new(),
            lagging: BTreeSet::new(),
            links: BTreeMap::new(),
            audio: settings.stream.audio.then(ShareAudio::new).flatten(),
            next_audio_sequence: 0,
            queue: VecDeque::new(),
        };
        sharer.emit(SharerEvent::Targets(sharer.rate.targets()));
        let info = sharer.info();
        let track = sharer.track();
        self.sharer = Some(sharer);
        super::log::publish_start(super::log::track_label(track.is_camera()), generation);
        for link in self.links.values() {
            link.send(StreamControl::Info {
                track,
                info: info.clone(),
            });
        }
        (self.scope.on_live)(Some(track));
        Ok(generation)
    }

    /// The sharer changed its quality or source, or turned its sound on or
    /// off: new targets, and the new stream info to every peer. A viewer
    /// that cannot decode a new codec is refused.
    pub(super) fn update_share(
        &mut self,
        generation: u64,
        settings: ShareSettings,
    ) -> Result<(), ScreenShareError> {
        let sharer = self
            .sharer
            .as_mut()
            .filter(|sharer| sharer.generation == generation)
            .ok_or(ScreenShareError::NotLive)?;
        // Switching capture kinds starts a new generation and a new placement policy.
        if sharer.settings.stream.source != settings.stream.source {
            return Err(ScreenShareError::InvalidSettings);
        }
        let quality_changed = sharer.settings.quality != settings.quality;
        sharer.settings = settings;
        if quality_changed {
            sharer.rate.set_quality(settings.quality);
        }
        if !settings.stream.audio {
            sharer.audio = None;
        } else if sharer.audio.is_none() {
            sharer.audio = ShareAudio::new();
        }
        let codec = settings.stream.codec;
        let track = super::log::track_label(sharer.settings.stream.source.is_camera());
        super::log::publish_replace(track, generation);
        let unsupported: Vec<StreamPeer> = sharer
            .decoders
            .iter()
            .chain(
                sharer
                    .queue
                    .iter()
                    .map(|queued| (&queued.viewer, &queued.decoders)),
            )
            .filter(|(_, decoders)| !decoders.decodes(codec))
            .map(|(viewer, _)| *viewer)
            .collect();
        let info = sharer.info();
        let track = sharer.track();
        if quality_changed {
            self.apply_bitrate();
        }
        for link in self.links.values() {
            link.send(StreamControl::Info {
                track,
                info: info.clone(),
            });
        }
        for viewer in unsupported {
            self.send_to(
                viewer,
                StreamControl::Refused {
                    track,
                    reason: StreamRefusal::UNSUPPORTED_CODEC,
                },
            );
            self.remove_viewer(viewer);
        }
        Ok(())
    }

    /// Ends the share with `end`: every peer hears it ended.
    pub(super) fn stop_share(&mut self, end: ShareEnd) -> Result<(), ScreenShareError> {
        let sharer = self.sharer.take().ok_or(ScreenShareError::NotLive)?;
        let track = sharer.track();
        let label = super::log::track_label(track.is_camera());
        let reason = super::log::share_reason(end);
        super::log::publish_stop(label, sharer.generation, reason);
        super::log::local_stop(label, label, reason);
        for link in self.links.values_mut() {
            link.send(StreamControl::Ended {
                track,
                generation: sharer.generation,
            });
            link.share_sender = None;
        }
        sharer.emit(SharerEvent::Ended(end));
        (self.scope.on_live)(None);
        Ok(())
    }

    /// Signs one encoded frame and hands it to each of the sharer's own
    /// children; a child that cannot take it skips to a keyframe.
    pub(super) fn push_local(&mut self, frame: EncodedVideoFrame) {
        let scope = (self.scope.room_id, self.scope.channel_id);
        let Some(sharer) = self.sharer.as_mut() else {
            return;
        };
        if frame.codec != sharer.settings.stream.codec {
            return;
        }
        let sequence = sharer.next_sequence;
        let track = sharer.track();
        let signed = match ShareFrame::sign(
            &self.scope.device,
            scope,
            track,
            sharer.generation,
            sequence,
            frame,
        ) {
            Ok(signed) => signed,
            Err(error) => {
                super::log::media_error("local", "frame-signature");
                tracing::debug!(?error, "screen share: a frame did not sign");
                return;
            }
        };
        // Every camera watch would drop it on arrival, so it is not sent at all.
        if sharer.is_camera() && signed.len() > CAMERA_FRAME_MAX_BYTES {
            super::log::media_error("local", "camera-frame-cap");
            tracing::debug!("screen share: a camera frame is past the camera cap");
            return;
        }
        sharer.next_sequence = sequence.saturating_add(1);
        let frame = Arc::new(signed);
        if frame.is_keyframe() {
            sharer.keyframes.keyframe_sent();
            sharer.last_keyframe_bytes = frame.len();
        }
        let bound = sharer.bound();
        let generation = sharer.generation;
        let track = sharer.track();
        let children = sharer.tree.root_children();
        let mut lagging = false;
        for child in children {
            let Some(link) = self.link_of(child) else {
                continue;
            };
            if let Some(sender) = &link.share_sender
                && sender.push(&frame, bound) == Pushed::StartedSkipping
            {
                link.send(StreamControl::CatchingUp {
                    track,
                    generation,
                    encoding: 0,
                });
                lagging = true;
            }
        }
        if lagging {
            self.request_keyframe();
        }
    }

    /// Encodes and signs one captured sound frame, while the share carries
    /// sound, and hands it to each of the sharer's own children, paused ones
    /// too: a hidden stage still plays the sound.
    pub(super) fn push_local_audio(&mut self, frame: &StreamAudioFrame) {
        let scope = (self.scope.room_id, self.scope.channel_id);
        let Some(sharer) = self.sharer.as_mut() else {
            return;
        };
        let generation = sharer.generation;
        let Some(encoded) = sharer.audio.as_mut().and_then(|audio| audio.encode(frame)) else {
            return;
        };
        let sequence = sharer.next_audio_sequence;
        sharer.next_audio_sequence = sequence.saturating_add(1);
        let device = &self.scope.device;
        let signed = match ShareFrame::sign(
            device,
            scope,
            TrackKind::SCREEN,
            generation,
            sequence,
            encoded,
        ) {
            Ok(signed) => Arc::new(signed),
            Err(error) => {
                super::log::media_error("local", "sound-signature");
                tracing::debug!(?error, "screen share: a sound frame did not sign");
                return;
            }
        };
        for child in sharer.tree.root_children() {
            if let Some(sender) = self
                .link_of(child)
                .and_then(|link| link.share_sender.as_ref())
            {
                sender.push_audio(&signed);
            }
        }
    }

    /// Asks the encoder for a keyframe, at once or once the one-a-second
    /// limit allows.
    pub(super) fn request_keyframe(&mut self) {
        let Some(sharer) = self.sharer.as_mut() else {
            return;
        };
        if sharer.keyframes.request(Instant::now()) {
            sharer.emit(SharerEvent::KeyframeWanted);
        }
    }

    /// A waiting keyframe request fell due.
    pub(super) fn fire_keyframe(&mut self) {
        let Some(sharer) = self.sharer.as_mut() else {
            return;
        };
        if sharer.keyframes.fire(Instant::now()) {
            sharer.emit(SharerEvent::KeyframeWanted);
        }
    }

    /// `peer`'s path to this device now: relayed or not, and its round-trip
    /// time.
    fn path_of(&self, peer: StreamPeer) -> (bool, Option<Duration>) {
        self.link_of(peer).map_or((false, None), |link| {
            let stats = link.carrier.stats();
            (stats.path == HubTransportPath::Relay, stats.rtt)
        })
    }

    /// The bitrate changed: the tree's places and the encoder's targets
    /// follow.
    fn apply_bitrate(&mut self) {
        let budget = self.upload.budget();
        let reserved = self.root_reserved();
        let Some(sharer) = self.sharer.as_mut() else {
            return;
        };
        let bitrate = sharer.rate.bitrate_bps();
        sharer.tree.set_bitrate(bitrate);
        let capacity = root_capacity(bitrate, budget, reserved, sharer.is_camera());
        sharer.tree.set_root(capacity);
        sharer.emit(SharerEvent::Targets(sharer.rate.targets()));
    }

    /// A watch from `from`. One no node has a place for yet waits in the
    /// admission queue; its watch sent again while it waits is the same
    /// request.
    pub(super) fn sharer_watch(&mut self, from: StreamPeer, watch: StreamSubscribe) {
        let peer = super::log::short_peer(from);
        let Some(sharer) = self.sharer.as_ref() else {
            super::log::refused("unknown", &peer, "not-live");
            self.send_to(
                from,
                StreamControl::Refused {
                    track: TrackKind::SCREEN,
                    reason: StreamRefusal::NOT_LIVE,
                },
            );
            return;
        };
        let track = sharer.track();
        let label = super::log::track_label(track.is_camera());
        super::log::subscribe(label, &peer);
        if self.is_blocked(from) {
            super::log::refused(label, &peer, "unavailable");
            self.send_to(
                from,
                StreamControl::Refused {
                    track,
                    reason: StreamRefusal::UNAVAILABLE,
                },
            );
            return;
        }
        if !watch.decoders.decodes(sharer.settings.stream.codec) {
            if let Some(sharer) = self.sharer.as_mut() {
                sharer.queue.retain(|queued| queued.viewer != from);
            }
            super::log::refused(label, &peer, "unsupported-codec");
            self.send_to(
                from,
                StreamControl::Refused {
                    track,
                    reason: StreamRefusal::UNSUPPORTED_CODEC,
                },
            );
            return;
        }
        let paused = watch.encoding.is_none();
        if sharer.tree.contains(from) {
            self.sharer_pause(from, paused);
            return;
        }
        let Some(sharer) = self.sharer.as_mut() else {
            return;
        };
        if let Some(queued) = sharer.queue.iter_mut().find(|queued| queued.viewer == from) {
            queued.decoders = watch.decoders;
            queued.paused = paused;
            return;
        }
        if sharer.is_camera() && sharer.tree.viewers().len() >= usize::from(CAMERA_VIEWERS) {
            super::log::refused(label, &peer, "full");
            self.send_to(
                from,
                StreamControl::Refused {
                    track,
                    reason: StreamRefusal::FULL,
                },
            );
            return;
        }
        if self.admit(from, watch.decoders, paused) {
            self.viewers_changed();
        } else {
            self.enqueue(from, watch.decoders, paused);
        }
    }

    /// Adds `viewer` to the tree and places it, telling it the stream and
    /// its place; `false`, with the tree as it was, when no node has a
    /// place for it.
    fn admit(&mut self, viewer: StreamPeer, decoders: VideoDecoders, paused: bool) -> bool {
        let (relayed, rtt) = self.path_of(viewer);
        let Some(sharer) = self.sharer.as_mut() else {
            return false;
        };
        let info = sharer.info();
        let track = sharer.track();
        sharer.tree.add(viewer, relayed, rtt);
        sharer.decoders.insert(viewer, decoders);
        if paused {
            sharer.paused.insert(viewer);
            sharer.tree.set_paused(viewer, true);
        }
        if let Some(placement) = self.place_viewer(viewer) {
            self.send_to(viewer, StreamControl::Info { track, info });
            self.assign(viewer, placement);
            return true;
        }
        if let Some(sharer) = self.sharer.as_mut() {
            sharer.tree.remove(viewer);
            sharer.decoders.remove(&viewer);
            sharer.paused.remove(&viewer);
        }
        false
    }

    /// Puts `viewer`, which no node has a place for yet, in the admission
    /// queue; with the queue full it is refused as full at once.
    fn enqueue(&mut self, viewer: StreamPeer, decoders: VideoDecoders, paused: bool) {
        let Some(sharer) = self.sharer.as_mut() else {
            return;
        };
        if sharer.queue.len() < ADMISSION_QUEUE {
            sharer.queue.push_back(Queued {
                viewer,
                decoders,
                paused,
                since: Instant::now(),
            });
            return;
        }
        self.send_to(
            viewer,
            StreamControl::Refused {
                track: self.share_track(),
                reason: StreamRefusal::FULL,
            },
        );
    }

    /// Places the viewers of the admission queue, the oldest first; one
    /// that waited [`ADMISSION_WAIT`] without a place is refused as full.
    fn admit_queued(&mut self) {
        let now = Instant::now();
        let track = self.share_track();
        let Some(sharer) = self.sharer.as_mut() else {
            return;
        };
        let queue = std::mem::take(&mut sharer.queue);
        for queued in queue {
            if now.duration_since(queued.since) >= ADMISSION_WAIT {
                self.send_to(
                    queued.viewer,
                    StreamControl::Refused {
                        track,
                        reason: StreamRefusal::FULL,
                    },
                );
            } else if !self.admit(queued.viewer, queued.decoders, queued.paused)
                && let Some(sharer) = self.sharer.as_mut()
            {
                sharer.queue.push_back(queued);
            }
        }
    }

    /// Places `viewer`, which waits for a place, lowering the bitrate a
    /// step at a time while no node has one; `None` at the lowest bitrate.
    fn place_viewer(&mut self, viewer: StreamPeer) -> Option<Placement> {
        loop {
            let sharer = self.sharer.as_mut()?;
            if let Some(placement) = sharer.tree.place(viewer) {
                return Some(placement);
            }
            if !sharer.rate.step_down_for_room(Instant::now()) {
                return None;
            }
            self.apply_bitrate();
        }
    }

    /// Tells `viewer` and its new parent where it was placed, and asks for
    /// the keyframe it starts at.
    fn assign(&mut self, viewer: StreamPeer, placement: Placement) {
        let Some(sharer) = self.sharer.as_ref() else {
            return;
        };
        let generation = sharer.generation;
        let track = sharer.track();
        let paused = sharer.paused.contains(&viewer);
        match placement.parent {
            None => {
                self.start_sender(viewer, false, paused);
            }
            Some(parent) => {
                if let Some(link) = self.link_of_mut(viewer) {
                    link.share_sender = None;
                }
                self.send_to(
                    parent,
                    StreamControl::Child {
                        track,
                        child: StreamChild {
                            generation,
                            child: viewer,
                            action: ChildAction::ADD,
                        },
                    },
                );
                if paused {
                    self.send_to(
                        parent,
                        StreamControl::Child {
                            track,
                            child: StreamChild {
                                generation,
                                child: viewer,
                                action: ChildAction::PAUSE,
                            },
                        },
                    );
                }
            }
        }
        self.send_to(
            viewer,
            StreamControl::Parent {
                track,
                parent: StreamParent {
                    generation,
                    parent: placement.parent,
                    depth: placement.depth,
                },
            },
        );
        self.request_keyframe();
    }

    /// `viewer`'s stage is hidden (`paused`) or shown again. A node that
    /// feeds children keeps getting frames for them; a hidden one takes no
    /// new children.
    fn sharer_pause(&mut self, viewer: StreamPeer, paused: bool) {
        let Some(sharer) = self.sharer.as_mut() else {
            return;
        };
        let changed = if paused {
            sharer.paused.insert(viewer)
        } else {
            sharer.paused.remove(&viewer)
        };
        if !changed {
            return;
        }
        sharer.tree.set_paused(viewer, paused);
        let feeds = !sharer.tree.children_of(Some(viewer)).is_empty();
        let generation = sharer.generation;
        let track = sharer.track();
        let Some(placement) = sharer.tree.placement(viewer) else {
            return;
        };
        if paused && feeds {
            return;
        }
        match placement.parent {
            None => {
                if let Some(sender) = self
                    .link_of(viewer)
                    .and_then(|link| link.share_sender.as_ref())
                {
                    sender.set_paused(paused);
                }
                self.prime_upload_sender(viewer, false);
            }
            Some(parent) => self.send_to(
                parent,
                StreamControl::Child {
                    track,
                    child: StreamChild {
                        generation,
                        child: viewer,
                        action: if paused {
                            ChildAction::PAUSE
                        } else {
                            ChildAction::RESUME
                        },
                    },
                },
            ),
        }
        if !paused {
            self.request_keyframe();
        }
    }

    /// Takes `viewer` out of the share, or out of the admission queue: its
    /// feed stops, its children, each with its subtree, are placed again,
    /// and the queue gets the place it left.
    pub(super) fn remove_viewer(&mut self, viewer: StreamPeer) {
        let Some(sharer) = self.sharer.as_mut() else {
            return;
        };
        sharer.queue.retain(|queued| queued.viewer != viewer);
        if !sharer.tree.contains(viewer) {
            return;
        }
        let generation = sharer.generation;
        let track = sharer.track();
        let parent = sharer
            .tree
            .placement(viewer)
            .and_then(|placement| placement.parent);
        let orphans = sharer.tree.remove(viewer);
        sharer.decoders.remove(&viewer);
        sharer.paused.remove(&viewer);
        sharer.lagging.remove(&viewer);
        if let Some(link) = self.link_of_mut(viewer) {
            link.share_sender = None;
        }
        if let Some(parent) = parent {
            self.send_to(
                parent,
                StreamControl::Child {
                    track,
                    child: StreamChild {
                        generation,
                        child: viewer,
                        action: ChildAction::REMOVE,
                    },
                },
            );
        }
        self.place_again(orphans);
        self.admit_queued();
        self.viewers_changed();
    }

    /// Places each of `waiting` again, with its subtree; one no node has a
    /// place for waits in the admission queue, and its own children wait in
    /// turn.
    fn place_again(&mut self, mut waiting: Vec<StreamPeer>) {
        while let Some(viewer) = waiting.pop() {
            if let Some(placement) = self.place_viewer(viewer) {
                self.assign(viewer, placement);
                continue;
            }
            let Some(sharer) = self.sharer.as_mut() else {
                return;
            };
            waiting.extend(sharer.tree.remove(viewer));
            let decoders = sharer.decoders.remove(&viewer);
            let paused = sharer.paused.remove(&viewer);
            if let Some(link) = self.link_of_mut(viewer) {
                link.share_sender = None;
            }
            match decoders {
                Some(decoders) => self.enqueue(viewer, decoders, paused),
                None => self.send_to(
                    viewer,
                    StreamControl::Refused {
                        track: self.share_track(),
                        reason: StreamRefusal::FULL,
                    },
                ),
            }
        }
    }

    /// `viewer` stopped watching; its children are placed again first.
    pub(super) fn sharer_stop(&mut self, viewer: StreamPeer) {
        let track = self.sharer.as_ref().map_or("unknown", |sharer| {
            super::log::track_label(sharer.is_camera())
        });
        super::log::unsubscribe(track, &super::log::short_peer(viewer));
        self.remove_viewer(viewer);
    }

    /// `peer`'s link is gone: it leaves the share.
    pub(super) fn sharer_peer_gone(&mut self, peer: StreamPeer) {
        self.remove_viewer(peer);
    }

    /// Accounts this device's account blocked from now on leave the share,
    /// told only that it is unavailable.
    pub(super) fn sharer_blocked(&mut self, newly: &BTreeSet<AccountId>) {
        let track = self.share_track();
        let Some(sharer) = self.sharer.as_ref() else {
            return;
        };
        let blocked: Vec<StreamPeer> = sharer
            .tree
            .viewers()
            .into_iter()
            .chain(sharer.queue.iter().map(|queued| queued.viewer))
            .filter(|viewer| newly.contains(&viewer.account_id))
            .collect();
        for viewer in blocked {
            self.send_to(
                viewer,
                StreamControl::Refused {
                    track,
                    reason: StreamRefusal::UNAVAILABLE,
                },
            );
            self.remove_viewer(viewer);
        }
    }

    pub(super) fn sharer_keyframe_request(&mut self, generation: u64, _encoding: u8) {
        if self
            .sharer
            .as_ref()
            .is_some_and(|sharer| sharer.generation == generation)
        {
            self.request_keyframe();
        }
    }

    pub(super) fn sharer_report(&mut self, from: StreamPeer, report: StreamReport) {
        let Some(sharer) = self.sharer.as_mut() else {
            return;
        };
        if sharer.generation == report.generation && report.skipped_frames > 0 {
            sharer.lagging.insert(from);
        }
    }

    pub(super) fn sharer_capacity(&mut self, from: StreamPeer, capacity: StreamCapacity) {
        let Some(sharer) = self.sharer.as_mut() else {
            return;
        };
        if sharer.is_camera() || sharer.generation != capacity.generation {
            return;
        }
        // A node's own limits are its product, not a malformed control: a
        // value past the tree's fan-out is held to it.
        let children = capacity.children.min(hub_core::limits::STREAM_MAX_CHILDREN);
        let bitrate = sharer.rate.bitrate_bps();
        sharer.tree.set_capacity(
            from,
            Capacity {
                children,
                relayed: capacity.relayed_children.min(children),
            },
            bitrate,
        );
        let allowed = usize::from(sharer.tree.capacity(Some(from)).children);
        let excess: Vec<_> = sharer
            .tree
            .children_of(Some(from))
            .into_iter()
            .skip(allowed)
            .collect();
        let generation = sharer.generation;
        let track = sharer.track();
        for viewer in &excess {
            sharer.tree.detach(*viewer);
        }
        for viewer in &excess {
            self.send_to(
                from,
                StreamControl::Child {
                    track,
                    child: StreamChild {
                        generation,
                        child: *viewer,
                        action: ChildAction::REMOVE,
                    },
                },
            );
        }
        self.place_again(excess);
        self.admit_queued();
        self.viewers_changed();
    }

    /// `from` asks for another parent than the relaying viewer it names,
    /// which never feeds it again. A request the sharer's own repair already
    /// answered -- `from` is under another node by now -- changes nothing.
    pub(super) fn sharer_reparent(&mut self, from: StreamPeer, reparent: StreamReparent) {
        // A reason this build does not know is ignored.
        if !reparent.reason.is_known() {
            return;
        }
        let Some(sharer) = self.sharer.as_mut() else {
            return;
        };
        let current = sharer
            .tree
            .placement(from)
            .is_some_and(|placement| placement.parent == Some(reparent.parent));
        if sharer.generation != reparent.generation || !current {
            return;
        }
        let generation = sharer.generation;
        let track = sharer.track();
        sharer.tree.detach(from);
        sharer.tree.exclude(from, reparent.parent);
        if reparent.reason != ReparentReason::PARENT_GONE {
            self.send_to(
                reparent.parent,
                StreamControl::Child {
                    track,
                    child: StreamChild {
                        generation,
                        child: from,
                        action: ChildAction::REMOVE,
                    },
                },
            );
        }
        self.place_again(vec![from]);
        self.viewers_changed();
    }

    /// A relaying viewer refuses, or dropped, `child.child`: it is placed
    /// elsewhere.
    pub(super) fn sharer_child_refused(&mut self, from: StreamPeer, child: StreamChild) {
        if child.action != ChildAction::REMOVE {
            return;
        }
        let Some(sharer) = self.sharer.as_mut() else {
            return;
        };
        let viewer = child.child;
        let under_from = sharer
            .tree
            .placement(viewer)
            .is_some_and(|placement| placement.parent == Some(from));
        if !under_from {
            return;
        }
        sharer.tree.detach(viewer);
        sharer.tree.exclude(viewer, from);
        self.place_again(vec![viewer]);
        self.viewers_changed();
    }

    /// Tells the sharer who watches, when that changed.
    fn viewers_changed(&mut self) {
        let Some(sharer) = self.sharer.as_mut() else {
            return;
        };
        let viewers = sharer.tree.viewers();
        if viewers != sharer.viewers_shown {
            sharer.viewers_shown = viewers.clone();
            sharer.emit(SharerEvent::Viewers(viewers));
        }
    }

    pub(super) fn reconsider_upload_room(&mut self) {
        let budget = self.upload.budget();
        let reserved = self.root_reserved();
        let Some(sharer) = self.sharer.as_mut() else {
            return;
        };
        let capacity = root_capacity(
            sharer.rate.bitrate_bps(),
            budget,
            reserved,
            sharer.is_camera(),
        );
        sharer.tree.set_root(capacity);
        let excess: Vec<_> = sharer
            .tree
            .root_children()
            .into_iter()
            .skip(usize::from(capacity.children))
            .collect();
        // place() admits only detached nodes. Keep each subtree and its existing
        // exclusions/authority while removing the old root ownership once.
        for viewer in &excess {
            sharer.tree.detach(*viewer);
        }
        // Existing repair keeps authority/generation/lineage and fallback rules.
        self.place_again(excess);
    }

    /// The sharer's one-second check (see `rate`'s module doc): paths and
    /// the relay budget, what the sharer's children kept up with, and the
    /// stream's progress to every viewer.
    pub(super) fn sharer_tick(&mut self) {
        let now = Instant::now();
        let budget = self.upload.budget();
        let reserved = self.root_reserved();
        let Some(sharer) = self.sharer.as_ref() else {
            return;
        };
        let viewers = sharer.tree.viewers();
        let paths: Vec<(StreamPeer, (bool, Option<Duration>))> = viewers
            .iter()
            .map(|viewer| (*viewer, self.path_of(*viewer)))
            .collect();
        let Some(sharer) = self.sharer.as_mut() else {
            return;
        };
        for (viewer, (relayed, rtt)) in paths {
            sharer.tree.set_path(viewer, relayed, rtt);
        }

        // The relay budget: children the sharer feeds over a relay past it
        // are placed elsewhere, at a lower bitrate if need be.
        let over = sharer.tree.over_relay_budget(None);
        let track = sharer.track();
        let bitrate_before = sharer.rate.bitrate_bps();
        for viewer in over {
            let Some(sharer) = self.sharer.as_mut() else {
                return;
            };
            sharer.tree.detach(viewer);
            match self.place_viewer(viewer) {
                Some(placement) => self.assign(viewer, placement),
                None => {
                    if self.sharer.as_ref().is_some_and(Sharer::is_camera) {
                        self.send_to(
                            viewer,
                            StreamControl::Refused {
                                track,
                                reason: StreamRefusal::FULL,
                            },
                        );
                        self.remove_viewer(viewer);
                    } else if let Some(sharer) = self.sharer.as_mut() {
                        sharer.tree.place_under_sharer(viewer);
                    }
                }
            }
        }
        let Some(sharer) = self.sharer.as_mut() else {
            return;
        };
        if sharer.rate.bitrate_bps() < bitrate_before {
            sharer.emit(SharerEvent::Notice(SharerNotice::RelayBudget));
        }

        // The viewers waiting for a place.
        self.admit_queued();
        let Some(sharer) = self.sharer.as_mut() else {
            return;
        };

        // What the sharer's own children kept up with: their queues, the
        // frames they reported skipped, and their links' losses and round
        // trips.
        let children = sharer.tree.root_children();
        let lagging = std::mem::take(&mut sharer.lagging);
        let readings: Vec<(StreamPeer, bool, Option<LinkReading>)> = children
            .iter()
            .map(|child| {
                let link = self.link_of(*child);
                let queue = link
                    .and_then(|link| link.share_sender.as_ref())
                    .is_some_and(|sender| sender.take_congested());
                let reading = link.map(|link| link_reading(link.carrier.stats()));
                (*child, queue || lagging.contains(child), reading)
            })
            .collect();
        let Some(sharer) = self.sharer.as_mut() else {
            return;
        };
        sharer.links.retain(|peer, _| children.contains(peer));
        let mut congested = 0;
        for (child, behind, reading) in &readings {
            let lossy = reading.is_some_and(|reading| {
                let sample = sharer.links.entry(*child).or_default();
                let (lossy, next) = sample.read(reading);
                *sample = next;
                lossy
            });
            if *behind || lossy {
                congested += 1;
            }
        }
        let majority = !children.is_empty() && congested * 2 >= children.len();
        // No climb while viewers wait: it would only take their places; nor
        // past what a child's congestion window carries.
        let may_climb = sharer.queue.is_empty()
            && sharer.rate.bitrate_after_climb().is_none_or(|next| {
                readings
                    .iter()
                    .all(|(_, _, reading)| reading.is_none_or(|reading| reading.carries(next)))
                    && sharer.tree.fits_at(
                        next,
                        root_capacity(next, budget, reserved, sharer.is_camera()),
                    )
            });
        match sharer.rate.tick(majority, may_climb, now) {
            Some(RateChange::Down) => {
                sharer.emit(SharerEvent::Notice(SharerNotice::SlowUpload));
                self.apply_bitrate();
            }
            Some(RateChange::Up) => self.apply_bitrate(),
            None => {}
        }

        // The stream's progress, so a viewer tells a stalled parent from a
        // still screen.
        let Some(sharer) = self.sharer.as_mut() else {
            return;
        };
        let newest = sharer.next_sequence.checked_sub(1);
        if newest.is_some() && newest != sharer.progress_sent {
            sharer.progress_sent = newest;
            let progress = StreamControl::Progress {
                track: sharer.track(),
                progress: StreamProgress {
                    generation: sharer.generation,
                    encoding: 0,
                    sequence: newest.unwrap_or(0),
                },
            };
            for viewer in sharer.tree.viewers() {
                self.send_to(viewer, progress.clone());
            }
        }
        self.viewers_changed();
    }
}

/// What the rate control reads of a link's statistics.
fn link_reading(stats: VoiceLinkStats) -> LinkReading {
    LinkReading {
        relayed: stats.path == HubTransportPath::Relay,
        rtt: stats.rtt,
        congestion_window_bytes: stats.congestion_window_bytes,
        lost_packets: stats.lost_packets,
        sent_bytes: stats.sent_bytes,
    }
}

#[cfg(test)]
mod camera_budget_tests {
    use super::super::{
        rate::DEFAULT_UPLOAD_ESTIMATE_BPS,
        upload_estimate::{UploadEstimate, UploadWindow},
    };
    use super::*;

    #[test]
    fn default_camera_target_admits_three_and_loss_keeps_one() {
        let now = Instant::now();
        let mut estimate = UploadEstimate::new(DEFAULT_UPLOAD_ESTIMATE_BPS, now);
        let reserved = Reserved {
            upload_bps: 0,
            voice_relay_bps: 0,
        };
        let capacity = |budget| root_capacity(900_000, budget, reserved, true).children;
        assert_eq!(capacity(estimate.budget()), 3);
        estimate.record(
            UploadWindow {
                transport_losses: 1,
                ..UploadWindow::default()
            },
            now + Duration::from_secs(1),
        );
        assert_eq!(estimate.admission_bps(), 2_000_000);
        assert_eq!(capacity(estimate.budget()), 1);
        estimate.record(
            UploadWindow {
                transport_losses: 1,
                ..UploadWindow::default()
            },
            now + Duration::from_secs(2),
        );
        assert_eq!(capacity(estimate.budget()), 1);
    }
}
