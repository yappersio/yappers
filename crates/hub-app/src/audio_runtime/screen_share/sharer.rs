//! The publisher's side of a hub (`docs/design/screen-share.md`): going live,
//! signing and fanning out each publication's frames, admitting and placing
//! viewers, repairing each publication's tree, and adapting to what the
//! publisher's own children keep up with.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Arc,
    time::Duration,
};

use hub_core::{
    bounded::BoundedVec,
    ids::AccountId,
    limits::STREAM_MAX_CHILDREN,
    video_media::{
        ChildAction, EncodingInfo, ReparentReason, StreamCapacity, StreamChild, StreamControl,
        StreamInfo, StreamParent, StreamPeer, StreamProgress, StreamRefusal, StreamReparent,
        StreamReport, StreamServing, StreamSubscribe, TrackKind, VideoDecoders,
    },
    voice_state::PublishedTracks,
};
use hub_crypto::{EntropySource, OsEntropy};
use hub_net::{HubTransportPath, voice_link::VoiceLinkStats};
use tokio::{sync::mpsc, time::Instant};

use super::{
    EncodedVideoFrame, ScreenShareError, ShareEnd, ShareSettings, SharerEvent, SharerNotice,
    audio::{ShareAudio, StreamAudioFrame},
    draw::DrawBoard,
    frame::ShareFrame,
    hub::ShareHub,
    rate::{
        CAMERA_LOW_BITRATE_BPS, KeyframeLimiter, LinkReading, LinkSample, RateChange, RateControl,
        ShareResolution, camera_low_encoding,
    },
    report::{ChildLink, KeyframeCause, SharerCounters, SharerShape},
    sender::{LaneKey, LanePressure, Pushed},
    tree::{Capacity, Placement, RelayTree},
    upload_estimate::{UploadBudget, admission_for},
};

/// A queue never holds less than this, whatever the bitrate.
const MIN_QUEUE_BYTES: usize = 256 * 1024;
/// How many viewers wait for a place at most; one more is refused as full
/// at once.
const ADMISSION_QUEUE: usize = 16;
/// How long a viewer waits for a place before it is refused as full: less
/// than the viewer's own wait for an answer to its watch.
pub(super) const ADMISSION_WAIT: Duration = Duration::from_secs(10);
/// How long a viewer that lost its place in a repair waits for another while
/// the tree still has room it may not take (a block or a refusal stands in
/// the way). With no room at all it is refused after [`ADMISSION_WAIT`].
const DISPLACED_WAIT: Duration = Duration::from_secs(30);
/// The most temporal layers a viewer may ask for. The design's encoders make
/// two; a later viewer naming more is held to the publisher's product limit.
pub(super) const MAX_TEMPORAL: u8 = 2;
/// A camera's main tile above this pixel height wants the large shape; at or
/// below it, 640 x 360 (design 4.6).
const CAMERA_TALL_TILE_HEIGHT: u16 = 400;
/// The least time between two audience-driven camera main size changes.
const CAMERA_MAIN_SIZE_INTERVAL: Duration = Duration::from_secs(10);

/// What a viewer asks of an encoding beyond which one it gets: its decoders,
/// temporal limit and tile height.
#[derive(Clone, Copy)]
struct WatchLimits {
    decoders: VideoDecoders,
    max_temporal: u8,
    max_height: u16,
}

/// A viewer in the admission queue: no node had a place for it yet.
pub(super) struct Queued {
    pub(super) viewer: StreamPeer,
    limits: WatchLimits,
    encoding: u8,
    paused: bool,
    since: Instant,
    /// It watched, placed, until a repair found it no place.
    displaced: bool,
}

/// Why a queued viewer that has waited `waited` is refused now, or `None`
/// while it waits on: a new viewer waits [`ADMISSION_WAIT`]; one a repair
/// displaced waits as long while the tree has `room`, its subtrees still
/// settling, up to [`DISPLACED_WAIT`].
fn queue_refusal(displaced: bool, waited: Duration, room: bool) -> Option<&'static str> {
    if waited < ADMISSION_WAIT {
        None
    } else if !displaced {
        Some("full")
    } else if !room {
        Some("full-no-room")
    } else if waited >= DISPLACED_WAIT {
        Some("full-no-fitting-place")
    } else {
        None
    }
}

/// One publication this device sends: a camera or a screen, with one or two
/// encodings.
pub(super) struct Sharer {
    pub(super) generation: u64,
    pub(super) settings: ShareSettings,
    events: mpsc::Sender<SharerEvent>,
    /// The next sequence of each encoding.
    next_sequence: BTreeMap<u8, u64>,
    /// The newest sequence of each encoding.
    last_sequence: BTreeMap<u8, u64>,
    pub(super) rate: RateControl,
    /// At most one forced keyframe per encoding, and that one serves
    /// everyone waiting on it.
    keyframes: BTreeMap<u8, KeyframeLimiter>,
    pub(super) tree: RelayTree,
    last_keyframe_bytes: BTreeMap<u8, usize>,
    /// The last sequence a progress control named, per encoding.
    progress_sent: BTreeMap<u8, u64>,
    viewers_shown: Vec<StreamPeer>,
    /// Each viewer's decoders.
    decoders: BTreeMap<StreamPeer, VideoDecoders>,
    /// The encoding each viewer gets now.
    encoding: BTreeMap<StreamPeer, u8>,
    /// The encoding each viewer asks for, kept apart from what it gets: a
    /// lowered viewer that asks main again can be raised when a place frees.
    wish: BTreeMap<StreamPeer, u8>,
    /// The most temporal layers each viewer decodes.
    max_temporal: BTreeMap<StreamPeer, u8>,
    /// The pixel height each viewer's tile asks for, a hint for a camera's
    /// main size.
    max_height: BTreeMap<StreamPeer, u16>,
    /// When the camera's main size last followed its audience.
    last_main_size_change: Option<Instant>,
    /// The viewers whose stage is hidden.
    paused: BTreeSet<StreamPeer>,
    /// The publisher's children that reported skipped frames since the last
    /// check.
    lagging: BTreeSet<StreamPeer>,
    /// Each of the publisher's children's links as last read, which the next
    /// reading is measured against.
    links: BTreeMap<StreamPeer, LinkSample>,
    /// The screen's sound, while it carries sound.
    audio: Option<ShareAudio>,
    /// Audio numbering lasts for the generation, even while its encoder is off.
    next_audio_sequence: u64,
    /// The viewers waiting for a place, the oldest first.
    pub(super) queue: VecDeque<Queued>,
    /// Who asks to draw on this screen and who draws now.
    pub(super) draw: DrawBoard,
    /// Who asks to control this screen and who controls it now.
    pub(super) control: super::control::ControlBoard,
    /// Whether a viewer's path was relayed at the last check: the bitrate
    /// steps down for room once when a path turns relayed, not every second
    /// it stays so.
    relayed: bool,
    /// What the publication counted since its last `video: sharer report`.
    counters: SharerCounters,
}

impl Sharer {
    pub(super) const fn track(&self) -> TrackKind {
        self.settings.stream.source
    }

    fn is_camera(&self) -> bool {
        self.track().is_camera()
    }

    /// The encodings this publication offers: a camera's main and, when its
    /// encoder makes one, low; a screen's one.
    fn encoding_ids(&self) -> Vec<u8> {
        if self.is_camera() && self.settings.stream.low {
            vec![0, 1]
        } else {
            vec![0]
        }
    }

    /// The bitrate of encoding `id` now.
    fn encoding_bitrate_bps(&self, id: u8) -> u32 {
        if self.is_camera() && self.settings.stream.low && id == 1 {
            CAMERA_LOW_BITRATE_BPS
        } else {
            self.rate.bitrate_bps()
        }
    }

    fn encoding_info(&self, id: u8) -> Option<EncodingInfo> {
        if !self.encoding_exists(id) {
            return None;
        }
        let stream = self.settings.stream;
        let (width, height, fps, bitrate) = if self.is_camera() && id == 1 {
            let low = camera_low_encoding(stream.width, stream.height);
            (low.width, low.height, low.fps, CAMERA_LOW_BITRATE_BPS)
        } else {
            (
                stream.width,
                stream.height,
                stream.fps,
                self.rate.bitrate_bps(),
            )
        };
        Some(EncodingInfo {
            id,
            codec: stream.codec,
            width,
            height,
            fps,
            bitrate_kbps: u16::try_from(bitrate / 1_000).unwrap_or(u16::MAX),
            // MD-15: L1T2 stays off until the encoder report shows it does
            // not select a software encoder.
            temporal_layers: 0,
            ext: Default::default(),
        })
    }

    pub(super) fn info(&self) -> StreamInfo {
        let encodings = self
            .encoding_ids()
            .into_iter()
            .filter_map(|id| self.encoding_info(id))
            .collect::<Vec<_>>();
        StreamInfo {
            generation: self.generation,
            sound: self.settings.stream.audio && !self.is_camera(),
            encodings: BoundedVec::new(encodings)
                .expect("a publication names one to three encodings"),
            ext: Default::default(),
        }
    }

    fn encoding_exists(&self, id: u8) -> bool {
        id == 0 || (self.is_camera() && self.settings.stream.low && id == 1)
    }

    /// The bitrate of this publication's tree: a camera's low encoding, or
    /// its main encoding when its encoder makes no low one; a screen's one.
    fn tree_bitrate_bps(&self) -> u32 {
        if self.is_camera() && self.settings.stream.low {
            CAMERA_LOW_BITRATE_BPS
        } else {
            self.rate.bitrate_bps()
        }
    }

    pub(super) fn emit(&self, event: SharerEvent) {
        if self.events.try_send(event).is_err() {
            tracing::debug!("screen share: a sharer event was dropped");
        }
    }

    /// Whether `viewer` watches this publication, placed or waiting for a
    /// place.
    pub(super) fn watched_by(&self, viewer: StreamPeer) -> bool {
        self.tree.contains(viewer) || self.queue.iter().any(|queued| queued.viewer == viewer)
    }

    /// A lane's queue bound: half a second of the encoding's bitrate, or two
    /// keyframes.
    fn bound(&self, encoding: u8) -> usize {
        let half_second =
            usize::try_from(self.encoding_bitrate_bps(encoding) / 16).unwrap_or(usize::MAX);
        half_second
            .max(
                self.last_keyframe_bytes
                    .get(&encoding)
                    .copied()
                    .unwrap_or(0)
                    .saturating_mul(2),
            )
            .max(MIN_QUEUE_BYTES)
    }

    /// Asks the encoder for a keyframe of `encoding`, at once or once that
    /// encoding's limit allows; `cause` is counted for the report.
    fn ask_keyframe(&mut self, encoding: u8, cause: KeyframeCause) {
        self.counters.keyframe_asked(cause);
        let audience = self.tree.viewers().len();
        let limiter = self.keyframes.entry(encoding).or_default();
        limiter.set_interval(if audience <= 4 {
            Duration::from_secs(1)
        } else {
            Duration::from_secs(2)
        });
        if limiter.request(Instant::now()) {
            self.emit(SharerEvent::KeyframeWanted { encoding });
        }
    }

    pub(super) fn keyframes_due(&self) -> Option<Instant> {
        self.keyframes
            .values()
            .filter_map(KeyframeLimiter::due)
            .min()
    }

    fn targets(&self) -> super::EncoderTargets {
        self.rate.targets()
    }

    /// The main encoding's target, for a camera's direct viewers.
    fn main_bitrate_bps(&self) -> u32 {
        self.encoding_bitrate_bps(0)
    }

    /// How many viewers this publication serves its main encoding.
    fn main_viewers(&self) -> usize {
        self.main_viewers_excluding(None)
    }

    /// How many viewers other than `except` this publication serves its main
    /// encoding: the asking viewer does not compete with itself.
    fn main_viewers_excluding(&self, except: Option<StreamPeer>) -> usize {
        if !self.is_camera() {
            return 0;
        }
        self.encoding
            .iter()
            .filter(|(viewer, encoding)| {
                **encoding == 0 && self.tree.contains(**viewer) && Some(**viewer) != except
            })
            .count()
    }

    /// The camera main size its audience asks for: 720p when any main viewer
    /// has a tile above [`CAMERA_TALL_TILE_HEIGHT`], else 640 x 360. With no
    /// main viewer the current size stays.
    fn audience_main_resolution(&self) -> ShareResolution {
        let mut watching = false;
        for (viewer, encoding) in &self.encoding {
            if *encoding != 0 || !self.tree.contains(*viewer) {
                continue;
            }
            watching = true;
            if self.max_height.get(viewer).copied().unwrap_or(0) > CAMERA_TALL_TILE_HEIGHT {
                return self.settings.quality.resolution;
            }
        }
        if watching {
            ShareResolution::P360
        } else {
            self.rate.resolution()
        }
    }
}

/// The publisher's capacity for `sharer`'s tree: a camera's main viewers
/// pay for their lanes before its low tree gets the rest (MD-02).
fn publication_capacity(sharer: &Sharer, budget: UploadBudget, reserved: Reserved) -> Capacity {
    // A camera without a low encoding has no relay tree: its root places
    // are just the main lanes its upload carries.
    if sharer.is_camera() && !sharer.settings.stream.low {
        return root_capacity(sharer.main_bitrate_bps(), budget, reserved);
    }
    if sharer.is_camera() {
        return camera_capacity(
            sharer.main_bitrate_bps(),
            sharer.main_viewers(),
            budget,
            reserved,
        );
    }
    root_capacity(sharer.rate.bitrate_bps(), budget, reserved)
}

/// The publisher's places for a camera with a low encoding: one for each of
/// its `main_viewers`, whose lanes are paid first, and the low places the
/// rest of the upload carries -- at least one. The main viewers are the
/// sharer's own children too, so they hold places of their own and are never
/// counted against the low ones a second time. The low encoding is the cheap
/// option: a viewer the upload cannot take at main is served low by the
/// publisher, never refused while a low place is free.
fn camera_capacity(
    main_bitrate_bps: u32,
    main_viewers: usize,
    budget: UploadBudget,
    reserved: Reserved,
) -> Capacity {
    let main = u64::try_from(main_viewers).unwrap_or(u64::MAX);
    let reserved = Reserved {
        upload_bps: reserved
            .upload_bps
            .saturating_add(u64::from(main_bitrate_bps).saturating_mul(main)),
        voice_relay_bps: reserved.voice_relay_bps,
    };
    let low = root_capacity(CAMERA_LOW_BITRATE_BPS, budget, reserved).children;
    let children = u8::try_from(main)
        .unwrap_or(STREAM_MAX_CHILDREN)
        .saturating_add(low)
        .min(STREAM_MAX_CHILDREN);
    Capacity {
        children,
        relayed: children,
    }
}

/// What the publisher's upload carries before its own children: the video it
/// relays of other publications, and the voice it forwards in a large call,
/// which spends its relay budget first too (P-VOICE-FORWARDERS section
/// 3.12).
#[derive(Clone, Copy)]
struct Reserved {
    upload_bps: u64,
    voice_relay_bps: u64,
}

/// The publisher's own capacity at `bitrate_bps`: what its upload feeds, at
/// least one child.
fn root_capacity(bitrate_bps: u32, budget: UploadBudget, reserved: Reserved) -> Capacity {
    let bitrate = u64::from(bitrate_bps);
    let children = budget.children(bitrate, reserved.upload_bps, false).max(1);
    // MD-06: one upload budget across own tracks and relay lanes; no
    // separate 6 Mbit/s relay cap.
    Capacity {
        children,
        relayed: children,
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
    /// The tracks this device publishes now, for presence.
    fn published_tracks(&self) -> PublishedTracks {
        let mut tracks = PublishedTracks::NONE;
        for (track, sharer) in &self.published {
            tracks = tracks
                | if track.is_camera() {
                    PublishedTracks::CAMERA
                } else {
                    PublishedTracks::SCREEN
                        | if sharer.settings.stream.audio {
                            PublishedTracks::SCREEN_SOUND
                        } else {
                            PublishedTracks::NONE
                        }
                };
        }
        tracks
    }

    fn root_reserved(&self) -> Reserved {
        Reserved {
            upload_bps: self
                .relay_video_reserved_bps()
                .saturating_add(self.voice_upload_bps()),
            voice_relay_bps: self.voice_relay_bps(),
        }
    }

    /// Runs `action` on the publication of `track`, out of the map.
    pub(super) fn with_publication<T>(
        &mut self,
        track: TrackKind,
        action: impl FnOnce(&mut Self, &mut Sharer) -> T,
    ) -> Option<T> {
        let mut sharer = self.published.remove(&track)?;
        let result = action(self, &mut sharer);
        self.published.insert(track, sharer);
        Some(result)
    }

    pub(super) fn start_share(
        &mut self,
        settings: ShareSettings,
        events: mpsc::Sender<SharerEvent>,
    ) -> Result<u64, ScreenShareError> {
        let track = settings.stream.source;
        if self.published.contains_key(&track) {
            return Err(ScreenShareError::AlreadyLive);
        }
        if !self.may_share {
            return Err(ScreenShareError::NoSpeakStanding);
        }
        let generation = fresh_generation();
        let rate = RateControl::new(settings.quality);
        let bitrate = rate.bitrate_bps();
        let label = super::log::track_label(track.is_camera());
        super::log::local_start(label, label);
        let is_camera = track.is_camera();
        let has_low = is_camera && settings.stream.low;
        if has_low {
            // MD-10: the low encoding is a software encoder by choice; the
            // main camera and the screen keep the hardware sessions.
            tracing::info!(
                encoding = 1,
                hardware = false,
                "media: camera low encoding is software"
            );
        }
        let tree_bitrate = if has_low {
            CAMERA_LOW_BITRATE_BPS
        } else {
            bitrate
        };
        let sharer = Sharer {
            generation,
            settings,
            events,
            next_sequence: BTreeMap::new(),
            last_sequence: BTreeMap::new(),
            tree: RelayTree::new(
                root_capacity(tree_bitrate, self.upload.budget(), self.root_reserved()),
                tree_bitrate,
            ),
            rate,
            keyframes: BTreeMap::new(),
            last_keyframe_bytes: BTreeMap::new(),
            progress_sent: BTreeMap::new(),
            viewers_shown: Vec::new(),
            decoders: BTreeMap::new(),
            encoding: BTreeMap::new(),
            wish: BTreeMap::new(),
            max_temporal: BTreeMap::new(),
            max_height: BTreeMap::new(),
            last_main_size_change: None,
            paused: BTreeSet::new(),
            lagging: BTreeSet::new(),
            links: BTreeMap::new(),
            audio: (settings.stream.audio && !is_camera)
                .then(ShareAudio::new)
                .flatten(),
            next_audio_sequence: 0,
            queue: VecDeque::new(),
            draw: DrawBoard::default(),
            control: super::control::ControlBoard::default(),
            relayed: false,
            counters: SharerCounters::new(Instant::now()),
        };
        sharer.emit(SharerEvent::Targets(sharer.targets()));
        let info = sharer.info();
        self.published.insert(track, sharer);
        super::log::publish_start(label, generation);
        for link in self.links.values() {
            link.send(StreamControl::Info {
                track,
                info: info.clone(),
            });
        }
        (self.scope.on_live)(self.published_tracks());
        Ok(generation)
    }

    /// The publisher changed its quality or stream, or turned its sound on or
    /// off: new targets, and the new stream info to every peer. A viewer
    /// that cannot decode an encoding is refused.
    pub(super) fn update_share(
        &mut self,
        track: TrackKind,
        generation: u64,
        settings: ShareSettings,
    ) -> Result<(), ScreenShareError> {
        if settings.stream.source != track {
            return Err(ScreenShareError::InvalidSettings);
        }
        if self
            .published
            .get(&track)
            .is_none_or(|sharer| sharer.generation != generation)
        {
            return Err(ScreenShareError::NotLive);
        }
        // `low` is a property of the publication: a camera names it at the
        // start, and withdrawing it within a generation would leave every
        // low viewer and its lanes where they were.
        if self
            .published
            .get(&track)
            .is_some_and(|sharer| sharer.settings.stream.low != settings.stream.low)
        {
            return Err(ScreenShareError::InvalidSettings);
        }
        let Some((quality_changed, unsupported, info)) =
            self.with_publication(track, |_, sharer| {
                let quality_changed = sharer.settings.quality != settings.quality;
                let sound_changed = sharer.settings.stream.audio != settings.stream.audio;
                sharer.settings = settings;
                if quality_changed {
                    sharer.rate.set_quality(settings.quality);
                }
                if sound_changed {
                    if !settings.stream.audio {
                        sharer.audio = None;
                    } else if sharer.audio.is_none() && !track.is_camera() {
                        sharer.audio = ShareAudio::new();
                    }
                }
                let unsupported: Vec<StreamPeer> = sharer
                    .decoders
                    .iter()
                    .filter(|(viewer, decoders)| {
                        let id = sharer.encoding.get(*viewer).copied().unwrap_or(0);
                        sharer
                            .encoding_info(id)
                            .is_some_and(|encoding| !decoders.decodes(encoding.codec))
                    })
                    .map(|(viewer, _)| *viewer)
                    .collect();
                (quality_changed, unsupported, sharer.info())
            })
        else {
            return Err(ScreenShareError::NotLive);
        };
        super::log::publish_replace(super::log::track_label(track.is_camera()), generation);
        if quality_changed {
            self.apply_bitrate(track);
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
            self.remove_viewer(track, viewer);
        }
        Ok(())
    }

    /// Ends the publication of `track` with `end`: every peer hears it ended.
    pub(super) fn stop_share(
        &mut self,
        track: TrackKind,
        end: ShareEnd,
    ) -> Result<(), ScreenShareError> {
        let generation = self
            .published
            .get(&track)
            .map(|sharer| sharer.generation)
            .ok_or(ScreenShareError::NotLive)?;
        if track.is_screen() {
            self.end_control_with_share(track, generation);
        }
        let sharer = self
            .published
            .remove(&track)
            .ok_or(ScreenShareError::NotLive)?;
        self.sync_control_session();
        let label = super::log::track_label(track.is_camera());
        let reason = super::log::share_reason(end);
        let children = self.child_links(&sharer);
        let mut sharer = sharer;
        sharer.report(true, children);
        super::log::publish_stop(label, sharer.generation, reason);
        super::log::local_stop(label, label, reason);
        for viewer in sharer.tree.viewers() {
            let lane = LaneKey::own(track, sharer.encoding.get(&viewer).copied().unwrap_or(0));
            self.stop_lane(viewer, lane);
        }
        for link in self.links.values_mut() {
            link.send(StreamControl::Ended {
                track,
                generation: sharer.generation,
            });
        }
        sharer.emit(SharerEvent::Ended(end));
        (self.scope.on_live)(self.published_tracks());
        Ok(())
    }

    pub(super) fn stop_all_shares(&mut self, end: ShareEnd) -> Result<(), ScreenShareError> {
        let tracks: Vec<_> = self.published.keys().copied().collect();
        if tracks.is_empty() {
            return Err(ScreenShareError::NotLive);
        }
        for track in tracks {
            let _ = self.stop_share(track, end);
        }
        Ok(())
    }

    /// Signs one encoded frame and hands it to each of the publisher's own
    /// children that gets this encoding and temporal layer; a child that
    /// cannot take it skips to a keyframe.
    pub(super) fn push_local(&mut self, frame: EncodedVideoFrame) {
        let track = frame.track;
        let _ = self.with_publication(track, |hub, sharer| {
            hub.push_publication_frame(sharer, frame);
        });
    }

    fn push_publication_frame(&mut self, sharer: &mut Sharer, frame: EncodedVideoFrame) {
        if frame.track != sharer.track() || !sharer.encoding_exists(frame.encoding) {
            return;
        }
        let Some(encoding_info) = sharer.encoding_info(frame.encoding) else {
            return;
        };
        if frame.codec != encoding_info.codec {
            return;
        }
        let sequence = sharer
            .next_sequence
            .get(&frame.encoding)
            .copied()
            .unwrap_or(0);
        let depends_on = if frame.keyframe {
            sequence
        } else {
            sharer
                .last_sequence
                .get(&frame.encoding)
                .copied()
                .unwrap_or(0)
        };
        let signed = match ShareFrame::sign(
            &self.scope.device,
            (self.scope.room_id, self.scope.channel_id),
            sharer.track(),
            sharer.generation,
            frame.encoding,
            frame.temporal,
            sequence,
            depends_on,
            frame,
        ) {
            Ok(signed) => signed,
            Err(error) => {
                super::log::media_error("local", "frame-signature");
                tracing::debug!(?error, "screen share: a frame did not sign");
                return;
            }
        };
        sharer
            .next_sequence
            .insert(signed.origin.encoding, sequence.saturating_add(1));
        sharer
            .last_sequence
            .insert(signed.origin.encoding, sequence);
        let frame = Arc::new(signed);
        sharer.counters.sent(frame.len(), frame.is_keyframe());
        if frame.is_keyframe() {
            sharer
                .keyframes
                .entry(frame.origin.encoding)
                .or_default()
                .keyframe_sent();
            sharer
                .last_keyframe_bytes
                .insert(frame.origin.encoding, frame.len());
        }
        let bound = sharer.bound(frame.origin.encoding);
        let generation = sharer.generation;
        let track = sharer.track();
        let encoding = frame.origin.encoding;
        let children = sharer.tree.root_children();
        let mut lagging = false;
        for child in children {
            let allowed = sharer.encoding.get(&child).copied() == Some(encoding)
                && sharer.max_temporal.get(&child).copied().unwrap_or(0) >= frame.origin.temporal;
            if !allowed {
                continue;
            }
            let Some(link) = self.link_of(child) else {
                continue;
            };
            if let Some(mux) = &link.mux
                && mux.push(LaneKey::own(track, encoding), &frame, bound) == Pushed::StartedSkipping
            {
                link.send(StreamControl::CatchingUp {
                    track,
                    generation,
                    encoding,
                });
                sharer.counters.lane_skipped();
                lagging = true;
            }
        }
        if lagging {
            // Asked on the publication in hand: `with_publication` has it out
            // of the map here, where `request_keyframe` would not find it. A
            // skipped lane sends nothing until this keyframe comes.
            sharer.ask_keyframe(encoding, KeyframeCause::Lane);
        }
    }

    /// Encodes and signs one captured sound frame, while the screen carries
    /// sound, and hands it to each of the screen's own children, paused ones
    /// too: a hidden stage still plays the sound.
    pub(super) fn push_local_audio(&mut self, frame: &StreamAudioFrame) {
        let _ = self.with_publication(TrackKind::SCREEN, |hub, sharer| {
            let generation = sharer.generation;
            let Some(encoded) = sharer.audio.as_mut().and_then(|audio| audio.encode(frame)) else {
                return;
            };
            let sequence = sharer.next_audio_sequence;
            sharer.next_audio_sequence = sequence.saturating_add(1);
            let signed = match ShareFrame::sign(
                &hub.scope.device,
                (hub.scope.room_id, hub.scope.channel_id),
                TrackKind::SCREEN,
                generation,
                0,
                0,
                sequence,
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
                if let Some(mux) = hub.link_of(child).and_then(|link| link.mux.as_ref()) {
                    mux.push_audio(LaneKey::own(TrackKind::SCREEN, 0), &signed);
                }
            }
        });
    }

    /// Asks the encoder for a keyframe of `track`'s `encoding`, at once or
    /// once that encoding's limit allows; `cause` is counted for the report.
    pub(super) fn request_keyframe(
        &mut self,
        track: TrackKind,
        encoding: u8,
        cause: KeyframeCause,
    ) {
        let _ = self.with_publication(track, |_, sharer| {
            sharer.ask_keyframe(encoding, cause);
        });
    }

    /// A waiting keyframe request of any encoding fell due.
    pub(super) fn fire_keyframes(&mut self) {
        let tracks: Vec<_> = self.published.keys().copied().collect();
        for track in tracks {
            let _ = self.with_publication(track, |_, sharer| {
                let now = Instant::now();
                let mut wanted = Vec::new();
                for (encoding, limiter) in &mut sharer.keyframes {
                    if limiter.fire(now) {
                        wanted.push(*encoding);
                    }
                }
                for encoding in wanted {
                    sharer.emit(SharerEvent::KeyframeWanted { encoding });
                }
            });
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

    fn apply_bitrate(&mut self, track: TrackKind) {
        let budget = self.upload.budget();
        let reserved = self.root_reserved();
        let _ = self.with_publication(track, |_, sharer| {
            sharer.tree.set_bitrate(sharer.tree_bitrate_bps());
            let capacity = publication_capacity(sharer, budget, reserved);
            sharer.tree.set_root(capacity);
            sharer.emit(SharerEvent::Targets(sharer.targets()));
        });
    }

    /// A camera's main size follows its audience (design 4.6): 720p for a tall
    /// tile, 640 x 360 for small ones, at most one change every
    /// [`CAMERA_MAIN_SIZE_INTERVAL`]. A screen's size comes from the modal.
    fn reconcile_camera_main_size(&mut self, track: TrackKind) {
        if !track.is_camera() {
            return;
        }
        let now = Instant::now();
        let changed = self
            .with_publication(track, |_, sharer| {
                let wanted = sharer.audience_main_resolution();
                if sharer.rate.resolution() == wanted {
                    return false;
                }
                if sharer
                    .last_main_size_change
                    .is_some_and(|last| now.duration_since(last) < CAMERA_MAIN_SIZE_INTERVAL)
                {
                    return false;
                }
                sharer.rate.set_resolution(wanted);
                sharer.last_main_size_change = Some(now);
                true
            })
            .unwrap_or(false);
        if changed {
            self.apply_bitrate(track);
        }
    }

    /// How many `main` camera viewers the upload carries now. None at all
    /// when it carries no main lane: a camera with a low encoding then serves
    /// low, which [`camera_capacity`] always has a place for.
    fn camera_main_capacity(&self, track: TrackKind) -> usize {
        let Some(sharer) = self.published.get(&track) else {
            return 0;
        };
        let reserved = self.root_reserved();
        usize::from(self.upload.budget().children(
            u64::from(sharer.main_bitrate_bps()),
            reserved.upload_bps,
            false,
        ))
    }

    /// A watch of `track` from `from`. One no node has a place for yet waits
    /// in the admission queue; its watch sent again while it waits is the
    /// same request.
    pub(super) fn sharer_watch(
        &mut self,
        from: StreamPeer,
        track: TrackKind,
        watch: StreamSubscribe,
    ) {
        let peer = super::log::short_peer(from);
        let Some(sharer) = self.published.get(&track) else {
            super::log::refused("unknown", &peer, "not-live");
            self.send_to(
                from,
                StreamControl::Refused {
                    track,
                    reason: StreamRefusal::NOT_LIVE,
                },
            );
            return;
        };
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
        // The wish outlives what the publisher serves: a paused or lowered
        // viewer that asks again keeps the encoding it wants.
        let requested = watch
            .encoding
            .or_else(|| sharer.wish.get(&from).copied())
            .unwrap_or(0);
        let switch = self.camera_main_capacity(track);
        let mut selected = requested;
        // MD-02: a camera lowers one viewer to `low` when the upload cannot
        // carry another `main`; the screen lowers per encoding. The asking
        // viewer is not counted among the main viewers it would compete
        // with.
        if selected == 0
            && track.is_camera()
            && sharer.settings.stream.low
            && sharer.main_viewers_excluding(Some(from)) >= switch
        {
            selected = 1;
        }
        let Some(encoding) = sharer.encoding_info(selected) else {
            super::log::refused(label, &peer, "unsupported-codec");
            self.send_to(
                from,
                StreamControl::Refused {
                    track,
                    reason: StreamRefusal::UNSUPPORTED_CODEC,
                },
            );
            return;
        };
        if !watch.decoders.decodes(encoding.codec) {
            let _ = self.with_publication(track, |_, sharer| {
                sharer.queue.retain(|queued| queued.viewer != from);
            });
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
        let limits = WatchLimits {
            decoders: watch.decoders,
            max_temporal: watch.max_temporal.min(MAX_TEMPORAL),
            max_height: watch.max_height,
        };
        let _ = self.with_publication(track, |_, sharer| {
            sharer.wish.insert(from, requested);
            sharer.max_height.insert(from, limits.max_height);
        });
        // A viewer waiting in the queue is in the tree too, without a place:
        // its watch sent again updates the queue, not a placement.
        let already = self
            .published
            .get(&track)
            .is_some_and(|sharer| sharer.tree.placement(from).is_some());
        if already {
            self.update_subscription(track, from, selected, limits.max_temporal, paused);
            self.reconcile_camera_main_size(track);
            return;
        }
        let Some((queue_len, queued)) = self.published.get(&track).map(|sharer| {
            (
                sharer.queue.len(),
                sharer.queue.iter().any(|queued| queued.viewer == from),
            )
        }) else {
            return;
        };
        if queued {
            let _ = self.with_publication(track, |_, sharer| {
                if let Some(queued) = sharer.queue.iter_mut().find(|queued| queued.viewer == from) {
                    queued.limits = limits;
                    queued.encoding = selected;
                    queued.paused = paused;
                }
            });
            return;
        }
        let admitted = self.admit(track, from, selected, limits, paused);
        if admitted {
            self.reconcile_camera_main_size(track);
        } else if queue_len >= ADMISSION_QUEUE {
            self.refuse_queued(track, from, "full-queue");
        } else {
            let _ = self.with_publication(track, |_, sharer| {
                sharer.queue.push_back(Queued {
                    viewer: from,
                    limits,
                    encoding: selected,
                    paused,
                    since: Instant::now(),
                    displaced: false,
                });
            });
        }
    }

    /// Adds `viewer` to the publication and places it, telling it the stream
    /// and its place; `false`, with the tree as it was, when no node has a
    /// place for it.
    fn admit(
        &mut self,
        track: TrackKind,
        viewer: StreamPeer,
        encoding: u8,
        limits: WatchLimits,
        paused: bool,
    ) -> bool {
        let (relayed, rtt) = self.path_of(viewer);
        let info = self.published.get(&track).map(Sharer::info);
        let Some(info) = info else {
            return false;
        };
        let budget = self.upload.budget();
        let reserved = self.root_reserved();
        let bitrate_before = self
            .published
            .get(&track)
            .map(|sharer| sharer.rate.bitrate_bps());
        let placed = self.with_publication(track, |_, sharer| {
            sharer.tree.add(viewer, relayed, rtt);
            sharer.decoders.insert(viewer, limits.decoders);
            sharer.encoding.insert(viewer, encoding);
            sharer.max_temporal.insert(viewer, limits.max_temporal);
            sharer.max_height.insert(viewer, limits.max_height);
            if paused {
                sharer.paused.insert(viewer);
                sharer.tree.set_paused(viewer, true);
            }
            // A camera's places follow its main viewers: the one admitted
            // now counts before it is placed.
            let capacity = publication_capacity(sharer, budget, reserved);
            sharer.tree.set_root(capacity);
            loop {
                if let Some(placement) = sharer.tree.place(viewer) {
                    return Some(placement);
                }
                if !sharer.rate.step_down_for_room(Instant::now()) {
                    return None;
                }
                sharer.tree.set_bitrate(sharer.tree_bitrate_bps());
                sharer
                    .tree
                    .set_root(publication_capacity(sharer, budget, reserved));
            }
        });
        let Some(placement) = placed.flatten() else {
            let _ = self.with_publication(track, |_, sharer| {
                sharer.tree.orphan(viewer);
                sharer.decoders.remove(&viewer);
                sharer.encoding.remove(&viewer);
                sharer.wish.remove(&viewer);
                sharer.max_temporal.remove(&viewer);
                sharer.max_height.remove(&viewer);
                sharer.paused.remove(&viewer);
            });
            return false;
        };
        if bitrate_before
            != self
                .published
                .get(&track)
                .map(|sharer| sharer.rate.bitrate_bps())
        {
            self.apply_bitrate(track);
        }
        self.send_to(viewer, StreamControl::Info { track, info });
        let generation = self
            .published
            .get(&track)
            .map(|sharer| sharer.generation)
            .unwrap_or(0);
        self.send_to(
            viewer,
            StreamControl::Serving {
                track,
                serving: StreamServing {
                    generation,
                    encoding: (!paused).then_some(encoding),
                    reason: StreamServing::UPLOAD,
                    ext: Default::default(),
                },
            },
        );
        self.assign(track, viewer, placement);
        if track.is_screen() {
            self.announce_control(viewer, track);
        }
        true
    }

    /// Places the viewers of a publication's admission queue, the oldest
    /// first; one still without a place is refused as full once
    /// [`queue_refusal`] says so, and leaves the tree.
    fn admit_queued(&mut self, track: TrackKind) {
        let now = Instant::now();
        let queued: Vec<Queued> = self
            .with_publication(track, |_, sharer| std::mem::take(&mut sharer.queue))
            .unwrap_or_default()
            .into_iter()
            .collect();
        for queued in queued {
            if self.admit(
                track,
                queued.viewer,
                queued.encoding,
                queued.limits,
                queued.paused,
            ) {
                continue;
            }
            let (relayed, _) = self.path_of(queued.viewer);
            let room = self
                .published
                .get(&track)
                .is_some_and(|sharer| sharer.tree.has_room(relayed));
            match queue_refusal(queued.displaced, now.duration_since(queued.since), room) {
                Some(reason) => self.refuse_queued(track, queued.viewer, reason),
                None => {
                    let _ = self.with_publication(track, |_, sharer| {
                        sharer.queue.push_back(queued);
                    });
                }
            }
        }
        self.reconcile_camera_main_size(track);
    }

    /// Refuses `viewer`, waiting in the queue, as full, saying why in the
    /// log; it leaves the tree, so a watch it sends again is a new one.
    fn refuse_queued(&mut self, track: TrackKind, viewer: StreamPeer, reason: &str) {
        #[cfg(feature = "swarm-hooks")]
        if track.is_screen()
            && let Some(sharer) = self.published.get(&track)
        {
            let (relayed, _) = self.path_of(viewer);
            crate::swarm_hooks::note_screen_refusal(
                viewer.device_id,
                sharer.tree.has_room(relayed),
            );
        }
        super::log::refused(
            super::log::track_label(track.is_camera()),
            &super::log::short_peer(viewer),
            reason,
        );
        self.send_to(
            viewer,
            StreamControl::Refused {
                track,
                reason: StreamRefusal::FULL,
            },
        );
        let _ = self.with_publication(track, |_, sharer| {
            sharer.tree.remove(viewer);
            sharer.decoders.remove(&viewer);
            sharer.encoding.remove(&viewer);
            sharer.wish.remove(&viewer);
            sharer.max_temporal.remove(&viewer);
            sharer.max_height.remove(&viewer);
            sharer.paused.remove(&viewer);
        });
    }

    /// Tells `viewer` and its new parent where it was placed, and asks for
    /// the keyframe it starts at.
    pub(super) fn assign(&mut self, track: TrackKind, viewer: StreamPeer, placement: Placement) {
        let Some((generation, encoding, paused, has_low)) =
            self.published.get(&track).map(|sharer| {
                (
                    sharer.generation,
                    sharer.encoding.get(&viewer).copied().unwrap_or(0),
                    sharer.paused.contains(&viewer),
                    sharer.settings.stream.low,
                )
            })
        else {
            return;
        };
        // A camera's tree carries its `low` encoding only: a viewer moved
        // under a relay is lowered to it (MD-06).
        let encoding = if track.is_camera() && has_low && placement.parent.is_some() {
            1
        } else {
            encoding
        };
        let _ = self.with_publication(track, |_, sharer| {
            sharer.encoding.insert(viewer, encoding);
        });
        match placement.parent {
            None => {
                self.start_lane(viewer, LaneKey::own(track, encoding), paused);
                self.metadata_dirty = true;
            }
            Some(parent) => {
                self.stop_own_lanes(track, viewer);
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
        // A viewer served through a relay learns why it is lowered.
        if placement.parent.is_some() {
            self.send_to(
                viewer,
                StreamControl::Serving {
                    track,
                    serving: StreamServing {
                        generation,
                        encoding: Some(encoding),
                        reason: StreamServing::RELAY_BUDGET,
                        ext: Default::default(),
                    },
                },
            );
            let _ = self.with_publication(track, |_, sharer| {
                sharer.rate.step_down_for_room(Instant::now());
            });
            self.apply_bitrate(track);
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
        // A joining viewer of a large audience waits for the next regular
        // keyframe instead of forcing one (MD-11).
        let audience = self
            .published
            .get(&track)
            .map(|sharer| sharer.tree.viewers().len())
            .unwrap_or(0);
        if audience <= 4 {
            self.request_keyframe(track, encoding, KeyframeCause::Join);
        }
    }

    /// A viewer changed its encoding or temporal layers, or hid or showed its
    /// stage. A switch starts at a keyframe of the new encoding.
    fn update_subscription(
        &mut self,
        track: TrackKind,
        viewer: StreamPeer,
        encoding: u8,
        max_temporal: u8,
        paused: bool,
    ) {
        let Some((old, generation, placement, feeds, has_low)) =
            self.published.get(&track).map(|sharer| {
                (
                    sharer.encoding.get(&viewer).copied().unwrap_or(0),
                    sharer.generation,
                    sharer.tree.placement(viewer),
                    !sharer.tree.children_of(Some(viewer)).is_empty(),
                    sharer.settings.stream.low,
                )
            })
        else {
            return;
        };
        // A camera viewer under a relay is fed the low encoding only, so an
        // ask for main stays at low and gets no Serving{0}.
        let encoding = if track.is_camera()
            && has_low
            && placement.is_some_and(|placement| placement.parent.is_some())
        {
            1
        } else {
            encoding
        };
        let changed = old != encoding;
        let _ = self.with_publication(track, |_, sharer| {
            sharer.encoding.insert(viewer, encoding);
            sharer.max_temporal.insert(viewer, max_temporal);
            if paused {
                sharer.paused.insert(viewer);
            } else {
                sharer.paused.remove(&viewer);
            }
            sharer.tree.set_paused(viewer, paused);
        });
        if changed {
            let Some(placement) = placement else {
                return;
            };
            if placement.parent.is_none() {
                self.start_lane(viewer, LaneKey::own(track, encoding), paused);
            }
            // The old encoding stops here; the new lane starts at a keyframe,
            // which the request below brings.
            self.stop_lane(viewer, LaneKey::own(track, old));
            self.send_to(
                viewer,
                StreamControl::Serving {
                    track,
                    serving: StreamServing {
                        generation,
                        encoding: Some(encoding),
                        reason: StreamServing::UPLOAD,
                        ext: Default::default(),
                    },
                },
            );
            self.request_keyframe(track, encoding, KeyframeCause::Switch);
        }
        if paused && feeds {
            return;
        }
        if let Some(placement) = placement {
            if placement.parent.is_none() {
                self.start_lane(viewer, LaneKey::own(track, encoding), paused);
            } else {
                self.send_to(
                    placement.parent.unwrap_or(viewer),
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
                );
            }
        }
        if !paused {
            self.request_keyframe(track, encoding, KeyframeCause::Switch);
        }
    }

    /// Takes `viewer` out of the publication, or out of its admission queue:
    /// its feed stops, its children, each with its subtree, are placed
    /// again, and the queue gets the place it left.
    pub(super) fn remove_viewer(&mut self, track: TrackKind, viewer: StreamPeer) {
        let Some((generation, was_controller, placed)) =
            self.with_publication(track, |hub, sharer| {
                if sharer.draw.remove(viewer) {
                    sharer.emit(SharerEvent::Drawers(sharer.draw.drawers()));
                }
                let was_controller = sharer.control.remove(viewer, Instant::now());
                if was_controller {
                    hub.scope.control.control_ended();
                    sharer.emit(SharerEvent::ControlEnded(super::ControlEnd::ControllerLeft));
                }
                sharer.emit(SharerEvent::Controls {
                    controls: sharer.control.controls(),
                    availability: hub.control_availability(),
                });
                sharer.queue.retain(|queued| queued.viewer != viewer);
                if !sharer.tree.contains(viewer) {
                    sharer.wish.remove(&viewer);
                    sharer.max_height.remove(&viewer);
                    // A queued viewer may hold control too: everyone still
                    // hears that it ended.
                    return (sharer.generation, was_controller, None);
                }
                let parent = sharer
                    .tree
                    .placement(viewer)
                    .and_then(|placement| placement.parent);
                let orphans = sharer.tree.remove(viewer);
                sharer.decoders.remove(&viewer);
                sharer.encoding.remove(&viewer);
                sharer.wish.remove(&viewer);
                sharer.max_temporal.remove(&viewer);
                sharer.max_height.remove(&viewer);
                sharer.paused.remove(&viewer);
                sharer.lagging.remove(&viewer);
                (sharer.generation, was_controller, Some((parent, orphans)))
            })
        else {
            return;
        };
        self.sync_control_session();
        if was_controller {
            self.broadcast_control(track, generation);
        }
        let Some((parent, orphans)) = placed else {
            return;
        };
        self.stop_own_lanes(track, viewer);
        self.metadata_dirty |= parent.is_none();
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
        self.place_again(track, orphans);
        self.admit_queued(track);
        self.reconcile_camera_main_size(track);
    }

    /// Places each of `heads` again, each with its subtree, all at once
    /// ([`RelayTree::place_all`]), stepping the bitrate down for room while
    /// any is left; a viewer still without a place waits in the admission
    /// queue as displaced.
    fn place_again(&mut self, track: TrackKind, heads: Vec<StreamPeer>) {
        if heads.is_empty() {
            return;
        }
        let label = super::log::track_label(track.is_camera());
        let lost = self
            .published
            .get(&track)
            .map(|sharer| {
                heads
                    .iter()
                    .map(|head| sharer.tree.subtree_len(*head))
                    .sum::<usize>()
            })
            .unwrap_or(0);
        tracing::info!(
            track = label,
            subtrees = heads.len(),
            viewers = lost,
            "video: subtree lost its parent"
        );
        let mut waiting = heads;
        let mut placed = 0_usize;
        let mut released = Vec::new();
        loop {
            let Some(replaced) =
                self.with_publication(track, |_, sharer| sharer.tree.place_all(waiting))
            else {
                return;
            };
            released.extend(replaced.released);
            placed += replaced.placed.len();
            for (viewer, placement) in replaced.placed {
                self.assign(track, viewer, placement);
            }
            waiting = replaced.unplaced;
            if waiting.is_empty() {
                break;
            }
            let lowered = self
                .with_publication(track, |_, sharer| {
                    sharer.rate.step_down_for_room(Instant::now())
                })
                .unwrap_or(false);
            if !lowered {
                break;
            }
            self.apply_bitrate(track);
        }
        // A rebuilt subtree's head no longer feeds a child placed elsewhere.
        let generation = self
            .published
            .get(&track)
            .map(|sharer| sharer.generation)
            .unwrap_or(0);
        for (parent, child) in released {
            let still = self.published.get(&track).is_some_and(|sharer| {
                sharer
                    .tree
                    .placement(child)
                    .is_some_and(|placement| placement.parent == Some(parent))
            });
            if !still {
                self.send_to(
                    parent,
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
        let queued = waiting.len();
        for viewer in waiting {
            // Detached and waiting: whatever this device fed it stops.
            self.stop_own_lanes(track, viewer);
            let limits = self
                .with_publication(track, |_, sharer| {
                    let decoders = sharer.decoders.remove(&viewer);
                    let encoding = sharer.encoding.remove(&viewer);
                    let max_temporal = sharer.max_temporal.remove(&viewer);
                    let max_height = sharer.max_height.remove(&viewer);
                    let paused = sharer.paused.remove(&viewer);
                    let limits = decoders.map(|decoders| WatchLimits {
                        decoders,
                        max_temporal: max_temporal.unwrap_or(0),
                        max_height: max_height.unwrap_or(0),
                    });
                    (limits, encoding, paused)
                })
                .and_then(|(limits, encoding, paused)| {
                    limits.map(|limits| (limits, encoding, paused))
                });
            match limits {
                Some((limits, encoding, paused)) => {
                    let _ = self.with_publication(track, |_, sharer| {
                        sharer.queue.push_back(Queued {
                            viewer,
                            limits,
                            encoding: encoding.unwrap_or(0),
                            paused,
                            since: Instant::now(),
                            displaced: true,
                        });
                    });
                }
                None => self.refuse_queued(track, viewer, "full-unknown-decoders"),
            }
        }
        tracing::info!(track = label, placed, queued, "video: subtree placed again");
    }

    /// Stops every encoding's own lane of `track` to `viewer`: the lane it
    /// was started on, whichever encoding the maps name now.
    fn stop_own_lanes(&mut self, track: TrackKind, viewer: StreamPeer) {
        let encodings = self
            .published
            .get(&track)
            .map(Sharer::encoding_ids)
            .unwrap_or_default();
        for encoding in encodings {
            self.stop_lane(viewer, LaneKey::own(track, encoding));
        }
    }

    /// `viewer` stopped watching `track`; its children are placed again
    /// first.
    pub(super) fn sharer_stop(&mut self, viewer: StreamPeer, track: TrackKind) {
        let label = self.published.get(&track).map_or("unknown", |sharer| {
            super::log::track_label(sharer.is_camera())
        });
        super::log::unsubscribe(label, &super::log::short_peer(viewer));
        self.remove_viewer(track, viewer);
    }

    /// `peer`'s link is gone: it leaves every publication.
    pub(super) fn publication_peer_gone(&mut self, track: TrackKind, peer: StreamPeer) {
        self.remove_viewer(track, peer);
    }

    /// Accounts this device's account blocked from now on leave every
    /// publication, told only that it is unavailable.
    pub(super) fn publication_blocked(&mut self, track: TrackKind, newly: &BTreeSet<AccountId>) {
        let Some(blocked) = self.published.get(&track).map(|sharer| {
            sharer
                .tree
                .viewers()
                .into_iter()
                .chain(sharer.queue.iter().map(|queued| queued.viewer))
                .filter(|viewer| newly.contains(&viewer.account_id))
                .collect::<Vec<_>>()
        }) else {
            return;
        };
        for viewer in blocked {
            self.send_to(
                viewer,
                StreamControl::Refused {
                    track,
                    reason: StreamRefusal::UNAVAILABLE,
                },
            );
            self.remove_viewer(track, viewer);
        }
    }

    /// `from` asks a keyframe of `track`: only a viewer in its tree, one the
    /// local account has not blocked, is heard.
    pub(super) fn publication_keyframe_request(
        &mut self,
        from: StreamPeer,
        track: TrackKind,
        generation: u64,
        encoding: u8,
    ) {
        let matches = !self.is_blocked(from)
            && self.published.get(&track).is_some_and(|sharer| {
                sharer.tree.contains(from)
                    && sharer.generation == generation
                    && sharer.encoding_exists(encoding)
            });
        if matches {
            self.request_keyframe(track, encoding, KeyframeCause::Viewer);
        }
    }

    pub(super) fn publication_report(
        &mut self,
        from: StreamPeer,
        track: TrackKind,
        report: StreamReport,
    ) {
        let _ = self.with_publication(track, |_, sharer| {
            if sharer.generation == report.generation
                && sharer.encoding.get(&from).copied() == Some(report.encoding)
                && report.skipped_frames > 0
            {
                sharer.lagging.insert(from);
            }
        });
    }

    pub(super) fn publication_capacity(
        &mut self,
        from: StreamPeer,
        track: TrackKind,
        capacity: StreamCapacity,
    ) {
        let Some((generation, bitrate)) = self
            .published
            .get(&track)
            .map(|sharer| (sharer.generation, sharer.encoding_bitrate_bps(1)))
        else {
            return;
        };
        if generation != capacity.generation {
            return;
        }
        // A camera's main encoding never relays: only a viewer served the
        // low encoding offers places in its tree.
        let relays = !track.is_camera()
            || self
                .published
                .get(&track)
                .and_then(|sharer| sharer.encoding.get(&from))
                .copied()
                == Some(1);
        let children = if relays {
            capacity.children.min(hub_core::limits::STREAM_MAX_CHILDREN)
        } else {
            0
        };
        let excess = self
            .with_publication(track, |_, sharer| {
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
                for viewer in &excess {
                    sharer.tree.detach(*viewer);
                }
                excess
            })
            .unwrap_or_default();
        let Some(generation) = self.published.get(&track).map(|sharer| sharer.generation) else {
            return;
        };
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
        self.place_again(track, excess);
        self.admit_queued(track);
    }

    /// `from` asks for another parent than the relaying viewer it names,
    /// which never feeds it again. A request the publisher's own repair
    /// already answered -- `from` is under another node by now -- changes
    /// nothing.
    pub(super) fn publication_reparent(
        &mut self,
        from: StreamPeer,
        track: TrackKind,
        reparent: StreamReparent,
    ) {
        // A reason this build does not know is ignored.
        if !reparent.reason.is_known() {
            return;
        }
        let Some((generation, current)) = self.published.get(&track).map(|sharer| {
            (
                sharer.generation,
                sharer
                    .tree
                    .placement(from)
                    .is_some_and(|placement| placement.parent == Some(reparent.parent)),
            )
        }) else {
            return;
        };
        if generation != reparent.generation || !current {
            return;
        }
        let _ = self.with_publication(track, |_, sharer| {
            sharer.tree.detach(from);
            sharer.tree.exclude(from, reparent.parent);
        });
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
        self.place_again(track, vec![from]);
    }

    /// A relaying viewer refuses, or dropped, `child.child`: it is placed
    /// elsewhere.
    pub(super) fn publication_child_refused(
        &mut self,
        from: StreamPeer,
        track: TrackKind,
        child: StreamChild,
    ) {
        if child.action != ChildAction::REMOVE {
            return;
        }
        let viewer = child.child;
        let under_from = self.published.get(&track).is_some_and(|sharer| {
            sharer
                .tree
                .placement(viewer)
                .is_some_and(|placement| placement.parent == Some(from))
        });
        if !under_from {
            return;
        }
        let _ = self.with_publication(track, |_, sharer| {
            sharer.tree.detach(viewer);
            sharer.tree.exclude(viewer, from);
        });
        self.place_again(track, vec![viewer]);
    }

    /// Tells the publisher who watches, when that changed since the last
    /// check: once a second at most, however many viewers came and went, so a
    /// herd of watches costs one list a second, not one per watch.
    fn publish_viewers(&mut self, track: TrackKind) {
        let _ = self.with_publication(track, |_, sharer| {
            let viewers = sharer.tree.viewers();
            if viewers != sharer.viewers_shown {
                sharer.viewers_shown = viewers.clone();
                sharer.emit(SharerEvent::Viewers(viewers));
            }
        });
    }

    pub(super) fn reconsider_upload_room(&mut self) {
        let budget = self.upload.budget();
        let reserved = self.root_reserved();
        let tracks: Vec<_> = self.published.keys().copied().collect();
        for track in tracks {
            let capacity = self
                .published
                .get(&track)
                .map(|sharer| publication_capacity(sharer, budget, reserved))
                .unwrap_or_default();
            let excess = self
                .with_publication(track, |_, sharer| {
                    sharer.tree.set_root(capacity);
                    let excess: Vec<_> = sharer
                        .tree
                        .root_children()
                        .into_iter()
                        .skip(usize::from(capacity.children))
                        .collect();
                    for viewer in &excess {
                        sharer.tree.detach(*viewer);
                    }
                    excess
                })
                .unwrap_or_default();
            if excess.is_empty() {
                self.promote(track);
            } else {
                self.place_again(track, excess);
            }
        }
    }

    /// The admission one more own child of a screen needs while its own
    /// places are all taken and viewers it could feed hang deeper or wait
    /// for a place (`UploadWindow::room_bps`); 0 when no screen wants room.
    /// A camera without a low encoding has no relay tree, and one with a low
    /// encoding serves the main lanes its upload carries first: neither asks.
    pub(super) fn root_room_bps(&self) -> u64 {
        let reserved = self.root_reserved().upload_bps;
        self.published
            .values()
            .filter(|sharer| !sharer.is_camera())
            .filter_map(|sharer| {
                let fed = sharer.tree.root_children().len();
                let places = usize::from(sharer.tree.capacity(None).children);
                let deeper = !sharer.queue.is_empty()
                    || sharer
                        .tree
                        .placed()
                        .iter()
                        .any(|(_, placement)| placement.depth >= 2);
                (fed >= places && deeper).then(|| {
                    admission_for(
                        u64::try_from(fed + 1).unwrap_or(u64::MAX),
                        u64::from(sharer.tree_bitrate_bps()),
                        reserved,
                    )
                })
            })
            .max()
            .unwrap_or(0)
    }

    /// Lifts one viewer of a screen a hop, with its subtree, to a place of
    /// the sharer's own that is free (`RelayTree::promotion`): a grown upload
    /// estimate shortens the chains a smaller one built. One a second at
    /// most, from the upload check, so the tree never churns; its old parent
    /// stops feeding it.
    fn promote(&mut self, track: TrackKind) {
        if !track.is_screen() {
            return;
        }
        let Some((viewer, parent, placement)) = self
            .with_publication(track, |_, sharer| {
                let viewer = sharer.tree.promotion()?;
                let parent = sharer.tree.detach(viewer).flatten();
                let placement = sharer.tree.place(viewer);
                Some((viewer, parent, placement, sharer.generation))
            })
            .flatten()
            .map(|(viewer, parent, placement, generation)| {
                (viewer, parent.map(|parent| (parent, generation)), placement)
            })
        else {
            return;
        };
        if let Some((parent, generation)) = parent {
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
        match placement {
            Some(placement) => self.assign(track, viewer, placement),
            None => self.place_again(track, vec![viewer]),
        }
    }

    /// Every publication's one-second check (see `rate`'s module doc).
    pub(super) fn publications_tick(&mut self) {
        let tracks: Vec<_> = self.published.keys().copied().collect();
        for track in tracks {
            self.publication_tick(track);
        }
    }

    fn publication_tick(&mut self, track: TrackKind) {
        self.expire_draw_requests(track);
        let now = Instant::now();
        let budget = self.upload.budget();
        let reserved = self.root_reserved();
        let Some(viewers) = self
            .published
            .get(&track)
            .map(|sharer| sharer.tree.viewers())
        else {
            return;
        };
        let paths: Vec<(StreamPeer, (bool, Option<Duration>))> = viewers
            .iter()
            .map(|viewer| (*viewer, self.path_of(*viewer)))
            .collect();
        let relayed_now = paths.iter().any(|(_, (relayed, _))| *relayed);
        let turned_relayed = self
            .with_publication(track, |_, sharer| {
                for (viewer, (relayed, rtt)) in paths {
                    sharer.tree.set_path(viewer, relayed, rtt);
                }
                !std::mem::replace(&mut sharer.relayed, relayed_now) && relayed_now
            })
            .unwrap_or(false);
        if turned_relayed {
            let lowered = self
                .with_publication(track, |_, sharer| {
                    sharer.rate.step_down_for_room(Instant::now())
                })
                .unwrap_or(false);
            if lowered {
                self.apply_bitrate(track);
                if let Some(sharer) = self.published.get(&track) {
                    sharer.emit(SharerEvent::Notice(SharerNotice::RelayBudget));
                }
            }
        }
        let over = self
            .published
            .get(&track)
            .map(|sharer| sharer.tree.over_relay_budget(None))
            .unwrap_or_default();
        let bitrate_before = self
            .published
            .get(&track)
            .map(|sharer| sharer.rate.bitrate_bps())
            .unwrap_or(0);
        for viewer in over {
            let placement = self
                .with_publication(track, |_, sharer| {
                    sharer.tree.detach(viewer);
                    sharer.tree.place(viewer)
                })
                .flatten();
            if let Some(placement) = placement {
                self.assign(track, viewer, placement);
                continue;
            }
            let lowered = self
                .with_publication(track, |_, sharer| {
                    sharer.rate.step_down_for_room(Instant::now())
                })
                .unwrap_or(false);
            if lowered {
                self.apply_bitrate(track);
            }
            let _ = self.with_publication(track, |_, sharer| {
                sharer.tree.place_under_sharer(viewer);
            });
        }
        if self
            .published
            .get(&track)
            .is_some_and(|sharer| sharer.rate.bitrate_bps() < bitrate_before)
            && let Some(sharer) = self.published.get(&track)
        {
            sharer.emit(SharerEvent::Notice(SharerNotice::RelayBudget));
        }
        self.admit_queued(track);
        self.reconcile_camera_main_size(track);

        let Some(children) = self
            .published
            .get(&track)
            .map(|sharer| sharer.tree.root_children())
        else {
            return;
        };
        let lagging = self
            .with_publication(track, |_, sharer| std::mem::take(&mut sharer.lagging))
            .unwrap_or_default();
        let readings: Vec<(StreamPeer, LanePressure, Option<LinkReading>)> = children
            .iter()
            .map(|child| {
                let link = self.link_of(*child);
                let lane = link
                    .and_then(|link| link.mux.as_ref())
                    .map_or(LanePressure::Clear, |mux| mux.take_pressure(track));
                let reading = link.map(|link| link_reading(link.carrier.stats()));
                (*child, lane, reading)
            })
            .collect();
        let mut pressure = VideoPressure::default();
        for (child, lane, reading) in &readings {
            let lossy = reading.is_some_and(|reading| {
                let sample = self
                    .published
                    .get(&track)
                    .and_then(|sharer| sharer.links.get(child).copied())
                    .unwrap_or_default();
                let (lossy, next) = sample.read(reading);
                let _ = self.with_publication(track, |_, sharer| {
                    sharer.links.insert(*child, next);
                });
                lossy
            });
            pressure.observe(
                *lane == LanePressure::Full,
                lossy,
                lagging.contains(child),
                reading.is_some_and(|r| r.relayed),
            );
        }
        let notice = pressure.cause(children.len());
        // Most children wait for a keyframe and no path showed trouble: there
        // is nothing to judge by, so the rate neither falls nor climbs.
        let waiting = readings
            .iter()
            .filter(|(_, lane, _)| *lane == LanePressure::Waiting)
            .count();
        let untold = notice.is_none() && waiting > 0 && waiting * 2 >= children.len();
        let may_climb = self.published.get(&track).is_some_and(|sharer| {
            sharer.queue.is_empty()
                && sharer.rate.bitrate_after_climb().is_none_or(|next| {
                    readings
                        .iter()
                        .all(|(_, _, reading)| reading.is_none_or(|reading| reading.carries(next)))
                        && sharer
                            .tree
                            .fits_at(next, root_capacity(next, budget, reserved))
                })
        });
        let delivered = self.last_delivered_bps;
        let change = if untold {
            None
        } else {
            self.with_publication(track, |_, sharer| {
                sharer
                    .rate
                    .tick(notice.is_some(), may_climb, now, delivered)
            })
            .flatten()
        };
        match change {
            Some(RateChange::Down) => {
                if let (Some(sharer), Some(cause)) = (self.published.get(&track), notice) {
                    let target = sharer.targets();
                    tracing::info!(?cause, ?pressure, viewers = children.len(),
                        bitrate = target.bitrate_bps, fps = target.fps, resolution = ?target.resolution,
                        "video: quality reduced");
                    sharer.emit(SharerEvent::Notice(cause));
                }
                self.apply_bitrate(track);
            }
            Some(RateChange::Up) => self.apply_bitrate(track),
            None => {}
        }
        if self
            .published
            .get(&track)
            .is_some_and(|sharer| sharer.counters.due(now))
        {
            let children = readings
                .iter()
                .filter_map(|(_, _, reading)| reading.map(child_link))
                .collect();
            let _ = self.with_publication(track, |_, sharer| sharer.report(false, children));
        }

        let progresses: Vec<(u8, u64)> = self
            .published
            .get(&track)
            .map(|sharer| {
                sharer
                    .encoding_ids()
                    .into_iter()
                    .filter_map(|encoding| {
                        let newest = sharer.last_sequence.get(&encoding).copied()?;
                        (sharer.progress_sent.get(&encoding).copied() != Some(newest))
                            .then_some((encoding, newest))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let generation = self
            .published
            .get(&track)
            .map(|sharer| sharer.generation)
            .unwrap_or(0);
        for (encoding, newest) in progresses {
            let _ = self.with_publication(track, |_, sharer| {
                sharer.progress_sent.insert(encoding, newest);
            });
            let control = StreamControl::Progress {
                track,
                progress: StreamProgress {
                    generation,
                    encoding,
                    sequence: newest,
                },
            };
            if let Some(sharer) = self.published.get(&track) {
                for viewer in sharer.tree.viewers() {
                    self.send_to(viewer, control.clone());
                }
            }
        }
        self.publish_viewers(track);
    }
}

/// Count a child once even when both the viewer and the sender see trouble.
/// A viewer skip alone does not establish a transport bottleneck.
#[derive(Debug, Default)]
struct VideoPressure {
    affected: usize,
    queued: usize,
    loss: usize,
    viewer_skips: usize,
    pressured_paths: usize,
    pressured_relays: usize,
}

impl VideoPressure {
    fn observe(&mut self, queued: bool, loss: bool, skipped: bool, relay: bool) {
        self.affected += usize::from(queued || loss || skipped);
        self.queued += usize::from(queued);
        self.loss += usize::from(loss);
        self.viewer_skips += usize::from(skipped);
        if queued || loss {
            self.pressured_paths += 1;
            self.pressured_relays += usize::from(relay);
        }
    }

    fn cause(&self, children: usize) -> Option<SharerNotice> {
        if children == 0 || self.affected * 2 < children {
            None
        } else if self.pressured_paths == 0 {
            Some(SharerNotice::ViewerSkips)
        } else if self.pressured_relays == self.pressured_paths {
            Some(SharerNotice::RelayPressure)
        } else {
            Some(SharerNotice::PathPressure)
        }
    }
}

/// One own child's link as the `video: sharer report` shows it.
fn child_link(reading: LinkReading) -> ChildLink {
    ChildLink {
        relayed: reading.relayed,
        rtt_ms: reading
            .rtt
            .map(|rtt| u32::try_from(rtt.as_millis()).unwrap_or(u32::MAX)),
        cwnd_bytes: reading.congestion_window_bytes,
    }
}

impl Sharer {
    /// Logs the `video: sharer report` of the window that ends now, with
    /// `children` its own children's links; the counters start again.
    fn report(&mut self, final_report: bool, children: Vec<ChildLink>) {
        let targets = self.targets();
        let shape = SharerShape {
            final_report,
            track: super::log::track_label(self.is_camera()),
            generation: self.generation,
            target_bps: targets.bitrate_bps,
            target_fps: targets.fps,
            viewers: self.tree.viewers().len(),
            children,
        };
        self.counters.take(Instant::now(), shape).log();
    }
}

impl ShareHub {
    /// `sharer`'s own children's links now.
    fn child_links(&self, sharer: &Sharer) -> Vec<ChildLink> {
        sharer
            .tree
            .root_children()
            .into_iter()
            .filter_map(|child| self.link_of(child))
            .map(|link| child_link(link_reading(link.carrier.stats())))
            .collect()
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
mod capacity_tests {
    #[test]
    fn video_pressure_requires_evidence_and_names_the_observed_side() {
        use super::{SharerNotice, VideoPressure};
        let mut pressure = VideoPressure::default();
        pressure.observe(false, false, false, true);
        assert_eq!(pressure.cause(1), None);
        pressure.observe(false, false, true, true);
        assert_eq!(pressure.cause(2), Some(SharerNotice::ViewerSkips));
        pressure.observe(true, true, true, true);
        assert_eq!(pressure.cause(3), Some(SharerNotice::RelayPressure));
        assert_eq!(pressure.cause(5), None);
        pressure.observe(false, true, false, false);
        assert_eq!(pressure.cause(4), Some(SharerNotice::PathPressure));
    }

    use tokio::time::Instant;

    use super::{Capacity, Reserved, camera_capacity, root_capacity};
    use crate::audio_runtime::screen_share::upload_estimate::{UploadBudget, UploadEstimate};

    const TEN_MBPS: u64 = 10_000_000;
    const CAMERA_MAIN: u32 = 2_500_000;
    const NOTHING: Reserved = Reserved {
        upload_bps: 0,
        voice_relay_bps: 0,
    };

    fn budget(upload_bps: u64) -> UploadBudget {
        UploadEstimate::new(upload_bps, Instant::now()).budget()
    }

    /// How `viewers` asking for a camera's main encoding are served on
    /// `upload_bps`, the way admission does it: main while the upload carries
    /// another main lane (MD-02), else low while a low place is free; the
    /// rest wait. Returns (main, low, waiting).
    fn serve_camera(upload_bps: u64, viewers: usize) -> (usize, usize, usize) {
        let budget = budget(upload_bps);
        let main_slots = usize::from(budget.children(u64::from(CAMERA_MAIN), 0, false));
        let (mut main, mut low, mut waiting) = (0, 0, 0);
        for _ in 0..viewers {
            let asks_main = main < main_slots;
            let capacity =
                camera_capacity(CAMERA_MAIN, main + usize::from(asks_main), budget, NOTHING);
            if usize::from(capacity.children) > main + low {
                if asks_main {
                    main += 1;
                } else {
                    low += 1;
                }
            } else {
                waiting += 1;
            }
        }
        (main, low, waiting)
    }

    #[test]
    fn a_ten_mbps_upload_serves_one_two_and_five_camera_viewers_without_refusing_any() {
        // 80% of 10 Mbit/s carries three 2.5 Mbit/s main lanes; everyone
        // past them is served the low encoding, never refused.
        assert_eq!(serve_camera(TEN_MBPS, 1), (1, 0, 0));
        assert_eq!(serve_camera(TEN_MBPS, 2), (2, 0, 0));
        assert_eq!(serve_camera(TEN_MBPS, 5), (3, 2, 0));
    }

    #[test]
    fn a_ten_mbps_upload_feeds_a_screens_viewers_directly_at_its_bitrate() {
        let budget = budget(TEN_MBPS);
        // 1080p30 motion starts at half its 4.5 Mbit/s target.
        assert_eq!(root_capacity(2_250_000, budget, NOTHING).children, 3);
        assert_eq!(root_capacity(1_000_000, budget, NOTHING).children, 8);
    }

    #[test]
    fn a_camera_always_has_a_low_place_beside_its_main_viewers() {
        // An upload lowered far below one main lane by a congestion still
        // serves the low encoding: the main viewer holds its own place.
        let starved = budget(500_000);
        assert_eq!(
            camera_capacity(CAMERA_MAIN, 1, starved, NOTHING),
            Capacity {
                children: 2,
                relayed: 2
            }
        );
        // With no main lane carried at all, everyone starts on low.
        assert_eq!(serve_camera(500_000, 2), (0, 2, 0));
        // The main viewer is not counted against the low places again: 80%
        // of 4 Mbit/s less one main lane leaves 0.7 Mbit/s, four low places,
        // beside the main viewer's own.
        assert_eq!(
            camera_capacity(CAMERA_MAIN, 1, budget(4_000_000), NOTHING).children,
            5
        );
    }
}

#[cfg(test)]
mod queue_tests {
    use std::time::Duration;

    use super::{ADMISSION_WAIT, DISPLACED_WAIT, queue_refusal};

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn a_new_viewer_waits_its_admission_time_then_hears_full() {
        assert_eq!(queue_refusal(false, ADMISSION_WAIT - SECOND, true), None);
        assert_eq!(queue_refusal(false, ADMISSION_WAIT, true), Some("full"));
        assert_eq!(queue_refusal(false, ADMISSION_WAIT, false), Some("full"));
    }

    #[test]
    fn a_displaced_viewer_waits_on_while_the_tree_has_room() {
        // A repair still settling is no reason for "full".
        assert_eq!(queue_refusal(true, ADMISSION_WAIT, true), None);
        assert_eq!(queue_refusal(true, DISPLACED_WAIT - SECOND, true), None);
        // Room it may never take ends the wait at last.
        assert_eq!(
            queue_refusal(true, DISPLACED_WAIT, true),
            Some("full-no-fitting-place")
        );
        // With no room anywhere the stream is full indeed.
        assert_eq!(queue_refusal(true, ADMISSION_WAIT - SECOND, false), None);
        assert_eq!(
            queue_refusal(true, ADMISSION_WAIT, false),
            Some("full-no-room")
        );
    }
}
