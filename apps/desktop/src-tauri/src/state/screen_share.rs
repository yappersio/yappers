//! Screen sharing's state (T13, SS3, `docs/design/screen-share.md`): the
//! bridge between the webview and hub-app's screen share -- going live with
//! frames the webview encoded and, where the platform captures it, the
//! system's sound, watching a stream the webview decodes, this device's
//! "Help relay calls and streams" choice and stream volume, and the host's say over
//! the webview's screen capture.
//!
//! ## Sharing
//!
//! The webview captures and encodes (`getDisplayMedia` and WebCodecs) and
//! hands each batch of encoded frames to
//! [`DesktopState::screen_share_push_frames`], one raw invoke per batch
//! (`frame.rs`); the share answers with one outcome per record. What the share
//! tells its sharer -- the targets to encode at, a keyframe to make, notices,
//! the viewers, its end -- goes back on a channel the webview opened for the
//! share (`forward.rs`). A share ends when the webview stops it, when the
//! call ends or the standing falls, and when the app locks; a webview that
//! stops listening ends it too, since nothing would feed it.
//!
//! A share with sound ("Include sound", SS7) runs a capture of what the
//! system plays, less this app's own sound, beside it (`sound.rs`: process
//! loopback on Windows, a Core Audio tap on macOS 14.2 and later); the
//! capture starts before the share goes live, turns on and off with the
//! share's settings, and stops with the share, whichever way it ends.
//!
//! ## Watching
//!
//! The page opens one frames channel for every subscription. Each
//! subscription's info and notices arrive on it as JSON at once, and its
//! frames in batches shared by all subscriptions, in order, whole and checked,
//! for the webview's decoder (`mux.rs`). The page acknowledges batches; a
//! forwarder holds its own subscription's frames back while too many are in
//! unacknowledged batches (`forward.rs`). A camera's forwarder gives up after
//! a few seconds without an acknowledgement; a screen's waits.
//!
//! ## Settings and relaying
//!
//! `screen-share-settings.json` in the data directory holds this device's
//! "Help relay calls and streams" choice, on by default, and its stream volume: how
//! loud the sound of every stream it watches plays, apart from every voice.
//! The choice and privacy mode -- the network's relay-only mode -- go into
//! hub-app's relay settings, which decide whether this device feeds other
//! viewers ([`DesktopState::apply_screen_share_relay_settings`]).
//!
//! ## Capture
//!
//! [`CaptureGate`] lets the webview capture only while a user click armed it
//! (`capture.rs`); `screen_share_commands.rs` hooks it into the webview. On
//! macOS the webview never captures: Rust captures the pictures natively
//! (`native.rs`, SS8) and they reach the share through the same push gate;
//! the share's sound is the same platform capture a webview's share has.
//!
//! ## The app lock
//!
//! Locking the app stops the share, its sound capture first, and the watch
//! ([`DesktopState::screen_share_lock_stop`]), and a locked app starts neither.
//! On macOS the system picker, if one is open, closes as cancelled and the
//! native capture stops before hub-app hears of the lock.

use hub_core::{limits::VIDEO_FRAME_MAX_BYTES, sync::LockExt};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};

use hub_app::{
    EncodedVideoFrame, HubApp, LockStopped, MAX_PEER_GAIN_PERCENT, PeerVolume, PushOutcome,
    RelaySettings, ScreenShareError, ScreenShareState, TrackKind, WatchEnd,
};
use hub_net::EndpointMode;
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, watch};

use super::scoped_spaces::{parse_scoped_channel_id, parse_scoped_room_id};
use super::settings_file::{read_settings_file, write_settings_file};
use super::{DesktopState, DesktopStateError};

mod capture;
mod dto;
mod forward;
mod frame;
mod mux;
pub(crate) use mux::{ChannelSink, FramesMux};
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod native;
mod sound;

pub(crate) use capture::CaptureGate;
#[cfg(desktop)]
pub use dto::ScreenShareControlStateResponse;
use dto::{CaptureDto, ViewerEventDto};
pub use dto::{
    CodecDto, ControlEventInput, DecoderQueueInput, EncoderReportInput, MediaErrorInput,
    MediaStatsInput, PushOutcomeDto, ScreenShareSettingsResponse, ScreenShareStartedResponse,
    ScreenShareStateResponse, ScreenShareStreamersResponse, ScreenShareSubscribedResponse,
    ShareSettingsInput, SharerEventDto, StreamPeerDto, StrokeInputDto, SubscriptionStatusDto,
    TrackDto, WatchWantInput,
};
use forward::{ForwardEnd, FrameAcks, forward_sharer_events, forward_viewer_events};
pub(crate) use forward::{SharerSink, ViewerMessage, ViewerSink};
pub(crate) use frame::FRAME_BATCH_MAX_BYTES;
use frame::{Admission, FrameBatch, FrameHeader, PushGate};
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub use native::{NativeChangeInput, NativePreviewDto, NativeShareInput, NativeUpdateInput};
#[cfg(target_os = "windows")]
pub use native::{NativeSourcesInput, windows::NativeSourceDto};
use sound::{SoundCapture, SoundSupport};

/// Where the settings persist, in the data directory.
const SCREEN_SHARE_SETTINGS_FILE: &str = "screen-share-settings.json";

/// The longest a lock waits for the share and the watch to stop.
const LOCK_STOP_TIMEOUT: Duration = Duration::from_secs(2);

/// Why a screen share command was refused, beside the shared errors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScreenShareErrorKind {
    /// This device is in no call.
    NotInCall,
    /// The standing in the channel is Listen: it may not stream there.
    NoSpeakStanding,
    AlreadyLive,
    NotLive,
    AlreadyWatching,
    NotWatching,
    /// This device holds no link to the sharer.
    SharerUnreachable,
    /// This device blocked the sharer.
    Blocked,
    /// The page holds no frames channel to send a subscription's frames on.
    NoFramesChannel,
    /// A device does not watch its own stream.
    OwnStream,
    /// A size, a frame rate, a volume or a name outside its bounds.
    InvalidSettings,
    /// Sound was asked for where this platform cannot capture it, or its
    /// capture did not start.
    SoundUnavailable,
    /// A frame that is empty, too large, of another codec, or no frame message.
    InvalidFrame,
    /// A request to draw came too soon after the last answer.
    DrawTooSoon,
    /// That viewer has no request to draw waiting.
    NoDrawRequest,
    /// That device does not draw, or the stroke is outside its bounds.
    NotDrawing,
    /// A control request came too soon after the last answer.
    ControlTooSoon,
    /// That viewer has no control request waiting.
    NoControlRequest,
    /// That device does not control the screen.
    NotControlling,
    /// This device cannot inject input here (macOS Accessibility, Wayland).
    ControlUnavailable,
    /// A page media error whose source, name or code is outside its bounds.
    InvalidMediaReport,
    /// A lifecycle stats line whose numbers or words are outside their bounds.
    InvalidStats,
    /// The settings could not be saved.
    SettingsUnavailable,
    /// This system has no native capture (macOS before 14).
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    CaptureUnavailable,
    /// The person closed the system's picker, or the app lock did.
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    CaptureCancelled,
    /// Screen Recording is not allowed for this app.
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    CaptureDenied,
    /// The native capture did not start, or System Settings did not open.
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    CaptureFailed,
}

impl ScreenShareErrorKind {
    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::NotInCall => "screen_share_not_in_call",
            Self::NoSpeakStanding => "screen_share_no_speak_standing",
            Self::AlreadyLive => "screen_share_already_live",
            Self::NotLive => "screen_share_not_live",
            Self::AlreadyWatching => "screen_share_already_watching",
            Self::NotWatching => "screen_share_not_watching",
            Self::SharerUnreachable => "screen_share_sharer_unreachable",
            Self::Blocked => "screen_share_blocked",
            Self::NoFramesChannel => "screen_share_no_frames_channel",
            Self::OwnStream => "screen_share_own_stream",
            Self::InvalidSettings => "screen_share_invalid_settings",
            Self::SoundUnavailable => "screen_share_sound_unavailable",
            Self::InvalidFrame => "screen_share_invalid_frame",
            Self::DrawTooSoon => "screen_share_draw_too_soon",
            Self::NoDrawRequest => "screen_share_no_draw_request",
            Self::NotDrawing => "screen_share_not_drawing",
            Self::ControlTooSoon => "screen_share_control_too_soon",
            Self::NoControlRequest => "screen_share_no_control_request",
            Self::NotControlling => "screen_share_not_controlling",
            Self::ControlUnavailable => "screen_share_control_unavailable",
            Self::InvalidMediaReport => "screen_share_invalid_media_report",
            Self::InvalidStats => "screen_share_invalid_stats",
            Self::SettingsUnavailable => "screen_share_settings_unavailable",
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            Self::CaptureUnavailable => "screen_share_capture_unavailable",
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            Self::CaptureCancelled => "screen_share_capture_cancelled",
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            Self::CaptureDenied => "screen_share_capture_denied",
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            Self::CaptureFailed => "screen_share_capture_failed",
        }
    }
}

/// A hub-app screen share refusal as the desktop reports it.
pub(super) const fn map_screen_share_error(error: ScreenShareError) -> DesktopStateError {
    DesktopStateError::ScreenShare(match error {
        ScreenShareError::NotInCall => ScreenShareErrorKind::NotInCall,
        ScreenShareError::NoSpeakStanding => ScreenShareErrorKind::NoSpeakStanding,
        ScreenShareError::AlreadyLive => ScreenShareErrorKind::AlreadyLive,
        ScreenShareError::NotLive => ScreenShareErrorKind::NotLive,
        ScreenShareError::AlreadyWatching => ScreenShareErrorKind::AlreadyWatching,
        ScreenShareError::NotWatching => ScreenShareErrorKind::NotWatching,
        ScreenShareError::SharerUnreachable => ScreenShareErrorKind::SharerUnreachable,
        ScreenShareError::Blocked => ScreenShareErrorKind::Blocked,
        ScreenShareError::OwnStream => ScreenShareErrorKind::OwnStream,
        ScreenShareError::InvalidSettings => ScreenShareErrorKind::InvalidSettings,
        ScreenShareError::InvalidFrame => ScreenShareErrorKind::InvalidFrame,
        ScreenShareError::DrawTooSoon => ScreenShareErrorKind::DrawTooSoon,
        ScreenShareError::NoDrawRequest => ScreenShareErrorKind::NoDrawRequest,
        ScreenShareError::NotDrawing => ScreenShareErrorKind::NotDrawing,
        ScreenShareError::ControlTooSoon => ScreenShareErrorKind::ControlTooSoon,
        ScreenShareError::NoControlRequest => ScreenShareErrorKind::NoControlRequest,
        ScreenShareError::NotControlling => ScreenShareErrorKind::NotControlling,
        ScreenShareError::ControlUnavailable => ScreenShareErrorKind::ControlUnavailable,
    })
}

/// A chat-lock session refuses a new grant; declining is always allowed.
#[must_use]
pub(super) const fn control_answer_blocked(chat_lock_open: bool, allow: bool) -> bool {
    chat_lock_open && allow
}

const fn invalid_frame() -> DesktopStateError {
    DesktopStateError::ScreenShare(ScreenShareErrorKind::InvalidFrame)
}

const fn settings_unavailable() -> DesktopStateError {
    DesktopStateError::ScreenShare(ScreenShareErrorKind::SettingsUnavailable)
}

/// What the push gate says to do with one frame before its payload is
/// copied.
enum FramePlan {
    Stale,
    Skip,
    Take,
}

/// Runs `header`'s gate, without touching its payload.
fn plan_frame(publish: &mut BTreeMap<TrackKind, PublishSlot>, header: &FrameHeader) -> FramePlan {
    let Some(slot) = publish.get_mut(&header.track) else {
        return FramePlan::Stale;
    };
    let Some(gate) = slot.gate_mut(header.encoding) else {
        return FramePlan::Stale;
    };
    match gate.admit(header) {
        Admission::Stale => FramePlan::Stale,
        Admission::Skip => FramePlan::Skip,
        Admission::Take => FramePlan::Take,
    }
}

/// A frame the gate admitted did not reach the share: hold every later one
/// of its encoding back to the next keyframe.
fn refuse_frame(publish: &mut BTreeMap<TrackKind, PublishSlot>, header: &FrameHeader) {
    if let Some(gate) = publish
        .get_mut(&header.track)
        .and_then(|slot| slot.gate_mut(header.encoding))
    {
        gate.refused();
    }
}

/// Hands a frame the gate admitted to the share, with its payload.
fn push_taken(
    publish: &mut BTreeMap<TrackKind, PublishSlot>,
    app: &Arc<HubApp>,
    header: &FrameHeader,
    payload: Vec<u8>,
) -> Result<PushOutcomeDto, DesktopStateError> {
    let frame = EncodedVideoFrame {
        track: header.track,
        encoding: header.encoding,
        temporal: header.temporal,
        keyframe: header.keyframe,
        capture_timestamp_us: header.timestamp_us,
        capture_unix_us: header.capture_unix_us,
        codec: header.codec,
        payload,
    };
    match app.screen_share().push_frame(frame) {
        Ok(PushOutcome::Accepted) => Ok(PushOutcomeDto::Accepted),
        Ok(PushOutcome::Dropped) => {
            refuse_frame(publish, header);
            Ok(PushOutcomeDto::Dropped)
        }
        Err(error) => {
            refuse_frame(publish, header);
            Err(map_screen_share_error(error))
        }
    }
}

/// Hands the publication in `publish` for `header.track` one frame, through
/// that encoding's push gate, and says what became of it: a frame the share
/// refused holds back the frames up to the next keyframe. The native capture
/// calls it with a whole payload; the webview's batch plans first and copies
/// only a frame it takes.
#[cfg(any(target_os = "macos", target_os = "windows"))]
fn push_into(
    publish: &mut BTreeMap<TrackKind, PublishSlot>,
    app: &Arc<HubApp>,
    header: &FrameHeader,
    payload: Vec<u8>,
) -> Result<PushOutcomeDto, DesktopStateError> {
    match plan_frame(publish, header) {
        FramePlan::Stale => Ok(PushOutcomeDto::Stale),
        FramePlan::Skip => Ok(PushOutcomeDto::Dropped),
        FramePlan::Take => push_taken(publish, app, header, payload),
    }
}

/// The relay settings of a saved "Help relay calls and streams" choice and the network's
/// mode: privacy mode is the relay-only mode, and what the upload carries stays
/// as `current` has it.
fn relay_settings_for(
    help_relay: bool,
    mode: EndpointMode,
    current: RelaySettings,
) -> RelaySettings {
    RelaySettings {
        help_relay,
        privacy_mode: mode == EndpointMode::RelayOnly,
        ..current
    }
}

/// What persists of screen sharing (see the module doc).
/// Deliberately tolerant: a missing field is its default and an unknown key is ignored, so
/// adding a setting never resets the others.
#[derive(Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct ScreenShareSettingsFile {
    help_relay: bool,
    stream_volume: StreamVolumeFile,
    /// The built-in (native) capture on Windows; off shares through the
    /// page's capture (a machine where the native one fails).
    native_capture: bool,
}

impl Default for ScreenShareSettingsFile {
    fn default() -> Self {
        Self {
            help_relay: true,
            stream_volume: StreamVolumeFile::default(),
            native_capture: true,
        }
    }
}

/// The stream volume as it persists: a gain in percent, as sent at 100, and
/// a local mute.
/// Deliberately tolerant: a missing field is its default and an unknown key is ignored, so
/// adding a setting never resets the others.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct StreamVolumeFile {
    gain_percent: u16,
    muted: bool,
}

impl Default for StreamVolumeFile {
    fn default() -> Self {
        Self::of(PeerVolume::default())
    }
}

impl StreamVolumeFile {
    const fn of(volume: PeerVolume) -> Self {
        Self {
            gain_percent: volume.gain_percent,
            muted: volume.muted,
        }
    }

    /// The volume it holds, a gain past the most held to it.
    fn volume(self) -> PeerVolume {
        PeerVolume {
            gain_percent: self.gain_percent.min(MAX_PEER_GAIN_PERCENT),
            muted: self.muted,
        }
    }
}

/// One track's live publication: the order and the chain of each encoding's
/// pushed frames, and the capture of its sound while it carries sound -- or,
/// on macOS, the native capture of its pictures and sound, which stops when
/// the slot is emptied. A screen has encoding 0 and may carry sound; a camera
/// has encodings 0 and 1 and never carries sound.
struct PublishSlot {
    /// The gates of encoding 0 (main) and 1 (a camera's low one). The slot
    /// has both for a camera; a screen only ever admits encoding 0.
    gates: [PushGate; 2],
    sound: Option<SoundCapture>,
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    native: Option<native::NativeSlot>,
}

impl PublishSlot {
    fn new(generation: u64) -> Self {
        Self {
            gates: [PushGate::new(generation), PushGate::new(generation)],
            sound: None,
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            native: None,
        }
    }

    const fn generation(&self) -> u64 {
        self.gates[0].generation()
    }

    fn gate_mut(&mut self, encoding: u8) -> Option<&mut PushGate> {
        self.gates.get_mut(usize::from(encoding))
    }
}

/// A stream this device watches, keyed by the host-made subscription: the
/// count of frames it confirmed, the ask it last sent, and the way to stop the
/// forwarder.
struct WatchSlot {
    /// hub-app's id of the watch.
    id: u64,
    sink: ViewerSink,
    cancel: Arc<Notify>,
    ask: hub_app::WatchAsk,
}

/// This desktop's screen sharing (see the module doc), held by
/// [`DesktopState`].
pub(super) struct DesktopScreenShare {
    path: PathBuf,
    help_relay: AtomicBool,
    /// The built-in capture is on (Windows' switch; always on elsewhere).
    native_capture: AtomicBool,
    stream_volume: Mutex<PeerVolume>,
    /// Each live publication, by track. Starting or stopping one track never
    /// touches the other's slot.
    publish: Mutex<BTreeMap<TrackKind, PublishSlot>>,
    watch: Mutex<BTreeMap<u32, WatchSlot>>,
    /// The page's one frames channel, opened once; opening it again ends the
    /// old one and every subscription on it.
    frames: Mutex<Option<Arc<FramesMux>>>,
    /// The number the next subscription gets; 0 is the pushed-frame
    /// subscription, so this starts at 1.
    next_subscription: AtomicU32,
    capture: Arc<CaptureGate>,
    sound: Arc<SoundSupport>,
    /// The native capture, where the system has one; set once, at the open
    /// (in the tests, by a test).
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    native: std::sync::OnceLock<native::NativeCapturer>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock_unpoisoned()
}

impl DesktopScreenShare {
    /// The settings read back from `data_dir`; a file that does not read is
    /// logged and the defaults are used, never fatal. The stream volume is
    /// the opener's to hand to hub-app ([`Self::stream_volume`]).
    pub(super) fn open(data_dir: &Path) -> Self {
        let path = data_dir.join(SCREEN_SHARE_SETTINGS_FILE);
        let settings = match read_settings_file::<ScreenShareSettingsFile>(&path) {
            Ok(settings) => settings.unwrap_or_default(),
            Err(error) => {
                eprintln!("Hub desktop screen share settings unreadable, defaults used: {error}");
                ScreenShareSettingsFile::default()
            }
        };
        let screen = Self {
            path,
            help_relay: AtomicBool::new(settings.help_relay),
            native_capture: AtomicBool::new(settings.native_capture),
            stream_volume: Mutex::new(settings.stream_volume.volume()),
            publish: Mutex::new(BTreeMap::new()),
            watch: Mutex::new(BTreeMap::new()),
            frames: Mutex::new(None),
            next_subscription: AtomicU32::new(1),
            capture: Arc::new(CaptureGate::default()),
            sound: Arc::new(SoundSupport::system()),
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            native: native::NativeCapturer::system().map_or_else(Default::default, From::from),
        };
        // macOS's probe asks the system's version only: asked at once, the
        // first Go Live already offers sound.
        #[cfg(target_os = "macos")]
        let _ = screen.sound.available();
        screen
    }

    /// How this device captures the screen: natively, in the webview behind
    /// its guard, or not at all.
    fn capture_kind(&self) -> CaptureDto {
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        if self.native.get().is_some() && self.native_capture() {
            return CaptureDto::Native;
        }
        if self.capture.webview_capture() {
            CaptureDto::Webview
        } else {
            CaptureDto::None
        }
    }

    /// Whether the built-in capture is on.
    fn native_capture(&self) -> bool {
        self.native_capture.load(Ordering::Acquire)
    }

    /// Settings > Voice's switch of the built-in capture: `Some(on)` where
    /// there is one to switch (Windows with a native capture), else `None`.
    fn native_capture_switch(&self) -> Option<bool> {
        #[cfg(target_os = "windows")]
        if self.native.get().is_some() {
            return Some(self.native_capture());
        }
        None
    }

    fn help_relay(&self) -> bool {
        self.help_relay.load(Ordering::Acquire)
    }

    /// How loud every stream this device watches plays.
    pub(super) fn stream_volume(&self) -> PeerVolume {
        *lock(&self.stream_volume)
    }

    /// Imports a salvaged file through this owner's typed reader and save path; whether it did.
    pub(super) fn import_salvaged(&self, from: &Path) -> bool {
        let Ok(Some(settings)) = read_settings_file::<ScreenShareSettingsFile>(from) else {
            return false;
        };
        self.native_capture
            .store(settings.native_capture, Ordering::Release);
        self.save(settings.help_relay, settings.stream_volume.volume())
            .is_ok()
    }

    /// Persists "Help relay calls and streams" and the stream volume, and makes them
    /// current.
    fn save(&self, help_relay: bool, stream_volume: PeerVolume) -> Result<(), DesktopStateError> {
        let settings = ScreenShareSettingsFile {
            help_relay,
            stream_volume: StreamVolumeFile::of(stream_volume),
            native_capture: self.native_capture(),
        };
        write_settings_file(&self.path, &settings).map_err(|_| settings_unavailable())?;
        self.help_relay.store(help_relay, Ordering::Release);
        *lock(&self.stream_volume) = stream_volume;
        Ok(())
    }

    /// The publication of `track` numbered `generation` is over: its slot is
    /// emptied, and its sound capture -- or its native capture -- stops, once
    /// the map's lock is let go. Whether it was still held.
    fn finish_publication(&self, track: TrackKind, generation: u64) -> bool {
        let mut publish = lock(&self.publish);
        if publish
            .get(&track)
            .is_some_and(|slot| slot.generation() == generation)
        {
            // Dropped at the return, after the lock.
            let _finished = publish.remove(&track);
            drop(publish);
            return true;
        }
        false
    }

    /// The generation the live publication of `track` holds, if any.
    fn publication(&self, track: TrackKind) -> Option<u64> {
        lock(&self.publish).get(&track).map(PublishSlot::generation)
    }

    /// The watch on `channel` is over: its slot is emptied. Whether it was
    /// still held; a watch that replaced it holds the slot.
    fn finish_watch(&self, channel: u32, id: u64) -> bool {
        let mut watches = lock(&self.watch);
        if watches.get(&channel).is_some_and(|slot| slot.id == id) {
            watches.remove(&channel);
            return true;
        }
        false
    }

    fn watch_id(&self, channel: u32) -> Result<u64, DesktopStateError> {
        lock(&self.watch)
            .get(&channel)
            .map(|slot| slot.id)
            .ok_or_else(|| map_screen_share_error(ScreenShareError::NotWatching))
    }
}

impl DesktopState {
    /// The screen share settings, how this device captures the screen, and
    /// whether it can capture the system's sound, which the platform's own
    /// capture does for a webview's capture and a native one alike.
    #[must_use]
    pub fn screen_share_settings(&self) -> ScreenShareSettingsResponse {
        let relay = RelaySettings {
            help_relay: self.screen_share.help_relay(),
            ..self.app.screen_share().relay_settings()
        };
        let capture = self.screen_share.capture_kind();
        let stream_audio = self.screen_share.sound.available();
        ScreenShareSettingsResponse::new(
            relay,
            capture,
            stream_audio,
            self.screen_share.stream_volume(),
            self.screen_share.native_capture_switch(),
        )
    }

    /// Keeps the built-in capture on or off on this device (Windows): off,
    /// the next share captures in the page. A share live now goes on as it is.
    #[cfg(target_os = "windows")]
    pub fn screen_share_set_native_capture(
        &self,
        enabled: bool,
    ) -> Result<ScreenShareSettingsResponse, DesktopStateError> {
        let screen = &self.screen_share;
        let before = screen.native_capture.swap(enabled, Ordering::AcqRel);
        if let Err(error) = screen.save(screen.help_relay(), screen.stream_volume()) {
            screen.native_capture.store(before, Ordering::Release);
            return Err(error);
        }
        Ok(self.screen_share_settings())
    }

    /// Keeps "Help relay calls and streams" as `enabled` on this device, and applies it.
    pub async fn screen_share_set_help_relay(
        &self,
        enabled: bool,
    ) -> Result<ScreenShareSettingsResponse, DesktopStateError> {
        let screen = &self.screen_share;
        screen.save(enabled, screen.stream_volume())?;
        self.apply_screen_share_relay_settings().await;
        Ok(self.screen_share_settings())
    }

    /// Keeps the stream volume -- `gain_percent` of the sound as sent, at
    /// most `MAX_PEER_GAIN_PERCENT`, and a mute -- on this device, and plays
    /// every stream this device watches at it from the next 20 ms on.
    pub fn screen_share_set_stream_volume(
        &self,
        gain_percent: u16,
        muted: bool,
    ) -> Result<ScreenShareSettingsResponse, DesktopStateError> {
        if gain_percent > MAX_PEER_GAIN_PERCENT {
            return Err(DesktopStateError::ScreenShare(
                ScreenShareErrorKind::InvalidSettings,
            ));
        }
        let volume = PeerVolume {
            gain_percent,
            muted,
        };
        let screen = &self.screen_share;
        screen.save(screen.help_relay(), volume)?;
        self.app.screen_share().set_stream_volume(volume);
        Ok(self.screen_share_settings())
    }

    /// Hands hub-app the relay settings: the saved choice, and privacy mode
    /// when the network runs relay-only. Runs at start-up and after a change
    /// of either.
    pub(crate) async fn apply_screen_share_relay_settings(&self) {
        let mode = self.network.lock().await.endpoint_mode();
        let share = self.app.screen_share();
        share.set_relay_settings(relay_settings_for(
            self.screen_share.help_relay(),
            mode,
            share.relay_settings(),
        ));
    }

    /// Screen sharing in this device's call now.
    #[must_use]
    pub fn screen_share_state(&self) -> ScreenShareStateResponse {
        ScreenShareStateResponse::of(&self.app.screen_share().state())
    }

    /// Follows [`Self::screen_share_state`].
    pub(crate) fn subscribe_screen_share(&self) -> watch::Receiver<ScreenShareState> {
        self.app.screen_share().subscribe()
    }

    /// Who shares their screen in a voice channel: the LIVE badge every
    /// reader of the channel shows, in the channel or not.
    pub fn screen_share_streamers(
        &self,
        space_id: String,
        channel_id: String,
    ) -> Result<ScreenShareStreamersResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        Ok(ScreenShareStreamersResponse::of(
            self.app.scoped_rooms().voice_streamers(room_id, channel_id),
        ))
    }

    /// The gate the platform hook of the webview's capture asks.
    #[cfg(any(target_os = "windows", target_os = "linux", test))]
    pub(crate) fn screen_share_capture_gate(&self) -> Arc<CaptureGate> {
        Arc::clone(&self.screen_share.capture)
    }

    /// The page is about to call `getDisplayMedia` for a click of the user's:
    /// the next capture the webview starts is allowed. Refused while the app
    /// is locked.
    #[cfg_attr(target_os = "android", allow(dead_code))]
    pub fn screen_share_arm_capture(&self) -> Result<(), DesktopStateError> {
        self.require_app_unlocked()?;
        self.screen_share.capture.arm(Instant::now());
        Ok(())
    }

    /// The page's `getDisplayMedia` settled: no capture is expected.
    #[cfg_attr(target_os = "android", allow(dead_code))]
    pub fn screen_share_disarm_capture(&self) {
        self.screen_share.capture.disarm();
    }

    /// Goes live on `track` in the call this device is in (see the module
    /// doc), telling `sink` what the share tells its sharer. Refused while the
    /// app is locked, and with sound where this platform cannot capture it;
    /// the sound's capture runs before the share goes live, and stops if it
    /// does not.
    pub(crate) async fn screen_share_start(
        &self,
        track: TrackDto,
        settings: ShareSettingsInput,
        sink: SharerSink,
    ) -> Result<ScreenShareStartedResponse, DesktopStateError> {
        self.require_app_unlocked()?;
        let track = track.into_hub();
        let settings = settings.into_hub(track)?;
        let sound = if settings.stream.audio {
            Some(SoundCapture::start(&self.screen_share.sound, &self.app).await?)
        } else {
            None
        };
        let share = self.app.screen_share();
        let session = share
            .start(settings)
            .await
            .map_err(map_screen_share_error)?;
        let generation = session.generation;
        let mut slot = PublishSlot::new(generation);
        slot.sound = sound;
        lock(&self.screen_share.publish).insert(track, slot);
        let screen = Arc::clone(&self.screen_share);
        let app = Arc::clone(&self.app);
        tokio::spawn(async move {
            let end = forward_sharer_events(session.events, &sink).await;
            // Nothing feeds a share whose webview is gone.
            if screen.finish_publication(track, generation) && end == ForwardEnd::SinkClosed {
                let _ = app.screen_share().stop(track).await;
            }
        });
        // The app locked between the check and the start: the share ends,
        // its sound first.
        if self.app_locked() == Some(true) {
            self.screen_share_lock_stop().await;
            return Err(DesktopStateError::AppLock(super::AppLockErrorKind::Locked));
        }
        Ok(ScreenShareStartedResponse::of(generation))
    }

    /// Hands one batch of frames the encoder made (see `frame.rs`) and says
    /// what became of each record, in order. A malformed batch, a malformed
    /// frame in it, or a frame past [`VIDEO_FRAME_MAX_BYTES`] is refused
    /// whole. A payload is copied only for a record the gate takes.
    pub fn screen_share_push_frames(
        &self,
        message: &[u8],
    ) -> Result<Vec<PushOutcomeDto>, DesktopStateError> {
        let batch = FrameBatch::parse(message).map_err(|_| invalid_frame())?;
        let mut frames = Vec::with_capacity(batch.records.len());
        for record in &batch.records {
            let (header, payload) =
                FrameHeader::parse(record.message).map_err(|_| invalid_frame())?;
            if payload.len() > VIDEO_FRAME_MAX_BYTES {
                return Err(invalid_frame());
            }
            frames.push((header, payload));
        }
        let mut publish = lock(&self.screen_share.publish);
        let mut outcomes = Vec::with_capacity(frames.len());
        for (header, payload) in frames {
            let outcome = match plan_frame(&mut publish, &header) {
                FramePlan::Stale => PushOutcomeDto::Stale,
                FramePlan::Skip => PushOutcomeDto::Dropped,
                FramePlan::Take => push_taken(&mut publish, &self.app, &header, payload.to_vec())?,
            };
            outcomes.push(outcome);
        }
        Ok(outcomes)
    }

    /// The sharer changed the quality of `track`, or what the encoder
    /// produces, or turned its sound on or off: a capture of the system's
    /// sound starts first, or the running one stops first. Refused with sound
    /// where this platform cannot capture it.
    pub async fn screen_share_update(
        &self,
        track: TrackDto,
        settings: ShareSettingsInput,
    ) -> Result<(), DesktopStateError> {
        let track = track.into_hub();
        let settings = settings.into_hub(track)?;
        let held = lock(&self.screen_share.publish)
            .get(&track)
            .map(|slot| (slot.generation(), slot.sound.is_some()));
        let generation = held.map(|(generation, _)| generation).unwrap_or(0);
        let started = match held {
            Some((generation, false)) if settings.stream.audio => Some((
                generation,
                SoundCapture::start(&self.screen_share.sound, &self.app).await?,
            )),
            Some((_, true)) if !settings.stream.audio => {
                if let Some(slot) = lock(&self.screen_share.publish)
                    .get_mut(&track)
                    .filter(|slot| slot.generation() == generation)
                {
                    slot.sound = None;
                }
                None
            }
            _ => None,
        };
        self.app
            .screen_share()
            .update_share(track, generation, settings)
            .await
            .map_err(map_screen_share_error)?;
        // The capture joins its share only while that share is still held.
        if let Some((generation, capture)) = started
            && let Some(slot) = lock(&self.screen_share.publish)
                .get_mut(&track)
                .filter(|slot| slot.generation() == generation)
        {
            slot.sound = Some(capture);
        }
        Ok(())
    }

    /// Stops the publication of `track`. Frames pushed after it are turned
    /// back as stale.
    pub async fn screen_share_stop(&self, track: TrackDto) -> Result<(), DesktopStateError> {
        let track = track.into_hub();
        let held = self.screen_share.publication(track);
        self.app
            .screen_share()
            .stop(track)
            .await
            .map_err(map_screen_share_error)?;
        if let Some(generation) = held {
            self.screen_share.finish_publication(track, generation);
        }
        Ok(())
    }

    /// Stops every live publication of this device, each by its track. Used
    /// where one call must end this device's media as a whole.
    #[cfg(any(target_os = "android", target_os = "ios", test))]
    pub(crate) async fn screen_share_stop_all(&self) -> Result<(), DesktopStateError> {
        let tracks: Vec<TrackKind> = lock(&self.screen_share.publish).keys().copied().collect();
        for track in tracks {
            self.screen_share_stop(TrackDto::of(track).unwrap_or(TrackDto::Screen))
                .await?;
        }
        Ok(())
    }

    /// The page opens its one frames channel: every subscription's events
    /// and frames go there, and the page acknowledges batches on it. Opening
    /// it again (a page reload) ends the old one and every subscription on
    /// it.
    pub async fn screen_share_open_frames(&self, sink: ChannelSink) {
        let mux = Arc::new(FramesMux::open(sink));
        let old = lock(&self.screen_share.frames).replace(mux);
        drop(old);
        let watches = std::mem::take(&mut *lock(&self.screen_share.watch));
        for (_, slot) in watches {
            slot.cancel.notify_one();
        }
        // The hub's watches belonged to the old page too.
        let _ = self.app.screen_share().stop_watches().await;
    }

    fn frames_mux(&self) -> Result<Arc<FramesMux>, DesktopStateError> {
        lock(&self.screen_share.frames)
            .clone()
            .filter(|mux| !mux.is_closed())
            .ok_or(DesktopStateError::ScreenShare(
                ScreenShareErrorKind::NoFramesChannel,
            ))
    }

    /// Subscribes to `sharer`'s `track` under a host-made number. `want` is
    /// the encoding, temporal limit and tile height the stage asks for;
    /// `h264_level` is the highest H.264 level this device decodes. Refused
    /// with `screen_share_no_frames_channel` until the page opened the
    /// channel.
    pub(crate) async fn screen_share_subscribe(
        &self,
        sharer: StreamPeerDto,
        track: TrackDto,
        want: WatchWantInput,
        decoders: &[CodecDto],
        h264_level: u8,
    ) -> Result<ScreenShareSubscribedResponse, DesktopStateError> {
        self.require_app_unlocked()?;
        let sharer = sharer.into_hub()?;
        let mux = self.frames_mux()?;
        let track = track.into_hub();
        let ask = want.into_hub(h264_level)?;
        let subscription = self
            .screen_share
            .next_subscription
            .fetch_add(1, Ordering::AcqRel)
            .max(1);
        let session = self
            .app
            .screen_share()
            .watch(sharer, track, dto::decoders_of(decoders), ask)
            .await
            .map_err(map_screen_share_error)?;
        let id = session.id;
        let (acks, acked) = FrameAcks::new();
        let cancel = Arc::new(Notify::new());
        let sink = mux.sink();
        lock(&self.screen_share.watch).insert(
            subscription,
            WatchSlot {
                id,
                sink: Arc::clone(&sink),
                cancel: Arc::clone(&cancel),
                ask,
            },
        );
        mux.register(subscription, acks);
        let screen = Arc::clone(&self.screen_share);
        let app = Arc::clone(&self.app);
        tokio::spawn(async move {
            let end =
                forward_viewer_events(subscription, session.events, &sink, acked, &cancel, track)
                    .await;
            mux.retire(subscription);
            screen.finish_watch(subscription, id);
            // Cancellation belongs to this accepted ID, even if its slot was retired already.
            if end != ForwardEnd::Ended {
                let _ = app.screen_share().unwatch(id).await;
            }
        });
        if self.app_locked() == Some(true) {
            self.screen_share_lock_stop().await;
            return Err(DesktopStateError::AppLock(super::AppLockErrorKind::Locked));
        }
        Ok(ScreenShareSubscribedResponse { subscription })
    }

    /// The stage changed: another encoding, another temporal limit or size,
    /// or hidden (`encoding: null` keeps the subscription's place and sends no
    /// video).
    pub async fn screen_share_set_subscription(
        &self,
        subscription: u32,
        want: WatchWantInput,
    ) -> Result<(), DesktopStateError> {
        let (id, ask) = {
            let mut watches = lock(&self.screen_share.watch);
            let slot = watches
                .get_mut(&subscription)
                .ok_or_else(|| map_screen_share_error(ScreenShareError::NotWatching))?;
            slot.ask = want.into_hub(slot.ask.h264_level)?;
            (slot.id, slot.ask)
        };
        self.app
            .screen_share()
            .set_watch_ask(id, ask)
            .await
            .map_err(map_screen_share_error)
    }

    pub async fn screen_share_request_keyframe(
        &self,
        subscription: u32,
    ) -> Result<(), DesktopStateError> {
        self.app
            .screen_share()
            .request_keyframe(self.screen_share.watch_id(subscription)?)
            .await
            .map_err(map_screen_share_error)
    }

    /// The sharer allows or declines `viewer`'s request to draw on its
    /// screen.
    pub async fn screen_share_answer_draw(
        &self,
        viewer: StreamPeerDto,
        allow: bool,
    ) -> Result<(), DesktopStateError> {
        self.app
            .screen_share()
            .answer_draw(TrackKind::SCREEN, viewer.into_hub()?, allow)
            .await
            .map_err(map_screen_share_error)
    }

    /// The sharer takes drawing on its screen back from `viewer`.
    pub async fn screen_share_revoke_draw(
        &self,
        viewer: StreamPeerDto,
    ) -> Result<(), DesktopStateError> {
        self.app
            .screen_share()
            .revoke_draw(TrackKind::SCREEN, viewer.into_hub()?)
            .await
            .map_err(map_screen_share_error)
    }

    /// Asks the sharer of the screen this subscription watches whether this
    /// device may draw on it.
    pub async fn screen_share_request_draw(
        &self,
        subscription: u32,
    ) -> Result<(), DesktopStateError> {
        self.app
            .screen_share()
            .request_draw(self.screen_share.watch_id(subscription)?)
            .await
            .map_err(map_screen_share_error)
    }

    /// One batch of a stroke this device draws on the screen this
    /// subscription watches; dropped unless drawing is allowed.
    pub fn screen_share_send_stroke(
        &self,
        subscription: u32,
        stroke: StrokeInputDto,
    ) -> Result<(), DesktopStateError> {
        let id = self.screen_share.watch_id(subscription)?;
        self.app.screen_share().send_stroke(id, stroke.into_hub()?);
        Ok(())
    }

    /// Ends remote control on this device's screen: the Stop pill, the
    /// emergency hotkey, a screen lock or the app lock. Content-free log
    /// only; the hub writes it.
    pub async fn screen_share_stop_control(
        &self,
        reason: hub_app::ControlEnd,
    ) -> Result<(), DesktopStateError> {
        self.app
            .screen_share()
            .stop_control_all(reason)
            .await
            .map_err(map_screen_share_error)
    }

    /// The sharer allows or declines `viewer`'s control request; the
    /// shortcuts opt-in is per grant and off unless chosen. A chat-lock
    /// session already ends control, so it never starts a new grant.
    pub async fn screen_share_answer_control(
        &self,
        viewer: StreamPeerDto,
        allow: bool,
        allow_shortcuts: bool,
    ) -> Result<(), DesktopStateError> {
        self.require_app_unlocked()?;
        if control_answer_blocked(self.chat_lock_session_open(), allow) {
            return Err(DesktopStateError::ScreenShare(
                ScreenShareErrorKind::ControlUnavailable,
            ));
        }
        self.app
            .screen_share()
            .answer_control(
                TrackKind::SCREEN,
                viewer.into_hub()?,
                allow,
                allow_shortcuts,
            )
            .await
            .map_err(map_screen_share_error)
    }

    /// The sharer takes control back from `viewer`. It only takes power
    /// away, so the app lock never refuses it (`ALLOWED_WHILE_LOCKED`).
    pub async fn screen_share_revoke_control(
        &self,
        viewer: StreamPeerDto,
    ) -> Result<(), DesktopStateError> {
        self.app
            .screen_share()
            .revoke_control(TrackKind::SCREEN, viewer.into_hub()?)
            .await
            .map_err(map_screen_share_error)
    }

    /// Asks the sharer of the screen this subscription watches whether this
    /// device may control it.
    pub async fn screen_share_request_control(
        &self,
        subscription: u32,
    ) -> Result<(), DesktopStateError> {
        self.require_app_unlocked()?;
        self.app
            .screen_share()
            .request_control(self.screen_share.watch_id(subscription)?)
            .await
            .map_err(map_screen_share_error)
    }

    /// One batch of this device's input while it controls the screen this
    /// subscription watches.
    pub fn screen_share_send_control_input(
        &self,
        subscription: u32,
        events: Vec<hub_core::video_media::ControlEvent>,
    ) -> Result<(), DesktopStateError> {
        self.require_app_unlocked()?;
        let id = self.screen_share.watch_id(subscription)?;
        self.app.screen_share().send_control_input(id, events);
        Ok(())
    }

    /// This device gives control of the screen this subscription watches
    /// back. Like a revoke, the app lock never refuses it.
    pub async fn screen_share_release_control(
        &self,
        subscription: u32,
    ) -> Result<(), DesktopStateError> {
        self.app
            .screen_share()
            .release_control(self.screen_share.watch_id(subscription)?)
            .await
            .map_err(map_screen_share_error)
    }

    /// The page shares a monitor: its real bounds go to the control guard.
    /// `None` (a window share, an unknown monitor) refuses control.
    #[cfg(desktop)]
    pub fn screen_share_set_control_monitor(&self, monitor: Option<hub_app::MonitorRect>) {
        self.app.screen_share().set_control_monitor(monitor);
    }

    /// Whether this device can inject remote input here now.
    #[cfg(desktop)]
    #[must_use]
    pub fn screen_share_control_availability(&self) -> hub_app::ControlAvailability {
        self.app.screen_share().control_availability()
    }

    /// The stream this subscription watches, as the host sees it now.
    pub async fn screen_share_subscription_status(
        &self,
        subscription: u32,
    ) -> Result<SubscriptionStatusDto, DesktopStateError> {
        let id = self.screen_share.watch_id(subscription)?;
        let status = self
            .app
            .screen_share()
            .watch_status(id)
            .await
            .ok_or_else(|| map_screen_share_error(ScreenShareError::NotWatching))?;
        Ok(SubscriptionStatusDto::of(status))
    }

    /// Acknowledges every batch up to `batch`, and carries each
    /// subscription's decoder numbers for the viewer report.
    pub fn screen_share_ack_frames(&self, batch: u32, queues: &[DecoderQueueInput]) {
        let Some(mux) = lock(&self.screen_share.frames).clone() else {
            return;
        };
        {
            let watches = lock(&self.screen_share.watch);
            for queue in queues {
                if let Some(slot) = watches.get(&queue.subscription) {
                    self.app.screen_share().report_decoder_queue(
                        slot.id,
                        queue.queued,
                        queue.decoded,
                    );
                }
            }
        }
        mux.ack(batch);
    }

    pub async fn screen_share_unsubscribe(
        &self,
        subscription: u32,
    ) -> Result<(), DesktopStateError> {
        let slot = lock(&self.screen_share.watch)
            .remove(&subscription)
            .ok_or_else(|| map_screen_share_error(ScreenShareError::NotWatching))?;
        slot.cancel.notify_one();
        if let Some(mux) = lock(&self.screen_share.frames).clone() {
            mux.retire(subscription);
        }
        self.app
            .screen_share()
            .unwatch(slot.id)
            .await
            .map_err(map_screen_share_error)
    }

    pub async fn screen_share_unsubscribe_all(&self) -> Result<(), DesktopStateError> {
        let watches = std::mem::take(&mut *lock(&self.screen_share.watch));
        let mux = lock(&self.screen_share.frames).clone();
        for (subscription, slot) in watches {
            if let Some(mux) = mux.as_ref() {
                mux.retire(subscription);
            }
            slot.cancel.notify_one();
        }
        self.app
            .screen_share()
            .stop_watches()
            .await
            .map_err(map_screen_share_error)
    }

    /// The app locks (T30): a locked app keeps neither broadcasting nor
    /// showing a stream. The sound capture stops at once, and the share's slot
    /// goes whatever captured it (the native picker or the webview's), so a
    /// frame pushed after the lock is stale: an app lock never keeps showing
    /// the user's screen to others. Both ended events reach the webview, which
    /// says so after the unlock.
    ///
    /// Bounded by [`LOCK_STOP_TIMEOUT`]: a lock is never held up.
    pub async fn screen_share_lock_stop(&self) -> LockStopped {
        let watches = std::mem::take(&mut *lock(&self.screen_share.watch));
        let mux = lock(&self.screen_share.frames).clone();
        for (subscription, slot) in watches {
            (slot.sink)(
                subscription,
                ViewerMessage::Event(ViewerEventDto::ended(WatchEnd::AppLocked)),
            );
            slot.cancel.notify_one();
            if let Some(mux) = mux.as_ref() {
                mux.retire(subscription);
            }
        }
        // An open picker closes and the native capture stops first; then
        // every publication goes, whichever track: its sound stops with its
        // slot, and a frame pushed after the lock is stale.
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        self.screen_share.stop_native_capture();
        let publications = std::mem::take(&mut *lock(&self.screen_share.publish));
        drop(publications);
        tokio::time::timeout(LOCK_STOP_TIMEOUT, self.app.screen_share().lock_stop())
            .await
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests;
