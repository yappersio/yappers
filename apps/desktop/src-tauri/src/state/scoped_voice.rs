//! Voice channel commands' state (plan slice V8; ADR 0055 decisions
//! 43, 45, 48, 50 and 52): joining and leaving a voice channel, the device's
//! own mute and deafen, push-to-talk, the audio devices, and what a voice UI
//! shows -- the local voice state, a channel's participants with this
//! device's link to each, and who speaks.
//!
//! ## Media
//!
//! Joining a channel joins its presence, then attaches voice media to the
//! participation and opens the selected devices on it
//! (`crate::voice_audio`). Joining another channel while in one moves the
//! participation and keeps the media running. On a desktop, devices that do
//! not open on joining leave the media running while they are tried again,
//! as a lost device does, the reason in the state's `mediaError`; where voice
//! is unsupported, on a phone, or while a DIRECT call holds the voice session,
//! the device stays in the channel without media, the reason in `mediaError`.
//! Selecting the devices again (Try again) opens them anew at once. Once media
//! runs, its devices are kept open
//! on it (`device_keeper.rs`): a device lost or a changed system default
//! reopens them on the same media, the system default stands in for a
//! selected device that is missing, and devices that do not open are tried
//! again while the media runs on without them -- the state's `deviceState`
//! says which. Selecting other devices while media runs reopens only the
//! streams on the same media, so the channel, every voice link and a screen
//! share stay up, even when the new devices do not open. When the media
//! stops by itself -- the voice session ending, or the participation ending
//! -- its devices are shut down and presence is left as it is; a session
//! that ended while the device stayed in its channel is reported as
//! `mediaError`.
//!
//! ## DM calls
//!
//! A DM call (`dm_calls.rs`) holds this device's one call slot, so joining a
//! channel while in one is refused `already_in_call`. The call's media opens
//! the devices selected here, and selecting others reopens them on it too.
//!
//! ## Flags and push-to-talk
//!
//! Mute and deafen go through the participation's presence flags, which
//! also mute and deafen the media, so presence and engine stay one state.
//! Push-to-talk is local: while it is on, capture is sent only while the
//! gate is held open, and neither presence nor mute ever changes with it.
//!
//! ## Settings
//!
//! The selected devices, whether push-to-talk is on, whether the AI noise
//! suppression is on (off by default: the WebRTC chain alone, Chrome-style) and the voice
//! gate's sensitivity persist
//! in `voice-settings.json` in the data directory: they name this machine's
//! devices and tune its microphone, so they belong to it rather than to the
//! account's preferences. The last two tune the capture chain of every voice
//! media -- a voice channel's and a DM call's -- while it runs (`media_hub.rs`).
//! The soundboard's settings persist there too, and the account's favourite
//! sounds beside it (`soundboard.rs`).
//!
//! ## Volumes
//!
//! How loud each person plays here, and a local mute, are kept per account on
//! this machine (`media_hub.rs`) and apply to every voice media, in a voice
//! channel and in a DM call, the moment that person's link comes up.
//!
//! ## Microphone test
//!
//! The voice settings show the microphone's level and can play it back to
//! the user, in a call or outside one (`mic_test.rs`).
//!
//! ## Changes
//!
//! Every change of the local voice state -- a command's or the media's own
//! end -- moves [`DesktopState::subscribe_voice_changes`], which the desktop
//! turns into its `scoped-voice-changed` event (`scoped_voice_commands.rs`).

use hub_core::sync::LockExt;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use hub_app::{
    HubApp, LiveAudioMediaHandle, LiveAudioTransportError, MAX_GATE_SENSITIVITY,
    MAX_PEER_GAIN_PERCENT, PeerVolume, ScopedVoiceCallFull, ScopedVoiceCallNotice,
    ScopedVoiceCallStatus, ScopedVoiceLinkRetry, ScopedVoiceLinkState, ScopedVoiceLinkStatus,
    ScopedVoiceMediaError, ScopedVoiceParticipant, VoiceTuning, live_audio_media_channel,
};
use hub_core::ids::{AccountId, DeviceId};
use hub_net::HubTransportPath;
use hub_store::LocalIdentity;
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex as AsyncMutex, watch};

use crate::voice_audio::{
    VoiceAudioBackend, VoiceAudioDevice, VoiceAudioDevices, VoiceAudioError, VoiceAudioFailure,
    VoiceAudioStreams, VoiceDeviceSelection, VoiceStreamFault, VoiceTransmitGate,
    platform_voice_audio,
};

use super::dm_calls::map_dm_call_error;
use super::scoped_spaces::{
    ScopedErrorKind, map_scoped_projection_error, map_scoped_room_error, parse_scoped_channel_id,
    parse_scoped_room_id, scoped_invalid_input, scoped_stale_binding,
};
use super::settings_file::{read_settings_file, write_settings_file};
use super::{DesktopState, DesktopStateError, StartupAccount, encode_id, parse_account_id};

mod device_keeper;
mod media_hub;
mod mic_test;
mod soundboard;
mod soundboard_play;

pub(super) use device_keeper::{DeviceState, KeptDevices};
use media_hub::{MediaHub, VolumeError};
use mic_test::MicTest;
pub use mic_test::{ScopedVoiceLevel, ScopedVoiceMicTestResponse};
use soundboard::DesktopSoundboard;
pub(super) use soundboard::SOUNDBOARD_FAVOURITES_FILE;
pub use soundboard::{SoundRefDto, SoundboardSettings};
pub use soundboard_play::{SoundboardPlayedEvent, SoundboardPreviewDto};

/// Where the voice settings persist, in the data directory.
const VOICE_SETTINGS_FILE: &str = "voice-settings.json";

/// The longest audio device id a selection takes.
const MAX_AUDIO_DEVICE_ID_BYTES: usize = 1_024;

/// How many times attaching media meets the device's previous voice session
/// still stopping before it counts as busy, and the wait between two tries.
const ATTACH_ATTEMPTS: usize = 10;
const ATTACH_RETRY_DELAY: Duration = Duration::from_millis(25);

/// What persists of voice (see the module doc's "Settings"). A missing field
/// is its default ([`VoiceTuning::default`]): the AI noise suppression off, the gate wide open.
/// Deliberately tolerant: a missing field is its default and an unknown key is ignored, so
/// adding a setting never resets the others.
#[derive(Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct VoiceSettings {
    devices: VoiceDeviceSelection,
    push_to_talk: bool,
    ai_noise_suppression: bool,
    input_sensitivity: u8,
    /// The echo canceller may hear the whole system's sound. Off until the person turns it on.
    system_echo: bool,
    soundboard: SoundboardSettings,
}

impl Default for VoiceSettings {
    fn default() -> Self {
        let tuning = VoiceTuning::default();
        Self {
            devices: VoiceDeviceSelection::default(),
            push_to_talk: false,
            ai_noise_suppression: tuning.ai_noise_suppression,
            input_sensitivity: tuning.gate_sensitivity,
            system_echo: false,
            soundboard: SoundboardSettings::default(),
        }
    }
}

impl VoiceSettings {
    fn tuning(&self) -> VoiceTuning {
        VoiceTuning {
            ai_noise_suppression: self.ai_noise_suppression,
            gate_sensitivity: self.input_sensitivity,
        }
        .clamped()
    }
}

/// This desktop's voice (see the module doc), held by [`DesktopState`].
pub(super) struct DesktopVoice {
    app: Arc<HubApp>,
    settings_path: PathBuf,
    backend: Mutex<Arc<dyn VoiceAudioBackend>>,
    gate: Arc<VoiceTransmitGate>,
    /// Serializes joining, leaving, device changes and the media's own end.
    media: AsyncMutex<VoiceMedia>,
    /// Moves at every change of the local voice state.
    changes: watch::Sender<u64>,
    /// The medias in use, how they are tuned and how loud each person plays.
    media_hub: MediaHub,
    /// The microphone test.
    mic_test: MicTest,
    /// The soundboard's settings and the account's favourite sounds.
    soundboard: DesktopSoundboard,
    /// A soundboard preview playing outside a call, until it ends or stops.
    sound_preview: std::sync::Mutex<Option<Box<dyn crate::voice_audio::SoundPreviewStreams>>>,
}

struct VoiceMedia {
    devices: VoiceDeviceSelection,
    attached: Option<AttachedMedia>,
    error: Option<VoiceMediaFailure>,
    attachments: u64,
    // The last native open belongs to the logical channel even if its first device attempt fails.
    audio_session: Option<u64>,
}

/// The media attached to this device's participation, and the devices kept
/// open on it.
struct AttachedMedia {
    id: u64,
    handle: Arc<LiveAudioMediaHandle>,
    devices: KeptDevices,
}

/// Why this device is in a voice channel without media.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VoiceMediaFailure {
    Audio(VoiceAudioError),
    /// A DIRECT call holds this device's one voice session.
    SessionBusy,
    /// The voice session ended while the device stayed in its channel.
    Ended,
}

impl VoiceMediaFailure {
    const fn code(self) -> &'static str {
        match self {
            Self::Audio(error) => error.code(),
            Self::SessionBusy => "session_busy",
            Self::Ended => "media_ended",
        }
    }
}

impl DesktopState {
    /// B3/P3: a voice channel, a DM or group call (ringing or live), or a screen share (sharing or
    /// watching) is live on this device, so the window may not go dormant in the tray.
    pub(crate) fn call_or_share_live(&self) -> bool {
        let share = self.app.screen_share().state();
        let ringing = self
            .app
            .dm_calls()
            .current()
            .is_some_and(|view| view.phase == hub_app::DmCallPhase::Ringing)
            || self.app.scoped_rooms().group_call_ringing();
        self.voice.media_hub.live_media().is_some()
            || ringing
            || !share.live.is_empty()
            || !share.watching.is_empty()
    }

    /// B3/B10: the host's rebuildable caches go while the window sits dormant in the tray.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(crate) fn release_idle_caches(&self) {
        self.app.release_idle_caches();
    }
}

impl DesktopVoice {
    #[cfg(target_os = "android")]
    pub(super) fn idle_reset(&self) -> u64 {
        self.gate.idle_reset()
    }

    pub(super) fn reset_idle(&self) {
        self.gate.reset_idle();
    }

    /// This desktop's voice over `app`, its settings read back from the data
    /// directory; missing or unreadable settings are the defaults.
    pub(super) fn open(app: Arc<HubApp>) -> Arc<Self> {
        let settings_path = app.store().data_dir().join(VOICE_SETTINGS_FILE);
        let settings = read_settings(&settings_path);
        let gate = Arc::new(VoiceTransmitGate::default());
        gate.set_push_to_talk(settings.push_to_talk);
        let media_hub = MediaHub::open(app.store().data_dir(), settings.tuning());
        media_hub.set_system_echo(settings.system_echo);
        let soundboard = DesktopSoundboard::open(app.store().data_dir(), settings.soundboard);
        let voice = Arc::new(Self {
            app,
            settings_path,
            backend: Mutex::new(platform_voice_audio()),
            gate,
            media: AsyncMutex::new(VoiceMedia {
                devices: settings.devices,
                attached: None,
                error: None,
                attachments: 0,
                audio_session: None,
            }),
            changes: watch::Sender::new(0),
            media_hub,
            mic_test: MicTest::new(),
            soundboard,
            sound_preview: std::sync::Mutex::new(None),
        });
        voice.apply_soundboard();
        voice
    }

    /// Imports a salvaged settings file through this owner's typed reader and writer; whether it
    /// did. The gate, tuning, selected devices and soundboard settings change with it.
    pub(super) async fn import_salvaged(&self, from: &Path) -> bool {
        let Ok(Some(settings)) = read_settings_file::<VoiceSettings>(from) else {
            return false;
        };
        if write_settings(&self.settings_path, &settings).is_err() {
            return false;
        }
        self.gate.set_push_to_talk(settings.push_to_talk);
        self.media_hub.set_tuning(settings.tuning());
        self.media_hub.set_system_echo(settings.system_echo);
        self.soundboard
            .replace_settings(settings.soundboard.normalised());
        self.apply_soundboard();
        self.media.lock().await.devices = settings.devices;
        true
    }

    /// Imports the salvaged per-person volumes through the media hub's typed reader and writer.
    pub(super) fn import_peer_volumes_salvaged(&self, from: &Path) -> bool {
        self.media_hub.import_salvaged(from)
    }

    /// Imports the salvaged soundboard favourites through the soundboard's typed reader and
    /// writer.
    pub(super) fn import_soundboard_favourites_salvaged(&self, from: &Path) -> bool {
        self.soundboard.import_favourites_salvaged(from)
    }

    #[cfg(any(test, feature = "swarm-hooks"))]
    fn set_backend(&self, backend: Arc<dyn VoiceAudioBackend>) {
        *self.backend.lock_unpoisoned() = backend;
    }

    fn backend(&self) -> Arc<dyn VoiceAudioBackend> {
        Arc::clone(&self.backend.lock_unpoisoned())
    }

    fn changed(&self) {
        self.changes
            .send_modify(|changes| *changes = changes.wrapping_add(1));
    }

    /// Persists `devices` and `push_to_talk`, with the tuning and the
    /// soundboard's settings as they are.
    fn save(
        &self,
        devices: &VoiceDeviceSelection,
        push_to_talk: bool,
    ) -> Result<(), DesktopStateError> {
        let tuning = self.media_hub.tuning();
        let settings = VoiceSettings {
            devices: devices.clone(),
            push_to_talk,
            ai_noise_suppression: tuning.ai_noise_suppression,
            input_sensitivity: tuning.gate_sensitivity,
            system_echo: self.media_hub.system_echo(),
            soundboard: self.soundboard.settings(),
        };
        write_settings(&self.settings_path, &settings)
            .map_err(|_| DesktopStateError::Scoped(ScopedErrorKind::StorageUnavailable))
    }

    /// Opens `devices` on `handle`, on a blocking thread, a fault that stops
    /// them going to `fault`. The media comes under the media hub first --
    /// tuned, and every person at their volume, whenever it runs or its
    /// links come up -- and the microphone test lets go of the devices.
    async fn open_streams(
        &self,
        devices: &VoiceDeviceSelection,
        handle: &Arc<LiveAudioMediaHandle>,
        fault: VoiceStreamFault,
        purpose: crate::voice_audio::VoiceAudioPurpose,
        session: u64,
    ) -> Result<Box<dyn VoiceAudioStreams>, VoiceAudioFailure> {
        self.media_hub.bind(handle.settings());
        self.mic_test_yield().await;
        let backend = self.backend();
        let devices = devices.clone();
        let media = Arc::clone(handle);
        let gate = Arc::clone(&self.gate);
        tokio::task::spawn_blocking(move || {
            backend.open_with_purpose(&devices, media, gate, fault, purpose, session)
        })
        .await
        .unwrap_or_else(|_| Err(VoiceAudioError::Failed.into()))
    }

    /// Starts the backend's watch of the system's device changes, on a blocking thread:
    /// `on_change` runs at each until the returned watch drops. `None` where the backend has
    /// none.
    async fn watch_devices(&self, on_change: Box<dyn Fn() + Send + Sync>) -> Option<Box<dyn Send>> {
        let backend = self.backend();
        tokio::task::spawn_blocking(move || backend.watch_devices(on_change))
            .await
            .ok()
            .flatten()
    }

    /// The devices the system lists now, on a blocking thread; `None` when
    /// they could not be listed.
    async fn listed_devices(&self) -> Option<VoiceAudioDevices> {
        let backend = self.backend();
        tokio::task::spawn_blocking(move || backend.devices())
            .await
            .ok()
            .and_then(Result::ok)
    }

    /// The devices the voice settings select, for a DM call's media.
    pub(super) async fn selected_devices(&self) -> VoiceDeviceSelection {
        self.media.lock().await.devices.clone()
    }

    /// Attaches media and opens the devices on it, when the device takes
    /// part in a voice channel without media (see the module doc's "Media").
    async fn attach(self: &Arc<Self>, media: &mut VoiceMedia) {
        if media.attached.is_some() || self.app.scoped_rooms().local_voice_channel().is_none() {
            return;
        }
        if let Some(previous) = media.audio_session.take() {
            Self::end_audio_session(previous);
        }
        let mut attempts = 0;
        let handle = loop {
            attempts += 1;
            let (handle, io) = live_audio_media_channel();
            let attached = self.app.scoped_rooms().attach_voice_media(io);
            match attached {
                Ok(()) => break Arc::new(handle),
                // The device's previous media or voice session, stopped a
                // moment ago, may still be ending.
                Err(
                    ScopedVoiceMediaError::AlreadyAttached
                    | ScopedVoiceMediaError::Session(LiveAudioTransportError::VoiceSessionActive),
                ) if attempts < ATTACH_ATTEMPTS => {
                    tokio::time::sleep(ATTACH_RETRY_DELAY).await;
                }
                Err(error) => {
                    media.error = attach_failure(&error);
                    return;
                }
            }
        };
        let voice = Arc::downgrade(self);
        let devices = KeptDevices::open(
            self,
            media.devices.clone(),
            Arc::clone(&handle),
            crate::voice_audio::VoiceAudioPurpose::Space,
            move || {
                if let Some(voice) = voice.upgrade() {
                    voice.changed();
                }
            },
        )
        .await;
        media.audio_session = Some(devices.session_key());
        if let DeviceState::Lost(error) = devices.state()
            && !keeps_devices_that_do_not_open(error)
        {
            // Retain the owner key until leave/replacement, so an already queued native End
            // still leaves presence. The failed open must release its foreground service.
            Self::end_audio_session(devices.session_key());
            devices.shutdown().await;
            // Stopping the media detaches it; the participation stays.
            handle.stop();
            media.error = Some(VoiceMediaFailure::Audio(error));
            return;
        }
        media.error = None;
        media.attachments = media.attachments.wrapping_add(1);
        let id = media.attachments;
        media.attached = Some(AttachedMedia {
            id,
            handle: Arc::clone(&handle),
            devices,
        });
        let voice = Arc::downgrade(self);
        tokio::spawn(async move {
            handle.stopped().await;
            if let Some(voice) = voice.upgrade() {
                voice.media_stopped(id).await;
            }
        });
    }

    /// Opens `media`'s devices anew: on the attached media when there is
    /// one, which keeps the channel, every voice link and a share even when
    /// they do not open, else by attaching.
    async fn reopen(self: &Arc<Self>, media: &mut VoiceMedia) {
        if let Some(attached) = media
            .attached
            .take_if(|attached| attached.handle.is_stopped())
        {
            // The media ended meanwhile: attach anew.
            attached.devices.shutdown().await;
        }
        match media.attached.as_ref() {
            Some(attached) => {
                attached.devices.select(media.devices.clone()).await;
                media.error = None;
            }
            None => self.attach(media).await,
        }
    }

    pub(super) fn end_audio_session(key: u64) {
        #[cfg(target_os = "android")]
        crate::android_audio::ended(key);
        #[cfg(not(target_os = "android"))]
        let _ = key;
    }

    /// Stops the attached media, if any, and shuts its devices down.
    async fn detach(media: &mut VoiceMedia) {
        if let Some(key) = media.audio_session.take() {
            Self::end_audio_session(key);
        }
        if let Some(attached) = media.attached.take() {
            attached.handle.stop();
            attached.devices.shutdown().await;
        }
        media.error = None;
    }

    /// The media attached as `id` stopped by itself (see the module doc's
    /// "Media"); nothing when it was detached or replaced first.
    async fn media_stopped(&self, id: u64) {
        let mut media = self.media.lock().await;
        let Some(attached) = media.attached.take_if(|attached| attached.id == id) else {
            return;
        };
        Self::end_audio_session(attached.devices.session_key());
        attached.devices.shutdown().await;
        let in_channel = self.app.scoped_rooms().local_voice_channel().is_some();
        media.error = in_channel.then_some(VoiceMediaFailure::Ended);
        drop(media);
        self.changed();
    }
}

/// Whether a voice channel whose devices did not open on joining keeps its media and has the
/// keeper try them again, as a DM call does (0.0.1 report, 2026-12: the media was stopped
/// instead, so nothing retried until the person pressed Try again). Not where voice is
/// unsupported, which no retry changes; and not on the phones, whose native audio session is
/// taken per open and released on a failed one.
const fn keeps_devices_that_do_not_open(error: VoiceAudioError) -> bool {
    !matches!(error, VoiceAudioError::Unsupported)
        && !cfg!(any(target_os = "android", target_os = "ios"))
}

/// Shuts `streams` down on a blocking thread.
async fn shutdown_streams(streams: Box<dyn VoiceAudioStreams>) -> Result<(), VoiceAudioError> {
    tokio::task::spawn_blocking(move || streams.shutdown())
        .await
        .unwrap_or(Err(VoiceAudioError::Failed))
}

/// What a refused attachment leaves in the state: nothing once the device
/// left its channel meanwhile.
fn attach_failure(error: &ScopedVoiceMediaError) -> Option<VoiceMediaFailure> {
    match error {
        ScopedVoiceMediaError::NotInVoiceChannel => None,
        ScopedVoiceMediaError::Session(LiveAudioTransportError::VoiceSessionActive) => {
            Some(VoiceMediaFailure::SessionBusy)
        }
        ScopedVoiceMediaError::AlreadyAttached | ScopedVoiceMediaError::Session(_) => {
            Some(VoiceMediaFailure::Audio(VoiceAudioError::Failed))
        }
    }
}

fn read_settings(path: &Path) -> VoiceSettings {
    read_settings_file(path).ok().flatten().unwrap_or_default()
}

/// Writes `settings` through the shared durable, versioned settings writer, so a crash never
/// leaves half a file and a newer document is never overwritten.
fn write_settings(path: &Path, settings: &VoiceSettings) -> std::io::Result<()> {
    write_settings_file(path, settings)
}

/// An audio device id a command names: `None` for the system default, else
/// a bounded, non-empty id.
fn parse_audio_device_id(value: Option<String>) -> Result<Option<String>, DesktopStateError> {
    match value {
        Some(id) if id.is_empty() || id.len() > MAX_AUDIO_DEVICE_ID_BYTES => {
            Err(scoped_invalid_input())
        }
        value => Ok(value),
    }
}

// -- Response DTOs --

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedVoiceDevicesResponse {
    inputs: Vec<ScopedVoiceDeviceDto>,
    outputs: Vec<ScopedVoiceDeviceDto>,
    selected_input_device_id: Option<String>,
    selected_output_device_id: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedVoiceDeviceDto {
    device_id: String,
    name: String,
    is_default: bool,
}

/// The local voice state: the channel this device is in with its own flags,
/// whether media runs there and why it has no audio (no media, or devices
/// that do not open on it), how its devices stand (`ready`, `fallback`,
/// `no_microphone` or `lost`, `None` without media), push-to-talk and its gate,
/// the selected devices (`None` for the system default), whether the AI
/// noise suppression is on, the voice gate's sensitivity (`0..=100`
/// percent of the level meter's scale) and whether the echo canceller may
/// hear the whole system's sound, `None` where there is nothing to choose.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedVoiceStateResponse {
    channel: Option<ScopedVoiceChannelDto>,
    media_active: bool,
    media_error: Option<&'static str>,
    device_state: Option<&'static str>,
    push_to_talk: bool,
    transmit_held: bool,
    input_device_id: Option<String>,
    output_device_id: Option<String>,
    ai_noise_suppression: bool,
    input_sensitivity: u8,
    system_echo: Option<bool>,
    call: ScopedVoiceCallDto,
}

/// How a large voice call stands on this device (P-VOICE-FORWARDERS): it
/// runs on forwarders, this device relays it to `relaying_for` people, and
/// what the person should know, as a code: `full`, `full_capacity`,
/// `needs_update` after the call refused this device, `struggling` or
/// `reconnecting`; V1: `links_down` while no link to any other participant is
/// up, and `connection_lost` after the call was left because none came back.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedVoiceCallDto {
    forwarded: bool,
    relaying_for: usize,
    notice: Option<&'static str>,
}

impl ScopedVoiceCallDto {
    const fn of(status: ScopedVoiceCallStatus) -> Self {
        Self {
            forwarded: status.forwarded,
            relaying_for: status.relaying_for,
            notice: match status.notice {
                None => None,
                Some(ScopedVoiceCallNotice::Full(ScopedVoiceCallFull::Participants)) => {
                    Some("full")
                }
                Some(ScopedVoiceCallNotice::Full(ScopedVoiceCallFull::Capacity)) => {
                    Some("full_capacity")
                }
                Some(ScopedVoiceCallNotice::Full(ScopedVoiceCallFull::NeedsUpdate)) => {
                    Some("needs_update")
                }
                Some(ScopedVoiceCallNotice::Struggling) => Some("struggling"),
                Some(ScopedVoiceCallNotice::Reconnecting) => Some("reconnecting"),
                Some(ScopedVoiceCallNotice::LinksDown) => Some("links_down"),
                Some(ScopedVoiceCallNotice::ConnectionLost) => Some("connection_lost"),
            },
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedVoiceChannelDto {
    join_id: String,
    video: bool,
    can_share: bool,
    space_id: String,
    channel_id: String,
    muted: bool,
    deafened: bool,
}

/// Whether capture is sent now, after a push-to-talk gate change.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedVoiceTransmitResponse {
    transmitting: bool,
}

/// How loud one person plays on this device (test round 1, T12): `0..=200`
/// percent of their own level, and a local mute.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedVoicePeerVolumeResponse {
    account_id: String,
    gain_percent: u16,
    muted: bool,
}

/// Every person whose volume differs from the default.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedVoicePeerVolumesResponse {
    volumes: Vec<ScopedVoicePeerVolumeResponse>,
}

fn peer_volume_response(
    account_id: AccountId,
    volume: PeerVolume,
) -> ScopedVoicePeerVolumeResponse {
    ScopedVoicePeerVolumeResponse {
        account_id: encode_id(account_id.as_bytes()),
        gain_percent: volume.gain_percent,
        muted: volume.muted,
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedVoiceParticipantsResponse {
    participants: Vec<ScopedVoiceParticipantDto>,
}

/// One participant device of a voice channel; `display_name` is the
/// member's name as the Space's member list has it, `null` until this device
/// holds one (plan slice S47b); `link` is this device's voice link to it,
/// `None` for this device itself and for a channel this device has no media
/// in. `blocked` is whether the local account blocked the participant (plan
/// slice S40): it stays in the channel and linked, but this device plays
/// nothing of it, and a UI says so.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedVoiceParticipantDto {
    video: bool,
    account_id: String,
    display_name: Option<String>,
    device_id: String,
    muted: bool,
    deafened: bool,
    since_ms: u64,
    is_local: bool,
    link: Option<ScopedVoiceLinkDto>,
    blocked: bool,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(
    tag = "state",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
enum ScopedVoiceLinkDto {
    Dialing,
    AwaitingPeer,
    Connected {
        path: ScopedVoicePathDto,
        initiator: bool,
    },
    Retrying {
        reason: ScopedVoiceRetryDto,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum ScopedVoicePathDto {
    Direct,
    Relayed,
    Unknown,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum ScopedVoiceRetryDto {
    Failed,
    Busy,
}

/// Who speaks in this device's voice channel, this device included: the
/// `scoped_voice_speakers` command's answer and the `scoped-voice-speaking`
/// event's payload. Both ids are `None`, and nobody speaks, outside a voice
/// channel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedVoiceSpeakersResponse {
    space_id: Option<String>,
    channel_id: Option<String>,
    speakers: Vec<ScopedVoiceSpeakerDto>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedVoiceSpeakerDto {
    account_id: String,
    device_id: String,
}

fn scoped_voice_device_dto(device: VoiceAudioDevice) -> ScopedVoiceDeviceDto {
    ScopedVoiceDeviceDto {
        device_id: device.id,
        name: device.name,
        is_default: device.is_default,
    }
}

/// One participant as the voice UI shows it: `local` names this device,
/// `links` this device's voice links.
fn scoped_voice_participant_dto(
    participant: ScopedVoiceParticipant,
    local: (AccountId, DeviceId),
    links: &[ScopedVoiceLinkStatus],
) -> ScopedVoiceParticipantDto {
    let key = (participant.account_id, participant.device_id);
    ScopedVoiceParticipantDto {
        video: participant.video,
        account_id: encode_id(participant.account_id.as_bytes()),
        display_name: participant.display_name,
        device_id: encode_id(participant.device_id.as_bytes()),
        muted: participant.muted,
        deafened: participant.deafened,
        since_ms: participant.since_ms,
        is_local: key == local,
        link: links
            .iter()
            .find(|status| (status.account_id, status.device_id) == key)
            .map(|status| scoped_voice_link_dto(status.state)),
        blocked: participant.blocked,
    }
}

const fn scoped_voice_link_dto(state: ScopedVoiceLinkState) -> ScopedVoiceLinkDto {
    match state {
        ScopedVoiceLinkState::Dialing => ScopedVoiceLinkDto::Dialing,
        ScopedVoiceLinkState::AwaitingPeer => ScopedVoiceLinkDto::AwaitingPeer,
        ScopedVoiceLinkState::Connected { path, initiator } => ScopedVoiceLinkDto::Connected {
            path: match path {
                HubTransportPath::Direct => ScopedVoicePathDto::Direct,
                HubTransportPath::Relay => ScopedVoicePathDto::Relayed,
                HubTransportPath::Unknown => ScopedVoicePathDto::Unknown,
            },
            initiator,
        },
        ScopedVoiceLinkState::Retrying { reason } => ScopedVoiceLinkDto::Retrying {
            reason: match reason {
                ScopedVoiceLinkRetry::Failed => ScopedVoiceRetryDto::Failed,
                ScopedVoiceLinkRetry::Busy => ScopedVoiceRetryDto::Busy,
            },
        },
    }
}

fn scoped_voice_speaker_dto(
    (account_id, device_id): (AccountId, DeviceId),
) -> ScopedVoiceSpeakerDto {
    ScopedVoiceSpeakerDto {
        account_id: encode_id(account_id.as_bytes()),
        device_id: encode_id(device_id.as_bytes()),
    }
}

impl DesktopState {
    /// Test-only (the bot swarm's `swarm_hooks`): voice media opens on
    /// `backend` instead of this machine's audio devices.
    #[cfg(feature = "swarm-hooks")]
    pub(crate) fn set_voice_audio_backend(&self, backend: Arc<dyn VoiceAudioBackend>) {
        self.voice.set_backend(backend);
    }

    #[cfg(any(target_os = "android", test))]
    pub(super) async fn android_space_audio_action(
        &self,
        key: u64,
        action: u8,
        reset: u64,
    ) -> bool {
        let mut media = self.voice.media.lock().await;
        if media.audio_session != Some(key)
            || self.app.scoped_rooms().local_voice_channel().is_none()
        {
            return false;
        }
        if action == 0 {
            let _ = self.app.scoped_rooms().leave_voice();
            DesktopVoice::detach(&mut media).await;
            self.voice.gate.set_held(false);
            self.voice.changed();
            return true;
        }
        let Some(attached) = media.attached.as_ref() else {
            return true;
        };
        if action == 1 && self.voice.gate.idle_reset() != reset {
            return true;
        }
        let muted = action == 1 || !attached.handle.is_muted();
        let deafened = if muted {
            attached.handle.is_deafened()
        } else {
            false
        };
        if self
            .app
            .scoped_rooms()
            .set_voice_flags(muted, deafened)
            .is_ok()
        {
            if !muted {
                self.voice.gate.reset_idle();
            }
            self.voice.changed();
            #[cfg(target_os = "android")]
            crate::android_audio::notify_muted(key, muted, action == 1);
        }
        true
    }
    /// The system added or removed an audio device (code review P5 #7): the voice channel's
    /// and a DM call's kept devices try a missing one again now instead of on their backoff.
    pub async fn voice_devices_changed(&self) {
        if let Some(attached) = self.voice.media.lock().await.attached.as_ref() {
            attached.devices.devices_changed();
        }
        self.dm_call_devices_changed().await;
    }

    /// Every capture and playback device, and the selected ones (plan slice
    /// V8). Needs no account: devices belong to the machine.
    pub async fn scoped_voice_devices(
        &self,
    ) -> Result<ScopedVoiceDevicesResponse, DesktopStateError> {
        let backend = self.voice.backend();
        let devices = tokio::task::spawn_blocking(move || backend.devices())
            .await
            .unwrap_or(Err(VoiceAudioError::Failed))
            .map_err(|_| DesktopStateError::Scoped(ScopedErrorKind::AudioUnavailable))?;
        let media = self.voice.media.lock().await;
        Ok(ScopedVoiceDevicesResponse {
            inputs: devices
                .inputs
                .into_iter()
                .map(scoped_voice_device_dto)
                .collect(),
            outputs: devices
                .outputs
                .into_iter()
                .map(scoped_voice_device_dto)
                .collect(),
            selected_input_device_id: media.devices.input_device_id.clone(),
            selected_output_device_id: media.devices.output_device_id.clone(),
        })
    }

    /// Selects the capture and playback devices, `None` following the
    /// system default, and persists them (plan slice V8). In a voice channel
    /// the devices reopen on the running media, or media is attached anew
    /// when there was none (see `scoped_voice.rs`'s module doc).
    pub async fn scoped_voice_select_devices(
        &self,
        input_device_id: Option<String>,
        output_device_id: Option<String>,
    ) -> Result<ScopedVoiceStateResponse, DesktopStateError> {
        let devices = VoiceDeviceSelection {
            input_device_id: parse_audio_device_id(input_device_id)?,
            output_device_id: parse_audio_device_id(output_device_id)?,
        };
        let identity = self.voice_identity().await?;
        let mut media = self.voice.media.lock().await;
        self.voice.save(&devices, self.voice.gate.push_to_talk())?;
        let changed = media.devices != devices;
        media.devices = devices.clone();
        // Selecting the same devices is the explicit Try again: devices that do not run on the
        // media, or stand on the default after failing, are opened anew from a fresh listing.
        let retry = media.attached.as_ref().is_none_or(|attached| {
            let state = attached.devices.state();
            state.needs_retry() || matches!(state, DeviceState::Fallback)
        });
        if changed || retry {
            self.voice.reopen(&mut media).await;
        }
        self.voice.changed();
        let response = self.voice_state_response(identity, &media);
        drop(media);
        if changed {
            self.voice.mic_test_devices(&devices).await;
        }
        // Selecting the same devices is also the explicit Retry audio action.
        self.dm_call_reopen_devices(&devices).await;
        Ok(response)
    }

    /// Joins `channel_id`, a voice channel of `space_id`, and attaches media
    /// to the participation (plan slice V8): moves there from the channel
    /// the device is in, keeping its media running. Devices that do not
    /// open leave it joined without media, with the reason in the state.
    /// Refused `already_in_call` while a DM call holds the one call slot.
    pub async fn scoped_voice_join(
        &self,
        space_id: String,
        channel_id: String,
    ) -> Result<ScopedVoiceStateResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        // Keep the original identity across readiness and open the vault afterward.
        let binding = self
            .capture_device_unlock_binding(DesktopStateError::DeviceUnlock)
            .await?;
        self.app
            .dm_calls()
            .join_space_voice(|| ())
            .map_err(map_dm_call_error)?;
        self.app
            .scoped_rooms()
            .await_voice_join_standing(room_id, channel_id)
            .await
            .map_err(map_scoped_room_error)?;
        let (device, unlocked_binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let mut media = self.voice.media.lock().await;
        let identity = {
            let _operation = self.operations.write().await;
            if binding != unlocked_binding || !self.device_binding_is_current(&binding, &device) {
                device.lock();
                return Err(scoped_stale_binding());
            }
            let identity = device.identity();
            // The participation signs its heartbeats with it until it ends.
            let device = device.into_shared_signing_device();
            self.app
                .dm_calls()
                .join_space_voice(|| {
                    self.app
                        .scoped_rooms()
                        .join_voice(&device, room_id, channel_id)
                })
                .map_err(map_dm_call_error)?
                .map_err(map_scoped_room_error)?;
            identity
        };
        self.voice.attach(&mut media).await;
        self.voice.changed();
        Ok(self.voice_state_response(identity, &media))
    }

    /// Leaves the voice channel the device is in, stopping its media and
    /// closing the push-to-talk gate (plan slice V8); nothing when it is in
    /// none.
    pub async fn scoped_voice_leave(&self) -> Result<ScopedVoiceStateResponse, DesktopStateError> {
        let identity = self.voice_identity().await?;
        let mut media = self.voice.media.lock().await;
        let left = self
            .app
            .scoped_rooms()
            .leave_voice()
            .map_err(map_scoped_room_error);
        DesktopVoice::detach(&mut media).await;
        self.voice.gate.set_held(false);
        left?;
        self.voice.changed();
        Ok(self.voice_state_response(identity, &media))
    }

    /// Sets the device's own mute and deafen in its voice channel through
    /// its presence flags, which mute and deafen its media too (plan slice
    /// V8). Refused `scoped_rejected` outside a voice channel.
    pub async fn scoped_voice_set_flags(
        &self,
        muted: bool,
        deafened: bool,
    ) -> Result<ScopedVoiceStateResponse, DesktopStateError> {
        let identity = self.voice_identity().await?;
        let media = self.voice.media.lock().await;
        self.app
            .scoped_rooms()
            .set_voice_flags(muted, deafened)
            .map_err(map_scoped_room_error)?;
        if !muted {
            self.voice.gate.reset_idle();
        }
        #[cfg(target_os = "android")]
        if let Some(attached) = media.attached.as_ref() {
            crate::android_audio::notify_muted(attached.devices.session_key(), muted, false);
        }
        self.voice.changed();
        Ok(self.voice_state_response(identity, &media))
    }

    /// Turns push-to-talk on or off and persists it (plan slice V8); the
    /// gate closes either way.
    pub async fn scoped_voice_set_push_to_talk(
        &self,
        enabled: bool,
    ) -> Result<ScopedVoiceStateResponse, DesktopStateError> {
        let identity = self.voice_identity().await?;
        let media = self.voice.media.lock().await;
        self.voice.save(&media.devices, enabled)?;
        self.voice.gate.set_push_to_talk(enabled);
        self.voice.changed();
        Ok(self.voice_state_response(identity, &media))
    }

    /// Holds the push-to-talk gate open or closes it (plan slice V8): local
    /// only, lock-free, never a presence or mute change. Answers whether
    /// capture is sent now.
    pub fn scoped_voice_set_transmit(&self, held: bool) -> ScopedVoiceTransmitResponse {
        self.voice.gate.set_held(held);
        self.voice.changed();
        ScopedVoiceTransmitResponse {
            transmitting: self.voice.gate.transmits(),
        }
    }

    /// Turns the AI noise suppression on or off and persists it (test round
    /// 1, T17). It tunes every voice media while it runs -- a voice channel's
    /// and a DM call's -- and the microphone test; a setting that could not
    /// be saved changes nothing.
    pub async fn scoped_voice_set_noise_suppression(
        &self,
        enabled: bool,
    ) -> Result<ScopedVoiceStateResponse, DesktopStateError> {
        let identity = self.voice_identity().await?;
        let media = self.voice.media.lock().await;
        let hub = &self.voice.media_hub;
        let previous = hub.tuning();
        hub.set_tuning(VoiceTuning {
            ai_noise_suppression: enabled,
            ..previous
        });
        if let Err(error) = self
            .voice
            .save(&media.devices, self.voice.gate.push_to_talk())
        {
            hub.set_tuning(previous);
            return Err(error);
        }
        self.voice.changed();
        Ok(self.voice_state_response(identity, &media))
    }

    /// Lets the echo canceller hear the whole system's sound, or not, and
    /// persists it: a running call follows at once. macOS asks the
    /// person when a call first uses it. Refused `scoped_invalid_input`
    /// where the platform leaves nothing to choose; a setting that could not
    /// be saved changes nothing.
    pub async fn scoped_voice_set_system_echo(
        &self,
        enabled: bool,
    ) -> Result<ScopedVoiceStateResponse, DesktopStateError> {
        if !self.voice.backend().offers_system_echo() {
            return Err(scoped_invalid_input());
        }
        let identity = self.voice_identity().await?;
        let media = self.voice.media.lock().await;
        let hub = &self.voice.media_hub;
        let previous = hub.system_echo();
        hub.set_system_echo(enabled);
        if let Err(error) = self
            .voice
            .save(&media.devices, self.voice.gate.push_to_talk())
        {
            hub.set_system_echo(previous);
            return Err(error);
        }
        self.voice.changed();
        Ok(self.voice_state_response(identity, &media))
    }

    /// Sets the voice gate's sensitivity, `0..=100` percent of the level
    /// meter's scale, and persists it (test round 1, T27) when `commit`;
    /// without it the sensitivity only applies, as a slider being dragged
    /// asks. Refused `scoped_invalid_input` beyond 100.
    pub async fn scoped_voice_set_input_sensitivity(
        &self,
        percent: u8,
        commit: bool,
    ) -> Result<ScopedVoiceStateResponse, DesktopStateError> {
        if percent > MAX_GATE_SENSITIVITY {
            return Err(scoped_invalid_input());
        }
        let identity = self.voice_identity().await?;
        let media = self.voice.media.lock().await;
        let hub = &self.voice.media_hub;
        let previous = hub.tuning();
        hub.set_tuning(VoiceTuning {
            gate_sensitivity: percent,
            ..previous
        });
        if commit
            && let Err(error) = self
                .voice
                .save(&media.devices, self.voice.gate.push_to_talk())
        {
            hub.set_tuning(previous);
            return Err(error);
        }
        self.voice.changed();
        Ok(self.voice_state_response(identity, &media))
    }

    /// Turns the microphone test on or off, and hearing oneself with it (test
    /// round 1, T27; see `mic_test.rs`). Needs no account: the devices belong
    /// to the machine. Answers how the test stands.
    pub async fn scoped_voice_mic_test(
        &self,
        active: bool,
        hearing: bool,
    ) -> ScopedVoiceMicTestResponse {
        let generation = self
            .voice
            .mic_test
            .generation
            .load(std::sync::atomic::Ordering::Acquire);
        let selection = self.voice.media.lock().await.devices.clone();
        self.voice
            .set_mic_test(self, generation, active, hearing, selection)
            .await
    }

    /// The window went to the tray or the phone app to the background (`hidden`), or came back:
    /// no microphone test runs where nobody sees it.
    pub(crate) fn mic_test_hidden(&self, hidden: bool) {
        self.voice
            .mic_test
            .hidden
            .store(hidden, std::sync::atomic::Ordering::Release);
        if hidden {
            self.stop_voice_test();
        }
    }

    /// Stops the microphone test from a place that cannot wait, whatever the page still asks.
    pub(super) fn stop_voice_test(&self) {
        let voice = Arc::clone(&self.voice);
        let generation = voice
            .mic_test
            .generation
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel)
            .wrapping_add(1);
        crate::crash_capture::spawn_logged(async move {
            voice.stop_mic_test(Some(generation)).await;
        });
    }

    /// Follows the microphone test's input level.
    #[must_use]
    pub(crate) fn subscribe_voice_level(&self) -> watch::Receiver<ScopedVoiceLevel> {
        self.voice.mic_test.subscribe_level()
    }

    /// Follows how the microphone test stands.
    #[must_use]
    pub(crate) fn subscribe_mic_test(&self) -> watch::Receiver<ScopedVoiceMicTestResponse> {
        self.voice.mic_test.subscribe_status()
    }

    /// Every person whose volume on this device differs from the default
    /// (test round 1, T12).
    pub async fn scoped_voice_peer_volumes(&self) -> ScopedVoicePeerVolumesResponse {
        ScopedVoicePeerVolumesResponse {
            volumes: self
                .voice
                .media_hub
                .volumes()
                .into_iter()
                .map(|(account_id, volume)| peer_volume_response(account_id, volume))
                .collect(),
        }
    }

    /// Plays `account_id` at `gain_percent` (`0..=200`) percent of their own
    /// level, muted or not, on every voice media -- now and whenever their
    /// link comes up -- and, when `commit`, keeps it on this machine; without
    /// it the volume only applies, as a slider being dragged asks. Refused
    /// `invalid_account_id` for a malformed account, `scoped_invalid_input`
    /// for a gain beyond 200, `scoped_rejected` when so many people already
    /// have a volume that another cannot be kept (the volume does not apply
    /// either) and `scoped_storage_unavailable` when it could not be written
    /// (the volume still applies).
    pub async fn scoped_voice_set_peer_volume(
        &self,
        account_id: String,
        gain_percent: u16,
        muted: bool,
        commit: bool,
    ) -> Result<ScopedVoicePeerVolumeResponse, DesktopStateError> {
        let account_id = parse_account_id(&account_id)?;
        if gain_percent > MAX_PEER_GAIN_PERCENT {
            return Err(scoped_invalid_input());
        }
        let volume = PeerVolume {
            gain_percent,
            muted,
        };
        self.voice
            .media_hub
            .set_volume(account_id, volume, commit)
            .map_err(|error| match error {
                VolumeError::Full => DesktopStateError::Scoped(ScopedErrorKind::Rejected),
                VolumeError::NotSaved => {
                    DesktopStateError::Scoped(ScopedErrorKind::StorageUnavailable)
                }
            })?;
        Ok(peer_volume_response(account_id, volume))
    }

    /// The local voice state (plan slice V8).
    pub async fn scoped_voice_state(&self) -> Result<ScopedVoiceStateResponse, DesktopStateError> {
        let identity = self.voice_identity().await?;
        let media = self.voice.media.lock().await;
        Ok(self.voice_state_response(identity, &media))
    }

    /// `channel_id`'s participants with their flags, each with this device's
    /// voice link to it (plan slice V8). Only for a reader of the channel.
    pub async fn scoped_voice_participants(
        &self,
        space_id: String,
        channel_id: String,
    ) -> Result<ScopedVoiceParticipantsResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let identity = self.voice_identity().await?;
        let rooms = self.app.scoped_rooms();
        let participants = rooms
            .voice_participants(room_id, channel_id)
            .map_err(map_scoped_projection_error)?;
        let links: Vec<ScopedVoiceLinkStatus> = rooms.voice_links();
        let local = (identity.account_id(), identity.device_id());
        Ok(ScopedVoiceParticipantsResponse {
            participants: participants
                .into_iter()
                .map(|participant| scoped_voice_participant_dto(participant, local, &links))
                .collect(),
        })
    }

    /// Who speaks in this device's voice channel now (plan slice V8).
    #[must_use]
    pub fn scoped_voice_speakers(&self) -> ScopedVoiceSpeakersResponse {
        let rooms = self.app.scoped_rooms();
        let Some((room_id, channel_id)) = rooms.local_voice_channel() else {
            return ScopedVoiceSpeakersResponse {
                space_id: None,
                channel_id: None,
                speakers: Vec::new(),
            };
        };
        ScopedVoiceSpeakersResponse {
            space_id: Some(encode_id(room_id.as_bytes())),
            channel_id: Some(encode_id(channel_id.as_bytes())),
            speakers: rooms
                .voice_speakers()
                .into_iter()
                .map(scoped_voice_speaker_dto)
                .collect(),
        }
    }

    /// Follows the local voice state: moves at every change (see
    /// `scoped_voice.rs`'s module doc's "Changes").
    #[must_use]
    pub(crate) fn subscribe_voice_changes(&self) -> watch::Receiver<u64> {
        self.voice.changes.subscribe()
    }

    /// Follows how this device's voice links stand.
    #[must_use]
    pub(crate) fn subscribe_voice_links(&self) -> watch::Receiver<Vec<ScopedVoiceLinkStatus>> {
        self.app.scoped_rooms().subscribe_voice_links()
    }

    /// Follows how a large voice call stands on this device.
    #[must_use]
    pub(crate) fn subscribe_voice_call(&self) -> watch::Receiver<ScopedVoiceCallStatus> {
        self.app.scoped_rooms().subscribe_voice_call_status()
    }

    /// P3: follows every group call's ringing/live change for the tray window's dormancy.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(crate) fn subscribe_group_calls(&self) -> watch::Receiver<u64> {
        self.app.scoped_rooms().subscribe_group_calls()
    }

    /// "Try another route" (P-VOICE-FORWARDERS): in a call on forwarders,
    /// this device takes its audio from another forwarder. `false` without
    /// voice media.
    #[must_use]
    pub fn scoped_voice_try_another_route(&self) -> bool {
        self.app.scoped_rooms().try_another_voice_route()
    }

    /// Follows who speaks in this device's voice channel.
    #[must_use]
    pub(crate) fn subscribe_voice_speakers(&self) -> watch::Receiver<Vec<(AccountId, DeviceId)>> {
        self.app.scoped_rooms().subscribe_voice_speakers()
    }

    /// Leaves the voice channel and shuts its devices down as the desktop
    /// shuts down, while the network can still carry the leaving state.
    pub(super) async fn shutdown_voice(&self) {
        self.voice.stop_mic_test(None).await;
        let mut media = self.voice.media.lock().await;
        let _ = self.app.scoped_rooms().leave_voice();
        DesktopVoice::detach(&mut media).await;
    }

    /// The ready account's identity, checked under `self.operations`.
    async fn voice_identity(&self) -> Result<LocalIdentity, DesktopStateError> {
        let _operation = self.operations.write().await;
        match self.ready_account()? {
            StartupAccount::Ready(identity) => Ok(identity),
            _ => unreachable!("ready_account returned a non-ready account"),
        }
    }

    fn voice_state_response(
        &self,
        identity: LocalIdentity,
        media: &VoiceMedia,
    ) -> ScopedVoiceStateResponse {
        let rooms = self.app.scoped_rooms();
        let tuning = self.voice.media_hub.tuning();
        let channel =
            rooms
                .local_voice_join()
                .map(|(room_id, channel_id, join_id)| {
                    let own = rooms.voice_participants(room_id, channel_id).ok().and_then(
                        |participants| {
                            participants.into_iter().find(|participant| {
                                participant.account_id == identity.account_id()
                                    && participant.device_id == identity.device_id()
                            })
                        },
                    );
                    ScopedVoiceChannelDto {
                        space_id: encode_id(room_id.as_bytes()),
                        channel_id: encode_id(channel_id.as_bytes()),
                        join_id: encode_id(join_id.as_bytes()),
                        video: own.as_ref().is_some_and(|participant| participant.video),
                        can_share: own
                            .as_ref()
                            .is_some_and(|participant| participant.can_stream),
                        muted: own.as_ref().is_some_and(|participant| participant.muted),
                        deafened: own.as_ref().is_some_and(|participant| participant.deafened),
                    }
                });
        ScopedVoiceStateResponse {
            channel,
            media_active: media.attached.is_some(),
            // Devices that do not open on the running media are told as a DM call tells them;
            // the media itself runs (`mediaActive`) while the keeper tries them again.
            media_error: media.error.map(VoiceMediaFailure::code).or_else(|| {
                match media.attached.as_ref()?.devices.state() {
                    DeviceState::Lost(error) => Some(error.code()),
                    _ => None,
                }
            }),
            device_state: media
                .attached
                .as_ref()
                .map(|attached| attached.devices.state().code()),
            push_to_talk: self.voice.gate.push_to_talk(),
            transmit_held: self.voice.gate.held(),
            input_device_id: media.devices.input_device_id.clone(),
            output_device_id: media.devices.output_device_id.clone(),
            ai_noise_suppression: tuning.ai_noise_suppression,
            input_sensitivity: tuning.gate_sensitivity,
            system_echo: self
                .voice
                .backend()
                .offers_system_echo()
                .then(|| self.voice.media_hub.system_echo()),
            call: ScopedVoiceCallDto::of(rooms.voice_call_status()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::BTreeSet,
        sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    };

    use hub_app::{
        MeterReading, ScreenShareError, ShareBestFor, ShareFrameRate, ShareQuality,
        ShareResolution, ShareSession, ShareSettings, StreamSettings,
    };
    use hub_core::room_scoped_control::{RoomChannelAccessGrantee, RoomChannelAccessMode};
    use hub_core::wire::AudioCodecProfile;

    use super::super::{ScopedChannelAccessChoice, now_ms};
    use super::*;
    use crate::voice_audio::MicTestStreams;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn scoped_voice_wait_leaves_desktop_reads_available() {
        use hub_core::room_scoped_session::ROOM_SCOPED_SESSION_ALPN;
        use hub_net::{
            IrohEndpointAddr, IrohEndpointId, MemoryNetwork, ScopedDialer, ScopedListener,
        };
        use std::time::Duration;

        async fn account() -> (tempfile::TempDir, DesktopState) {
            let directory = tempfile::tempdir().unwrap();
            let state = DesktopState::open(Some(directory.path())).unwrap();
            state
                .create_account_with_password(Some("TEST-pending-voice".to_owned()))
                .await
                .unwrap();
            (directory, state)
        }

        let (_owner_dir, owner) = account().await;
        let (_member_dir, member) = account().await;
        let owner_device = owner.app.unlock_local_device_platform_user().await.unwrap();
        let member_device = member
            .app
            .unlock_local_device_platform_user()
            .await
            .unwrap();
        let owner_endpoint = owner_device.identity().iroh_endpoint_id();
        let member_endpoint = member_device.identity().iroh_endpoint_id();
        let now = now_ms();
        let rooms = owner.app.scoped_rooms();
        let room = rooms
            .create_space(owner_device.signing_device(), "TEST Voice", now)
            .unwrap();
        let ticket = rooms
            .invite(
                owner_device.signing_device(),
                room.room_id,
                member_device.identity().account_id(),
                now,
            )
            .unwrap();
        let owner_device = owner_device.into_shared_signing_device();
        let member_device = member_device.into_shared_signing_device();

        let network = MemoryNetwork::new();
        let listener = network.listen(owner_endpoint, ROOM_SCOPED_SESSION_ALPN);
        let dialer = network.dialer(member_endpoint);
        let endpoint = IrohEndpointId::from_bytes(owner_endpoint.as_bytes()).unwrap();
        let (outbound, inbound) = tokio::join!(
            dialer.dial(IrohEndpointAddr::new(endpoint), ROOM_SCOPED_SESSION_ALPN),
            listener.accept(),
        );
        let (outbound, inbound) = (outbound.unwrap(), inbound.unwrap());
        let (initiated, accepted) = tokio::join!(
            hub_app::scoped_session_initiate(
                &member.app,
                outbound.clone(),
                room.room_id,
                &member_device,
                now
            ),
            hub_app::scoped_session_accept(&owner.app, inbound.clone(), &owner_device, now),
        );
        let (joined, admitted) = tokio::join!(
            hub_app::establish_and_join_scoped_session(
                member.app.clone(),
                outbound,
                initiated.unwrap(),
                member_device,
                Some(&ticket),
                now,
            ),
            hub_app::establish_and_join_scoped_session(
                owner.app.clone(),
                inbound,
                accepted.unwrap(),
                owner_device,
                None,
                now,
            ),
        );
        let (joined, admitted) = (joined.unwrap(), admitted.unwrap());
        tokio::time::timeout(Duration::from_secs(8), async {
            while member.app.scoped_rooms().join_policy(room.room_id).is_err() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the member's committed roster arrives");

        let join = member.scoped_voice_join(encode_id(room.room_id.as_bytes()), "42".repeat(32));
        tokio::pin!(join);
        tokio::select! {
            biased;
            result = &mut join => panic!("voice join finished before an unrelated desktop read: {result:?}"),
            spaces = member.scoped_list_spaces() => { spaces.unwrap(); }
        }
        let app = member.app.clone();
        tokio::time::timeout(
            Duration::from_secs(1),
            tokio::task::spawn_blocking(move || app.dm_calls().join_space_voice(|| ())),
        )
        .await
        .expect("the DM call slot stays available while waiting")
        .unwrap()
        .unwrap();
        assert!(member.app.scoped_rooms().local_voice_channel().is_none());
        let _ = joined.stop().await;
        let _ = admitted.stop().await;
    }

    /// Plan slice S47b: a participant row carries the member's display name,
    /// and `null` for one this device holds no name of.
    #[test]
    fn scoped_voice_participant_dto_carries_the_display_name() {
        let account_id = AccountId::from_bytes([3; 32]);
        let device_id = DeviceId::from_bytes([4; 32]);
        let participant = |display_name: Option<&str>| ScopedVoiceParticipant {
            video: false,
            can_stream: true,
            account_id,
            display_name: display_name.map(str::to_owned),
            device_id,
            muted: true,
            deafened: false,
            since_ms: 7,
            blocked: false,
        };

        let named = serde_json::to_value(scoped_voice_participant_dto(
            participant(Some("Ada")),
            (account_id, device_id),
            &[],
        ))
        .unwrap();
        assert_eq!(named["displayName"], "Ada");
        assert_eq!(named["isLocal"], true);
        assert_eq!(named["muted"], true);
        assert!(named["link"].is_null());
        let unnamed = serde_json::to_value(scoped_voice_participant_dto(
            participant(None),
            (AccountId::from_bytes([5; 32]), device_id),
            &[],
        ))
        .unwrap();
        assert!(unnamed["displayName"].is_null());
        assert_eq!(unnamed["isLocal"], false);
        assert_eq!(unnamed["blocked"], false);
    }

    /// Plan slice S40: a participant the local account blocked is flagged,
    /// and the row carries exactly the keys the bridge's parser reads.
    #[test]
    fn scoped_voice_participant_dto_flags_a_blocked_participant() {
        let account_id = AccountId::from_bytes([3; 32]);
        let device_id = DeviceId::from_bytes([4; 32]);
        let blocked = ScopedVoiceParticipant {
            video: false,
            can_stream: true,
            account_id,
            display_name: None,
            device_id,
            muted: false,
            deafened: false,
            since_ms: 7,
            blocked: true,
        };

        let row = serde_json::to_value(scoped_voice_participant_dto(
            blocked,
            (AccountId::from_bytes([5; 32]), device_id),
            &[],
        ))
        .unwrap();
        assert_eq!(row["blocked"], true);
        let mut keys: Vec<&String> = row.as_object().unwrap().keys().collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "accountId",
                "blocked",
                "deafened",
                "deviceId",
                "displayName",
                "isLocal",
                "link",
                "muted",
                "sinceMs",
                "video",
            ]
        );
    }

    /// A voice audio backend with no device: it records what it opened and
    /// how often it was asked to, can refuse to open, lists `mic`, `mic-2`
    /// and `speakers` less the ones unplugged (which it refuses to open),
    /// and loses its device on demand as a real one does -- its streams
    /// report the fault, and again on shutdown, and leave the media running.
    #[derive(Default)]
    struct FakeVoiceAudio {
        state: Mutex<FakeAudioState>,
        open_streams: Arc<AtomicUsize>,
        attempts: AtomicUsize,
        /// The keeper's device watch, called to tell it the system's devices changed.
        watch: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
    }

    #[derive(Default)]
    struct FakeAudioState {
        refuse: Option<VoiceAudioError>,
        /// Refuses this many more opens with `refuse_next`'s error, then opens.
        refuse_next: Option<(usize, VoiceAudioError)>,
        unplugged: BTreeSet<String>,
        /// The whole system's sound can be had, as on Windows and macOS.
        offers_system_echo: bool,
        opened: Vec<VoiceDeviceSelection>,
        current: Option<FakeOpened>,
        mics: Vec<Arc<FakeMic>>,
    }

    /// The devices the fake backend opened last: what their shutdown
    /// reports, the media they feed, and where their fault goes.
    struct FakeOpened {
        fault: Arc<Mutex<Option<VoiceAudioError>>>,
        media: Arc<LiveAudioMediaHandle>,
        report: Option<VoiceStreamFault>,
    }

    struct FakeStreams {
        fault: Arc<Mutex<Option<VoiceAudioError>>>,
        open_streams: Arc<AtomicUsize>,
    }

    /// One microphone test the fake backend opened: what it was given and
    /// what it answers.
    #[derive(Default)]
    struct FakeMic {
        selection: VoiceDeviceSelection,
        tuning: Mutex<VoiceTuning>,
        hearing: AtomicBool,
        /// What every look at the level answers.
        level: Mutex<MeterReading>,
        /// Set to make the devices stop, as a lost device does.
        fault: Mutex<Option<VoiceAudioError>>,
        shut_down: AtomicBool,
    }

    struct FakeMicStreams {
        mic: Arc<FakeMic>,
    }

    impl MicTestStreams for FakeMicStreams {
        fn set_tuning(&self, tuning: VoiceTuning) {
            *self.mic.tuning.lock().unwrap() = tuning;
        }

        fn set_hearing(&self, hearing: bool) {
            self.mic.hearing.store(hearing, Ordering::Release);
        }

        fn read_level(&self) -> MeterReading {
            *self.mic.level.lock().unwrap()
        }

        fn is_stopped(&self) -> bool {
            self.mic.fault.lock().unwrap().is_some()
        }

        fn shutdown(self: Box<Self>) -> Result<(), VoiceAudioError> {
            self.mic.shut_down.store(true, Ordering::Release);
            self.mic.fault.lock().unwrap().take().map_or(Ok(()), Err)
        }
    }

    impl VoiceAudioBackend for FakeVoiceAudio {
        fn offers_system_echo(&self) -> bool {
            self.state.lock().unwrap().offers_system_echo
        }

        fn devices(&self) -> Result<VoiceAudioDevices, VoiceAudioError> {
            let state = self.state.lock().unwrap();
            let listed = |id: &str, name: &str, is_default: bool| {
                (!state.unplugged.contains(id)).then(|| VoiceAudioDevice {
                    id: id.to_owned(),
                    name: name.to_owned(),
                    is_default,
                })
            };
            Ok(VoiceAudioDevices {
                inputs: [
                    listed("mic", "Microphone", true),
                    listed("mic-2", "Headset microphone", false),
                ]
                .into_iter()
                .flatten()
                .collect(),
                outputs: listed("speakers", "Speakers", true).into_iter().collect(),
            })
        }

        fn open(
            &self,
            selection: &VoiceDeviceSelection,
            media: Arc<LiveAudioMediaHandle>,
            _gate: Arc<VoiceTransmitGate>,
            report: VoiceStreamFault,
        ) -> Result<Box<dyn VoiceAudioStreams>, VoiceAudioFailure> {
            self.attempts.fetch_add(1, Ordering::AcqRel);
            let mut state = self.state.lock().unwrap();
            if let Some(error) = state.refuse {
                return Err(error.into());
            }
            if let Some((left, error)) = state.refuse_next.take() {
                if left > 1 {
                    state.refuse_next = Some((left - 1, error));
                }
                return Err(error.into());
            }
            let named = [&selection.input_device_id, &selection.output_device_id];
            if named
                .into_iter()
                .flatten()
                .any(|id| state.unplugged.contains(id))
            {
                return Err(VoiceAudioError::DeviceUnavailable.into());
            }
            state.opened.push(selection.clone());
            let fault = Arc::new(Mutex::new(None));
            state.current = Some(FakeOpened {
                fault: Arc::clone(&fault),
                media,
                report: Some(report),
            });
            self.open_streams.fetch_add(1, Ordering::AcqRel);
            Ok(Box::new(FakeStreams {
                fault,
                open_streams: Arc::clone(&self.open_streams),
            }))
        }

        fn watch_devices(&self, on_change: Box<dyn Fn() + Send + Sync>) -> Option<Box<dyn Send>> {
            *self.watch.lock().unwrap() = Some(on_change);
            Some(Box::new(()))
        }

        fn open_mic_test(
            &self,
            selection: &VoiceDeviceSelection,
            tuning: VoiceTuning,
            hearing: bool,
        ) -> Result<Box<dyn MicTestStreams>, VoiceAudioError> {
            let mut state = self.state.lock().unwrap();
            if let Some(error) = state.refuse {
                return Err(error);
            }
            let mic = Arc::new(FakeMic {
                selection: selection.clone(),
                tuning: Mutex::new(tuning),
                hearing: AtomicBool::new(hearing),
                ..FakeMic::default()
            });
            state.mics.push(Arc::clone(&mic));
            Ok(Box::new(FakeMicStreams { mic }))
        }
    }

    impl VoiceAudioStreams for FakeStreams {
        fn shutdown(self: Box<Self>) -> Result<(), VoiceAudioError> {
            self.open_streams.fetch_sub(1, Ordering::AcqRel);
            self.fault.lock().unwrap().take().map_or(Ok(()), Err)
        }
    }

    impl FakeVoiceAudio {
        fn refuse(&self, error: Option<VoiceAudioError>) {
            self.state.lock().unwrap().refuse = error;
        }

        /// The next `times` opens fail with `error`; the ones after open.
        fn refuse_next(&self, times: usize, error: VoiceAudioError) {
            self.state.lock().unwrap().refuse_next = Some((times, error));
        }

        /// The system tells the keeper's watch that its devices changed.
        fn devices_changed(&self) {
            let watch = self.watch.lock().unwrap();
            (watch.as_ref().expect("the keeper watches the devices"))();
        }

        fn opened(&self) -> Vec<VoiceDeviceSelection> {
            self.state.lock().unwrap().opened.clone()
        }

        /// How often voice devices were asked to open, refused or not.
        fn attempts(&self) -> usize {
            self.attempts.load(Ordering::Acquire)
        }

        /// The device `id` disappears from the list and no longer opens.
        fn unplug(&self, id: &str) {
            self.state.lock().unwrap().unplugged.insert(id.to_owned());
        }

        /// The device `id` is back.
        fn plug(&self, id: &str) {
            self.state.lock().unwrap().unplugged.remove(id);
        }

        fn live_streams(&self) -> usize {
            self.open_streams.load(Ordering::Acquire)
        }

        /// The media the devices opened last feed.
        fn media(&self) -> Arc<LiveAudioMediaHandle> {
            let state = self.state.lock().unwrap();
            Arc::clone(&state.current.as_ref().expect("devices were opened").media)
        }

        /// Every microphone test opened, oldest first.
        fn mics(&self) -> Vec<Arc<FakeMic>> {
            self.state.lock().unwrap().mics.clone()
        }

        /// The microphone test opened last.
        fn mic(&self) -> Arc<FakeMic> {
            Arc::clone(self.mics().last().expect("a microphone test was opened"))
        }

        /// How many microphone tests have their devices open.
        fn live_mics(&self) -> usize {
            self.mics()
                .iter()
                .filter(|mic| !mic.shut_down.load(Ordering::Acquire))
                .count()
        }

        /// The open device disappears, or the system default it follows
        /// changes: the worker reports the fault, which its shutdown reports
        /// again, and leaves the media running.
        fn lose_device(&self) {
            let mut state = self.state.lock().unwrap();
            let opened = state.current.as_mut().expect("devices were opened");
            *opened.fault.lock().unwrap() = Some(VoiceAudioError::DeviceUnavailable);
            let report = opened
                .report
                .take()
                .expect("the devices had not failed yet");
            let _ = report.send(VoiceAudioError::DeviceUnavailable.into());
        }
    }

    /// A fresh account, no network, and the fake backend. The returned
    /// directory owns the store and must outlive `state`.
    async fn voice_state() -> (tempfile::TempDir, DesktopState, Arc<FakeVoiceAudio>) {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        let audio = Arc::new(FakeVoiceAudio::default());
        state.voice.set_backend(audio.clone());
        (directory, state, audio)
    }

    /// A Space with two open voice channels and one text channel: its id,
    /// then the channels' ids.
    async fn voice_space(state: &DesktopState) -> (String, String, String, String) {
        let created = state
            .scoped_create_space("Voice Space".to_owned())
            .await
            .unwrap();
        let space_id = serde_json::to_value(created).unwrap()["spaceId"]
            .as_str()
            .unwrap()
            .to_owned();
        let room_id = parse_scoped_room_id(&space_id).unwrap();
        let device = state.app.unlock_local_device_platform_user().await.unwrap();
        let open = [(
            RoomChannelAccessGrantee::Everyone,
            RoomChannelAccessMode::READ_WRITE,
        )];
        let now = now_ms();
        let rooms = state.app.scoped_rooms();
        let lounge = rooms
            .create_voice_channel(device.signing_device(), room_id, "lounge", &open, now)
            .unwrap();
        let stage = rooms
            .create_voice_channel(device.signing_device(), room_id, "stage", &open, now + 1)
            .unwrap();
        device.lock();
        let text = state
            .scoped_create_channel(
                space_id.clone(),
                "general".to_owned(),
                ScopedChannelAccessChoice::Open,
                None,
            )
            .await
            .unwrap();
        let text = serde_json::to_value(text).unwrap()["channelId"]
            .as_str()
            .unwrap()
            .to_owned();
        (
            space_id,
            encode_id(lounge.as_bytes()),
            encode_id(stage.as_bytes()),
            text,
        )
    }

    fn json<T: Serialize>(value: T) -> serde_json::Value {
        serde_json::to_value(value).unwrap()
    }

    /// Waits until the local voice state satisfies `done`, woken by its
    /// changes.
    async fn voice_state_until(
        state: &DesktopState,
        mut done: impl FnMut(&serde_json::Value) -> bool,
    ) -> serde_json::Value {
        let mut changes = state.subscribe_voice_changes();
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let voice = json(state.scoped_voice_state().await.unwrap());
                if done(&voice) {
                    return voice;
                }
                changes.changed().await.unwrap();
            }
        })
        .await
        .expect("the voice state never got there")
    }

    #[tokio::test]
    async fn joining_attaches_media_and_moving_channels_keeps_it() {
        let (_directory, state, audio) = voice_state().await;
        let (space_id, lounge, stage, _) = voice_space(&state).await;

        let joined = json(
            state
                .scoped_voice_join(space_id.clone(), lounge.clone())
                .await
                .unwrap(),
        );
        assert_eq!(joined["channel"]["spaceId"], space_id);
        assert_eq!(joined["channel"]["channelId"], lounge);
        assert_eq!(joined["channel"]["muted"], false);
        assert_eq!(joined["mediaActive"], true);
        assert!(joined["mediaError"].is_null());
        assert_eq!(
            joined["call"],
            serde_json::json!({ "forwarded": false, "relayingFor": 0, "notice": null })
        );
        assert_eq!(audio.live_streams(), 1);
        let media = audio.media();

        let moved = json(
            state
                .scoped_voice_join(space_id.clone(), stage.clone())
                .await
                .unwrap(),
        );
        assert_eq!(moved["channel"]["channelId"], stage);
        assert_eq!(moved["mediaActive"], true);
        assert_eq!(audio.opened().len(), 1, "moving never reopens the devices");
        assert!(!media.is_stopped(), "moving keeps the media running");

        let participants = json(
            state
                .scoped_voice_participants(space_id.clone(), stage.clone())
                .await
                .unwrap(),
        );
        let participants = participants["participants"].as_array().unwrap();
        assert_eq!(participants.len(), 1);
        assert_eq!(participants[0]["isLocal"], true);
        assert!(participants[0]["link"].is_null());
        let speakers = json(state.scoped_voice_speakers());
        assert_eq!(speakers["channelId"], stage);
        assert_eq!(speakers["speakers"], serde_json::json!([]));

        let left = json(state.scoped_voice_leave().await.unwrap());
        assert!(left["channel"].is_null());
        assert_eq!(left["mediaActive"], false);
        assert!(media.is_stopped(), "leaving stops the media");
        assert_eq!(audio.live_streams(), 0, "leaving shuts the devices down");
    }

    /// Where voice is unsupported no retry helps: the device stays in its channel without media.
    #[tokio::test]
    async fn devices_that_do_not_open_leave_the_device_joined_without_media() {
        let (_directory, state, audio) = voice_state().await;
        let (space_id, lounge, _, _) = voice_space(&state).await;
        audio.refuse(Some(VoiceAudioError::Unsupported));

        let joined = json(
            state
                .scoped_voice_join(space_id.clone(), lounge.clone())
                .await
                .unwrap(),
        );
        assert_eq!(joined["channel"]["channelId"], lounge);
        assert_eq!(joined["mediaActive"], false);
        assert_eq!(joined["mediaError"], "unsupported");

        audio.refuse(None);
        let retried = json(state.scoped_voice_select_devices(None, None).await.unwrap());
        assert_eq!(retried["mediaActive"], true);
        assert!(retried["mediaError"].is_null());
    }

    /// 0.0.1 report (2026-12): devices that failed on joining stopped the media, so nothing
    /// tried them again until a tester found Try again. The media now runs on and the keeper
    /// retries them, each try a fresh listing and open, until they open.
    #[tokio::test]
    async fn devices_that_do_not_open_on_joining_are_retried_until_they_do() {
        let (_directory, state, audio) = voice_state().await;
        let (space_id, lounge, _, _) = voice_space(&state).await;
        audio.refuse_next(3, VoiceAudioError::Failed);

        let joined = json(state.scoped_voice_join(space_id, lounge).await.unwrap());
        assert_eq!(
            joined["mediaActive"], true,
            "the media runs without its devices"
        );
        assert_eq!(joined["deviceState"], "lost");
        assert_eq!(joined["mediaError"], "audio_failed");

        let voice = voice_state_until(&state, |voice| voice["deviceState"] == "ready").await;
        assert!(voice["mediaError"].is_null());
        assert_eq!(audio.attempts(), 4, "three refused, the fourth opened");
        assert_eq!(audio.live_streams(), 1);
        assert!(!audio.media().is_stopped());
    }

    /// Try again on a kept, lost device opens it at once, past the retry pause.
    #[tokio::test]
    async fn try_again_opens_devices_that_do_not_open_at_once() {
        let (_directory, state, audio) = voice_state().await;
        let (space_id, lounge, _, _) = voice_space(&state).await;
        audio.refuse(Some(VoiceAudioError::DeviceBusy));
        let joined = json(state.scoped_voice_join(space_id, lounge).await.unwrap());
        assert_eq!(joined["mediaError"], "device_busy");

        tokio::time::sleep(Duration::from_millis(50)).await;
        audio.refuse(None);
        let retried = json(state.scoped_voice_select_devices(None, None).await.unwrap());
        assert_eq!(retried["deviceState"], "ready");
        assert!(retried["mediaError"].is_null());
        assert_eq!(audio.live_streams(), 1);
    }

    /// The system's word that its devices changed tries again at once, not after the pause the
    /// retries reached.
    #[tokio::test]
    async fn a_device_change_retries_at_once_past_the_pause() {
        let (_directory, state, audio) = voice_state().await;
        let (space_id, lounge, _, _) = voice_space(&state).await;
        audio.refuse(Some(VoiceAudioError::DeviceUnavailable));
        state.scoped_voice_join(space_id, lounge).await.unwrap();
        // Tries at 0, 0.25, 0.75 and 1.75 s; the next waits 2 s.
        eventually("four tries", || audio.attempts() >= 4).await;

        audio.refuse(None);
        let told = std::time::Instant::now();
        audio.devices_changed();
        voice_state_until(&state, |voice| voice["deviceState"] == "ready").await;
        assert!(
            told.elapsed() < Duration::from_millis(1_500),
            "opened {:?} after the change, not on the 2 s pause",
            told.elapsed()
        );
    }

    #[tokio::test]
    async fn native_end_owns_failed_open_and_rejects_replaced_session() {
        let (_directory, state, audio) = voice_state().await;
        let (space, lounge, _, _) = voice_space(&state).await;
        audio.refuse(Some(VoiceAudioError::Unsupported));
        state
            .scoped_voice_join(space.clone(), lounge.clone())
            .await
            .unwrap();
        let failed = {
            let media = state.voice.media.lock().await;
            assert!(media.attached.is_none());
            media.audio_session.unwrap()
        };
        assert!(state.android_space_audio_action(failed, 0, 0).await);
        assert!(json(state.scoped_voice_state().await.unwrap())["channel"].is_null());
        assert!(state.voice.media.lock().await.audio_session.is_none());
        state.scoped_voice_join(space, lounge).await.unwrap();
        let old = state.voice.media.lock().await.audio_session.unwrap();
        audio.refuse(None);
        state.scoped_voice_select_devices(None, None).await.unwrap();
        let current = state.voice.media.lock().await.audio_session.unwrap();
        assert_ne!(old, current);
        assert!(!state.android_space_audio_action(old, 0, 0).await);
        assert!(json(state.scoped_voice_state().await.unwrap())["channel"].is_object());
        assert!(state.android_space_audio_action(current, 0, 0).await);
        assert!(json(state.scoped_voice_state().await.unwrap())["channel"].is_null());
    }

    #[tokio::test]
    async fn selecting_devices_reopens_them_on_the_same_media_and_persists() {
        let (directory, state, audio) = voice_state().await;
        let (space_id, lounge, _, _) = voice_space(&state).await;
        state.scoped_voice_join(space_id, lounge).await.unwrap();
        let media = audio.media();

        let selected = json(
            state
                .scoped_voice_select_devices(Some("mic-2".to_owned()), None)
                .await
                .unwrap(),
        );
        assert_eq!(selected["inputDeviceId"], "mic-2");
        assert!(selected["outputDeviceId"].is_null());
        assert_eq!(selected["mediaActive"], true);
        assert_eq!(audio.opened().len(), 2);
        assert_eq!(audio.opened()[1].input_device_id.as_deref(), Some("mic-2"));
        assert_eq!(audio.live_streams(), 1, "the old devices were shut down");
        assert!(Arc::ptr_eq(&media, &audio.media()), "the same media");
        assert!(!media.is_stopped(), "the channel's media kept running");

        let settings = read_settings(&directory.path().join(VOICE_SETTINGS_FILE));
        assert_eq!(settings.devices.input_device_id.as_deref(), Some("mic-2"));

        let devices = json(state.scoped_voice_devices().await.unwrap());
        assert_eq!(devices["selectedInputDeviceId"], "mic-2");
        assert_eq!(devices["inputs"][0]["deviceId"], "mic");
        assert_eq!(devices["inputs"][0]["isDefault"], true);
    }

    /// Goes live in the call this device is in, once its link manager says
    /// it may speak there.
    async fn go_live(state: &DesktopState) -> ShareSession {
        let settings = ShareSettings {
            quality: ShareQuality {
                resolution: ShareResolution::P720,
                frame_rate: ShareFrameRate::Fps30,
                best_for: ShareBestFor::Motion,
            },
            stream: StreamSettings {
                codec: AudioCodecProfile::H264_ANNEXB,
                width: 1_280,
                height: 720,
                fps: 30,
                audio: false,
                source: hub_app::TrackKind::SCREEN,
                low: false,
            },
        };
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                match state.app.screen_share().start(settings).await {
                    Ok(share) => return share,
                    Err(ScreenShareError::NotInCall | ScreenShareError::NoSpeakStanding) => {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                    Err(error) => panic!("the share did not start: {error:?}"),
                }
            }
        })
        .await
        .expect("the device never went live")
    }

    fn share_is_live(state: &DesktopState) -> bool {
        !state.app.screen_share().state().live.is_empty()
    }

    /// Owner bug 2026-10-03: a sound card turned off and on mid-call cut the
    /// call and its screen share. A lost device leaves the media, the
    /// participation and the share running on silence, retries, and reopens
    /// on the same media once the device is back.
    #[tokio::test]
    async fn a_lost_device_keeps_the_media_and_the_share_and_reopens_when_it_returns() {
        let (_directory, state, audio) = voice_state().await;
        let (space_id, lounge, _, _) = voice_space(&state).await;
        state
            .scoped_voice_join(space_id, lounge.clone())
            .await
            .unwrap();
        let media = audio.media();
        let _share = go_live(&state).await;

        audio.refuse(Some(VoiceAudioError::DeviceUnavailable));
        audio.lose_device();
        let voice = voice_state_until(&state, |voice| voice["deviceState"] == "lost").await;
        assert_eq!(voice["mediaActive"], true);
        assert_eq!(
            voice["mediaError"], "device_unavailable",
            "the media runs; its devices say why there is no audio"
        );
        assert_eq!(voice["channel"]["channelId"], lounge, "presence stays");
        assert!(!media.is_stopped(), "the media runs on without the device");
        assert_eq!(audio.live_streams(), 0, "the lost streams were shut down");
        assert!(share_is_live(&state), "the share goes on");

        audio.refuse(None);
        let voice = voice_state_until(&state, |voice| voice["deviceState"] == "ready").await;
        assert_eq!(voice["mediaActive"], true);
        assert_eq!(audio.live_streams(), 1);
        assert!(
            Arc::ptr_eq(&media, &audio.media()),
            "reopened on the same media"
        );
        assert!(!media.is_stopped());
        assert!(share_is_live(&state), "the share never ended");
    }

    /// A stream on the system default reports the default's change as a
    /// fault: the devices reopen on the new default, on the same media, with
    /// one open.
    #[tokio::test]
    async fn a_changed_default_device_reopens_the_streams_on_the_same_media() {
        let (_directory, state, audio) = voice_state().await;
        let (space_id, lounge, _, _) = voice_space(&state).await;
        state.scoped_voice_join(space_id, lounge).await.unwrap();
        let media = audio.media();
        let _share = go_live(&state).await;

        audio.lose_device();
        eventually("the devices reopened", || {
            audio.opened().len() == 2 && audio.live_streams() == 1
        })
        .await;
        assert!(!media.is_stopped());
        assert!(Arc::ptr_eq(&media, &audio.media()));
        assert!(share_is_live(&state));
        let voice = json(state.scoped_voice_state().await.unwrap());
        assert_eq!(voice["mediaActive"], true);
        assert_eq!(voice["deviceState"], "ready");
        assert_eq!(audio.attempts(), 2, "one open for the change");
    }

    /// A selected device that is gone gives way to the system default while
    /// it is missing, and is taken back once it is listed again; the
    /// selection itself never changes.
    #[tokio::test]
    async fn a_missing_selected_device_falls_back_to_the_default_until_it_returns() {
        let (_directory, state, audio) = voice_state().await;
        let (space_id, lounge, _, _) = voice_space(&state).await;
        state
            .scoped_voice_select_devices(Some("mic-2".to_owned()), None)
            .await
            .unwrap();
        state.scoped_voice_join(space_id, lounge).await.unwrap();
        let media = audio.media();
        assert_eq!(audio.opened()[0].input_device_id.as_deref(), Some("mic-2"));

        audio.unplug("mic-2");
        audio.lose_device();
        let voice = voice_state_until(&state, |voice| voice["deviceState"] == "fallback").await;
        assert_eq!(voice["inputDeviceId"], "mic-2", "the selection stays");
        assert_eq!(
            audio.opened().last(),
            Some(&VoiceDeviceSelection::default()),
            "the system default stands in"
        );
        assert_eq!(audio.live_streams(), 1);
        assert!(!media.is_stopped());

        audio.plug("mic-2");
        voice_state_until(&state, |voice| voice["deviceState"] == "ready").await;
        assert_eq!(
            audio.opened().last().unwrap().input_device_id.as_deref(),
            Some("mic-2")
        );
        assert_eq!(audio.live_streams(), 1);
        assert!(Arc::ptr_eq(&media, &audio.media()));
        assert!(!media.is_stopped());
    }

    /// Owner bug 2026-10-03: switching the input mid-call broke the stream.
    /// A switch to devices that do not open keeps the media and the share,
    /// and the chosen devices open once they can.
    #[tokio::test]
    async fn a_device_that_does_not_open_on_a_switch_keeps_the_media_and_the_share() {
        let (_directory, state, audio) = voice_state().await;
        let (space_id, lounge, _, _) = voice_space(&state).await;
        state.scoped_voice_join(space_id, lounge).await.unwrap();
        let media = audio.media();
        let _share = go_live(&state).await;

        audio.refuse(Some(VoiceAudioError::DeviceBusy));
        let switched = json(
            state
                .scoped_voice_select_devices(Some("mic-2".to_owned()), None)
                .await
                .unwrap(),
        );
        assert_eq!(switched["inputDeviceId"], "mic-2");
        assert_eq!(switched["mediaActive"], true);
        assert_eq!(switched["mediaError"], "device_busy");
        assert_eq!(switched["deviceState"], "lost");
        assert!(!media.is_stopped());
        assert!(share_is_live(&state));

        audio.refuse(None);
        voice_state_until(&state, |voice| voice["deviceState"] == "ready").await;
        assert_eq!(
            audio.opened().last().unwrap().input_device_id.as_deref(),
            Some("mic-2")
        );
        assert_eq!(audio.live_streams(), 1);
        assert!(Arc::ptr_eq(&media, &audio.media()));
        assert!(share_is_live(&state));
    }

    /// A chosen selection that faults twice before STABLE_RUN opens the default and stays there
    /// until the person selects again or the system's devices change.
    #[tokio::test]
    async fn a_selection_that_faults_twice_before_stable_falls_back_until_selected_or_changed() {
        let (_directory, state, audio) = voice_state().await;
        let (space_id, lounge, _, _) = voice_space(&state).await;
        state
            .scoped_voice_select_devices(Some("mic-2".to_owned()), None)
            .await
            .unwrap();
        state.scoped_voice_join(space_id, lounge).await.unwrap();
        assert_eq!(
            audio.opened().last().unwrap().input_device_id.as_deref(),
            Some("mic-2")
        );

        audio.lose_device();
        eventually("the first short fault tries the selection again", || {
            audio.opened().len() == 2 && audio.live_streams() == 1
        })
        .await;
        assert_eq!(
            audio.opened().last().unwrap().input_device_id.as_deref(),
            Some("mic-2")
        );
        voice_state_until(&state, |voice| voice["deviceState"] == "ready").await;

        audio.lose_device();
        let fallback = voice_state_until(&state, |voice| voice["deviceState"] == "fallback").await;
        assert_eq!(fallback["inputDeviceId"], "mic-2", "the selection stays");
        assert_eq!(
            audio.opened().last(),
            Some(&VoiceDeviceSelection::default()),
            "the system default stands in after the second short fault"
        );
        assert_eq!(audio.live_streams(), 1);
        let opened = audio.opened().len();
        tokio::time::sleep(Duration::from_millis(700)).await;
        assert_eq!(
            audio.opened().len(),
            opened,
            "the failed selection is not tried again on its own"
        );
        assert_eq!(
            json(state.scoped_voice_state().await.unwrap())["deviceState"],
            "fallback"
        );

        audio.devices_changed();
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(
            audio.opened().len(),
            opened,
            "a change that lists the same devices is no reason to try again"
        );

        audio.unplug("speakers");
        audio.devices_changed();
        voice_state_until(&state, |voice| {
            voice["deviceState"] == "ready" && voice["inputDeviceId"] == "mic-2"
        })
        .await;
        assert_eq!(
            audio.opened().last().unwrap().input_device_id.as_deref(),
            Some("mic-2"),
            "a system device change tries the selection again"
        );

        audio.lose_device();
        eventually("the selection reopens after the device change", || {
            audio.opened().len() == opened + 2 && audio.live_streams() == 1
        })
        .await;
        voice_state_until(&state, |voice| voice["deviceState"] == "ready").await;
        audio.lose_device();
        let fallback = voice_state_until(&state, |voice| voice["deviceState"] == "fallback").await;
        assert_eq!(fallback["inputDeviceId"], "mic-2");
        assert_eq!(
            audio.opened().last(),
            Some(&VoiceDeviceSelection::default())
        );

        state
            .scoped_voice_select_devices(Some("mic-2".to_owned()), None)
            .await
            .unwrap();
        let ready = json(state.scoped_voice_state().await.unwrap());
        assert_eq!(ready["deviceState"], "ready");
        assert_eq!(
            audio.opened().last().unwrap().input_device_id.as_deref(),
            Some("mic-2"),
            "selecting the devices again tries them once more"
        );
    }

    /// While no device opens, the retries pause longer and longer: nothing
    /// spins.
    #[tokio::test]
    async fn a_missing_device_is_retried_with_a_growing_pause() {
        let (_directory, state, audio) = voice_state().await;
        let (space_id, lounge, _, _) = voice_space(&state).await;
        state.scoped_voice_join(space_id, lounge).await.unwrap();

        audio.refuse(Some(VoiceAudioError::DeviceUnavailable));
        audio.lose_device();
        voice_state_until(&state, |voice| voice["deviceState"] == "lost").await;
        let first = audio.attempts();
        tokio::time::sleep(Duration::from_millis(1_500)).await;
        let retries = audio.attempts() - first;
        assert!(
            (1..=4).contains(&retries),
            "{retries} attempts to open in 1.5 s"
        );
        assert!(!audio.media().is_stopped());
    }

    /// A DM call's devices are kept the same way: a lost device leaves the
    /// call's media running and reopens on it.
    #[tokio::test]
    async fn a_dm_calls_lost_device_keeps_the_call_media_and_reopens_it() {
        let (_directory, state, audio) = voice_state().await;
        let (handle, _io) = live_audio_media_channel();
        let handle = Arc::new(handle);
        state.dm_call_open_test_media(Arc::clone(&handle)).await;
        assert_eq!(audio.live_streams(), 1);

        audio.refuse(Some(VoiceAudioError::DeviceUnavailable));
        audio.lose_device();
        eventually("the lost streams were shut down", || {
            audio.live_streams() == 0
        })
        .await;
        assert!(!handle.is_stopped(), "the call's media runs on");

        tokio::time::pause();
        audio.refuse(None);
        state.scoped_voice_select_devices(None, None).await.unwrap();
        assert_eq!(audio.live_streams(), 1, "Retry audio bypasses the backoff");
        assert_eq!(audio.opened().len(), 2);
        assert!(!handle.is_stopped());
        assert!(Arc::ptr_eq(&handle, &audio.media()));
    }

    /// A person's volume, set with the voice commands, plays the friend of a
    /// DM call: on the call's media as it opens, and as it changes.
    #[tokio::test]
    async fn a_persons_volume_applies_to_a_dm_calls_media() {
        let (_directory, state, _audio) = voice_state().await;
        let friend = "62".repeat(32);
        let account = AccountId::from_bytes([0x62; 32]);
        state
            .scoped_voice_set_peer_volume(friend.clone(), 40, false, true)
            .await
            .unwrap();
        let (handle, _io) = live_audio_media_channel();
        let handle = Arc::new(handle);
        state.dm_call_open_test_media(Arc::clone(&handle)).await;
        let settings = handle.settings();
        assert_eq!(settings.peer_volume(account).gain_percent, 40);

        state
            .scoped_voice_set_peer_volume(friend, 180, true, false)
            .await
            .unwrap();
        assert_eq!(
            settings.peer_volume(account),
            PeerVolume {
                gain_percent: 180,
                muted: true,
            }
        );
    }

    #[tokio::test]
    async fn flags_go_through_presence_and_mute_the_media() {
        let (_directory, state, audio) = voice_state().await;
        let (space_id, lounge, _, _) = voice_space(&state).await;
        state.scoped_voice_join(space_id, lounge).await.unwrap();

        let muted = json(state.scoped_voice_set_flags(true, false).await.unwrap());
        assert_eq!(muted["channel"]["muted"], true);
        assert_eq!(muted["channel"]["deafened"], false);
        assert!(audio.media().is_muted(), "presence and media are one state");

        let unmuted = json(state.scoped_voice_set_flags(false, true).await.unwrap());
        assert_eq!(unmuted["channel"]["muted"], false);
        assert_eq!(unmuted["channel"]["deafened"], true);
        assert!(!audio.media().is_muted());
        assert!(audio.media().is_deafened());
    }

    #[tokio::test]
    async fn push_to_talk_gates_capture_without_touching_presence() {
        let (directory, state, audio) = voice_state().await;
        let (space_id, lounge, _, _) = voice_space(&state).await;
        state.scoped_voice_join(space_id, lounge).await.unwrap();

        let enabled = json(state.scoped_voice_set_push_to_talk(true).await.unwrap());
        assert_eq!(enabled["pushToTalk"], true);
        assert_eq!(enabled["transmitHeld"], false);
        assert_eq!(
            json(state.scoped_voice_set_transmit(true))["transmitting"],
            true
        );
        let held = json(state.scoped_voice_state().await.unwrap());
        assert_eq!(held["transmitHeld"], true);
        assert_eq!(held["channel"]["muted"], false, "the gate is never a mute");
        assert!(!audio.media().is_muted());
        assert_eq!(
            json(state.scoped_voice_set_transmit(false))["transmitting"],
            false
        );
        assert!(read_settings(&directory.path().join(VOICE_SETTINGS_FILE)).push_to_talk);

        let disabled = json(state.scoped_voice_set_push_to_talk(false).await.unwrap());
        assert_eq!(disabled["pushToTalk"], false);
        assert!(state.voice.gate.transmits());
    }

    #[tokio::test]
    async fn voice_commands_refuse_bad_input_and_what_presence_refuses() {
        let (_directory, state, _audio) = voice_state().await;
        let (space_id, _, _, text) = voice_space(&state).await;

        assert!(matches!(
            state
                .scoped_voice_join("short".to_owned(), text.clone())
                .await,
            Err(DesktopStateError::Scoped(ScopedErrorKind::InvalidInput))
        ));
        // A text channel gives no voice standing (P8 #27 keeps that cause apart from Rejected).
        assert!(matches!(
            state.scoped_voice_join(space_id.clone(), text).await,
            Err(DesktopStateError::Scoped(ScopedErrorKind::NoChannelAccess))
        ));
        assert!(matches!(
            state.scoped_voice_set_flags(true, false).await,
            Err(DesktopStateError::Scoped(ScopedErrorKind::Rejected))
        ));
        assert!(matches!(
            state
                .scoped_voice_select_devices(Some(String::new()), None)
                .await,
            Err(DesktopStateError::Scoped(ScopedErrorKind::InvalidInput))
        ));
        let idle = json(state.scoped_voice_leave().await.unwrap());
        assert!(idle["channel"].is_null());
        assert_eq!(
            json(state.scoped_voice_speakers())["spaceId"],
            serde_json::Value::Null
        );
    }

    /// DM calls (`docs/design/dm-calls.md`): the one call slot holds this
    /// device's voice channel, so a DM call cannot start while it is in one.
    #[tokio::test]
    async fn a_dm_call_cannot_start_while_the_device_is_in_a_voice_channel() {
        let (_directory, state, _audio) = voice_state().await;
        let identity = state.app.store().local_identity().unwrap().unwrap();
        let owner: crate::state::DmCallOwnerDto = serde_json::from_value(serde_json::json!({
            "accountId":super::super::encode_id(identity.account_id().as_bytes()),
            "localDeviceId":super::super::encode_id(identity.device_id().as_bytes()),
            "localDeviceGeneration":identity.device_generation(),"callSession":"1",
        }))
        .unwrap();
        let (space_id, lounge, _, _) = voice_space(&state).await;
        state.scoped_voice_join(space_id, lounge).await.unwrap();

        assert!(matches!(
            state
                .dm_call_start("0b".repeat(32), owner.clone(), false)
                .await,
            Err(DesktopStateError::DmCall(
                super::super::dm_calls::DmCallErrorKind::AlreadyInCall
            ))
        ));
        let idle = json(state.dm_call_state().await.unwrap());
        assert!(idle["call"].is_null(), "no call started");

        state.scoped_voice_leave().await.unwrap();
        assert!(matches!(
            state.dm_call_start("0b".repeat(32), owner, false).await,
            Err(DesktopStateError::DmCall(
                super::super::dm_calls::DmCallErrorKind::NetworkUnavailable
            ))
        ));
    }

    /// Security review G4-01: a native Answer (the Android lock-screen call screen, CallKit) does
    /// what the app's own Answer does. With the device in a voice channel and sharing its screen,
    /// a friend's ring is accepted after the share stops and the channel is left. The devices wait
    /// for the webview's permission step (#187); a granted video answer arms the camera only for a
    /// ring that was itself a video call, and a refused one leaves the call muted.
    #[cfg(windows)]
    #[tokio::test]
    async fn native_answer_waits_for_permission_and_arms_the_camera_only_for_a_video_ring() {
        let mailbox = crate::state::mailbox_test_support::Mailbox::new().await;
        use crate::state::AccountSnapshot;
        use hub_net::EndpointMode;

        tokio::time::timeout(Duration::from_secs(120), async {
            let open = |directory: &tempfile::TempDir| {
                let path = directory.path().to_owned();
                async move {
                    let state = DesktopState::open_runtime_with_options(
                        Some(&path),
                        false,
                        EndpointMode::LocalOnly,
                        Default::default(),
                    )
                    .await
                    .unwrap();
                    state.voice.set_backend(Arc::new(FakeVoiceAudio::default()));
                    state
                }
            };
            let (directory_a, directory_b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
            let caller = open(&directory_a).await;
            let callee = open(&directory_b).await;
            caller
                .create_seeded_account_fixture(
                    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about"
                        .to_owned(),
                )
                .await
                .unwrap();
            callee
                .create_seeded_account_fixture(
                    "legal winner thank year wave sausage worth useful legal winner thank yellow"
                        .to_owned(),
                )
                .await
                .unwrap();
            mailbox.configure(&caller).await;
            caller.start_network().await.unwrap();
            mailbox.configure(&callee).await;
            callee.start_network().await.unwrap();
            let published = callee.prepare_friend_invite().await.unwrap();
            let AccountSnapshot::Ready(ready) = published.account else {
                panic!("the callee should be ready");
            };
            let requested = caller
                .request_friend(ready.friend_invite.unwrap(), "Caller".to_owned())
                .await
                .unwrap();
            assert_eq!(crate::state::mailbox_test_support::wait_pending_request(&callee).await, requested.request_id);
            callee.accept_contact(requested.request_id).await.unwrap();

            let (space_id, lounge, _, _) = voice_space(&callee).await;
            callee.scoped_voice_join(space_id, lounge).await.unwrap();
            let _share = go_live(&callee).await;
            assert!(share_is_live(&callee));

            let mut rings = callee.subscribe_dm_call();
            let mut previous = None;
            for video in [false, true] {
                // The caller's call owner exists once its network is attached; the friend's
                // devices are dialable once their links are known and the last call has ended.
                loop {
                    let owner = json(caller.dm_call_state().await.unwrap())["owner"].clone();
                    if let Ok(owner) = serde_json::from_value::<crate::state::DmCallOwnerDto>(owner)
                        && caller
                            .dm_call_start(ready.account_id.clone(), owner, video)
                            .await
                            .is_ok()
                    {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                let view = loop {
                    let view = *rings.borrow_and_update();
                    if let Some(view) = view.filter(|view| {
                        view.phase == hub_app::DmCallPhase::Ringing
                            && Some(view.call_id) != previous
                    }) {
                        break view;
                    }
                    rings.changed().await.unwrap();
                };
                previous = Some(view.call_id);
                let call_id = super::super::encode_id(view.call_id.as_bytes());
                callee.dm_call_accept_ringing(&call_id, true).await.unwrap();
                assert!(!share_is_live(&callee), "the share stopped first");
                assert!(
                    callee.app.scoped_rooms().local_voice_channel().is_none(),
                    "the voice channel was left"
                );
                let state = json(callee.dm_call_state().await.unwrap());
                assert_eq!(state["cameraOnAccept"], video, "only a video ring asks for the camera");
                assert_eq!(state["permissionPending"], true, "the lock-screen answer waits for the app");
                assert_eq!(state["mediaActive"], false, "no device opens before the grant");
                assert_eq!(state["call"]["video"], video);
                assert_ne!(state["call"]["phase"], "ringing", "the call was accepted");
                let owner: crate::state::DmCallOwnerDto =
                    serde_json::from_value(state["owner"].clone()).unwrap();
                let state = json(
                    callee
                        .dm_call_accept_permission(call_id.clone(), owner.clone(), true, video)
                        .await
                        .unwrap(),
                );
                assert_eq!(state["permissionPending"], false);
                assert_eq!(state["cameraOnAccept"], video);
                assert_eq!(state["mediaActive"], true, "the granted devices opened");
                callee.dm_call_hang_up(call_id, owner).await.unwrap();
            }
        })
        .await
        .expect("the native answer never got there");
        mailbox.shutdown().await;
    }

    #[test]
    fn a_refused_attachment_names_its_reason() {
        assert_eq!(
            attach_failure(&ScopedVoiceMediaError::Session(
                LiveAudioTransportError::VoiceSessionActive
            )),
            Some(VoiceMediaFailure::SessionBusy)
        );
        assert_eq!(
            attach_failure(&ScopedVoiceMediaError::NotInVoiceChannel),
            None
        );
        assert_eq!(VoiceMediaFailure::SessionBusy.code(), "session_busy");
        assert_eq!(
            VoiceMediaFailure::Audio(VoiceAudioError::DeviceUnavailable).code(),
            "device_unavailable"
        );
    }

    #[test]
    fn a_link_crosses_the_bridge_by_state_path_and_reason() {
        assert_eq!(
            json(scoped_voice_link_dto(ScopedVoiceLinkState::Connected {
                path: HubTransportPath::Relay,
                initiator: true,
            })),
            serde_json::json!({ "state": "connected", "path": "relayed", "initiator": true })
        );
        assert_eq!(
            json(scoped_voice_link_dto(ScopedVoiceLinkState::Retrying {
                reason: ScopedVoiceLinkRetry::Failed,
            })),
            serde_json::json!({ "state": "retrying", "reason": "failed" })
        );
        assert_eq!(
            json(scoped_voice_link_dto(ScopedVoiceLinkState::AwaitingPeer)),
            serde_json::json!({ "state": "awaiting_peer" })
        );
    }

    /// Waits until `condition` holds; the fakes change it from other tasks.
    async fn eventually(what: &str, condition: impl Fn() -> bool) {
        tokio::time::timeout(Duration::from_secs(10), async {
            while !condition() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("never happened: {what}"));
    }

    /// Waits until the microphone test's status satisfies `done`.
    async fn mic_status_until(
        state: &DesktopState,
        mut done: impl FnMut(&serde_json::Value) -> bool,
    ) -> serde_json::Value {
        let mut status = state.subscribe_mic_test();
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let current = json(*status.borrow_and_update());
                if done(&current) {
                    return current;
                }
                status.changed().await.unwrap();
            }
        })
        .await
        .expect("the microphone test never got there")
    }

    /// Test round 1, T17 and T27: the AI switch and the gate's sensitivity
    /// are part of the voice state, persist, and tune every media that runs
    /// and every one that opens later.
    #[tokio::test]
    async fn the_ai_switch_and_the_sensitivity_persist_and_tune_the_media() {
        let (directory, state, audio) = voice_state().await;
        let (space_id, lounge, stage, _) = voice_space(&state).await;
        let path = directory.path().join(VOICE_SETTINGS_FILE);
        let idle = json(state.scoped_voice_state().await.unwrap());
        assert_eq!(idle["aiNoiseSuppression"], false, "off by default");
        assert_eq!(idle["inputSensitivity"], 0);

        state
            .scoped_voice_join(space_id.clone(), lounge)
            .await
            .unwrap();
        let settings = audio.media().settings();
        assert_eq!(settings.tuning(), VoiceTuning::default());

        let on = json(
            state
                .scoped_voice_set_noise_suppression(true)
                .await
                .unwrap(),
        );
        assert_eq!(on["aiNoiseSuppression"], true);
        assert!(
            settings.tuning().ai_noise_suppression,
            "the running media follows the switch"
        );
        assert!(read_settings(&path).ai_noise_suppression);

        let dragged = json(
            state
                .scoped_voice_set_input_sensitivity(40, false)
                .await
                .unwrap(),
        );
        assert_eq!(dragged["inputSensitivity"], 40);
        assert_eq!(settings.tuning().gate_sensitivity, 40);
        assert_eq!(
            read_settings(&path).input_sensitivity,
            0,
            "a slider being dragged is not written"
        );
        state
            .scoped_voice_set_input_sensitivity(40, true)
            .await
            .unwrap();
        assert_eq!(read_settings(&path).input_sensitivity, 40);

        assert!(matches!(
            state.scoped_voice_set_input_sensitivity(101, true).await,
            Err(DesktopStateError::Scoped(ScopedErrorKind::InvalidInput))
        ));
        assert_eq!(settings.tuning().gate_sensitivity, 40, "nothing changed");

        // A media that opens after the settings changed is tuned by them.
        state.scoped_voice_leave().await.unwrap();
        state.scoped_voice_join(space_id, stage).await.unwrap();
        assert_eq!(
            audio.media().settings().tuning(),
            VoiceTuning {
                ai_noise_suppression: true,
                gate_sensitivity: 40,
            }
        );
    }

    /// The system's sound for the echo canceller: a switch only where it can be had, off
    /// until the person turns it on, kept across restarts and followed by a running call.
    #[tokio::test]
    async fn the_system_sound_is_off_until_turned_on_and_offered_only_where_it_can_be_had() {
        let (directory, state, audio) = voice_state().await;
        let (space_id, lounge, ..) = voice_space(&state).await;
        let path = directory.path().join(VOICE_SETTINGS_FILE);
        let none = json(state.scoped_voice_state().await.unwrap());
        assert_eq!(none["systemEcho"], serde_json::Value::Null);
        assert!(matches!(
            state.scoped_voice_set_system_echo(true).await,
            Err(DesktopStateError::Scoped(ScopedErrorKind::InvalidInput))
        ));

        audio.state.lock().unwrap().offers_system_echo = true;
        let idle = json(state.scoped_voice_state().await.unwrap());
        assert_eq!(idle["systemEcho"], false, "never by surprise");
        state.scoped_voice_join(space_id, lounge).await.unwrap();
        let settings = audio.media().settings();
        assert!(!settings.system_echo());

        let on = json(state.scoped_voice_set_system_echo(true).await.unwrap());
        assert_eq!(on["systemEcho"], true);
        assert!(settings.system_echo(), "the running call follows");
        assert!(read_settings(&path).system_echo);
        state
            .scoped_voice_set_noise_suppression(true)
            .await
            .unwrap();
        assert!(read_settings(&path).system_echo, "another setting keeps it");
        state.scoped_voice_set_system_echo(false).await.unwrap();
        assert!(!settings.system_echo());
        assert!(!read_settings(&path).system_echo);
    }

    /// A settings file of 0.0.4 knows nothing of the switch, and one of today still reads there:
    /// its other fields are as they were.
    #[test]
    fn a_voice_settings_file_without_the_system_sound_reads_as_off() {
        let old: VoiceSettings = serde_json::from_value(
            serde_json::json!({ "pushToTalk": true, "inputSensitivity": 7 }),
        )
        .unwrap();
        assert!(old.push_to_talk && !old.system_echo);
        assert_eq!(old.input_sensitivity, 7);
        let written = json(VoiceSettings {
            system_echo: true,
            ..old
        });
        assert_eq!(written["systemEcho"], true);
        assert_eq!(written["pushToTalk"], true);
    }

    #[tokio::test]
    async fn a_setting_that_could_not_be_saved_changes_nothing() {
        let (directory, state, _audio) = voice_state().await;
        // The staged file cannot be created where a directory stands.
        std::fs::create_dir(directory.path().join("voice-settings.json.tmp")).unwrap();

        assert!(matches!(
            state.scoped_voice_set_noise_suppression(true).await,
            Err(DesktopStateError::Scoped(
                ScopedErrorKind::StorageUnavailable
            ))
        ));
        assert!(matches!(
            state.scoped_voice_set_input_sensitivity(60, true).await,
            Err(DesktopStateError::Scoped(
                ScopedErrorKind::StorageUnavailable
            ))
        ));
        let voice = json(state.scoped_voice_state().await.unwrap());
        assert_eq!(voice["aiNoiseSuppression"], false);
        assert_eq!(voice["inputSensitivity"], 0);
    }

    /// Test round 1, T12: a person's volume is kept per account, applies to
    /// every media, before their link exists and again whenever a media
    /// opens, and persists.
    #[tokio::test]
    async fn a_persons_volume_applies_now_and_to_every_media_opened_later_and_persists() {
        let (directory, state, audio) = voice_state().await;
        let (space_id, lounge, stage, _) = voice_space(&state).await;
        let person = "07".repeat(32);
        let account = AccountId::from_bytes([7; 32]);
        let path = directory.path().join("voice-peer-volumes.json");

        // Set with no media and no link of the person anywhere.
        let set = json(
            state
                .scoped_voice_set_peer_volume(person.clone(), 150, false, false)
                .await
                .unwrap(),
        );
        assert_eq!(
            set,
            serde_json::json!({ "accountId": person, "gainPercent": 150, "muted": false })
        );
        assert!(!path.exists(), "a slider being dragged is not written");

        state
            .scoped_voice_join(space_id.clone(), lounge)
            .await
            .unwrap();
        let settings = audio.media().settings();
        assert_eq!(
            settings.peer_volume(account).gain_percent,
            150,
            "a media that opens later gets every volume"
        );

        state
            .scoped_voice_set_peer_volume(person.clone(), 30, true, true)
            .await
            .unwrap();
        assert_eq!(
            settings.peer_volume(account),
            PeerVolume {
                gain_percent: 30,
                muted: true,
            },
            "and the running one follows"
        );
        assert_eq!(
            json(state.scoped_voice_peer_volumes().await),
            serde_json::json!({
                "volumes": [{ "accountId": person, "gainPercent": 30, "muted": true }]
            })
        );
        assert!(path.exists());

        state.scoped_voice_leave().await.unwrap();
        state.scoped_voice_join(space_id, stage).await.unwrap();
        assert!(
            audio.media().settings().peer_volume(account).muted,
            "the next media plays the person as before"
        );

        state
            .scoped_voice_set_peer_volume(person, 100, false, true)
            .await
            .unwrap();
        assert_eq!(
            json(state.scoped_voice_peer_volumes().await),
            serde_json::json!({ "volumes": [] })
        );
    }

    #[tokio::test]
    async fn a_volume_command_refuses_a_malformed_account_and_a_gain_beyond_the_range() {
        let (_directory, state, _audio) = voice_state().await;
        assert!(matches!(
            state
                .scoped_voice_set_peer_volume("short".to_owned(), 100, false, true)
                .await,
            Err(DesktopStateError::InvalidAccountId)
        ));
        assert!(matches!(
            state
                .scoped_voice_set_peer_volume("07".repeat(32), 201, false, true)
                .await,
            Err(DesktopStateError::Scoped(ScopedErrorKind::InvalidInput))
        ));
        assert_eq!(
            json(state.scoped_voice_peer_volumes().await),
            serde_json::json!({ "volumes": [] })
        );
    }

    /// A thousand people with a volume leave no room for one more, which is
    /// refused `scoped_rejected` and not applied; those who have one still
    /// change it.
    #[tokio::test]
    async fn a_thousand_people_with_a_volume_leave_no_room_for_one_more() {
        let (_directory, state, _audio) = voice_state().await;
        let person = |number: u16| format!("{number:04x}").repeat(16);
        for number in 0..1_000 {
            state
                .scoped_voice_set_peer_volume(person(number), 150, false, false)
                .await
                .unwrap();
        }
        assert!(matches!(
            state
                .scoped_voice_set_peer_volume(person(1_000), 150, false, false)
                .await,
            Err(DesktopStateError::Scoped(ScopedErrorKind::Rejected))
        ));
        state
            .scoped_voice_set_peer_volume(person(7), 90, false, false)
            .await
            .unwrap();
        state
            .scoped_voice_set_peer_volume(person(8), 100, false, false)
            .await
            .unwrap();
        assert_eq!(
            state.scoped_voice_peer_volumes().await.volumes.len(),
            999,
            "a default volume frees its place"
        );
    }

    #[tokio::test]
    async fn late_mic_requests_cannot_start_behind_a_cover() {
        let (_directory, state, _audio) = voice_state().await;
        state.mic_test_hidden(true);
        assert_eq!(
            json(state.scoped_voice_mic_test(true, true).await)["active"],
            false
        );
        state.mic_test_hidden(false);
        state.lock_for_wipe();
        assert_eq!(
            json(state.scoped_voice_mic_test(true, true).await)["active"],
            false
        );
    }

    /// Test round 1, T27: outside a call the test opens the selected devices
    /// itself, tuned as the settings say, and reports what they hear.
    #[tokio::test]
    async fn the_mic_test_runs_the_devices_outside_a_call_and_reports_the_level() {
        let (_directory, state, audio) = voice_state().await;
        let mut levels = state.subscribe_voice_level();

        let started = json(state.scoped_voice_mic_test(true, false).await);
        assert_eq!(
            started,
            serde_json::json!({
                "active": true, "hearing": false, "source": "device", "error": null
            })
        );
        assert_eq!(audio.mics().len(), 1);
        let mic = audio.mic();
        assert_eq!(*mic.tuning.lock().unwrap(), VoiceTuning::default());

        *mic.level.lock().unwrap() = MeterReading {
            level: 0.5,
            open: true,
        };
        let heard = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                levels.changed().await.unwrap();
                let level = json(*levels.borrow_and_update());
                if level["level"] != 0.0 {
                    return level;
                }
            }
        })
        .await
        .expect("the level never came");
        assert_eq!(heard, serde_json::json!({ "level": 0.5, "open": true }));

        // A change of the settings reaches the running test.
        state
            .scoped_voice_set_noise_suppression(false)
            .await
            .unwrap();
        eventually("the test is retuned", || {
            !mic.tuning.lock().unwrap().ai_noise_suppression
        })
        .await;

        let hearing = json(state.scoped_voice_mic_test(true, true).await);
        assert_eq!(hearing["hearing"], true);
        assert!(mic.hearing.load(Ordering::Acquire), "the loopback is on");
        assert_eq!(audio.mics().len(), 1, "the same devices go on");

        let stopped = json(state.scoped_voice_mic_test(false, false).await);
        assert_eq!(
            stopped,
            serde_json::json!({
                "active": false, "hearing": false, "source": null, "error": null
            })
        );
        assert_eq!(audio.live_mics(), 0, "the devices were shut down");
    }

    /// The edge cases of a mic test meeting a call: the devices belong to
    /// the call while it lasts, hearing oneself turns off for good, and the
    /// test picks its own devices up again after.
    #[tokio::test]
    async fn a_call_takes_the_devices_from_the_mic_test_and_gives_them_back() {
        let (_directory, state, audio) = voice_state().await;
        let (space_id, lounge, _, _) = voice_space(&state).await;
        state.scoped_voice_mic_test(true, true).await;
        assert_eq!(audio.live_mics(), 1);
        assert!(audio.mic().hearing.load(Ordering::Acquire));

        state.scoped_voice_join(space_id, lounge).await.unwrap();
        assert_eq!(
            audio.live_mics(),
            0,
            "the test let go of the devices before the call opened them"
        );
        assert_eq!(audio.live_streams(), 1);
        let in_call = mic_status_until(&state, |status| {
            status["source"] == "call" && status["hearing"] == false
        })
        .await;
        assert_eq!(
            in_call["active"], true,
            "the test goes on with the call's level"
        );
        assert!(
            json(state.scoped_voice_mic_test(true, true).await)["hearing"] == false,
            "hearing oneself is not offered in a call"
        );

        state.scoped_voice_leave().await.unwrap();
        eventually("the test reopens its devices", || audio.live_mics() == 1).await;
        assert_eq!(audio.mics().len(), 2);
        assert!(
            !audio.mic().hearing.load(Ordering::Acquire),
            "hearing stayed off after the call"
        );
        let after = mic_status_until(&state, |status| status["source"] == "device").await;
        assert_eq!(after["hearing"], false);
    }

    #[tokio::test]
    async fn devices_that_fail_are_reported_and_asked_again_only_on_request() {
        let (_directory, state, audio) = voice_state().await;
        audio.refuse(Some(VoiceAudioError::PermissionDenied));
        let failed = json(state.scoped_voice_mic_test(true, false).await);
        assert_eq!(failed["error"], "permission_denied");
        assert_eq!(failed["active"], true);

        // Not tried again on its own.
        tokio::time::sleep(Duration::from_millis(250)).await;
        assert_eq!(audio.mics().len(), 0);

        audio.refuse(None);
        let retried = json(state.scoped_voice_mic_test(true, false).await);
        assert!(retried["error"].is_null());
        assert_eq!(audio.mics().len(), 1);
    }

    #[tokio::test]
    async fn a_device_that_stops_by_itself_is_reported() {
        let (_directory, state, audio) = voice_state().await;
        state.scoped_voice_mic_test(true, false).await;
        *audio.mic().fault.lock().unwrap() = Some(VoiceAudioError::DeviceUnavailable);

        let status =
            mic_status_until(&state, |status| status["error"] == "device_unavailable").await;
        assert_eq!(status["active"], true);
        assert_eq!(audio.live_mics(), 0);
    }

    #[tokio::test]
    async fn selecting_other_devices_reopens_the_running_mic_test_on_them() {
        let (_directory, state, audio) = voice_state().await;
        state.scoped_voice_mic_test(true, false).await;
        assert_eq!(audio.mics().len(), 1);

        state
            .scoped_voice_select_devices(Some("mic-2".to_owned()), None)
            .await
            .unwrap();
        assert_eq!(audio.mics().len(), 2);
        assert_eq!(
            audio.mic().selection.input_device_id.as_deref(),
            Some("mic-2")
        );
        assert_eq!(audio.live_mics(), 1, "the old devices were shut down");
    }
}
