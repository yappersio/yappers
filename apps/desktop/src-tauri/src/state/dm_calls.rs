//! DM voice calls' state (`docs/design/dm-calls.md`): starting, accepting,
//! declining and hanging up a call through hub-app's DM calls, the call's
//! media on this machine's devices, its mute and deafen, and this device's
//! call log.
//!
//! ## Media
//!
//! Starting or accepting a call opens the devices the voice settings select
//! (`scoped_voice.rs`) on a fresh media handle, whose other end the call
//! carries once it connects. The devices are kept open on it as a voice
//! channel's are (`scoped_voice/device_keeper.rs`): a lost device or a
//! changed system default never ends the call, the system default stands in
//! for a selected device that is missing, and devices that do not open leave
//! the call without audio, the reason in the state's `mediaError`, while
//! they are tried again; `deviceState` says how they stand. Selecting
//! devices again reopens them on the same media. When the call ends, hub-app
//! stops its media and the devices shut down. Push-to-talk is the voice
//! channels' own gate, so it works in a call the same way.
//!
//! ## Speaking and volume
//!
//! Who speaks in the call -- this device and the friend -- is read from the
//! call's media (`LiveAudioMediaHandle::speaking`) as a voice channel's is:
//! each for a moment after their last voiced frame, this device never while
//! muted. A follower task per media wakes only when someone starts speaking
//! or the first speaker stops counting, and never polls. The friend's volume
//! here is their voice volume (`scoped_voice/media_hub.rs`): kept per
//! account, it applies to the call's media as to a voice channel's.
//!
//! ## The one-call rule
//!
//! Hub-app's `DmCallUseCases` holds this device's one call slot: starting or
//! accepting a call in a voice channel, and joining a voice channel in a
//! call, are refused `already_in_call`.
//!
//! ## Call log
//!
//! Every ended call leaves one entry in `dm-call-log.json` in the data
//! directory, on this device only, the newest [`MAX_CALL_LOG_ENTRIES`] kept.
//!
//! ## Changes
//!
//! The call's own changes follow [`DesktopState::subscribe_dm_call`]; its
//! media's (attached, detached, flags) move
//! [`DesktopState::subscribe_dm_call_media`]; who speaks moves
//! [`DesktopState::subscribe_dm_call_speaking`]; every log entry goes out on
//! [`DesktopState::subscribe_dm_call_ended`]. `dm_call_commands.rs` turns
//! them into the desktop's DM call events.

use hub_core::sync::LockExt;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use hub_app::{
    DmCallDirection, DmCallEndReason, DmCallError, DmCallId, DmCallOutcome, DmCallOwner,
    DmCallPhase, DmCallRecord, DmCallView, HubApp, LiveAudioMediaHandle, MediaSpeaking,
    live_audio_media_channel,
};
use hub_core::ids::AudioSessionId;
use serde::{Deserialize, Serialize};
use tokio::{
    sync::{Mutex as AsyncMutex, broadcast, watch},
    time::Instant,
};

use crate::voice_audio::VoiceDeviceSelection;

use super::scoped_voice::{DeviceState, KeptDevices};
use super::settings_file::{read_sealed_settings_file, write_sealed_settings_file};
use super::{
    DesktopState, DesktopStateError, NetworkOperationContext, encode_id, parse_account_id,
};

/// Where the call log persists, in the data directory.
const CALL_LOG_FILE: &str = "dm-call-log.json";

/// How many calls the log keeps, the newest.
const MAX_CALL_LOG_ENTRIES: usize = 1_000;

/// How many ended calls the events task may lag behind.
const ENDED_CAPACITY: usize = 16;

/// Why a DM call command was refused, beside the shared errors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DmCallErrorKind {
    /// This device is in a voice channel or another call.
    AlreadyInCall,
    NotAContact,
    /// The account network is not running.
    NetworkUnavailable,
    /// No such call rings here.
    UnknownCall,
    InvalidCallId,
    Unavailable,
    StateChanged,
    /// US-04: the friend declined or missed this device's recent calls.
    DeclinedTryLater,
}

impl DmCallErrorKind {
    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::AlreadyInCall => "already_in_call",
            Self::NotAContact => "dm_call_not_a_contact",
            Self::NetworkUnavailable => "dm_call_network_unavailable",
            Self::UnknownCall => "dm_call_unknown",
            Self::InvalidCallId => "dm_call_invalid_id",
            Self::Unavailable => "dm_call_unavailable",
            Self::StateChanged => "dm_call_state_changed",
            Self::DeclinedTryLater => "dm_call_declined_try_later",
        }
    }
}

/// A hub-app DM call refusal as the desktop reports it.
pub(super) const fn map_dm_call_error(error: DmCallError) -> DesktopStateError {
    DesktopStateError::DmCall(match error {
        DmCallError::AlreadyInCall => DmCallErrorKind::AlreadyInCall,
        DmCallError::NotAContact => DmCallErrorKind::NotAContact,
        DmCallError::NetworkUnavailable => DmCallErrorKind::NetworkUnavailable,
        DmCallError::UnknownCall => DmCallErrorKind::UnknownCall,
        DmCallError::Unavailable => DmCallErrorKind::Unavailable,
        DmCallError::DeclinedTryLater => DmCallErrorKind::DeclinedTryLater,
    })
}
fn map_dm_call_target_error(error: DmCallError) -> DesktopStateError {
    if error == DmCallError::UnknownCall {
        DesktopStateError::DmCall(DmCallErrorKind::StateChanged)
    } else {
        map_dm_call_error(error)
    }
}

/// This desktop's DM calls (see the module doc), held by [`DesktopState`].
pub(super) struct DesktopDmCalls {
    log: Arc<CallLog>,
    /// The current call's media; serializes starting, accepting, device
    /// changes and the media's own end.
    media: AsyncMutex<Option<CallMedia>>,
    attachments: AtomicU64,
    /// Moves at every change of the call's media.
    changes: watch::Sender<u64>,
    /// Who speaks in the newest media (see the module doc's "Speaking and
    /// volume").
    speaking: watch::Sender<CallSpeaking>,
    #[cfg(test)]
    device_selection_gate: Mutex<Option<super::NetworkOperationTestGate>>,
}

/// A call's media and the devices kept open on it.
struct CallMedia {
    id: u64,
    call_id: DmCallId,
    owner: DmCallOwner,
    handle: Arc<LiveAudioMediaHandle>,
    camera_on_accept: bool,
    /// The webview's OS permission step after an answer on a native surface.
    permission: CallPermission,
    /// `None` only before its devices were opened.
    devices: Option<KeptDevices>,
}

/// How a call answered on a native surface stands with the webview's permission step (#187).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CallPermission {
    /// The app's own Answer already asked, or the native answer needs no step: devices may open.
    Ready,
    /// The lock screen or CallKit answered: the devices wait for the app's permission step.
    Pending,
    /// The app refused the microphone: the call stays connected and muted without devices.
    Denied,
}

impl DesktopState {
    /// A DM call's kept devices try a missing one again now (code review P5 #7).
    pub(super) async fn dm_call_devices_changed(&self) {
        if let Some(kept) = self
            .dm_calls
            .media
            .lock()
            .await
            .as_ref()
            .and_then(|media| media.devices.as_ref())
        {
            kept.devices_changed();
        }
    }
}

impl DesktopDmCalls {
    /// This desktop's DM calls over `app`, the call log read back from the
    /// data directory; every call that ends from now on is logged.
    pub(super) fn open(app: &Arc<HubApp>) -> Arc<Self> {
        let log = Arc::new(CallLog::open(app.store().data_dir().join(CALL_LOG_FILE)));
        let sink = Arc::clone(&log);
        let source = Arc::downgrade(app);
        app.dm_calls().set_record_sink(move |record| {
            if let Some(app) = source.upgrade() {
                sink.append_current(&app, record);
            }
        });
        Arc::new(Self {
            log,
            media: AsyncMutex::new(None),
            attachments: AtomicU64::new(0),
            changes: watch::Sender::new(0),
            speaking: watch::Sender::new(CallSpeaking::default()),
            #[cfg(test)]
            device_selection_gate: Mutex::new(None),
        })
    }

    /// Imports a salvaged call log through its owner's typed reader and writer.
    pub(super) fn import_log_salvaged(&self, from: &Path) -> bool {
        self.log.import_salvaged(from)
    }

    fn changed(&self) {
        self.changes
            .send_modify(|changes| *changes = changes.wrapping_add(1));
    }

    /// Follows who speaks in `handle`, the media attached as `id` for call
    /// `call_id`, until it stops; then nobody speaks in it.
    async fn follow_speaking(&self, id: u64, call_id: DmCallId, handle: &LiveAudioMediaHandle) {
        loop {
            let speaking = handle.speaking();
            publish_speaking(&self.speaking, CallSpeaking::of(id, call_id, speaking));
            tokio::select! {
                biased;
                () = handle.stopped() => break,
                () = handle.speaking_changed() => {}
                () = until(speaking.stops_at) => {}
            }
        }
        let nobody = MediaSpeaking::default();
        publish_speaking(&self.speaking, CallSpeaking::of(id, call_id, nobody));
    }

    /// The media attached as `id` stopped -- its call ended: its devices
    /// shut down. Nothing when it was replaced first.
    async fn media_stopped(&self, id: u64) {
        let mut media = self.media.lock().await;
        let Some(stopped) = media.take_if(|media| media.id == id) else {
            return;
        };
        if let Some(devices) = stopped.devices {
            super::scoped_voice::DesktopVoice::end_audio_session(devices.session_key());
            devices.shutdown().await;
        }
        drop(media);
        self.changed();
    }
}

/// Who speaks in one call's media, as its follower last read it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct CallSpeaking {
    /// The media attached as this id; `0` before any.
    media: u64,
    call_id: Option<DmCallId>,
    local: bool,
    remote: bool,
}

impl CallSpeaking {
    const fn of(media: u64, call_id: DmCallId, speaking: MediaSpeaking) -> Self {
        Self {
            media,
            call_id: Some(call_id),
            local: speaking.local,
            remote: speaking.remote,
        }
    }
}

/// Shows `next`, unless it is already shown or a later media's speaking is:
/// the follower of a replaced media never overwrites its successor's.
fn publish_speaking(speaking: &watch::Sender<CallSpeaking>, next: CallSpeaking) {
    speaking.send_if_modified(|current| {
        if current.media > next.media || *current == next {
            return false;
        }
        *current = next;
        true
    });
}

/// Resolves at `deadline`, or never without one.
async fn until(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

/// This device's call log (see the module doc's "Call log").
struct CallLog {
    path: PathBuf,
    entries: Mutex<Vec<DmCallLogEntry>>,
    ended: broadcast::Sender<DmCallEndedDto>,
}

/// The call log as it persists.
/// Deliberately tolerant: a missing field is its default and an unknown key is ignored, so
/// adding a setting never resets the others.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct CallLogFile {
    entries: Vec<DmCallLogEntry>,
}

impl CallLog {
    fn append_current(&self, app: &HubApp, record: DmCallRecord) {
        if app
            .store()
            .local_identity()
            .ok()
            .flatten()
            .is_some_and(|identity| identity.account_id() == record.owner.account_id)
        {
            self.append(record);
        }
    }
    fn open(path: PathBuf) -> Self {
        let entries = match read_sealed_settings_file::<CallLogFile>(&path) {
            Ok(file) => file.unwrap_or_default().entries,
            Err(error) => {
                eprintln!("Hub desktop call log unreadable, starting empty: {error}");
                Vec::new()
            }
        };
        let (ended, _) = broadcast::channel(ENDED_CAPACITY);
        Self {
            path,
            entries: Mutex::new(entries),
            ended,
        }
    }

    /// Imports a salvaged log through its typed reader and writer, merging it into the live log:
    /// a call id the live log already holds keeps the live entry, and both sides' entries are
    /// kept newest-last under the log's bound.
    fn import_salvaged(&self, from: &Path) -> bool {
        let Ok(Some(file)) = read_sealed_settings_file::<CallLogFile>(from) else {
            return false;
        };
        let mut entries = self.entries.lock_unpoisoned();
        let mut next = entries.clone();
        for entry in file.entries {
            if !next.iter().any(|live| live.call_id == entry.call_id) {
                next.push(entry);
            }
        }
        next.sort_by_key(|entry| entry.ended_at_ms);
        let excess = next.len().saturating_sub(MAX_CALL_LOG_ENTRIES);
        next.drain(..excess);
        if next.len() != entries.len() {
            let file = CallLogFile {
                entries: next.clone(),
            };
            if write_sealed_settings_file(&self.path, &file).is_err() {
                return false;
            }
        }
        *entries = next;
        true
    }

    /// Logs one ended call and announces it.
    fn append(&self, record: DmCallRecord) {
        let notice = ended_dto(record);
        let entry = notice.entry.clone();
        {
            let mut entries = self.entries.lock_unpoisoned();
            if entries.iter().any(|old| old.call_id == entry.call_id) {
                return;
            }
            entries.push(entry.clone());
            let excess = entries.len().saturating_sub(MAX_CALL_LOG_ENTRIES);
            entries.drain(..excess);
            let file = CallLogFile {
                entries: entries.clone(),
            };
            if let Err(error) = write_sealed_settings_file(&self.path, &file) {
                eprintln!("Hub desktop call log was not saved: {error}");
            }
        }
        let _ = self.ended.send(notice);
    }

    /// The calls with `peer_account_id`, oldest first.
    fn with_peer(&self, peer_account_id: &str) -> Vec<DmCallLogEntry> {
        self.entries
            .lock_unpoisoned()
            .iter()
            .filter(|entry| entry.peer_account_id == peer_account_id)
            .cloned()
            .collect()
    }

    #[cfg(test)]
    fn path(&self) -> &std::path::Path {
        &self.path
    }
}

// -- DTOs --

/// The DM call state: this device's current call, if any, and its media.
/// `mediaActive` is whether the devices are open on the call's media,
/// `mediaError` why they are not, and `deviceState` how they stand
/// (`ready`, `fallback` or `lost`; `None` without media).
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DmCallStateResponse {
    owner: Option<DmCallOwnerDto>,
    call: Option<DmCallDto>,
    camera_on_accept: bool,
    /// A native answer still waits for the webview's OS permission step (#187).
    permission_pending: bool,
    /// The webview refused the microphone: the connected call stays muted without devices.
    permission_denied: bool,
    media_active: bool,
    media_error: Option<&'static str>,
    device_state: Option<&'static str>,
    muted: bool,
    deafened: bool,
}

/// The caller's receipt survives a call ending during audio-device startup.
/// It is correlated only inside the initiating UI lifetime and never persisted.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DmCallStartResponse {
    state: DmCallStateResponse,
    initiation: DmCallInitiationDto,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DmCallInitiationDto {
    owner: DmCallOwnerDto,
    call_id: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DmCallDto {
    call_id: String,
    peer_account_id: String,
    video: bool,
    direction: DmCallDirectionDto,
    phase: DmCallPhaseDto,
    started_at_ms: u64,
    connected_at_ms: Option<u64>,
    peer_ringing: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum DmCallDirectionDto {
    Outgoing,
    Incoming,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum DmCallPhaseDto {
    Ringing,
    Connecting,
    InCall,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum DmCallOutcomeDto {
    Completed,
    Missed,
    NoAnswer,
    Declined,
    /// US-04: the friend declined or missed recent calls; try later.
    DeclinedTryLater,
    Busy,
    Unavailable,
    Cancelled,
    /// Another device of this account answered or declined; the call log keeps this name.
    AnsweredElsewhere,
    Failed,
}

/// One call of the call log, as it persists and as `dm_call_log` lists it.
/// Ended events nest this unchanged entry in a transient owner/reason envelope.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DmCallLogEntry {
    call_id: String,
    peer_account_id: String,
    video: bool,
    direction: DmCallDirectionDto,
    outcome: DmCallOutcomeDto,
    started_at_ms: u64,
    connected_at_ms: Option<u64>,
    ended_at_ms: u64,
    /// How long the call's media ran; 0 for a call that never connected.
    duration_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DmCallOwnerDto {
    account_id: String,
    local_device_id: String,
    local_device_generation: u32,
    call_session: String,
}
impl DmCallOwnerDto {
    fn parse(&self) -> Result<DmCallOwner, DesktopStateError> {
        let changed = || DesktopStateError::DmCall(DmCallErrorKind::StateChanged);
        let id = |value: &str| -> Result<[u8; 32], DesktopStateError> {
            let bytes = data_encoding::HEXLOWER
                .decode(value.as_bytes())
                .map_err(|_| changed())?;
            let bytes: [u8; 32] = bytes.try_into().map_err(|_| changed())?;
            if encode_id(&bytes) != value {
                return Err(changed());
            }
            Ok(bytes)
        };
        let attachment: u64 = self.call_session.parse().map_err(|_| changed())?;
        if attachment == 0
            || attachment.to_string() != self.call_session
            || self.local_device_generation == 0
        {
            return Err(changed());
        }
        Ok(DmCallOwner {
            account_id: hub_core::ids::AccountId::from_bytes(id(&self.account_id)?),
            device_id: hub_core::ids::DeviceId::from_bytes(id(&self.local_device_id)?),
            device_generation: self.local_device_generation,
            attachment,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DmCallEndedDto {
    pub(crate) owner: DmCallOwnerDto,
    entry: DmCallLogEntry,
    reason: Option<&'static str>,
}
fn owner_dto(owner: DmCallOwner) -> DmCallOwnerDto {
    DmCallOwnerDto {
        account_id: encode_id(owner.account_id.as_bytes()),
        local_device_id: encode_id(owner.device_id.as_bytes()),
        local_device_generation: owner.device_generation,
        call_session: owner.attachment.to_string(),
    }
}
fn ended_dto(record: DmCallRecord) -> DmCallEndedDto {
    DmCallEndedDto {
        owner: owner_dto(record.owner),
        entry: log_entry(record),
        reason: record.end_reason.map(|reason| match reason {
            DmCallEndReason::BlockedLocally => "blocked_locally",
            DmCallEndReason::ContactEnded => "contact_ended",
            DmCallEndReason::AuthorityChanged => "authority_changed",
            DmCallEndReason::PeerNeedsUpdate => "peer_needs_update",
        }),
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DmCallLogResponse {
    entries: Vec<DmCallLogEntry>,
}

/// Who speaks in this device's call, this device included: the
/// `dm_call_speakers` command's answer and the `dm-call-speaking` event's
/// payload, shaped as a voice channel's speaking set. `callId` is `None`, and
/// nobody speaks, outside a call.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DmCallSpeakersResponse {
    call_id: Option<String>,
    speakers: Vec<DmCallSpeakerDto>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct DmCallSpeakerDto {
    account_id: String,
}

/// Who of `view`'s call speaks, as `speaking` last read its media: this
/// device's account first, then the friend.
fn speakers_response(view: Option<DmCallView>, speaking: CallSpeaking) -> DmCallSpeakersResponse {
    let Some(view) = view else {
        return DmCallSpeakersResponse {
            call_id: None,
            speakers: Vec::new(),
        };
    };
    let current = speaking.call_id == Some(view.call_id);
    let speakers = [
        (current && speaking.local, view.owner.account_id),
        (current && speaking.remote, view.peer_account_id),
    ]
    .into_iter()
    .filter(|(speaks, _)| *speaks)
    .map(|(_, account_id)| DmCallSpeakerDto {
        account_id: encode_id(account_id.as_bytes()),
    })
    .collect();
    DmCallSpeakersResponse {
        call_id: Some(encode_id(view.call_id.as_bytes())),
        speakers,
    }
}

/// The `dm-call-incoming` event's payload: a ring started here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DmCallIncomingDto {
    owner: DmCallOwnerDto,
    call_id: String,
    peer_account_id: String,
    video: bool,
    ringing_since_ms: u64,
}

const fn direction_dto(direction: DmCallDirection) -> DmCallDirectionDto {
    match direction {
        DmCallDirection::Outgoing => DmCallDirectionDto::Outgoing,
        DmCallDirection::Incoming => DmCallDirectionDto::Incoming,
    }
}

fn dm_call_dto(view: DmCallView) -> DmCallDto {
    DmCallDto {
        call_id: encode_id(view.call_id.as_bytes()),
        peer_account_id: encode_id(view.peer_account_id.as_bytes()),
        video: view.video,
        direction: direction_dto(view.direction),
        phase: match view.phase {
            DmCallPhase::Ringing => DmCallPhaseDto::Ringing,
            DmCallPhase::Connecting => DmCallPhaseDto::Connecting,
            DmCallPhase::InCall => DmCallPhaseDto::InCall,
        },
        started_at_ms: view.started_at_ms,
        connected_at_ms: view.connected_at_ms,
        peer_ringing: view.peer_ringing,
    }
}

/// The ring `view` is, when it is one that rings here.
pub(crate) fn incoming_ring(view: Option<DmCallView>) -> Option<DmCallIncomingDto> {
    view.filter(|view| {
        view.direction == DmCallDirection::Incoming && view.phase == DmCallPhase::Ringing
    })
    .map(|view| DmCallIncomingDto {
        owner: owner_dto(view.owner),
        call_id: encode_id(view.call_id.as_bytes()),
        peer_account_id: encode_id(view.peer_account_id.as_bytes()),
        video: view.video,
        ringing_since_ms: view.started_at_ms,
    })
}

fn log_entry(record: DmCallRecord) -> DmCallLogEntry {
    DmCallLogEntry {
        call_id: encode_id(record.call_id.as_bytes()),
        peer_account_id: encode_id(record.peer_account_id.as_bytes()),
        video: record.video,
        direction: direction_dto(record.direction),
        outcome: match record.outcome {
            DmCallOutcome::Completed => DmCallOutcomeDto::Completed,
            DmCallOutcome::Missed => DmCallOutcomeDto::Missed,
            DmCallOutcome::NoAnswer => DmCallOutcomeDto::NoAnswer,
            DmCallOutcome::Declined => DmCallOutcomeDto::Declined,
            DmCallOutcome::DeclinedTryLater => DmCallOutcomeDto::DeclinedTryLater,
            DmCallOutcome::Busy => DmCallOutcomeDto::Busy,
            DmCallOutcome::Unavailable => DmCallOutcomeDto::Unavailable,
            DmCallOutcome::Cancelled => DmCallOutcomeDto::Cancelled,
            DmCallOutcome::AnsweredElsewhere => DmCallOutcomeDto::AnsweredElsewhere,
            DmCallOutcome::Failed => DmCallOutcomeDto::Failed,
        },
        started_at_ms: record.started_at_ms,
        connected_at_ms: record.connected_at_ms,
        ended_at_ms: record.ended_at_ms,
        duration_ms: record.duration_ms,
    }
}

/// A call id a command names: 32 lowercase hex digits.
fn parse_call_id(value: &str) -> Result<DmCallId, DesktopStateError> {
    let invalid = || DesktopStateError::DmCall(DmCallErrorKind::InvalidCallId);
    if value.len() != 32 {
        return Err(invalid());
    }
    let bytes = data_encoding::HEXLOWER
        .decode(value.as_bytes())
        .map_err(|_| invalid())?;
    let bytes: [u8; 16] = bytes.try_into().map_err(|_| invalid())?;
    Ok(AudioSessionId::from_bytes(bytes))
}

impl DesktopState {
    /// The running DM call's media, for a soundboard play or preview.
    pub(super) async fn dm_call_media_handle(&self) -> Option<Arc<LiveAudioMediaHandle>> {
        self.dm_calls
            .media
            .lock()
            .await
            .as_ref()
            .filter(|media| !media.handle.is_stopped())
            .map(|media| Arc::clone(&media.handle))
    }

    #[cfg(target_os = "android")]
    pub(super) async fn android_direct_audio_action(&self, key: u64, action: u8, reset: u64) {
        let mut media = self.dm_calls.media.lock().await;
        let Some(call) = media.as_ref().filter(|value| {
            value
                .devices
                .as_ref()
                .is_some_and(|devices| devices.session_key() == key)
        }) else {
            return;
        };
        let _operation = self.operations.write().await;
        if self
            .app
            .dm_calls()
            .current()
            .is_none_or(|view| view.call_id != call.call_id || view.owner != call.owner)
        {
            return;
        }
        if action == 0 {
            let _ = self
                .app
                .dm_calls()
                .hang_up_for_owner(call.owner, call.call_id);
            let ended = media.take();
            drop(_operation);
            if let Some(ended) = ended {
                ended.handle.stop();
                if let Some(devices) = ended.devices {
                    super::scoped_voice::DesktopVoice::end_audio_session(devices.session_key());
                    devices.shutdown().await;
                }
            }
            self.dm_calls.changed();
            return;
        }
        if action == 1 && self.voice.idle_reset() != reset {
            return;
        }
        let muted = action == 1 || !call.handle.is_muted();
        call.handle.set_muted(muted);
        if !muted {
            call.handle.set_deafened(false);
            self.voice.reset_idle();
        }
        self.dm_calls.changed();
        crate::android_audio::notify_muted(key, muted, action == 1);
    }
    /// Calls `peer_account_id`, ringing every device of it (see
    /// `dm_calls.rs`'s module doc), and opens the selected devices for the
    /// call. Refused `already_in_call` in a voice channel or another call.
    pub async fn dm_call_start(
        &self,
        peer_account_id: String,
        owner: DmCallOwnerDto,
        video: bool,
    ) -> Result<DmCallStartResponse, DesktopStateError> {
        let peer_account_id = parse_account_id(&peer_account_id)?;
        let (owner, context) = self.dm_call_context(&owner).await?;
        let devices = self.selected_dm_devices().await;
        self.dm_call_context_current(context, owner)?;
        let mut media = self.dm_calls.media.lock().await;
        self.dm_call_context_current(context, owner)?;
        let (handle, io) = live_audio_media_channel();
        let view = {
            let _operation = self.operations.write().await;
            self.dm_call_context_current(context, owner)?;
            self.app
                .dm_calls()
                .start_for_owner(owner, peer_account_id, io, video)
                .map_err(map_dm_call_target_error)?
        };
        self.dm_call_open_media(&mut media, view, Arc::new(handle), &devices, false)
            .await;
        self.dm_call_complete_start(&mut media, view, context).await
    }

    /// Accepts call `call_id`, which rings here, and opens the selected
    /// devices for it. Refused `already_in_call` in a voice channel.
    pub async fn dm_call_accept(
        &self,
        call_id: String,
        owner: DmCallOwnerDto,
        video: bool,
    ) -> Result<DmCallStateResponse, DesktopStateError> {
        self.dm_call_accept_guarded(call_id, owner, video, false, || Ok(()))
            .await
    }

    /// Accepts call `call_id`; `native` says a lock screen or CallKit answered, so the selected
    /// devices wait for the webview's permission step (`dm_call_accept_permission`) instead of
    /// opening here.
    async fn dm_call_accept_guarded(
        &self,
        call_id: String,
        owner: DmCallOwnerDto,
        video: bool,
        native: bool,
        allowed: impl Fn() -> Result<(), DesktopStateError>,
    ) -> Result<DmCallStateResponse, DesktopStateError> {
        allowed()?;
        let call_id = parse_call_id(&call_id)?;
        let (owner, context) = self.dm_call_context(&owner).await?;
        let devices = if native {
            None
        } else {
            Some(self.selected_dm_devices().await)
        };
        self.dm_call_context_current(context, owner)?;
        allowed()?;
        let mut media = self.dm_calls.media.lock().await;
        self.dm_call_context_current(context, owner)?;
        allowed()?;
        let (handle, io) = live_audio_media_channel();
        let view = {
            let _operation = self.operations.write().await;
            self.dm_call_context_current(context, owner)?;
            allowed()?;
            self.app
                .dm_calls()
                .accept_for_owner(owner, call_id, io)
                .map_err(map_dm_call_target_error)?
        };
        if native {
            self.dm_call_hold_native_media(&mut media, view, Arc::new(handle), video && view.video)
                .await;
        } else {
            self.dm_call_open_media(
                &mut media,
                view,
                Arc::new(handle),
                devices.as_ref().expect("selected for the app's own accept"),
                video && view.video,
            )
            .await;
        }
        self.dm_call_complete_owned(&mut media, view, context).await
    }

    /// Answers the webview's permission step after a call was accepted on a native surface
    /// (#187): `granted` opens the selected devices on the call's media, and `camera` arms the
    /// camera of a video answer; a refusal keeps the connected call muted, with
    /// `permissionDenied` for its card and no dead capture. Refused `dm_call_state_changed` when
    /// this call does not wait for the step.
    pub async fn dm_call_accept_permission(
        &self,
        call_id: String,
        owner: DmCallOwnerDto,
        granted: bool,
        camera: bool,
    ) -> Result<DmCallStateResponse, DesktopStateError> {
        let call_id = parse_call_id(&call_id)?;
        let (owner, context) = self.dm_call_context(&owner).await?;
        let devices = if granted {
            Some(self.selected_dm_devices().await)
        } else {
            None
        };
        self.dm_call_context_current(context, owner)?;
        let mut media = self.dm_calls.media.lock().await;
        let changed = || DesktopStateError::DmCall(DmCallErrorKind::StateChanged);
        let Some(call) = media.as_mut().filter(|call| {
            call.call_id == call_id
                && call.owner == owner
                && call.permission == CallPermission::Pending
        }) else {
            return Err(changed());
        };
        if call.handle.is_stopped() {
            return Err(changed());
        }
        call.camera_on_accept = granted && camera;
        call.permission = if granted {
            CallPermission::Ready
        } else {
            CallPermission::Denied
        };
        if granted {
            let handle = Arc::clone(&call.handle);
            call.devices = Some(
                self.dm_call_keep_devices(
                    devices.as_ref().expect("selected for a granted permission"),
                    handle,
                )
                .await,
            );
        } else {
            call.handle.set_muted(true);
        }
        self.dm_calls.changed();
        Ok(self.dm_call_state_response(media.as_ref()))
    }

    /// The cold notification only authorizes a lookup after unlock, not a call identity.
    /// Recheck the exact authenticated incoming ring and app lock across media/operation waits.
    #[cfg(any(target_os = "android", test))]
    pub(crate) async fn dm_call_accept_cold_push(
        &self,
        call_id: &str,
        deadline: tokio::time::Instant,
    ) -> Result<(), DesktopStateError> {
        let allowed = || {
            self.require_app_unlocked()?;
            if tokio::time::Instant::now() >= deadline {
                return Err(DesktopStateError::DmCall(DmCallErrorKind::StateChanged));
            }
            Ok(())
        };
        allowed()?;
        let view = *self.subscribe_dm_call().borrow();
        let Some(view) = view.filter(|v| {
            v.direction == DmCallDirection::Incoming
                && v.phase == DmCallPhase::Ringing
                && encode_id(v.call_id.as_bytes()) == call_id
        }) else {
            return Ok(());
        };
        self.dm_call_accept_guarded(
            call_id.to_owned(),
            owner_dto(view.owner),
            false,
            true,
            allowed,
        )
        .await
        .map(|_| ())
    }

    /// Declines call `call_id`, which rings here.
    pub async fn dm_call_decline(
        &self,
        call_id: String,
        owner: DmCallOwnerDto,
    ) -> Result<DmCallStateResponse, DesktopStateError> {
        let call_id = parse_call_id(&call_id)?;
        let (owner, context) = self.dm_call_context(&owner).await?;
        {
            let _operation = self.operations.write().await;
            self.dm_call_context_current(context, owner)?;
            self.app
                .dm_calls()
                .decline_for_owner(owner, call_id)
                .map_err(map_dm_call_target_error)?;
        }
        self.dm_call_state().await
    }

    /// Declines the incoming call `call_id` while it still rings here, as the device that owns the
    /// ring: the Android lock-screen call screen has no webview owner of its own. Anything else
    /// (another call, an answered or ended one) is left alone.
    #[cfg(any(target_os = "android", target_os = "ios"))]
    pub(crate) async fn dm_call_decline_ringing(
        &self,
        call_id: &str,
    ) -> Result<(), DesktopStateError> {
        let view = *self.subscribe_dm_call().borrow();
        let Some(view) = view.filter(|view| {
            view.direction == DmCallDirection::Incoming
                && view.phase == DmCallPhase::Ringing
                && encode_id(view.call_id.as_bytes()) == call_id
        }) else {
            return Ok(());
        };
        self.dm_call_decline(call_id.to_owned(), owner_dto(view.owner))
            .await
            .map(|_| ())
    }

    /// Accepts the incoming call `call_id` while it still rings here, as the device that owns the
    /// ring: the native call screens (the Android lock-screen call screen, CallKit) have no webview
    /// owner of their own. As the app's own Answer does (`callArbiter.ts`), a Space voice channel
    /// this device is in is left first, its own screen share stopped before it, and the ring is
    /// checked again after. A ring that is gone is `state_changed`: the native screen must not show a call.
    #[cfg(any(target_os = "android", target_os = "ios", test))]
    pub(crate) async fn dm_call_accept_ringing(
        &self,
        call_id: &str,
        video: bool,
    ) -> Result<(), DesktopStateError> {
        let ringing = || {
            let view = *self.subscribe_dm_call().borrow();
            view.filter(|view| {
                view.direction == DmCallDirection::Incoming
                    && view.phase == DmCallPhase::Ringing
                    && encode_id(view.call_id.as_bytes()) == call_id
            })
            .ok_or(DesktopStateError::DmCall(DmCallErrorKind::StateChanged))
        };
        let mut view = ringing()?;
        if self.app.scoped_rooms().local_voice_channel().is_some() {
            if !self.app.screen_share().state().live.is_empty() {
                self.screen_share_stop_all().await?;
            }
            self.scoped_voice_leave().await?;
            view = ringing()?;
        }
        self.dm_call_accept_guarded(
            call_id.to_owned(),
            owner_dto(view.owner),
            video,
            true,
            || Ok(()),
        )
        .await
        .map(|_| ())
    }

    /// The current call when it is `call_id`, with its owner: the lock-screen call screen acts
    /// as the device that owns the call (it has no webview owner of its own).
    #[cfg(any(target_os = "android", target_os = "ios"))]
    fn own_dm_call(&self, call_id: &str) -> Option<DmCallOwnerDto> {
        let view = *self.subscribe_dm_call().borrow();
        view.filter(|view| encode_id(view.call_id.as_bytes()) == call_id)
            .map(|view| owner_dto(view.owner))
    }

    /// Hangs up `call_id` from the lock-screen call screen, if it is still the current call.
    #[cfg(any(target_os = "android", target_os = "ios"))]
    pub(crate) async fn dm_call_hang_up_own(&self, call_id: &str) -> Result<(), DesktopStateError> {
        let Some(owner) = self.own_dm_call(call_id) else {
            return Ok(());
        };
        self.dm_call_hang_up(call_id.to_owned(), owner)
            .await
            .map(|_| ())
    }

    /// Mutes or unmutes `call_id` from the lock-screen call screen (never deafens).
    #[cfg(any(target_os = "android", target_os = "ios"))]
    pub(crate) async fn dm_call_mute_own(
        &self,
        call_id: &str,
        muted: bool,
    ) -> Result<(), DesktopStateError> {
        let Some(owner) = self.own_dm_call(call_id) else {
            return Ok(());
        };
        self.dm_call_set_flags(call_id.to_owned(), owner, muted, false)
            .await
            .map(|_| ())
    }

    /// Hangs up the current call, whatever its phase; nothing without one.
    pub async fn dm_call_hang_up(
        &self,
        call_id: String,
        owner: DmCallOwnerDto,
    ) -> Result<DmCallStateResponse, DesktopStateError> {
        let call_id = parse_call_id(&call_id)?;
        let (owner, context) = self.dm_call_context(&owner).await?;
        {
            let _operation = self.operations.write().await;
            self.dm_call_context_current(context, owner)?;
            self.app
                .dm_calls()
                .hang_up_for_owner(owner, call_id)
                .map_err(map_dm_call_target_error)?;
        }
        self.dm_call_state().await
    }

    /// Mutes and deafens the current call's media. Refused `dm_call_not_in_call`
    /// without a call that has media.
    pub async fn dm_call_set_flags(
        &self,
        call_id: String,
        owner: DmCallOwnerDto,
        muted: bool,
        deafened: bool,
    ) -> Result<DmCallStateResponse, DesktopStateError> {
        let call_id = parse_call_id(&call_id)?;
        let (owner, context) = self.dm_call_context(&owner).await?;
        let media = self.dm_calls.media.lock().await;
        let _operation = self.operations.write().await;
        self.dm_call_context_current(context, owner)?;
        let current = self.app.dm_calls().current();
        let call_media = media
            .as_ref()
            .filter(|media| {
                media.call_id == call_id
                    && media.owner == owner
                    && current.is_some_and(|view| view.call_id == call_id && view.owner == owner)
            })
            .ok_or(DesktopStateError::DmCall(DmCallErrorKind::StateChanged))?;
        call_media.handle.set_muted(muted);
        if !muted {
            self.voice.reset_idle();
        }
        #[cfg(target_os = "android")]
        if let Some(devices) = call_media.devices.as_ref() {
            crate::android_audio::notify_muted(devices.session_key(), muted, false);
        }
        call_media.handle.set_deafened(deafened);
        self.dm_calls.changed();
        Ok(self.dm_call_state_response(media.as_ref()))
    }

    /// The current call and its media.
    pub async fn dm_call_state(&self) -> Result<DmCallStateResponse, DesktopStateError> {
        let media = self.dm_calls.media.lock().await;
        Ok(self.dm_call_state_response(media.as_ref()))
    }

    /// Who speaks in the current call now.
    #[must_use]
    pub fn dm_call_speakers(&self) -> DmCallSpeakersResponse {
        speakers_response(
            self.app.dm_calls().current(),
            *self.dm_calls.speaking.borrow(),
        )
    }

    /// This device's calls with `peer_account_id`, oldest first.
    pub fn dm_call_log(
        &self,
        peer_account_id: String,
    ) -> Result<DmCallLogResponse, DesktopStateError> {
        let peer_account_id = parse_account_id(&peer_account_id)?;
        if self.chat_lock_blocks(hub_store::ChatLockTarget::dm(peer_account_id)) {
            return Ok(DmCallLogResponse {
                entries: Vec::new(),
            });
        }
        Ok(DmCallLogResponse {
            entries: self
                .dm_calls
                .log
                .with_peer(&encode_id(peer_account_id.as_bytes())),
        })
    }

    /// Follows this device's current call.
    #[must_use]
    pub(crate) fn subscribe_dm_call(&self) -> watch::Receiver<Option<DmCallView>> {
        self.app.dm_calls().subscribe()
    }

    /// Follows the current call's media: moves at every change of it.
    #[must_use]
    pub(crate) fn subscribe_dm_call_media(&self) -> watch::Receiver<u64> {
        self.dm_calls.changes.subscribe()
    }

    /// Follows who speaks in the current call's media.
    #[must_use]
    pub(crate) fn subscribe_dm_call_speaking(&self) -> watch::Receiver<CallSpeaking> {
        self.dm_calls.speaking.subscribe()
    }

    /// Every call's log entry as it ends.
    #[must_use]
    pub(crate) fn subscribe_dm_call_ended(&self) -> broadcast::Receiver<DmCallEndedDto> {
        self.dm_calls.log.ended.subscribe()
    }

    /// Attachment cleanup may precede the notice. Bind to the same current
    /// account/device here; the UI additionally requires its tracked call lifetime.
    pub(crate) fn dm_call_notice_is_current(&self, owner: &DmCallOwnerDto) -> bool {
        self.ready_account().is_ok_and(|account| {
            matches!(account,super::StartupAccount::Ready(identity)
            if encode_id(identity.account_id().as_bytes())==owner.account_id
                && encode_id(identity.device_id().as_bytes())==owner.local_device_id
                && identity.device_generation()==owner.local_device_generation)
        })
    }

    /// Opens `devices` anew on the current call's media, after the voice
    /// settings selected them (`scoped_voice_select_devices`).
    pub(super) async fn dm_call_reopen_devices(&self, devices: &VoiceDeviceSelection) {
        let mut media = self.dm_calls.media.lock().await;
        let Some(call_media) = media.as_mut() else {
            return;
        };
        if call_media.handle.is_stopped() || call_media.permission != CallPermission::Ready {
            return;
        }
        match call_media.devices.as_ref() {
            Some(kept) => {
                kept.select(devices.clone()).await;
            }
            None => {
                let handle = Arc::clone(&call_media.handle);
                call_media.devices = Some(self.dm_call_keep_devices(devices, handle).await);
            }
        }
        drop(media);
        self.dm_calls.changed();
    }

    async fn selected_dm_devices(&self) -> VoiceDeviceSelection {
        #[cfg(test)]
        {
            let gate = self.dm_calls.device_selection_gate.lock().unwrap().clone();
            if let Some(gate) = gate {
                gate.enter().await;
            }
        }
        self.voice.selected_devices().await
    }
    async fn dm_call_complete_owned(
        &self,
        media: &mut Option<CallMedia>,
        view: DmCallView,
        context: NetworkOperationContext,
    ) -> Result<DmCallStateResponse, DesktopStateError> {
        let stale = {
            let _operation = self.operations.write().await;
            self.dm_call_context_current(context, view.owner).is_err()
                || self.app.dm_calls().current().is_some_and(|current| {
                    current.call_id != view.call_id || current.owner != view.owner
                })
        };
        if stale {
            self.dm_call_rollback(media, view).await;
            return Err(DesktopStateError::DmCall(DmCallErrorKind::StateChanged));
        }
        Ok(self.dm_call_state_response(media.as_ref()))
    }

    async fn dm_call_complete_start(
        &self,
        media: &mut Option<CallMedia>,
        started: DmCallView,
        context: NetworkOperationContext,
    ) -> Result<DmCallStartResponse, DesktopStateError> {
        let state = self.dm_call_complete_owned(media, started, context).await?;
        Ok(DmCallStartResponse {
            state,
            initiation: DmCallInitiationDto {
                owner: owner_dto(started.owner),
                call_id: encode_id(started.call_id.as_bytes()),
            },
        })
    }
    /// Captures the local command lifetime before any device or media wait.
    async fn dm_call_context(
        &self,
        owner: &DmCallOwnerDto,
    ) -> Result<(DmCallOwner, NetworkOperationContext), DesktopStateError> {
        let owner = owner.parse()?;
        let context = self
            .capture_network_operation_context(DesktopStateError::DmCall(
                DmCallErrorKind::StateChanged,
            ))
            .await?;
        self.dm_call_context_current(context, owner)?;
        Ok((owner, context))
    }
    fn dm_call_context_current(
        &self,
        context: NetworkOperationContext,
        owner: DmCallOwner,
    ) -> Result<(), DesktopStateError> {
        let changed = || DesktopStateError::DmCall(DmCallErrorKind::StateChanged);
        if !self.network_operation_is_current(context)
            || context.identity.account_id() != owner.account_id
            || context.identity.device_id() != owner.device_id
            || context.identity.device_generation() != owner.device_generation
        {
            return Err(changed());
        }
        let local = self
            .app
            .store()
            .local_identity()
            .map_err(|_| changed())?
            .ok_or_else(changed)?;
        if local.account_id() != owner.account_id
            || local.device_id() != owner.device_id
            || local.device_generation() != owner.device_generation
        {
            return Err(changed());
        }
        Ok(())
    }
    async fn dm_call_rollback(&self, media: &mut Option<CallMedia>, view: DmCallView) {
        let _ = self
            .app
            .dm_calls()
            .hang_up_for_owner(view.owner, view.call_id);
        if let Some(owned) =
            media.take_if(|media| media.call_id == view.call_id && media.owner == view.owner)
        {
            owned.handle.stop();
            if let Some(devices) = owned.devices {
                super::scoped_voice::DesktopVoice::end_audio_session(devices.session_key());
                devices.shutdown().await;
            }
            self.dm_calls.changed();
        }
    }

    /// Opens `devices` on `handle`, call `call_id`'s media, replacing any
    /// earlier call's media still here, follows who speaks in it, and shuts
    /// the devices down once the media stops.
    async fn dm_call_open_media(
        &self,
        media: &mut Option<CallMedia>,
        view: DmCallView,
        handle: Arc<LiveAudioMediaHandle>,
        devices: &VoiceDeviceSelection,
        camera_on_accept: bool,
    ) {
        self.dm_call_take_media(media).await;
        if handle.is_stopped() {
            return;
        }
        let devices = self
            .dm_call_keep_devices(devices, Arc::clone(&handle))
            .await;
        self.dm_call_attach_media(
            media,
            view,
            handle,
            camera_on_accept,
            CallPermission::Ready,
            Some(devices),
        );
    }

    /// Keeps call `view`'s media channel without opening its devices: a native answer waits for
    /// the webview's permission step, which opens them (`dm_call_accept_permission`).
    async fn dm_call_hold_native_media(
        &self,
        media: &mut Option<CallMedia>,
        view: DmCallView,
        handle: Arc<LiveAudioMediaHandle>,
        camera_on_accept: bool,
    ) {
        self.dm_call_take_media(media).await;
        if handle.is_stopped() {
            return;
        }
        self.dm_call_attach_media(
            media,
            view,
            handle,
            camera_on_accept,
            CallPermission::Pending,
            None,
        );
    }

    /// Takes any earlier call's media off the slot, stopping it and its devices.
    async fn dm_call_take_media(&self, media: &mut Option<CallMedia>) {
        if let Some(previous) = media.take() {
            previous.handle.stop();
            if let Some(devices) = previous.devices {
                super::scoped_voice::DesktopVoice::end_audio_session(devices.session_key());
                devices.shutdown().await;
            }
        }
    }

    /// Puts `view`'s media on the slot and follows who speaks in it until it stops.
    fn dm_call_attach_media(
        &self,
        media: &mut Option<CallMedia>,
        view: DmCallView,
        handle: Arc<LiveAudioMediaHandle>,
        camera_on_accept: bool,
        permission: CallPermission,
        devices: Option<KeptDevices>,
    ) {
        let id = self.dm_calls.attachments.fetch_add(1, Ordering::AcqRel) + 1;
        *media = Some(CallMedia {
            id,
            call_id: view.call_id,
            owner: view.owner,
            handle: Arc::clone(&handle),
            camera_on_accept,
            permission,
            devices,
        });
        let calls = Arc::clone(&self.dm_calls);
        let call_id = view.call_id;
        crate::crash_capture::spawn_logged(async move {
            calls.follow_speaking(id, call_id, &handle).await;
            calls.media_stopped(id).await;
        });
        self.dm_calls.changed();
    }

    /// Keeps `devices` open on `handle`, a call's media, every change of how
    /// they stand moving the call's media changes.
    async fn dm_call_keep_devices(
        &self,
        devices: &VoiceDeviceSelection,
        handle: Arc<LiveAudioMediaHandle>,
    ) -> KeptDevices {
        let calls = Arc::downgrade(&self.dm_calls);
        KeptDevices::open(
            &self.voice,
            devices.clone(),
            handle,
            crate::voice_audio::VoiceAudioPurpose::Direct,
            move || {
                if let Some(calls) = calls.upgrade() {
                    calls.changed();
                }
            },
        )
        .await
    }

    fn dm_call_state_response(&self, media: Option<&CallMedia>) -> DmCallStateResponse {
        let view = self.app.dm_calls().current();
        let media = media.filter(|media| {
            view.is_some_and(|view| view.call_id == media.call_id && view.owner == media.owner)
        });
        let devices = media
            .and_then(|media| media.devices.as_ref())
            .map(KeptDevices::state);
        DmCallStateResponse {
            owner: view
                .map(|view| view.owner)
                .or_else(|| self.app.dm_calls().owner())
                .map(owner_dto),
            call: view.map(dm_call_dto),
            camera_on_accept: media.is_some_and(|media| media.camera_on_accept),
            permission_pending: media
                .is_some_and(|media| media.permission == CallPermission::Pending),
            permission_denied: media
                .is_some_and(|media| media.permission == CallPermission::Denied),
            media_active: devices.is_some_and(|state| !matches!(state, DeviceState::Lost(_))),
            media_error: match devices {
                Some(DeviceState::Lost(error)) => Some(error.code()),
                _ => None,
            },
            device_state: devices.map(DeviceState::code),
            muted: media.is_some_and(|media| media.handle.is_muted()),
            deafened: media.is_some_and(|media| media.handle.is_deafened()),
        }
    }
}

#[cfg(test)]
impl DesktopState {
    /// Opens the selected devices on `handle` as a ringing call's media, as
    /// starting a call does, for the voice tests' fake devices.
    pub(super) async fn dm_call_open_test_media(&self, handle: Arc<LiveAudioMediaHandle>) {
        let identity = self.app.store().local_identity().unwrap().unwrap();
        let view = DmCallView {
            owner: DmCallOwner {
                account_id: identity.account_id(),
                device_id: identity.device_id(),
                device_generation: identity.device_generation(),
                attachment: 1,
            },
            call_id: AudioSessionId::from_bytes([0x61; 16]),
            peer_account_id: hub_core::ids::AccountId::from_bytes([0x62; 32]),
            video: false,
            direction: DmCallDirection::Outgoing,
            phase: DmCallPhase::Ringing,
            started_at_ms: 1,
            connected_at_ms: None,
            peer_ringing: false,
        };
        let devices = self.voice.selected_devices().await;
        let mut media = self.dm_calls.media.lock().await;
        self.dm_call_open_media(&mut media, view, handle, &devices, false)
            .await;
    }
}

#[cfg(test)]
mod tests {
    use hub_core::ids::AccountId;

    use super::*;

    fn record(peer: u8, outcome: DmCallOutcome, ended_at_ms: u64) -> DmCallRecord {
        let mut call_id = [0; 16];
        call_id[..8].copy_from_slice(&ended_at_ms.to_le_bytes());
        DmCallRecord {
            owner: test_owner(),
            end_reason: None,
            call_id: AudioSessionId::from_bytes(call_id),
            peer_account_id: AccountId::from_bytes([peer; 32]),
            video: false,
            direction: DmCallDirection::Incoming,
            outcome,
            started_at_ms: ended_at_ms - 10,
            connected_at_ms: None,
            ended_at_ms,
            duration_ms: 0,
        }
    }
    fn test_owner() -> DmCallOwner {
        DmCallOwner {
            account_id: AccountId::from_bytes([1; 32]),
            device_id: hub_core::ids::DeviceId::from_bytes([2; 32]),
            device_generation: 1,
            attachment: 1,
        }
    }
    fn bound_owner(state: &DesktopState) -> DmCallOwnerDto {
        let identity = state.app.store().local_identity().unwrap().unwrap();
        owner_dto(DmCallOwner {
            account_id: identity.account_id(),
            device_id: identity.device_id(),
            device_generation: identity.device_generation(),
            attachment: 1,
        })
    }

    #[test]
    fn dm_call_owner_input_requires_canonical_ids_and_attachment_lifetime() {
        let owner = owner_dto(test_owner());
        assert_eq!(owner.parse().unwrap(), test_owner());
        for session in ["0", "01", "+1", "-1", "18446744073709551616"] {
            let invalid = DmCallOwnerDto {
                call_session: session.into(),
                ..owner.clone()
            };
            assert!(matches!(
                invalid.parse(),
                Err(DesktopStateError::DmCall(DmCallErrorKind::StateChanged))
            ));
        }
        let invalid = DmCallOwnerDto {
            local_device_generation: 0,
            ..owner.clone()
        };
        assert!(invalid.parse().is_err());
        let invalid = DmCallOwnerDto {
            account_id: "short".into(),
            ..owner
        };
        assert!(invalid.parse().is_err());
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn authority_notice_survives_attachment_cleanup_but_cannot_cross_account_or_change_log_shape()
     {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        let identity = state.app.store().local_identity().unwrap().unwrap();
        let device = state
            .app
            .unlock_local_device_windows()
            .unwrap()
            .into_shared_signing_device();
        let endpoint = hub_net::EndpointConfig::new(
            hub_net::IrohSecretKey::from_bytes(&[0x9c; 32]),
            hub_net::EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        let network = state.app.dm_calls().attach_network(
            endpoint.clone(),
            identity.account_id(),
            Arc::clone(&device),
            Arc::new(|_| None),
        );
        let owner = state.app.dm_calls().owner().unwrap();
        let peer = AccountId::from_bytes([0x9d; 32]);
        state
            .app
            .friend_private_decisions()
            .block(&device, peer, super::super::now_ms().unwrap())
            .unwrap();
        let record = DmCallRecord {
            owner,
            end_reason: Some(DmCallEndReason::BlockedLocally),
            peer_account_id: peer,
            ..record(1, DmCallOutcome::Cancelled, 100)
        };
        let mut events = state.subscribe_dm_call_ended();
        drop(network);
        assert!(state.app.dm_calls().owner().is_none());
        state.dm_calls.log.append_current(&state.app, record);
        state.dm_calls.log.append_current(&state.app, record);
        let notice = events.try_recv().unwrap();
        assert_eq!(notice.reason, Some("blocked_locally"));
        assert!(
            state.dm_call_notice_is_current(&notice.owner),
            "cleanup must not erase a tracked call's valid end reason"
        );
        assert!(
            events.try_recv().is_err(),
            "one logical call emits one notice"
        );
        let mut wrong = record;
        wrong.owner.account_id = AccountId::from_bytes([0x9e; 32]);
        wrong.call_id = AudioSessionId::from_bytes([0x9f; 16]);
        state.dm_calls.log.append_current(&state.app, wrong);
        assert!(events.try_recv().is_err());
        assert!(!state.dm_call_notice_is_current(&ended_dto(wrong).owner));
        let file = read_sealed_settings_file::<CallLogFile>(state.dm_calls.log.path())
            .unwrap()
            .unwrap();
        assert_eq!(file.entries.len(), 1);
        let entry = serde_json::to_value(&file.entries[0]).unwrap();
        assert!(entry.get("owner").is_none());
        assert!(entry.get("reason").is_none());
        assert_eq!(serde_json::to_value(notice).unwrap()["entry"], entry);
        endpoint.close().await;
    }

    #[test]
    fn a_log_entry_crosses_the_bridge_with_exactly_its_keys() {
        let entry = serde_json::to_value(log_entry(DmCallRecord {
            video: true,
            direction: DmCallDirection::Outgoing,
            connected_at_ms: Some(1_500),
            duration_ms: 61_000,
            ..record(7, DmCallOutcome::Completed, 70)
        }))
        .unwrap();
        assert_eq!(entry["callId"], format!("46{}", "00".repeat(15)));
        assert_eq!(entry["peerAccountId"], "07".repeat(32));
        assert_eq!(entry["direction"], "outgoing");
        assert_eq!(entry["outcome"], "completed");
        assert_eq!(entry["connectedAtMs"], 1_500);
        assert_eq!(entry["durationMs"], 61_000);
        assert_eq!(entry["video"], true);
        let mut keys: Vec<&String> = entry.as_object().unwrap().keys().collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "callId",
                "connectedAtMs",
                "direction",
                "durationMs",
                "endedAtMs",
                "outcome",
                "peerAccountId",
                "startedAtMs",
                "video",
            ]
        );
        for (outcome, code) in [
            (DmCallOutcome::Missed, "missed"),
            (DmCallOutcome::NoAnswer, "no_answer"),
            (DmCallOutcome::Declined, "declined"),
            (DmCallOutcome::DeclinedTryLater, "declined_try_later"),
            (DmCallOutcome::Busy, "busy"),
            (DmCallOutcome::Unavailable, "unavailable"),
            (DmCallOutcome::Cancelled, "cancelled"),
            (DmCallOutcome::AnsweredElsewhere, "answered_elsewhere"),
            (DmCallOutcome::Failed, "failed"),
        ] {
            let entry = serde_json::to_value(log_entry(record(7, outcome, 70))).unwrap();
            assert_eq!(entry["outcome"], code);
        }
    }

    #[test]
    fn the_call_log_persists_lists_a_peers_calls_oldest_first_and_keeps_the_newest() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(CALL_LOG_FILE);
        let log = CallLog::open(path.clone());
        let mut ended = log.ended.subscribe();
        log.append(record(1, DmCallOutcome::Missed, 100));
        log.append(record(2, DmCallOutcome::Declined, 200));
        log.append(record(1, DmCallOutcome::Completed, 300));
        assert_eq!(
            ended.try_recv().unwrap().entry,
            log_entry(record(1, DmCallOutcome::Missed, 100))
        );

        let reopened = CallLog::open(path);
        let first = reopened.with_peer(&"01".repeat(32));
        assert_eq!(
            first,
            [
                log_entry(record(1, DmCallOutcome::Missed, 100)),
                log_entry(record(1, DmCallOutcome::Completed, 300)),
            ]
        );
        assert_eq!(reopened.with_peer(&"02".repeat(32)).len(), 1);
        assert!(reopened.with_peer(&"03".repeat(32)).is_empty());

        // A full log keeps the newest: the oldest entry goes for the next.
        let full = CallLogFile {
            entries: (0..MAX_CALL_LOG_ENTRIES as u64)
                .map(|index| log_entry(record(4, DmCallOutcome::Busy, 1_000 + index)))
                .collect(),
        };
        write_sealed_settings_file(reopened.path(), &full).unwrap();
        let newest = record(5, DmCallOutcome::Completed, 9_000);
        CallLog::open(reopened.path().to_path_buf()).append(newest);
        let kept = CallLog::open(reopened.path().to_path_buf());
        let busy = kept.with_peer(&"04".repeat(32));
        assert_eq!(busy.len(), MAX_CALL_LOG_ENTRIES - 1);
        assert_eq!(busy[0].ended_at_ms, 1_001, "the oldest went");
        assert_eq!(kept.with_peer(&"05".repeat(32)).len(), 1);
    }

    #[test]
    fn a_salvaged_call_log_is_merged_and_keeps_every_live_entry() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(CALL_LOG_FILE);
        let log = CallLog::open(path.clone());
        log.append(record(1, DmCallOutcome::Completed, 300));

        let salvaged_path = directory.path().join("salvaged-dm-call-log.json");
        write_sealed_settings_file(
            &salvaged_path,
            &CallLogFile {
                entries: vec![
                    // The same call id as the live entry: the live outcome stays.
                    log_entry(record(1, DmCallOutcome::Missed, 300)),
                    log_entry(record(2, DmCallOutcome::Busy, 100)),
                ],
            },
        )
        .unwrap();

        assert!(log.import_salvaged(&salvaged_path));

        let peer_one = log.with_peer(&"01".repeat(32));
        assert_eq!(peer_one.len(), 1);
        assert_eq!(peer_one[0].outcome, DmCallOutcomeDto::Completed);
        assert_eq!(log.with_peer(&"02".repeat(32)).len(), 1);

        let reopened = CallLog::open(path);
        assert_eq!(reopened.with_peer(&"01".repeat(32)).len(), 1);
        assert_eq!(reopened.with_peer(&"02".repeat(32)).len(), 1);
        assert_eq!(
            reopened.with_peer(&"01".repeat(32))[0].outcome,
            DmCallOutcomeDto::Completed
        );
        assert!(log.import_salvaged(&salvaged_path));
        assert_eq!(log.with_peer(&"02".repeat(32)).len(), 1);
    }

    #[test]
    fn an_unreadable_call_log_starts_empty() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(CALL_LOG_FILE);
        std::fs::write(&path, b"{\"entries\": [").unwrap();
        assert!(CallLog::open(path).with_peer(&"01".repeat(32)).is_empty());
    }

    #[test]
    fn an_incoming_ring_is_announced_only_while_it_rings_here() {
        let view = DmCallView {
            owner: test_owner(),
            call_id: AudioSessionId::from_bytes([10; 16]),
            peer_account_id: AccountId::from_bytes([11; 32]),
            video: true,
            direction: DmCallDirection::Incoming,
            phase: DmCallPhase::Ringing,
            started_at_ms: 1_234,
            connected_at_ms: None,
            peer_ringing: false,
        };
        assert_eq!(
            serde_json::to_value(incoming_ring(Some(view))).unwrap(),
            serde_json::json!({
                "owner":{"accountId":"01".repeat(32),"localDeviceId":"02".repeat(32),"localDeviceGeneration":1,"callSession":"1"},
                "callId": "0a".repeat(16),
                "peerAccountId": "0b".repeat(32),
                "ringingSinceMs": 1_234,
                "video": true,
            })
        );
        let accepted = DmCallView {
            phase: DmCallPhase::Connecting,
            ..view
        };
        let outgoing = DmCallView {
            direction: DmCallDirection::Outgoing,
            ..view
        };
        assert_eq!(incoming_ring(Some(accepted)), None);
        assert_eq!(incoming_ring(Some(outgoing)), None);
        assert_eq!(incoming_ring(None), None);
    }

    #[test]
    fn a_call_crosses_the_bridge_by_direction_and_phase() {
        let view = DmCallView {
            owner: test_owner(),
            call_id: AudioSessionId::from_bytes([10; 16]),
            peer_account_id: AccountId::from_bytes([11; 32]),
            video: true,
            direction: DmCallDirection::Outgoing,
            phase: DmCallPhase::InCall,
            started_at_ms: 1_000,
            connected_at_ms: Some(2_000),
            peer_ringing: true,
        };
        assert_eq!(
            serde_json::to_value(dm_call_dto(view)).unwrap(),
            serde_json::json!({
                "callId": "0a".repeat(16),
                "peerAccountId": "0b".repeat(32),
                "direction": "outgoing",
                "phase": "in_call",
                "startedAtMs": 1_000,
                "connectedAtMs": 2_000,
                "peerRinging": true,
                "video": true,
            })
        );
    }

    #[test]
    fn who_speaks_crosses_the_bridge_for_the_current_call_only() {
        let view = DmCallView {
            owner: test_owner(),
            call_id: AudioSessionId::from_bytes([10; 16]),
            peer_account_id: AccountId::from_bytes([11; 32]),
            video: false,
            direction: DmCallDirection::Incoming,
            phase: DmCallPhase::InCall,
            started_at_ms: 1_000,
            connected_at_ms: Some(2_000),
            peer_ringing: false,
        };
        let both = MediaSpeaking {
            local: true,
            remote: true,
            stops_at: None,
        };
        assert_eq!(
            serde_json::to_value(speakers_response(
                Some(view),
                CallSpeaking::of(1, view.call_id, both)
            ))
            .unwrap(),
            serde_json::json!({
                "callId": "0a".repeat(16),
                "speakers": [{ "accountId": "01".repeat(32) }, { "accountId": "0b".repeat(32) }],
            })
        );
        let friend = MediaSpeaking {
            local: false,
            ..both
        };
        assert_eq!(
            serde_json::to_value(speakers_response(
                Some(view),
                CallSpeaking::of(1, view.call_id, friend)
            ))
            .unwrap()["speakers"],
            serde_json::json!([{ "accountId": "0b".repeat(32) }])
        );
        let earlier_call = CallSpeaking::of(1, AudioSessionId::from_bytes([9; 16]), both);
        assert_eq!(
            serde_json::to_value(speakers_response(Some(view), earlier_call)).unwrap(),
            serde_json::json!({ "callId": "0a".repeat(16), "speakers": [] }),
            "an earlier call's media speaks for no one in this one"
        );
        assert_eq!(
            speakers_response(None, CallSpeaking::of(1, view.call_id, both)),
            DmCallSpeakersResponse {
                call_id: None,
                speakers: Vec::new(),
            }
        );
    }

    #[test]
    fn a_replaced_medias_speaking_never_overwrites_its_successors() {
        let speaking = watch::Sender::new(CallSpeaking::default());
        let mut follower = speaking.subscribe();
        let call = AudioSessionId::from_bytes([10; 16]);
        let talking = MediaSpeaking {
            local: false,
            remote: true,
            stops_at: None,
        };
        publish_speaking(&speaking, CallSpeaking::of(2, call, talking));
        assert!(follower.has_changed().unwrap());
        follower.mark_unchanged();

        publish_speaking(&speaking, CallSpeaking::of(2, call, talking));
        assert!(
            !follower.has_changed().unwrap(),
            "the same set moves nothing"
        );
        publish_speaking(
            &speaking,
            CallSpeaking::of(1, call, MediaSpeaking::default()),
        );
        assert!(!follower.has_changed().unwrap());
        assert_eq!(*speaking.borrow(), CallSpeaking::of(2, call, talking));

        publish_speaking(
            &speaking,
            CallSpeaking::of(2, call, MediaSpeaking::default()),
        );
        assert!(follower.has_changed().unwrap());
        assert!(
            !speaking.borrow().remote,
            "a stopped media speaks for no one"
        );
    }

    #[tokio::test]
    async fn cold_push_accept_requires_unlock_and_an_existing_authenticated_ring() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        let id = "0a".repeat(16);
        state
            .dm_call_accept_cold_push(
                &id,
                tokio::time::Instant::now() + std::time::Duration::from_secs(60),
            )
            .await
            .unwrap();
        assert!(state.subscribe_dm_call().borrow().is_none());
        state
            .app_password_set(None, "cold call test password".to_owned())
            .await
            .unwrap();
        state.app_lock().unwrap();
        assert!(matches!(
            state
                .dm_call_accept_cold_push(
                    &id,
                    tokio::time::Instant::now() + std::time::Duration::from_secs(60)
                )
                .await,
            Err(DesktopStateError::AppLock(_))
        ));
        assert!(state.subscribe_dm_call().borrow().is_none());
        assert!(state.network.lock().await.push_network().is_none());
    }

    #[tokio::test]
    async fn a_native_accept_without_its_ring_is_refused_so_no_call_shows() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        assert!(matches!(
            state.dm_call_accept_ringing(&"0a".repeat(16), false).await,
            Err(DesktopStateError::DmCall(DmCallErrorKind::StateChanged))
        ));
        assert!(state.subscribe_dm_call().borrow().is_none());
    }

    #[tokio::test]
    async fn dm_call_commands_refuse_bad_input_and_a_call_without_the_network() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        let owner = bound_owner(&state);

        assert!(matches!(
            state
                .dm_call_start("short".to_owned(), owner.clone(), false)
                .await,
            Err(DesktopStateError::InvalidAccountId)
        ));
        assert!(matches!(
            state
                .dm_call_accept("0".repeat(31), owner.clone(), false)
                .await,
            Err(DesktopStateError::DmCall(DmCallErrorKind::InvalidCallId))
        ));
        assert!(matches!(
            state.dm_call_decline("G".repeat(32), owner.clone()).await,
            Err(DesktopStateError::DmCall(DmCallErrorKind::InvalidCallId))
        ));
        assert!(matches!(
            state
                .dm_call_accept("0a".repeat(16), owner.clone(), false)
                .await,
            Err(DesktopStateError::DmCall(DmCallErrorKind::StateChanged))
        ));
        assert!(matches!(
            state
                .dm_call_set_flags("0a".repeat(16), owner.clone(), true, false)
                .await,
            Err(DesktopStateError::DmCall(DmCallErrorKind::StateChanged))
        ));
        assert!(matches!(
            state
                .dm_call_start("0b".repeat(32), owner.clone(), false)
                .await,
            Err(DesktopStateError::DmCall(
                DmCallErrorKind::NetworkUnavailable
            ))
        ));
        assert!(matches!(
            state.dm_call_hang_up("0a".repeat(16), owner).await,
            Err(DesktopStateError::DmCall(DmCallErrorKind::StateChanged))
        ));
        let idle = serde_json::to_value(state.dm_call_state().await.unwrap()).unwrap();
        assert_eq!(
            idle,
            serde_json::json!({
                "owner":null,
                "call": null,
                "cameraOnAccept": false,
                "permissionPending": false,
                "permissionDenied": false,
                "mediaActive": false,
                "mediaError": null,
                "deviceState": null,
                "muted": false,
                "deafened": false,
            })
        );
        assert_eq!(
            serde_json::to_value(state.dm_call_speakers()).unwrap(),
            serde_json::json!({ "callId": null, "speakers": [] })
        );
        assert!(
            state
                .dm_call_log("0b".repeat(32))
                .map(|log| log.entries.is_empty())
                .unwrap()
        );
        assert_eq!(DmCallErrorKind::AlreadyInCall.code(), "already_in_call");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn stale_dm_device_selection_and_media_lock_waits_cannot_start_for_a_new_lifetime() {
        use std::{future::Future, task::Poll};
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        let owner = bound_owner(&state);
        let gate = super::super::NetworkOperationTestGate::default();
        *state.dm_calls.device_selection_gate.lock().unwrap() = Some(gate.clone());
        let mut pending = Box::pin(state.dm_call_start("07".repeat(32), owner.clone(), false));
        tokio::select! {
            result=&mut pending=>panic!("device wait unexpectedly finished: {result:?}"),
            ()=gate.wait_until_entered()=>{}
        }
        state.begin_network_generation();
        gate.release();
        assert!(matches!(
            pending.await,
            Err(DesktopStateError::DmCall(DmCallErrorKind::StateChanged))
        ));
        *state.dm_calls.device_selection_gate.lock().unwrap() = None;
        let media = state.dm_calls.media.lock().await;
        let mut pending = Box::pin(state.dm_call_start("07".repeat(32), owner.clone(), false));
        assert!(
            std::future::poll_fn(|cx| Poll::Ready(pending.as_mut().poll(cx).is_pending())).await
        );
        state.begin_network_generation();
        drop(media);
        assert!(matches!(
            pending.await,
            Err(DesktopStateError::DmCall(DmCallErrorKind::StateChanged))
        ));
        assert!(matches!(
            state.dm_call_start("07".repeat(32), owner, false).await,
            Err(DesktopStateError::DmCall(
                DmCallErrorKind::NetworkUnavailable
            ))
        ));
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn stale_media_completion_stops_only_its_own_handle_and_preserves_replacement_media() {
        use std::{future::Future, task::Poll};
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        let owner = bound_owner(&state).parse().unwrap();
        let context = state
            .capture_network_operation_context(DesktopStateError::DmCall(
                DmCallErrorKind::StateChanged,
            ))
            .await
            .unwrap();
        let view = DmCallView {
            owner,
            call_id: AudioSessionId::from_bytes([0x51; 16]),
            peer_account_id: AccountId::from_bytes([0x52; 32]),
            video: false,
            direction: DmCallDirection::Outgoing,
            phase: DmCallPhase::Ringing,
            started_at_ms: 1,
            connected_at_ms: None,
            peer_ringing: false,
        };
        let (handle, _io) = live_audio_media_channel();
        let handle = Arc::new(handle);
        let mut media = Some(CallMedia {
            id: 1,
            call_id: view.call_id,
            owner,
            handle: Arc::clone(&handle),
            camera_on_accept: false,
            permission: CallPermission::Ready,
            devices: None,
        });
        let operation = state.operations.write().await;
        {
            let mut pending = Box::pin(state.dm_call_complete_owned(&mut media, view, context));
            assert!(
                std::future::poll_fn(|cx| Poll::Ready(pending.as_mut().poll(cx).is_pending()))
                    .await
            );
            state.begin_network_generation();
            drop(operation);
            assert!(matches!(
                pending.await,
                Err(DesktopStateError::DmCall(DmCallErrorKind::StateChanged))
            ));
        }
        assert!(media.is_none());
        assert!(handle.is_stopped());
        let (replacement, _replacement_io) = live_audio_media_channel();
        let replacement = Arc::new(replacement);
        media = Some(CallMedia {
            id: 2,
            call_id: AudioSessionId::from_bytes([0x53; 16]),
            owner: DmCallOwner {
                attachment: 2,
                ..owner
            },
            handle: Arc::clone(&replacement),
            camera_on_accept: false,
            permission: CallPermission::Ready,
            devices: None,
        });
        assert!(
            state
                .dm_call_complete_owned(&mut media, view, context)
                .await
                .is_err()
        );
        assert!(media.is_some());
        assert!(!replacement.is_stopped());
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn fast_ended_start_completion_keeps_exact_receipt_but_stale_lifetime_returns_no_receipt()
    {
        use std::{future::Future, task::Poll};
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        let owner = bound_owner(&state).parse().unwrap();
        let context = state
            .capture_network_operation_context(DesktopStateError::DmCall(
                DmCallErrorKind::StateChanged,
            ))
            .await
            .unwrap();
        let ended = DmCallRecord {
            owner,
            direction: DmCallDirection::Outgoing,
            end_reason: Some(DmCallEndReason::BlockedLocally),
            ..record(7, DmCallOutcome::Cancelled, 100)
        };
        let started = DmCallView {
            owner,
            call_id: ended.call_id,
            peer_account_id: ended.peer_account_id,
            video: false,
            direction: DmCallDirection::Outgoing,
            phase: DmCallPhase::Ringing,
            started_at_ms: ended.started_at_ms,
            connected_at_ms: None,
            peer_ringing: false,
        };
        let device = state.app.unlock_local_device_windows().unwrap();
        state
            .app
            .friend_private_decisions()
            .block(
                device.signing_device(),
                ended.peer_account_id,
                super::super::now_ms().unwrap(),
            )
            .unwrap();
        device.lock();
        let mut events = state.subscribe_dm_call_ended();
        let mut media = None;
        let operation = state.operations.write().await;
        let response = {
            // The production post-device-open path cannot publish its response yet.
            let mut pending = Box::pin(state.dm_call_complete_start(&mut media, started, context));
            assert!(
                std::future::poll_fn(|cx| Poll::Ready(pending.as_mut().poll(cx).is_pending()))
                    .await
            );
            state.dm_calls.log.append_current(&state.app, ended);
            let notice = events
                .try_recv()
                .expect("ended is delivered before the command response");
            assert_eq!(notice.reason, Some("blocked_locally"));
            assert!(
                state.app.dm_calls().current().is_none(),
                "completion observes idle rather than a current call"
            );
            drop(operation);
            let response = pending.await.unwrap();
            assert_eq!(response.initiation.owner, notice.owner);
            assert_eq!(response.initiation.call_id, notice.entry.call_id);
            response
        };
        let value = serde_json::to_value(response).unwrap();
        assert!(value["state"]["call"].is_null());
        assert_eq!(
            value["initiation"]["callId"],
            encode_id(started.call_id.as_bytes())
        );
        assert_eq!(
            value["initiation"]["owner"]["accountId"],
            encode_id(owner.account_id.as_bytes())
        );
        // Same identity after a lifetime change does not authorize an old receipt.
        state.begin_network_generation();
        state.begin_network_generation();
        assert!(matches!(
            state
                .dm_call_complete_start(&mut media, started, context)
                .await,
            Err(DesktopStateError::DmCall(DmCallErrorKind::StateChanged))
        ));
    }
}
