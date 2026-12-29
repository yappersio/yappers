//! Screen sharing (T13, `docs/design/screen-share.md`): a device goes live
//! in the call it is in -- a Space voice channel or a DM call -- and the
//! other participants watch, over the links the call already holds.
//!
//! ## The seam
//!
//! The encoder (the webview's, or a native one) hands encoded frames to
//! [`ScreenShareUseCases::push_frame`], which answers at once: a frame the
//! share cannot take now is dropped, and the encoder's next frame should be
//! a keyframe. The share tells the encoder what to aim for as
//! [`SharerEvent::Targets`] and asks it for a keyframe as
//! [`SharerEvent::KeyframeWanted`], at most once a second however many
//! viewers wait for one. A viewer gets its frames in order, whole, checked
//! and opened, as [`ViewerEvent::Frame`]; keys and plaintext never leave this
//! crate otherwise.
//!
//! The share's sound comes from the platform's capture, one stereo 20 ms
//! frame at a time ([`ScreenShareUseCases::push_audio`]), and a viewer plays
//! it through its voice mix at the stream volume
//! ([`ScreenShareUseCases::set_stream_volume`]); see [`audio`].
//!
//! ## One share, many viewers
//!
//! The sharer signs every frame once ([`hub_core::video_media`]) and seals
//! it once per link it sends on, each link with its own video key: a random
//! key per link and direction, granted on the link's control stream as a
//! watch is accepted, rotated every 60 seconds and dropped when the viewer
//! stops. Each frame goes out on a stream of its own; a link's queue holds
//! half a second of the stream's bitrate or two keyframes, whichever is
//! more, and a frame that does not fit skips that link to the next keyframe
//! ([`sender`]). A viewer puts frames back in order and skips to a keyframe
//! after a gap of 300 ms, asking the sharer for one ([`receiver`]).
//!
//! In a Space voice channel the sharer feeds as many viewers directly as its
//! upload carries, and viewers relay the stream to the rest: the relay tree
//! ([`tree`]). The sharer places each viewer, repairs the tree as viewers
//! leave, stall or are blocked, and lowers the bitrate a step before it
//! refuses a watch as full. A relaying viewer checks each frame's signature,
//! then seals it again for each child: it can drop frames, never change
//! them. A DM call has one viewer and no tree.
//!
//! A device publishes its camera and its screen at the same time, each as its own
//! publication with its own viewers, tree and encodings. A viewer subscribes to
//! each publication on its own, keyed by publisher and track; starting or
//! stopping one never touches another, local or remote. One key chain serves
//! every lane a link carries.
//!
//! ## Who may take part
//!
//! Only the call's own links carry a share, so a viewer is always a current
//! participant: leave, kick, revoke, a lost standing or channel access close
//! its link, and its stream ends with it. Going live needs Speak standing in
//! a Space; a standing that falls to Listen ends the share. A sharer never
//! sends to an account it blocked (the refusal says `UNAVAILABLE`), a viewer
//! stops watching a sharer it blocks, and no viewer is placed under a parent
//! either side of which blocked the other. Locking the app stops the share
//! and every watch ([`ScreenShareUseCases::lock_stop`]).

mod audio;
mod carrier;
#[cfg(feature = "swarm-hooks")]
pub use control::swarm_probe as remote_control_swarm_probe;
pub use control::{
    ControlAvailability, ControlBlocked, ControlEnd, ControlPlatform, ControlStatus, Controls,
    IdleSource, InjectError, InjectEvent, InputInjector, MonitorRect, RemoteControl, WindowJudge,
};
#[cfg(any(test, feature = "swarm-hooks"))]
pub use control::{FakeIdle, FakeInjector, FakeWindows};
mod control;
mod draw;
mod frame;
mod hub;
mod keys;
mod log;
mod rate;
mod receiver;
mod report;
mod sender;
mod sharer;
mod tree;
mod upload_estimate;
mod viewer;

#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use hub_audio::PeerVolume;
pub use hub_core::video_media::{StreamInfo, StreamPeer, TrackKind, VideoDecoders};
use hub_core::{
    ids::{AccountId, AudioSessionId, RoomChannelId, RoomId},
    limits::{VIDEO_FRAME_PAYLOAD_MAX_BYTES, VIDEO_MAX_DIMENSION, VIDEO_MAX_FPS},
    voice_state::{PublishedTracks, VoiceJoinId},
    wire::AudioCodecProfile,
};
use hub_crypto::DeviceKeyBundle;
use hub_net::HubTransportPath;
use tokio::sync::{mpsc, oneshot, watch};

pub use audio::StreamAudioFrame;
pub(crate) use audio::StreamAudioOutput;
pub(crate) use carrier::{
    CarrierPeer, DirectCarrier, StreamCarrier, StreamInbox, VoiceLinkCarrier,
};
pub use draw::{DrawStatus, Drawers, DrawnStroke, StrokeInput};
use hub::{HubCommand, HubHandle, HubInput};
pub use hub_core::video_media::DrawPoint;
pub use rate::{
    CameraEncoding, ShareBestFor, ShareFrameRate, ShareQuality, ShareResolution, camera_encodings,
};
pub use report::VideoSummary;
#[cfg(test)]
pub(crate) use viewer::LINK_WAIT;

use crate::HubApp;

/// How many sharer events wait for the application before new ones are
/// dropped.
const SHARER_EVENT_CAPACITY: usize = 256;
/// How many viewer events wait for the application. A frame is only queued
/// while a few places stay free for the events that are not frames.
/// It holds what a filled gap lets go at once: a second of a 60 frames a
/// second stream, the longest a gap waits (`receiver::GAP_WAIT_MAX`). With
/// fewer places a frame that was only late cost the viewer a keyframe.
const VIEWER_EVENT_CAPACITY: usize = 96;

/// What the encoder produces now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamSettings {
    /// `H264_ANNEXB` or `VP8`.
    pub codec: AudioCodecProfile,
    pub width: u16,
    pub height: u16,
    pub fps: u8,
    /// The stream carries sound: the share sends what
    /// [`ScreenShareUseCases::push_audio`] is handed.
    pub audio: bool,
    /// A screen or a camera: what viewers show it as.
    pub source: TrackKind,
    /// The publisher produces a camera's low encoding beside its main one.
    /// A screen, and a camera whose encoder makes one size only, has no low
    /// encoding.
    pub low: bool,
}

impl StreamSettings {
    fn validate(self) -> Result<(), ScreenShareError> {
        let valid = self.codec.is_video()
            && (1..=VIDEO_MAX_DIMENSION).contains(&self.width)
            && (1..=VIDEO_MAX_DIMENSION).contains(&self.height)
            && (1..=VIDEO_MAX_FPS).contains(&self.fps)
            && !(self.source.is_camera() && self.audio)
            && (!self.low || self.source.is_camera());
        if valid {
            Ok(())
        } else {
            Err(ScreenShareError::InvalidSettings)
        }
    }
}

/// What going live asks for: the Go Live modal's quality, and what the
/// encoder produces at the start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShareSettings {
    pub quality: ShareQuality,
    pub stream: StreamSettings,
}

/// One encoded frame, as the encoder hands it over.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EncodedVideoFrame {
    /// The publication the frame belongs to.
    pub track: TrackKind,
    /// `0` is the main encoding, `1` a camera's low one.
    pub encoding: u8,
    /// This frame's temporal layer inside its encoding; `0` is the base.
    pub temporal: u8,
    pub keyframe: bool,
    pub capture_timestamp_us: u64,
    /// When the picture was captured, on this device's Unix clock in
    /// microseconds, so a viewer can measure glass-to-glass; `0` stamps the
    /// frame when it is signed (a capture that has no such reading).
    pub capture_unix_us: u64,
    pub codec: AudioCodecProfile,
    pub payload: Vec<u8>,
}

/// What became of one pushed frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PushOutcome {
    /// The share took it.
    Accepted,
    /// The share could not take it now; the encoder's next frame should be
    /// a keyframe.
    Dropped,
}

/// What the encoder aims for (see the module doc).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EncoderTargets {
    /// The encoding these targets are for: `0` main, `1` a camera's low one.
    pub encoding: u8,
    pub bitrate_bps: u32,
    pub fps: u8,
    /// The size preset to encode at, the quality's own or one below it.
    pub resolution: ShareResolution,
}

/// Something the sharer shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SharerNotice {
    /// At least one viewer explicitly reported skipped frames.
    ViewerSkips,
    /// The sending queue or measured packet loss indicates path pressure.
    PathPressure,
    /// The affected transport paths are relayed.
    RelayPressure,
    /// "Relayed viewers are limited: quality lowered".
    RelayBudget,
}

/// Why a share ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShareEnd {
    /// This device stopped it.
    Stopped,
    /// Its standing in the channel fell to Listen: "You can't stream in
    /// this channel".
    ListenStanding,
    /// This device left the call, or moved to another.
    CallLeft,
    /// The app was locked.
    AppLocked,
}

/// What a share tells its sharer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SharerEvent {
    Targets(EncoderTargets),
    /// Encode the next frame of `encoding` as a keyframe.
    KeyframeWanted {
        encoding: u8,
    },
    Notice(SharerNotice),
    /// Everyone who watches now, relayed viewers included.
    Viewers(Vec<StreamPeer>),
    /// Who asks to draw on this screen and who draws now, at every change.
    Drawers(Drawers),
    /// A stroke batch an allowed viewer drew, for the overlay on this
    /// device's real screen.
    Stroke(DrawnStroke),
    /// Who asks to control this screen, who controls it now, and whether
    /// this device can inject input here.
    Controls {
        controls: Controls,
        availability: ControlAvailability,
    },
    /// Remote control ended, for the notice after it.
    ControlEnded(ControlEnd),
    /// A remote event was refused by a local defence.
    ControlBlocked(ControlBlocked),
    Ended(ShareEnd),
}

/// One frame a viewer decodes, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewerFrame {
    pub sequence: u64,
    pub keyframe: bool,
    /// The publication's track.
    pub track: TrackKind,
    /// The encoding this frame belongs to: `0` main, `1` a camera's low one.
    pub encoding: u8,
    /// This frame's temporal layer inside its encoding.
    pub temporal: u8,
    pub capture_timestamp_us: u64,
    /// The publisher's stamp on its own clock, in Unix microseconds; `0`
    /// when the publisher had no clock reading.
    pub capture_unix_us: u64,
    pub codec: AudioCodecProfile,
    pub payload: Vec<u8>,
}

/// Something a viewer shows while it watches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewerNotice {
    /// "Reconnecting to the stream": its parent in the tree left or stalled.
    Reconnecting,
    /// "Poor connection: catching up": frames up to a keyframe were skipped.
    CatchingUp,
}

/// Why a watch ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WatchEnd {
    /// "The stream ended".
    StreamEnded,
    /// "This stream is full".
    Full,
    /// The sharer is not live (any more).
    NotLive,
    /// "This device can't play this stream".
    UnsupportedCodec,
    Unavailable,
    /// The link to the sharer is gone.
    LinkLost,
    /// This device blocked the sharer.
    Blocked,
    /// This device stopped watching.
    Stopped,
    /// This device left the call.
    CallLeft,
    /// The app was locked.
    AppLocked,
}

/// What a watch tells its viewer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ViewerEvent {
    /// The stream it gets: at the start and at every change.
    Info(StreamInfo),
    Frame(ViewerFrame),
    Notice(ViewerNotice),
    /// The publisher lowered this subscription from what it asked.
    Serving(hub_core::video_media::StreamServing),
    /// The publisher's answer to this device's request to draw, or a change
    /// of it.
    Draw(DrawStatus),
    /// A stroke batch another viewer drew, relayed by the publisher.
    Stroke(DrawnStroke),
    /// This device's control of the screen, or who controls it now.
    Control(ControlStatus),
    Ended(WatchEnd),
}

/// A share this device went live with.
#[derive(Debug)]
pub struct ShareSession {
    pub generation: u64,
    pub events: mpsc::Receiver<SharerEvent>,
}

/// What a viewer asks of one subscription: at the start and when its stage
/// changes. The wish is kept apart from what the publisher serves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WatchAsk {
    /// `Some(0)` main, `Some(1)` a camera's low encoding; `None` keeps the
    /// place and sends no video.
    pub encoding: Option<u8>,
    /// How many temporal layers the viewer decodes.
    pub max_temporal: u8,
    /// The pixel height of the viewer's tile, a hint for the publisher.
    pub max_height: u16,
    /// The highest H.264 `level_idc` the viewer decodes; 0 means no limit.
    pub h264_level: u8,
}

impl WatchAsk {
    /// The main encoding, no temporal limit, no size or level hint.
    pub const MAIN: Self = Self {
        encoding: Some(0),
        max_temporal: 0,
        max_height: 0,
        h264_level: 0,
    };
}

/// A stream this device watches.
#[derive(Debug)]
pub struct WatchSession {
    pub id: u64,
    pub sharer: StreamPeer,
    pub events: mpsc::Receiver<ViewerEvent>,
}

/// Where the stream this device watches comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WatchParent {
    /// The sharer feeds this device itself.
    Sharer,
    /// A relaying viewer feeds it.
    Relay(StreamPeer),
}

/// What a watch counted since it started, video only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WatchTotals {
    /// Frames whose sharer signature held, and their bytes.
    pub received_frames: u64,
    pub received_bytes: u64,
    /// Frames skipped on the way to a keyframe, and frames that came after
    /// their place in the order had passed.
    pub skipped_frames: u64,
    pub late_frames: u64,
    /// How often the sharer placed this device under another parent after
    /// its first placement.
    pub reparents: u32,
    /// Frames handed to a child's link to relay.
    pub relayed_frames: u64,
    /// Frames a child's link did not take: paused, or waiting for a
    /// keyframe.
    pub relay_dropped: u64,
    /// How often a child's link fell behind and skipped to a keyframe.
    pub relay_skips: u64,
}

/// The stream this device watches, as this device sees it now
/// ([`ScreenShareUseCases::watch_status`]): read from the hub's own state,
/// never sent anywhere or stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WatchStatus {
    pub sharer: StreamPeer,
    /// The publication this watch follows.
    pub track: TrackKind,
    /// The share's generation, once its stream info arrived.
    pub generation: Option<u64>,
    /// `None` until the sharer placed this device, and while it repairs.
    pub parent: Option<WatchParent>,
    /// Hops from the sharer, as its placement said.
    pub depth: Option<u8>,
    /// The children this device relays the stream to, in (account id,
    /// device id) order.
    pub children: Vec<StreamPeer>,
    /// The stream's bitrate as received: the busiest of the last whole
    /// seconds.
    pub measured_bps: Option<u64>,
    /// The sharer sent a frame newer than the last one handed to the
    /// application. A still screen sends none, so its watch is not behind.
    pub behind: bool,
    pub totals: WatchTotals,
    /// The path of the link to the parent and its round-trip time, read
    /// now.
    pub parent_path: Option<HubTransportPath>,
    pub parent_rtt: Option<Duration>,
}

/// This device's share, as its sharer sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveShare {
    pub generation: u64,
    pub settings: ShareSettings,
    /// Everyone placed in the relay tree, in (account id, device id) order.
    pub viewers: Vec<LiveViewer>,
}

/// One viewer of this device's share and where the relay tree placed it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LiveViewer {
    pub peer: StreamPeer,
    /// The relaying viewer that feeds it, `None` for this device itself.
    pub parent: Option<StreamPeer>,
    /// Hops from this device.
    pub depth: u8,
}

/// What a call's hub asks of this device's voice links now
/// (P-VOICE-FORWARDERS section 3.12).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct LinkWants {
    /// Every peer a share or a watch needs a link to, beyond the ones the
    /// call links anyway: a watch's publisher and its relay parent and
    /// children.
    pub peers: BTreeSet<StreamPeer>,
    /// The peers that feed this device: a watch's publisher while it has no
    /// relaying parent, and its relay parents. This device dials them.
    pub upstream: BTreeSet<StreamPeer>,
    /// The peers this device feeds: the children it relays a watched stream
    /// to. They dial this device.
    pub downstream: BTreeSet<StreamPeer>,
}

/// Screen sharing in this device's call now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScreenShareState {
    /// This device's publications, by track.
    pub live: BTreeMap<TrackKind, LiveShare>,
    /// The publications this device watches, by publisher and track.
    pub watching: BTreeSet<(StreamPeer, TrackKind)>,
    /// The call's peers that are live, by publisher and track.
    pub streams: BTreeMap<(StreamPeer, TrackKind), StreamInfo>,
}

/// How this device takes part in relay trees, and what its upload carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RelaySettings {
    /// Settings > Voice > "Help relay calls and streams", on by default.
    pub help_relay: bool,
    /// Privacy mode sends everything through relays: this device feeds no
    /// children.
    pub privacy_mode: bool,
    /// What this device's upload is taken to carry, in bits a second.
    pub upload_estimate_bps: u64,
}

impl Default for RelaySettings {
    fn default() -> Self {
        Self {
            help_relay: true,
            privacy_mode: false,
            upload_estimate_bps: rate::ADVISORY_UPLOAD_ESTIMATE_BPS,
        }
    }
}

/// What [`ScreenShareUseCases::lock_stop`] stopped.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LockStopped {
    pub share: bool,
    pub watch: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ScreenShareError {
    #[error("this device is in no call")]
    NotInCall,
    #[error("this device may not stream in this channel")]
    NoSpeakStanding,
    #[error("this device is live already")]
    AlreadyLive,
    #[error("this device is not live")]
    NotLive,
    #[error("this device watches this stream already")]
    AlreadyWatching,
    #[error("this device watches no stream")]
    NotWatching,
    #[error("this device holds no link to that device")]
    SharerUnreachable,
    #[error("this device blocked that account")]
    Blocked,
    #[error("a device does not watch its own stream")]
    OwnStream,
    #[error("the settings are outside their bounds")]
    InvalidSettings,
    #[error("the frame is empty, too large or of another codec")]
    InvalidFrame,
    #[error("this device asked to draw too soon after the last answer")]
    DrawTooSoon,
    #[error("that viewer has no draw request waiting")]
    NoDrawRequest,
    #[error("that device does not draw")]
    NotDrawing,
    #[error("this device asked to control too soon after the last answer")]
    ControlTooSoon,
    #[error("that viewer has no control request waiting")]
    NoControlRequest,
    #[error("that device does not control")]
    NotControlling,
    #[error("this device cannot inject input here")]
    ControlUnavailable,
}

/// The call a hub serves: a Space voice participation or a DM call.
#[derive(Clone, Copy, Debug)]
pub(crate) enum ShareScopeKey {
    Space {
        room_id: RoomId,
        channel_id: RoomChannelId,
        join_id: VoiceJoinId,
    },
    Call {
        call_id: AudioSessionId,
    },
}

impl PartialEq for ShareScopeKey {
    /// One participation, or one call: every part of the key alike.
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Space {
                    room_id,
                    channel_id,
                    join_id,
                },
                Self::Space {
                    room_id: other_room,
                    channel_id: other_channel,
                    join_id: other_join,
                },
            ) => (room_id, channel_id, join_id) == (other_room, other_channel, other_join),
            (Self::Call { call_id }, Self::Call { call_id: other }) => call_id == other,
            _ => false,
        }
    }
}

impl Eq for ShareScopeKey {}

impl ShareScopeKey {
    /// A short prefix for the media lifecycle log: never a full id.
    pub(super) fn log_id(self) -> String {
        match self {
            Self::Space { room_id, .. } => format!("space/{}", log::short_id(room_id.as_bytes())),
            Self::Call { call_id } => format!("call/{}", log::short_id(call_id.as_bytes())),
        }
    }
}

/// Everything a hub needs to know about its call.
#[derive(Clone)]
pub(crate) struct ShareScope {
    pub(crate) key: ShareScopeKey,
    /// This device and the key it signs its frames with.
    pub(crate) local: StreamPeer,
    pub(crate) device: Arc<DeviceKeyBundle>,
    /// What every frame's origin names: the channel, or a DM call's
    /// stand-ins derived from its session.
    pub(crate) room_id: RoomId,
    pub(crate) channel_id: RoomChannelId,
    /// Whether viewers relay to each other; a DM call has one viewer.
    pub(crate) relay_tree: bool,
    /// Whether this device may go live until told otherwise: a Space's
    /// standing is read and told to the hub as its links manager starts.
    pub(crate) may_share: bool,
    /// Told the set of tracks this device publishes whenever it changes: a
    /// Space shows it in its presence.
    pub(crate) on_live: Arc<dyn Fn(PublishedTracks) + Send + Sync>,
    /// The guard between accepted remote input and the operating system,
    /// shared with the desktop.
    pub(crate) control: Arc<RemoteControl>,
}

impl ShareScope {
    /// A DM call's scope: `call_id`'s, signed with `device` as `local`.
    pub(crate) fn call(
        call_id: AudioSessionId,
        local: StreamPeer,
        device: Arc<DeviceKeyBundle>,
        room_id: RoomId,
        channel_id: RoomChannelId,
    ) -> Self {
        Self {
            key: ShareScopeKey::Call { call_id },
            local,
            device,
            room_id,
            channel_id,
            relay_tree: false,
            may_share: true,
            on_live: Arc::new(|_| {}),
            control: Arc::new(RemoteControl::unsupported()),
        }
    }
}

/// This app's screen sharing (see the module doc): the hub of the call it
/// is in, if any, and its relay settings. Held by [`HubApp`].
pub(crate) struct ScreenShareRuntime {
    current: Mutex<Option<HubHandle>>,
    relay: Arc<Mutex<upload_estimate::RelayMemory>>,
    state: watch::Sender<ScreenShareState>,
    /// What the served call's hub needs of the voice links now: the peers a
    /// share or watch needs, and which side dials each (P-VOICE-FORWARDERS
    /// section 3.12).
    link_wants: watch::Sender<LinkWants>,
    /// What voice forwarding takes of the upload, ahead of any share.
    voice: Arc<upload_estimate::VoiceReserve>,
    /// The number of the hub that publishes `state`, 0 for none.
    publishing: Arc<AtomicU64>,
    next_link: Mutex<u64>,
    /// Where the sound of the stream this device watches plays, for the
    /// voice session's mix.
    stream_audio: Arc<StreamAudioOutput>,
    /// The guard between remote input and this device, replaced by the
    /// desktop before a call with its platform backend.
    control: Mutex<Arc<RemoteControl>>,
}

impl Default for ScreenShareRuntime {
    fn default() -> Self {
        Self {
            current: Mutex::new(None),
            relay: Arc::new(Mutex::new(upload_estimate::RelayMemory::default())),
            state: watch::Sender::new(ScreenShareState::default()),
            link_wants: watch::Sender::new(LinkWants::default()),
            voice: Arc::new(upload_estimate::VoiceReserve::default()),
            publishing: Arc::new(AtomicU64::new(0)),
            next_link: Mutex::new(0),
            stream_audio: Arc::new(StreamAudioOutput::default()),
            control: Mutex::new(Arc::new(RemoteControl::unsupported())),
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl ScreenShareRuntime {
    /// Serves `scope` from now on, ending whatever the call before it
    /// shared or watched. Must run inside a Tokio runtime.
    pub(crate) fn enter(&self, mut scope: ShareScope) {
        // The hub uses the guard the desktop installed for this device.
        scope.control = Arc::clone(&lock(&self.control));
        let mut current = lock(&self.current);
        if current.as_ref().is_some_and(|hub| hub.key == scope.key) {
            return;
        }
        if let Some(previous) = current.take() {
            previous.end(ShareEnd::CallLeft, WatchEnd::CallLeft);
        }
        // A new call shares no monitor until its capture says so.
        scope.control.set_monitor(None);
        *current = Some(HubHandle::spawn(
            scope,
            Arc::clone(&self.relay),
            self.state.clone(),
            self.link_wants.clone(),
            Arc::clone(&self.voice),
            Arc::clone(&self.publishing),
            Arc::clone(&self.stream_audio),
        ));
    }

    /// Where the sound of the stream this device watches plays: the voice
    /// session takes a frame of it every 20 ms for its mix.
    pub(crate) fn stream_audio(&self) -> Arc<StreamAudioOutput> {
        Arc::clone(&self.stream_audio)
    }

    /// Installs this device's injection backend. Must run before a call
    /// starts so its hub takes the new guard.
    pub(crate) fn set_control_backend(
        &self,
        injector: Arc<dyn InputInjector>,
        windows: Arc<dyn WindowJudge>,
        idle: Arc<dyn IdleSource>,
    ) {
        *lock(&self.control) = Arc::new(RemoteControl::new(injector, windows, idle));
    }

    pub(crate) fn control(&self) -> Arc<RemoteControl> {
        Arc::clone(&lock(&self.control))
    }

    /// The captured monitor's bounds, ending control when the source changes.
    pub(crate) fn set_control_monitor(&self, monitor: Option<MonitorRect>) {
        let control = self.control();
        let before = control.monitor();
        control.set_monitor(monitor);
        let current = lock(&self.current);
        if let Some(hub) = current.as_ref() {
            // A changed source ends control: a point mapped to the old monitor is meaningless.
            if before.is_some() && before != monitor {
                hub.input(HubInput::StopControlAll(ControlEnd::Revoked));
            }
            // Viewers admitted before the bounds were known hear availability now.
            hub.input(HubInput::AnnounceControl);
        }
    }

    /// Stops serving `key`, ending its share and watch; nothing once another
    /// call replaced it.
    pub(crate) fn leave(&self, key: ShareScopeKey) {
        let mut current = lock(&self.current);
        if current.as_ref().is_some_and(|hub| hub.key == key)
            && let Some(hub) = current.take()
        {
            hub.end(ShareEnd::CallLeft, WatchEnd::CallLeft);
            {
                let _memory = lock(&self.relay);
                self.publishing.store(0, Ordering::Release);
            }
            self.state.send_replace(ScreenShareState::default());
            self.link_wants.send_replace(LinkWants::default());
        }
    }

    /// What the served call's hub needs of the voice links now (see
    /// `link_wants`).
    pub(crate) fn link_wants(&self) -> LinkWants {
        self.link_wants.borrow().clone()
    }

    /// Follows [`Self::link_wants`].
    pub(crate) fn subscribe_link_wants(&self) -> watch::Receiver<LinkWants> {
        self.link_wants.subscribe()
    }

    /// What forwarding a large voice call takes now of this device's upload
    /// and of its relay budget, in bits a second; a share's children get
    /// what is left.
    pub(crate) fn set_voice_reserve(&self, upload_bps: u64, relay_bps: u64) {
        self.voice.set(upload_bps, relay_bps);
    }

    /// Hands `carrier`, a link of `key`'s call to a peer this device's
    /// account blocked or not, to its hub. Returns the link's number and
    /// where its reader delivers the stream controls the peer sends; `None`
    /// once `key` is not the call served.
    pub(crate) fn attach_link(
        &self,
        key: ShareScopeKey,
        carrier: Arc<dyn StreamCarrier>,
        blocked: bool,
    ) -> Option<(u64, StreamInbox)> {
        let serial = {
            let mut next = lock(&self.next_link);
            *next = next.wrapping_add(1);
            *next
        };
        let current = lock(&self.current);
        let hub = current.as_ref().filter(|hub| hub.key == key)?;
        let inbox = hub.inbox(serial);
        hub.input(HubInput::LinkUp {
            serial,
            carrier,
            blocked,
        });
        Some((serial, inbox))
    }

    /// The link numbered `serial` is gone.
    pub(crate) fn detach_link(&self, key: ShareScopeKey, serial: u64) {
        self.input(
            key,
            HubInput::LinkDown {
                serial,
                interrupted: false,
            },
        );
    }

    /// The Space session still stands and will authenticate a replacement.
    pub(crate) fn interrupt_link(&self, key: ShareScopeKey, serial: u64) {
        self.input(
            key,
            HubInput::LinkDown {
                serial,
                interrupted: true,
            },
        );
    }

    /// Current sharers allowed by the Space channel's governance. DM calls
    /// keep their call-wide policy. Updates are driven by authority changes.
    pub(crate) fn set_stream_permissions(&self, key: ShareScopeKey, allowed: BTreeSet<StreamPeer>) {
        self.input(key, HubInput::StreamPermissions(allowed));
    }

    /// The accounts this device's account blocked, among the call's peers.
    pub(crate) fn set_blocked(&self, key: ShareScopeKey, blocked: BTreeSet<AccountId>) {
        self.input(key, HubInput::Blocked(blocked));
    }

    /// Whether this device may go live in `key`'s call: Speak standing.
    pub(crate) fn set_may_share(&self, key: ShareScopeKey, may_share: bool) {
        self.input(key, HubInput::MayShare(may_share));
    }

    fn input(&self, key: ShareScopeKey, input: HubInput) {
        let current = lock(&self.current);
        if let Some(hub) = current.as_ref().filter(|hub| hub.key == key) {
            hub.input(input);
        }
    }

    fn command<T>(
        &self,
        command: impl FnOnce(oneshot::Sender<Result<T, ScreenShareError>>) -> HubCommand,
    ) -> Result<oneshot::Receiver<Result<T, ScreenShareError>>, ScreenShareError> {
        let current = lock(&self.current);
        let hub = current.as_ref().ok_or(ScreenShareError::NotInCall)?;
        let (reply, response) = oneshot::channel();
        hub.input(HubInput::Command(command(reply)));
        Ok(response)
    }

    async fn ask<T>(
        &self,
        command: impl FnOnce(oneshot::Sender<Result<T, ScreenShareError>>) -> HubCommand,
    ) -> Result<T, ScreenShareError> {
        let response = self.command(command)?;
        response.await.map_err(|_| ScreenShareError::NotInCall)?
    }

    async fn start(&self, settings: ShareSettings) -> Result<ShareSession, ScreenShareError> {
        settings.stream.validate()?;
        let (events, receiver) = mpsc::channel(SHARER_EVENT_CAPACITY);
        let generation = self
            .ask(|reply| HubCommand::Start {
                settings,
                events,
                reply,
            })
            .await?;
        Ok(ShareSession {
            generation,
            events: receiver,
        })
    }

    fn push_frame(&self, frame: EncodedVideoFrame) -> Result<PushOutcome, ScreenShareError> {
        if frame.payload.is_empty()
            || frame.payload.len() > VIDEO_FRAME_PAYLOAD_MAX_BYTES
            || !frame.codec.is_video()
        {
            return Err(ScreenShareError::InvalidFrame);
        }
        let current = lock(&self.current);
        let hub = current.as_ref().ok_or(ScreenShareError::NotInCall)?;
        Ok(hub.push(frame))
    }

    fn push_room(&self) -> Option<usize> {
        lock(&self.current).as_ref().map(HubHandle::push_room)
    }

    fn push_audio(&self, frame: StreamAudioFrame) -> Result<PushOutcome, ScreenShareError> {
        let current = lock(&self.current);
        let hub = current.as_ref().ok_or(ScreenShareError::NotInCall)?;
        Ok(hub.push_audio(frame))
    }

    async fn update_share(
        &self,
        track: TrackKind,
        generation: u64,
        settings: ShareSettings,
    ) -> Result<(), ScreenShareError> {
        settings.stream.validate()?;
        self.ask(|reply| HubCommand::UpdateStream {
            track,
            generation,
            settings,
            reply,
        })
        .await
    }

    async fn stop(&self, track: TrackKind, end: ShareEnd) -> Result<(), ScreenShareError> {
        self.ask(|reply| HubCommand::Stop { track, end, reply })
            .await
    }

    async fn watch(
        &self,
        sharer: StreamPeer,
        track: TrackKind,
        decoders: VideoDecoders,
        ask: WatchAsk,
    ) -> Result<WatchSession, ScreenShareError> {
        static NEXT_WATCH: AtomicU64 = AtomicU64::new(1);
        let id = NEXT_WATCH.fetch_add(1, Ordering::Relaxed);
        let (events, receiver) = mpsc::channel(VIEWER_EVENT_CAPACITY);
        self.ask(|reply| HubCommand::Watch {
            id,
            sharer,
            track,
            decoders,
            ask,
            events,
            reply,
        })
        .await?;
        Ok(WatchSession {
            id,
            sharer,
            events: receiver,
        })
    }

    async fn set_watch_ask(&self, id: u64, ask: WatchAsk) -> Result<(), ScreenShareError> {
        self.ask(|reply| HubCommand::WatchAsk { id, ask, reply })
            .await
    }

    async fn request_keyframe(&self, id: u64) -> Result<(), ScreenShareError> {
        self.ask(|reply| HubCommand::RequestKeyframe { id, reply })
            .await
    }

    fn report_decoder_queue(&self, id: u64, queued: u16, decoded: u16) {
        let current = lock(&self.current);
        if let Some(hub) = current.as_ref() {
            hub.input(HubInput::DecoderQueue {
                id,
                queued,
                decoded,
            });
        }
    }

    async fn unwatch(&self, id: u64, end: WatchEnd) -> Result<(), ScreenShareError> {
        self.ask(|reply| HubCommand::Unwatch { id, end, reply })
            .await
    }

    async fn answer_draw(
        &self,
        track: TrackKind,
        viewer: StreamPeer,
        allow: bool,
    ) -> Result<(), ScreenShareError> {
        self.ask(|reply| HubCommand::AnswerDraw {
            track,
            viewer,
            allow,
            reply,
        })
        .await
    }

    async fn revoke_draw(
        &self,
        track: TrackKind,
        viewer: StreamPeer,
    ) -> Result<(), ScreenShareError> {
        self.ask(|reply| HubCommand::RevokeDraw {
            track,
            viewer,
            reply,
        })
        .await
    }

    async fn request_draw(&self, id: u64) -> Result<(), ScreenShareError> {
        self.ask(|reply| HubCommand::RequestDraw { id, reply })
            .await
    }

    fn send_stroke(&self, id: u64, stroke: StrokeInput) {
        let current = lock(&self.current);
        if let Some(hub) = current.as_ref() {
            hub.input(HubInput::Stroke { id, stroke });
        }
    }

    async fn answer_control(
        &self,
        track: TrackKind,
        viewer: StreamPeer,
        allow: bool,
        allow_shortcuts: bool,
    ) -> Result<(), ScreenShareError> {
        self.ask(|reply| HubCommand::AnswerControl {
            track,
            viewer,
            allow,
            allow_shortcuts,
            reply,
        })
        .await
    }

    async fn revoke_control(
        &self,
        track: TrackKind,
        viewer: StreamPeer,
    ) -> Result<(), ScreenShareError> {
        self.ask(|reply| HubCommand::RevokeControl {
            track,
            viewer,
            reply,
        })
        .await
    }

    async fn request_control(&self, id: u64) -> Result<(), ScreenShareError> {
        self.ask(|reply| HubCommand::RequestControl { id, reply })
            .await
    }

    fn send_control_input(&self, id: u64, events: Vec<hub_core::video_media::ControlEvent>) {
        let current = lock(&self.current);
        if let Some(hub) = current.as_ref() {
            hub.input(HubInput::ControlInput { id, events });
        }
    }

    async fn release_control(&self, id: u64) -> Result<(), ScreenShareError> {
        self.ask(|reply| HubCommand::ReleaseControl { id, reply })
            .await
    }

    async fn watch_status(&self, id: u64) -> Result<WatchStatus, ScreenShareError> {
        self.ask(|reply| HubCommand::WatchStatus { id, reply })
            .await
    }

    fn set_relay_settings(&self, settings: RelaySettings) {
        let token = {
            let mut memory = lock(&self.relay);
            memory.settings = settings;
            memory.token = Arc::new(());
            memory.last_admission_bps = None;
            Arc::clone(&memory.token)
        };
        let current = lock(&self.current);
        if let Some(hub) = current.as_ref() {
            hub.input(HubInput::Relay(settings, token));
        }
    }

    async fn lock_stop(&self) -> LockStopped {
        let _ = self
            .ask(|reply| HubCommand::StopControlAll {
                reason: ControlEnd::AppLocked,
                reply,
            })
            .await;
        LockStopped {
            share: self
                .ask(|reply| HubCommand::StopAll {
                    end: ShareEnd::AppLocked,
                    reply,
                })
                .await
                .is_ok(),
            watch: self
                .ask(|reply| HubCommand::StopWatches {
                    end: WatchEnd::AppLocked,
                    reply,
                })
                .await
                .is_ok(),
        }
    }
}

/// Screen sharing's use cases (see the module doc).
pub struct ScreenShareUseCases {
    app: Arc<HubApp>,
}

impl ScreenShareUseCases {
    pub(crate) const fn new(app: Arc<HubApp>) -> Self {
        Self { app }
    }

    fn runtime(&self) -> &ScreenShareRuntime {
        &self.app.screen_share_runtime
    }

    /// Goes live in the call this device is in. Refused while it is in
    /// none, while it is live already, or without Speak standing in a
    /// Space.
    pub async fn start(&self, settings: ShareSettings) -> Result<ShareSession, ScreenShareError> {
        self.runtime().start(settings).await
    }

    /// Hands one encoded frame to the share, at once (see the module doc).
    pub fn push_frame(&self, frame: EncodedVideoFrame) -> Result<PushOutcome, ScreenShareError> {
        self.runtime().push_frame(frame)
    }

    /// How many more encoded frames the share takes at once now; `None`
    /// outside a call. A capture that sees it run low drops pictures before
    /// encoding them rather than have encoded frames turned back.
    #[must_use]
    pub fn push_room(&self) -> Option<usize> {
        self.runtime().push_room()
    }

    /// Hands one captured sound frame to the share, at once: taken while the
    /// share carries sound, dropped otherwise or when the share cannot take
    /// it now. The capture never waits for it.
    pub fn push_audio(&self, frame: StreamAudioFrame) -> Result<PushOutcome, ScreenShareError> {
        self.runtime().push_audio(frame)
    }

    /// The publisher changed its quality, or what the encoder produces
    /// changed: a new size or frame rate, or sound turned on or off. The
    /// targets follow a new quality, and every viewer gets the new stream
    /// info. Refused if `generation` is no longer that track's publication.
    pub async fn update_share(
        &self,
        track: TrackKind,
        generation: u64,
        settings: ShareSettings,
    ) -> Result<(), ScreenShareError> {
        self.runtime()
            .update_share(track, generation, settings)
            .await
    }

    /// Stops the publication of `track`. Refused while this device does not
    /// publish it.
    pub async fn stop(&self, track: TrackKind) -> Result<(), ScreenShareError> {
        self.runtime().stop(track, ShareEnd::Stopped).await
    }

    /// Watches `sharer`'s `track`, each publication on its own. In a large
    /// call the link is made on demand: the watch waits up to a few seconds
    /// for it, then [`ScreenShareError::SharerUnreachable`]. Refused for this
    /// device's own stream or for an account this device blocked.
    pub async fn watch(
        &self,
        sharer: StreamPeer,
        track: TrackKind,
        decoders: VideoDecoders,
        ask: WatchAsk,
    ) -> Result<WatchSession, ScreenShareError> {
        self.runtime().watch(sharer, track, decoders, ask).await
    }

    /// Asks another encoding, temporal limit or size of the subscription
    /// `id`; `encoding: None` pauses its video. Resuming starts at a keyframe.
    pub async fn set_watch_ask(&self, id: u64, ask: WatchAsk) -> Result<(), ScreenShareError> {
        self.runtime().set_watch_ask(id, ask).await
    }

    /// The decoder needs a keyframe.
    pub async fn request_keyframe(&self, id: u64) -> Result<(), ScreenShareError> {
        self.runtime().request_keyframe(id).await
    }

    /// How many frames wait in the decoder now, and how many it decoded in
    /// the interval, for the viewer's reports.
    pub fn report_decoder_queue(&self, id: u64, queued: u16, decoded: u16) {
        self.runtime().report_decoder_queue(id, queued, decoded);
    }

    /// Stops watching.
    pub async fn unwatch(&self, id: u64) -> Result<(), ScreenShareError> {
        self.runtime().unwatch(id, WatchEnd::Stopped).await
    }

    /// The stream this device watches, as it sees it now: where it comes
    /// from, whom this device relays it to and what it counted. `None`
    /// while this device watches nothing. For diagnostics and load tests.
    pub async fn watch_status(&self, id: u64) -> Option<WatchStatus> {
        self.runtime().watch_status(id).await.ok()
    }

    /// The sharer allows or declines `viewer`'s waiting request to draw on
    /// its `track` (see [`draw`]).
    pub async fn answer_draw(
        &self,
        track: TrackKind,
        viewer: StreamPeer,
        allow: bool,
    ) -> Result<(), ScreenShareError> {
        self.runtime().answer_draw(track, viewer, allow).await
    }

    /// The sharer takes drawing on its `track` back from `viewer`.
    pub async fn revoke_draw(
        &self,
        track: TrackKind,
        viewer: StreamPeer,
    ) -> Result<(), ScreenShareError> {
        self.runtime().revoke_draw(track, viewer).await
    }

    /// Asks the publisher of the screen watch `id` follows whether this device
    /// may draw on it; the answer comes as [`ViewerEvent::Draw`]. Asking
    /// again while asked or drawing sends nothing.
    pub async fn request_draw(&self, id: u64) -> Result<(), ScreenShareError> {
        self.runtime().request_draw(id).await
    }

    /// One batch of a stroke this device draws on the screen watch `id`
    /// follows, at once: dropped unless drawing is allowed and the batch
    /// fits its bounds.
    pub fn send_stroke(&self, id: u64, stroke: StrokeInput) {
        self.runtime().send_stroke(id, stroke);
    }

    /// Installs this device's injection backend (see [`control`]). Call it
    /// before a call starts, so its hub takes the new guard.
    pub fn set_control_backend(
        &self,
        injector: Arc<dyn InputInjector>,
        windows: Arc<dyn WindowJudge>,
        idle: Arc<dyn IdleSource>,
    ) {
        self.runtime().set_control_backend(injector, windows, idle);
    }

    /// The captured monitor's real bounds in physical pixels; `None` ends
    /// control and forgets it (a window share, or the share ending).
    pub fn set_control_monitor(&self, monitor: Option<MonitorRect>) {
        self.runtime().set_control_monitor(monitor);
    }

    /// Whether this device can inject remote input here now.
    #[must_use]
    pub fn control_availability(&self) -> ControlAvailability {
        self.runtime().control().availability()
    }

    /// Whether a control request waits or a controller holds this device's screen now.
    #[must_use]
    pub fn control_session_active(&self) -> bool {
        self.runtime().control().control_session_active()
    }

    /// Notifies when a control request starts or ends and when control starts or ends.
    #[must_use]
    pub fn watch_control_session(&self) -> watch::Receiver<bool> {
        self.runtime().control().watch_control_session()
    }

    /// The sharer allows or declines `viewer`'s waiting control request.
    /// `allow_shortcuts` is per grant and off unless the sharer opts in.
    pub async fn answer_control(
        &self,
        track: TrackKind,
        viewer: StreamPeer,
        allow: bool,
        allow_shortcuts: bool,
    ) -> Result<(), ScreenShareError> {
        self.runtime()
            .answer_control(track, viewer, allow, allow_shortcuts)
            .await
    }

    /// The sharer takes control of its `track` back from `viewer`.
    pub async fn revoke_control(
        &self,
        track: TrackKind,
        viewer: StreamPeer,
    ) -> Result<(), ScreenShareError> {
        self.runtime().revoke_control(track, viewer).await
    }

    /// Ends control on every screen publication: the emergency hotkey, a
    /// screen lock, the app lock.
    pub async fn stop_control_all(&self, reason: ControlEnd) -> Result<(), ScreenShareError> {
        self.runtime()
            .ask(|reply| HubCommand::StopControlAll { reason, reply })
            .await
    }

    /// Asks the publisher of the screen watch `id` follows whether this
    /// device may control it; the answer comes as [`ViewerEvent::Control`].
    pub async fn request_control(&self, id: u64) -> Result<(), ScreenShareError> {
        self.runtime().request_control(id).await
    }

    /// One batch of this device's input while it controls the screen watch
    /// `id` follows, at once: dropped unless control is granted.
    pub fn send_control_input(&self, id: u64, events: Vec<hub_core::video_media::ControlEvent>) {
        self.runtime().send_control_input(id, events);
    }

    /// This device gives control of the screen watch `id` follows back.
    pub async fn release_control(&self, id: u64) -> Result<(), ScreenShareError> {
        self.runtime().release_control(id).await
    }

    /// Explicit shutdown for a page reset; individual controls always require an ID.
    pub async fn stop_watches(&self) -> Result<(), ScreenShareError> {
        self.runtime()
            .ask(|reply| HubCommand::StopWatches {
                end: WatchEnd::Stopped,
                reply,
            })
            .await
    }

    /// Takes `settings` from now on, in this call and the next.
    pub fn set_relay_settings(&self, settings: RelaySettings) {
        self.runtime().set_relay_settings(settings);
    }

    #[must_use]
    pub fn relay_settings(&self) -> RelaySettings {
        lock(&self.runtime().relay).settings
    }

    /// The upload the hub last measured on this device, `None` until it has.
    #[must_use]
    pub(crate) fn measured_upload_bps(&self) -> Option<u64> {
        lock(&self.runtime().relay).last_admission_bps
    }

    /// Plays the sound of every stream this device watches at `volume`,
    /// apart from every person's voice, from the next 20 ms on.
    pub fn set_stream_volume(&self, volume: PeerVolume) {
        self.runtime().stream_audio.set_volume(volume);
    }

    #[must_use]
    pub fn stream_volume(&self) -> PeerVolume {
        self.runtime().stream_audio.volume()
    }

    /// The app locks (T30): stops the share and the watch. Returns what it
    /// stopped, for the notice shown after unlock.
    pub async fn lock_stop(&self) -> LockStopped {
        self.runtime().lock_stop().await
    }

    /// Screen sharing in this device's call now.
    #[must_use]
    pub fn state(&self) -> ScreenShareState {
        self.runtime().state.borrow().clone()
    }

    /// Follows [`Self::state`]: the value moves only when it changes.
    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<ScreenShareState> {
        self.runtime().state.subscribe()
    }
}
