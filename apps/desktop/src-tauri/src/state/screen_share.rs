//! Screen sharing's state (T13, SS3, `docs/design/screen-share.md`): the
//! bridge between the webview and hub-app's screen share -- going live with
//! frames the webview encoded, watching a stream the webview decodes, this
//! device's "Help relay streams" choice, and the host's say over the webview's
//! screen capture.
//!
//! ## Sharing
//!
//! The webview captures and encodes (`getDisplayMedia` and WebCodecs) and
//! hands each encoded frame to [`DesktopState::screen_share_push_frame`], one
//! raw invoke each (`frame.rs`); the share answers at once. What the share
//! tells its sharer -- the targets to encode at, a keyframe to make, notices,
//! the viewers, its end -- goes back on a channel the webview opened for the
//! share (`forward.rs`). A share ends when the webview stops it, when the
//! call ends or the standing falls, and when the app locks; a webview that
//! stops listening ends it too, since nothing would feed it.
//!
//! ## Watching
//!
//! A watch opens a channel of its own. The stream's info and notices arrive
//! on it as JSON, and each frame as bytes -- in order, whole and checked --
//! for the webview's decoder. The webview counts the frames it received back
//! to the forwarder, which holds frames back while too many are on their way
//! (`forward.rs`). A viewer watches one stream at a time.
//!
//! ## Settings and relaying
//!
//! `screen-share-settings.json` in the data directory holds this device's
//! "Help relay streams" choice, on by default. The choice and privacy mode --
//! the network's relay-only mode -- go into hub-app's relay settings, which
//! decide whether this device feeds other viewers
//! ([`DesktopState::apply_screen_share_relay_settings`]).
//!
//! ## Capture
//!
//! [`CaptureGate`] lets the webview capture only while a user click armed it
//! (`capture.rs`); `screen_share_commands.rs` hooks it into the webview.
//!
//! ## The app lock
//!
//! Locking the app stops the share and the watch
//! ([`DesktopState::screen_share_lock_stop`]), and a locked app starts neither.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use hub_app::{
    EncodedVideoFrame, LockStopped, PushOutcome, RelaySettings, ScreenShareError, ScreenShareState,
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

pub(crate) use capture::CaptureGate;
pub use dto::{
    CodecDto, PushOutcomeDto, ScreenShareSettingsResponse, ScreenShareStartedResponse,
    ScreenShareStateResponse, ScreenShareStreamersResponse, ShareSettingsInput, SharerEventDto,
    StreamPeerDto,
};
use forward::{ForwardEnd, FrameAcks, forward_sharer_events, forward_viewer_events};
pub(crate) use forward::{SharerSink, ViewerMessage, ViewerSink};
use frame::{Admission, FrameHeader, PushGate};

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
    /// A device does not watch its own stream.
    OwnStream,
    /// A size, a frame rate or a name outside its bounds.
    InvalidSettings,
    /// A frame that is empty, too large, of another codec, or no frame message.
    InvalidFrame,
    /// The settings could not be saved.
    SettingsUnavailable,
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
            Self::OwnStream => "screen_share_own_stream",
            Self::InvalidSettings => "screen_share_invalid_settings",
            Self::InvalidFrame => "screen_share_invalid_frame",
            Self::SettingsUnavailable => "screen_share_settings_unavailable",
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
    })
}

const fn invalid_frame() -> DesktopStateError {
    DesktopStateError::ScreenShare(ScreenShareErrorKind::InvalidFrame)
}

const fn settings_unavailable() -> DesktopStateError {
    DesktopStateError::ScreenShare(ScreenShareErrorKind::SettingsUnavailable)
}

/// The relay settings of a saved "Help relay streams" choice and the network's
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

/// What persists of screen sharing (see the module doc). A missing field is
/// its default.
#[derive(Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct ScreenShareSettingsFile {
    help_relay: bool,
}

impl Default for ScreenShareSettingsFile {
    fn default() -> Self {
        Self { help_relay: true }
    }
}

/// The share this device is live with: the order and the chain of its
/// pushed frames.
struct ShareSlot {
    gate: PushGate,
}

/// The stream this device watches: the webview's channel, the count of
/// frames it confirmed, and the way to stop the forwarder.
struct WatchSlot {
    /// The number of the webview's channel, which names the watch.
    channel: u32,
    acks: FrameAcks,
    cancel: Arc<Notify>,
}

/// This desktop's screen sharing (see the module doc), held by
/// [`DesktopState`].
pub(super) struct DesktopScreenShare {
    path: PathBuf,
    help_relay: AtomicBool,
    share: Mutex<Option<ShareSlot>>,
    watch: Mutex<Option<WatchSlot>>,
    capture: Arc<CaptureGate>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl DesktopScreenShare {
    /// The settings read back from `data_dir`; a file that does not read is
    /// logged and the defaults are used, never fatal.
    pub(super) fn open(data_dir: &Path) -> Self {
        let path = data_dir.join(SCREEN_SHARE_SETTINGS_FILE);
        let settings = match read_settings_file::<ScreenShareSettingsFile>(&path) {
            Ok(settings) => settings.unwrap_or_default(),
            Err(error) => {
                eprintln!("Hub desktop screen share settings unreadable, defaults used: {error}");
                ScreenShareSettingsFile::default()
            }
        };
        Self {
            path,
            help_relay: AtomicBool::new(settings.help_relay),
            share: Mutex::new(None),
            watch: Mutex::new(None),
            capture: Arc::new(CaptureGate::default()),
        }
    }

    fn help_relay(&self) -> bool {
        self.help_relay.load(Ordering::Acquire)
    }

    /// Persists the choice and makes it current.
    fn save_help_relay(&self, enabled: bool) -> Result<(), DesktopStateError> {
        let settings = ScreenShareSettingsFile {
            help_relay: enabled,
        };
        write_settings_file(&self.path, &settings).map_err(|_| settings_unavailable())?;
        self.help_relay.store(enabled, Ordering::Release);
        Ok(())
    }

    /// The share numbered `generation` is over: its slot is emptied.
    /// Whether it was still held.
    fn finish_share(&self, generation: u64) -> bool {
        let mut share = lock(&self.share);
        if share
            .as_ref()
            .is_some_and(|slot| slot.gate.generation() == generation)
        {
            *share = None;
            return true;
        }
        false
    }

    /// The watch on `channel` is over: its slot is emptied. Whether it was
    /// still held; a watch that replaced it holds the slot.
    fn finish_watch(&self, channel: u32) -> bool {
        let mut watch = lock(&self.watch);
        if watch.as_ref().is_some_and(|slot| slot.channel == channel) {
            *watch = None;
            return true;
        }
        false
    }
}

impl DesktopState {
    /// The screen share settings, and whether this platform's webview can
    /// capture the screen.
    #[must_use]
    pub fn screen_share_settings(&self) -> ScreenShareSettingsResponse {
        let relay = RelaySettings {
            help_relay: self.screen_share.help_relay(),
            ..self.app.screen_share().relay_settings()
        };
        ScreenShareSettingsResponse::new(relay, self.screen_share.capture.webview_capture())
    }

    /// Keeps "Help relay streams" as `enabled` on this device, and applies it.
    pub async fn screen_share_set_help_relay(
        &self,
        enabled: bool,
    ) -> Result<ScreenShareSettingsResponse, DesktopStateError> {
        self.screen_share.save_help_relay(enabled)?;
        self.apply_screen_share_relay_settings().await;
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
    pub(crate) fn screen_share_capture_gate(&self) -> Arc<CaptureGate> {
        Arc::clone(&self.screen_share.capture)
    }

    /// The page is about to call `getDisplayMedia` for a click of the user's:
    /// the next capture the webview starts is allowed. Refused while the app
    /// is locked.
    pub fn screen_share_arm_capture(&self) -> Result<(), DesktopStateError> {
        self.require_app_unlocked()?;
        self.screen_share.capture.arm(Instant::now());
        Ok(())
    }

    /// The page's `getDisplayMedia` settled: no capture is expected.
    pub fn screen_share_disarm_capture(&self) {
        self.screen_share.capture.disarm();
    }

    /// Goes live in the call this device is in (see the module doc), telling
    /// `sink` what the share tells its sharer. Refused while the app is
    /// locked.
    pub(crate) async fn screen_share_start(
        &self,
        settings: ShareSettingsInput,
        sink: SharerSink,
    ) -> Result<ScreenShareStartedResponse, DesktopStateError> {
        self.require_app_unlocked()?;
        let settings = settings.into_hub()?;
        let share = self.app.screen_share();
        let session = share
            .start(settings)
            .await
            .map_err(map_screen_share_error)?;
        let generation = session.generation;
        *lock(&self.screen_share.share) = Some(ShareSlot {
            gate: PushGate::new(generation),
        });
        let screen = Arc::clone(&self.screen_share);
        let app = Arc::clone(&self.app);
        tokio::spawn(async move {
            let end = forward_sharer_events(session.events, &sink).await;
            // Nothing feeds a share whose webview is gone.
            if screen.finish_share(generation) && end == ForwardEnd::SinkClosed {
                let _ = app.screen_share().stop().await;
            }
        });
        // The app locked between the check and the start: the share ends.
        if self.app_locked() == Some(true) {
            share.lock_stop().await;
            return Err(DesktopStateError::AppLock(super::AppLockErrorKind::Locked));
        }
        Ok(ScreenShareStartedResponse::of(generation))
    }

    /// Hands the share one frame the encoder made (see `frame.rs`) and says
    /// what became of it, at once.
    pub fn screen_share_push_frame(
        &self,
        message: &[u8],
    ) -> Result<PushOutcomeDto, DesktopStateError> {
        let (header, payload) = FrameHeader::parse(message).map_err(|_| invalid_frame())?;
        let mut share = lock(&self.screen_share.share);
        let Some(slot) = share.as_mut() else {
            return Ok(PushOutcomeDto::Stale);
        };
        match slot.gate.admit(&header) {
            Admission::Stale => Ok(PushOutcomeDto::Stale),
            Admission::Skip => Ok(PushOutcomeDto::Dropped),
            Admission::Take => {
                let frame = EncodedVideoFrame {
                    keyframe: header.keyframe,
                    capture_timestamp_us: header.timestamp_us,
                    codec: header.codec,
                    payload: payload.to_vec(),
                };
                match self.app.screen_share().push_frame(frame) {
                    Ok(PushOutcome::Accepted) => Ok(PushOutcomeDto::Accepted),
                    Ok(PushOutcome::Dropped) => {
                        slot.gate.refused();
                        Ok(PushOutcomeDto::Dropped)
                    }
                    Err(error) => {
                        slot.gate.refused();
                        Err(map_screen_share_error(error))
                    }
                }
            }
        }
    }

    /// The sharer changed its quality, or what the encoder produces.
    pub async fn screen_share_update(
        &self,
        settings: ShareSettingsInput,
    ) -> Result<(), DesktopStateError> {
        self.app
            .screen_share()
            .update_share(settings.into_hub()?)
            .await
            .map_err(map_screen_share_error)
    }

    /// Stops the share. Frames pushed after it are turned back as stale.
    pub async fn screen_share_stop(&self) -> Result<(), DesktopStateError> {
        let generation = lock(&self.screen_share.share)
            .as_ref()
            .map(|slot| slot.gate.generation());
        self.app
            .screen_share()
            .stop()
            .await
            .map_err(map_screen_share_error)?;
        if let Some(generation) = generation {
            self.screen_share.finish_share(generation);
        }
        Ok(())
    }

    /// Watches `sharer`'s stream (see the module doc), stopping any other
    /// this device watches; its messages go to `sink`, and `channel` is the
    /// number of the webview's channel behind it. Refused while the app is
    /// locked.
    pub(crate) async fn screen_share_watch(
        &self,
        sharer: StreamPeerDto,
        decoders: &[CodecDto],
        channel: u32,
        sink: ViewerSink,
    ) -> Result<(), DesktopStateError> {
        self.require_app_unlocked()?;
        let sharer = sharer.into_hub()?;
        let share = self.app.screen_share();
        let session = share
            .watch(sharer, dto::decoders_of(decoders))
            .await
            .map_err(map_screen_share_error)?;
        let (acks, acked) = FrameAcks::new();
        let cancel = Arc::new(Notify::new());
        // A watch this one replaces was ended by hub-app: its forwarder sends
        // what it holds and ends with the event, since its count is gone.
        let replaced = lock(&self.screen_share.watch).replace(WatchSlot {
            channel,
            acks,
            cancel: Arc::clone(&cancel),
        });
        drop(replaced);
        let screen = Arc::clone(&self.screen_share);
        let app = Arc::clone(&self.app);
        tokio::spawn(async move {
            let end = forward_viewer_events(session.events, &sink, acked, &cancel).await;
            // Nothing shows a stream whose webview is gone.
            if screen.finish_watch(channel) && end == ForwardEnd::SinkClosed {
                let _ = app.screen_share().unwatch().await;
            }
        });
        // The app locked between the check and the watch: the watch ends.
        if self.app_locked() == Some(true) {
            share.lock_stop().await;
            return Err(DesktopStateError::AppLock(super::AppLockErrorKind::Locked));
        }
        Ok(())
    }

    /// The stage is hidden (`false`) or shown again: the video of the watch
    /// pauses or resumes at a keyframe.
    pub async fn screen_share_watch_video(&self, video: bool) -> Result<(), DesktopStateError> {
        self.app
            .screen_share()
            .set_watch_video(video)
            .await
            .map_err(map_screen_share_error)
    }

    /// The decoder needs a keyframe.
    pub async fn screen_share_request_keyframe(&self) -> Result<(), DesktopStateError> {
        self.app
            .screen_share()
            .request_keyframe()
            .await
            .map_err(map_screen_share_error)
    }

    /// How many frames wait in the decoder now, for the viewer's reports.
    pub fn screen_share_report_decoder(&self, frames: u16) {
        self.app.screen_share().report_decoder_queue(frames);
    }

    /// The webview received `received` frames of the watch on `channel` in
    /// all; nothing for a watch that is over or replaced.
    pub fn screen_share_ack_frames(&self, channel: u32, received: u64) {
        if let Some(slot) = lock(&self.screen_share.watch)
            .as_ref()
            .filter(|slot| slot.channel == channel)
        {
            slot.acks.ack(received);
        }
    }

    /// Stops watching. Nothing more is sent to the watch's channel.
    pub async fn screen_share_unwatch(&self) -> Result<(), DesktopStateError> {
        let slot = lock(&self.screen_share.watch).take();
        if let Some(slot) = &slot {
            slot.cancel.notify_one();
        }
        self.app
            .screen_share()
            .unwatch()
            .await
            .map_err(map_screen_share_error)
    }

    /// The app locks (T30): a locked app keeps neither broadcasting nor
    /// showing a stream. Both ended events reach the webview, which says so
    /// after the unlock.
    ///
    /// Bounded by [`LOCK_STOP_TIMEOUT`]: a lock is never held up.
    pub async fn screen_share_lock_stop(&self) -> LockStopped {
        tokio::time::timeout(LOCK_STOP_TIMEOUT, self.app.screen_share().lock_stop())
            .await
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests;
