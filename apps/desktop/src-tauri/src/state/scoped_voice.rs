//! Voice channel commands' state (plan slice V8; ADR 0055 owner decisions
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
//! participation and keeps the media running. Devices that do not open, or
//! a voice session a DIRECT call holds, leave the device in the channel
//! without media, with the reason in the state's `mediaError`; selecting
//! devices again tries once more. Selecting other devices while media runs
//! reopens only the streams on the same media, so the channel and every
//! voice link stay up. When the media stops by itself -- a device lost, the
//! voice session ending, or the participation ending -- its devices are shut
//! down and presence is left as it is; a device fault or a session that
//! ended while the device stayed in its channel is reported as `mediaError`.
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
//! The selected devices and whether push-to-talk is on persist in
//! `voice-settings.json` in the data directory: they name this machine's
//! devices, so they belong to it rather than to the account's preferences.
//!
//! ## Changes
//!
//! Every change of the local voice state -- a command's or the media's own
//! end -- moves [`DesktopState::subscribe_voice_changes`], which the desktop
//! turns into its `scoped-voice-changed` event (`scoped_voice_commands.rs`).

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use hub_app::{
    HubApp, LiveAudioMediaHandle, LiveAudioTransportError, ScopedVoiceLinkRetry,
    ScopedVoiceLinkState, ScopedVoiceLinkStatus, ScopedVoiceMediaError, ScopedVoiceParticipant,
    live_audio_media_channel,
};
use hub_core::ids::{AccountId, DeviceId};
use hub_net::HubTransportPath;
use hub_store::LocalIdentity;
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex as AsyncMutex, watch};

use crate::voice_audio::{
    VoiceAudioBackend, VoiceAudioDevice, VoiceAudioError, VoiceAudioStreams, VoiceDeviceSelection,
    VoiceTransmitGate, platform_voice_audio,
};

use super::dm_calls::map_dm_call_error;
use super::scoped_spaces::{
    ScopedErrorKind, map_scoped_projection_error, map_scoped_room_error, parse_scoped_channel_id,
    parse_scoped_room_id, scoped_invalid_input, scoped_stale_binding,
};
use super::{DesktopState, DesktopStateError, StartupAccount, encode_id};

/// Where the voice settings persist, in the data directory.
const VOICE_SETTINGS_FILE: &str = "voice-settings.json";

/// The longest audio device id a selection takes.
const MAX_AUDIO_DEVICE_ID_BYTES: usize = 1_024;

/// How many times attaching media meets the device's previous voice session
/// still stopping before it counts as busy, and the wait between two tries.
const ATTACH_ATTEMPTS: usize = 10;
const ATTACH_RETRY_DELAY: Duration = Duration::from_millis(25);

/// What persists of voice (see the module doc's "Settings").
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct VoiceSettings {
    devices: VoiceDeviceSelection,
    push_to_talk: bool,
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
}

struct VoiceMedia {
    devices: VoiceDeviceSelection,
    attached: Option<AttachedMedia>,
    error: Option<VoiceMediaFailure>,
    attachments: u64,
}

/// The media attached to this device's participation, and the devices open
/// on it.
struct AttachedMedia {
    id: u64,
    handle: Arc<LiveAudioMediaHandle>,
    /// `None` only while the devices reopen.
    streams: Option<Box<dyn VoiceAudioStreams>>,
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

impl DesktopVoice {
    /// This desktop's voice over `app`, its settings read back from the data
    /// directory; missing or unreadable settings are the defaults.
    pub(super) fn open(app: Arc<HubApp>) -> Arc<Self> {
        let settings_path = app.store().data_dir().join(VOICE_SETTINGS_FILE);
        let settings = read_settings(&settings_path);
        let gate = Arc::new(VoiceTransmitGate::default());
        gate.set_push_to_talk(settings.push_to_talk);
        Arc::new(Self {
            app,
            settings_path,
            backend: Mutex::new(platform_voice_audio()),
            gate,
            media: AsyncMutex::new(VoiceMedia {
                devices: settings.devices,
                attached: None,
                error: None,
                attachments: 0,
            }),
            changes: watch::Sender::new(0),
        })
    }

    #[cfg(test)]
    fn set_backend(&self, backend: Arc<dyn VoiceAudioBackend>) {
        *self.backend.lock().unwrap_or_else(PoisonError::into_inner) = backend;
    }

    fn backend(&self) -> Arc<dyn VoiceAudioBackend> {
        Arc::clone(&self.backend.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn changed(&self) {
        self.changes
            .send_modify(|changes| *changes = changes.wrapping_add(1));
    }

    /// Persists `devices` and `push_to_talk`.
    fn save(
        &self,
        devices: &VoiceDeviceSelection,
        push_to_talk: bool,
    ) -> Result<(), DesktopStateError> {
        let settings = VoiceSettings {
            devices: devices.clone(),
            push_to_talk,
        };
        write_settings(&self.settings_path, &settings)
            .map_err(|_| DesktopStateError::Scoped(ScopedErrorKind::StorageUnavailable))
    }

    /// Opens `devices` on `handle`, on a blocking thread.
    pub(super) async fn open_streams(
        &self,
        devices: &VoiceDeviceSelection,
        handle: &Arc<LiveAudioMediaHandle>,
    ) -> Result<Box<dyn VoiceAudioStreams>, VoiceAudioError> {
        let backend = self.backend();
        let devices = devices.clone();
        let media = Arc::clone(handle);
        let gate = Arc::clone(&self.gate);
        tokio::task::spawn_blocking(move || backend.open(&devices, media, gate))
            .await
            .unwrap_or(Err(VoiceAudioError::Failed))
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
        let streams = match self.open_streams(&media.devices, &handle).await {
            Ok(streams) => streams,
            Err(error) => {
                // Stopping the media detaches it; the participation stays.
                handle.stop();
                media.error = Some(VoiceMediaFailure::Audio(error));
                return;
            }
        };
        media.error = None;
        media.attachments = media.attachments.wrapping_add(1);
        let id = media.attachments;
        media.attached = Some(AttachedMedia {
            id,
            handle: Arc::clone(&handle),
            streams: Some(streams),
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
    /// one, which keeps the channel and every voice link, else by attaching.
    async fn reopen(self: &Arc<Self>, media: &mut VoiceMedia) {
        let Some(handle) = media
            .attached
            .as_ref()
            .map(|attached| Arc::clone(&attached.handle))
        else {
            self.attach(media).await;
            return;
        };
        let streams = media
            .attached
            .as_mut()
            .and_then(|attached| attached.streams.take());
        if let Some(streams) = streams {
            let _ = shutdown_streams(streams).await;
        }
        if handle.is_stopped() {
            // The media ended meanwhile: attach anew.
            media.attached = None;
            self.attach(media).await;
            return;
        }
        match self.open_streams(&media.devices, &handle).await {
            Ok(streams) => {
                if let Some(attached) = media.attached.as_mut() {
                    attached.streams = Some(streams);
                }
                media.error = None;
            }
            Err(error) => {
                media.attached = None;
                handle.stop();
                media.error = Some(VoiceMediaFailure::Audio(error));
            }
        }
    }

    /// Stops the attached media, if any, and shuts its devices down.
    async fn detach(media: &mut VoiceMedia) {
        if let Some(attached) = media.attached.take() {
            attached.handle.stop();
            if let Some(streams) = attached.streams {
                let _ = shutdown_streams(streams).await;
            }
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
        let fault = match attached.streams {
            Some(streams) => shutdown_streams(streams).await.err(),
            None => None,
        };
        let in_channel = self.app.scoped_rooms().local_voice_channel().is_some();
        media.error = match fault {
            Some(error) => Some(VoiceMediaFailure::Audio(error)),
            None if in_channel => Some(VoiceMediaFailure::Ended),
            None => None,
        };
        drop(media);
        self.changed();
    }
}

/// Shuts `streams` down on a blocking thread.
pub(super) async fn shutdown_streams(
    streams: Box<dyn VoiceAudioStreams>,
) -> Result<(), VoiceAudioError> {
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
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Writes `settings` to `path` through a temporary file, so a crash never
/// leaves half a file.
fn write_settings(path: &Path, settings: &VoiceSettings) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(settings).map_err(std::io::Error::other)?;
    let staged = path.with_extension("json.tmp");
    std::fs::write(&staged, bytes)?;
    std::fs::rename(&staged, path)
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
/// whether media runs there and why not, push-to-talk and its gate, and the
/// selected devices (`None` for the system default).
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedVoiceStateResponse {
    channel: Option<ScopedVoiceChannelDto>,
    media_active: bool,
    media_error: Option<&'static str>,
    push_to_talk: bool,
    transmit_held: bool,
    input_device_id: Option<String>,
    output_device_id: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedVoiceChannelDto {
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
        if changed || media.attached.is_none() {
            self.voice.reopen(&mut media).await;
        }
        self.voice.changed();
        let response = self.voice_state_response(identity, &media);
        drop(media);
        if changed {
            self.dm_call_reopen_devices(&devices).await;
        }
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
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let mut media = self.voice.media.lock().await;
        let identity = {
            let _operation = self.operations.lock().await;
            if !self.device_binding_is_current(&binding, &device) {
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

    /// Follows who speaks in this device's voice channel.
    #[must_use]
    pub(crate) fn subscribe_voice_speakers(&self) -> watch::Receiver<Vec<(AccountId, DeviceId)>> {
        self.app.scoped_rooms().subscribe_voice_speakers()
    }

    /// Leaves the voice channel and shuts its devices down as the desktop
    /// shuts down, while the network can still carry the leaving state.
    pub(super) async fn shutdown_voice(&self) {
        let mut media = self.voice.media.lock().await;
        let _ = self.app.scoped_rooms().leave_voice();
        DesktopVoice::detach(&mut media).await;
    }

    /// The ready account's identity, checked under `self.operations`.
    async fn voice_identity(&self) -> Result<LocalIdentity, DesktopStateError> {
        let _operation = self.operations.lock().await;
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
        let channel = rooms.local_voice_channel().map(|(room_id, channel_id)| {
            let own = rooms
                .voice_participants(room_id, channel_id)
                .ok()
                .and_then(|participants| {
                    participants.into_iter().find(|participant| {
                        participant.account_id == identity.account_id()
                            && participant.device_id == identity.device_id()
                    })
                });
            ScopedVoiceChannelDto {
                space_id: encode_id(room_id.as_bytes()),
                channel_id: encode_id(channel_id.as_bytes()),
                muted: own.as_ref().is_some_and(|participant| participant.muted),
                deafened: own.as_ref().is_some_and(|participant| participant.deafened),
            }
        });
        ScopedVoiceStateResponse {
            channel,
            media_active: media.attached.is_some(),
            media_error: media.error.map(VoiceMediaFailure::code),
            push_to_talk: self.voice.gate.push_to_talk(),
            transmit_held: self.voice.gate.held(),
            input_device_id: media.devices.input_device_id.clone(),
            output_device_id: media.devices.output_device_id.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use hub_core::room_scoped_control::{RoomChannelAccessGrantee, RoomChannelAccessMode};

    use super::super::{ScopedChannelAccessChoice, now_ms};
    use super::*;
    use crate::voice_audio::VoiceAudioDevices;

    /// Plan slice S47b: a participant row carries the member's display name,
    /// and `null` for one this device holds no name of.
    #[test]
    fn scoped_voice_participant_dto_carries_the_display_name() {
        let account_id = AccountId::from_bytes([3; 32]);
        let device_id = DeviceId::from_bytes([4; 32]);
        let participant = |display_name: Option<&str>| ScopedVoiceParticipant {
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
            ]
        );
    }

    /// A voice audio backend with no device: it records what it opened, can
    /// refuse to open, and loses its device on demand as a real one does --
    /// its streams stop the media and report the fault on shutdown.
    #[derive(Default)]
    struct FakeVoiceAudio {
        state: Mutex<FakeAudioState>,
        open_streams: Arc<AtomicUsize>,
    }

    #[derive(Default)]
    struct FakeAudioState {
        refuse: Option<VoiceAudioError>,
        opened: Vec<VoiceDeviceSelection>,
        current: Option<(
            Arc<Mutex<Option<VoiceAudioError>>>,
            Arc<LiveAudioMediaHandle>,
        )>,
    }

    struct FakeStreams {
        fault: Arc<Mutex<Option<VoiceAudioError>>>,
        open_streams: Arc<AtomicUsize>,
    }

    impl VoiceAudioBackend for FakeVoiceAudio {
        fn devices(&self) -> Result<VoiceAudioDevices, VoiceAudioError> {
            Ok(VoiceAudioDevices {
                inputs: vec![VoiceAudioDevice {
                    id: "mic".to_owned(),
                    name: "Microphone".to_owned(),
                    is_default: true,
                }],
                outputs: vec![VoiceAudioDevice {
                    id: "speakers".to_owned(),
                    name: "Speakers".to_owned(),
                    is_default: true,
                }],
            })
        }

        fn open(
            &self,
            selection: &VoiceDeviceSelection,
            media: Arc<LiveAudioMediaHandle>,
            _gate: Arc<VoiceTransmitGate>,
        ) -> Result<Box<dyn VoiceAudioStreams>, VoiceAudioError> {
            let mut state = self.state.lock().unwrap();
            if let Some(error) = state.refuse {
                return Err(error);
            }
            state.opened.push(selection.clone());
            let fault = Arc::new(Mutex::new(None));
            state.current = Some((Arc::clone(&fault), media));
            self.open_streams.fetch_add(1, Ordering::AcqRel);
            Ok(Box::new(FakeStreams {
                fault,
                open_streams: Arc::clone(&self.open_streams),
            }))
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

        fn opened(&self) -> Vec<VoiceDeviceSelection> {
            self.state.lock().unwrap().opened.clone()
        }

        fn live_streams(&self) -> usize {
            self.open_streams.load(Ordering::Acquire)
        }

        /// The media the devices opened last feed.
        fn media(&self) -> Arc<LiveAudioMediaHandle> {
            let state = self.state.lock().unwrap();
            Arc::clone(&state.current.as_ref().expect("devices were opened").1)
        }

        /// The open device disappears: the worker stops the media and its
        /// shutdown reports the fault.
        fn lose_device(&self) {
            let state = self.state.lock().unwrap();
            let (fault, media) = state.current.as_ref().expect("devices were opened");
            *fault.lock().unwrap() = Some(VoiceAudioError::DeviceUnavailable);
            media.stop();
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
        let now = now_ms().unwrap();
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

    #[tokio::test]
    async fn devices_that_do_not_open_leave_the_device_joined_without_media() {
        let (_directory, state, audio) = voice_state().await;
        let (space_id, lounge, _, _) = voice_space(&state).await;
        audio.refuse(Some(VoiceAudioError::PermissionDenied));

        let joined = json(
            state
                .scoped_voice_join(space_id.clone(), lounge.clone())
                .await
                .unwrap(),
        );
        assert_eq!(joined["channel"]["channelId"], lounge);
        assert_eq!(joined["mediaActive"], false);
        assert_eq!(joined["mediaError"], "permission_denied");

        audio.refuse(None);
        let retried = json(state.scoped_voice_select_devices(None, None).await.unwrap());
        assert_eq!(retried["mediaActive"], true);
        assert!(retried["mediaError"].is_null());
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

    #[tokio::test]
    async fn a_lost_device_detaches_the_media_and_keeps_the_participation() {
        let (_directory, state, audio) = voice_state().await;
        let (space_id, lounge, _, _) = voice_space(&state).await;
        state
            .scoped_voice_join(space_id, lounge.clone())
            .await
            .unwrap();

        audio.lose_device();
        let voice = voice_state_until(&state, |voice| voice["mediaActive"] == false).await;
        assert_eq!(voice["mediaError"], "device_unavailable");
        assert_eq!(voice["channel"]["channelId"], lounge, "presence stays");
        assert_eq!(audio.live_streams(), 0);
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
        assert!(matches!(
            state.scoped_voice_join(space_id.clone(), text).await,
            Err(DesktopStateError::Scoped(ScopedErrorKind::Rejected))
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
        let (space_id, lounge, _, _) = voice_space(&state).await;
        state.scoped_voice_join(space_id, lounge).await.unwrap();

        assert!(matches!(
            state.dm_call_start("0b".repeat(32)).await,
            Err(DesktopStateError::DmCall(
                super::super::dm_calls::DmCallErrorKind::AlreadyInCall
            ))
        ));
        let idle = json(state.dm_call_state().await.unwrap());
        assert!(idle["call"].is_null(), "no call started");

        state.scoped_voice_leave().await.unwrap();
        assert!(matches!(
            state.dm_call_start("0b".repeat(32)).await,
            Err(DesktopStateError::DmCall(
                super::super::dm_calls::DmCallErrorKind::NetworkUnavailable
            ))
        ));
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
}
