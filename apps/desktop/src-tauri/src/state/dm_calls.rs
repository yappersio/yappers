//! DM voice calls' state (`docs/design/dm-calls.md`): starting, accepting,
//! declining and hanging up a call through hub-app's DM calls, the call's
//! media on this machine's devices, its mute and deafen, and this device's
//! call log.
//!
//! ## Media
//!
//! Starting or accepting a call opens the devices the voice settings select
//! (`scoped_voice.rs`) on a fresh media handle, whose other end the call
//! carries once it connects. Devices that do not open leave the call without
//! audio, the reason in the state's `mediaError`; selecting devices again
//! reopens them on the same media. When the call ends, hub-app stops its
//! media and the devices shut down. Push-to-talk is the voice channels' own
//! gate, so it works in a call the same way.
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
//! [`DesktopState::subscribe_dm_call_media`]; every log entry goes out on
//! [`DesktopState::subscribe_dm_call_ended`]. `dm_call_commands.rs` turns
//! them into the desktop's DM call events.

use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
};

use hub_app::{
    DmCallDirection, DmCallError, DmCallId, DmCallOutcome, DmCallPhase, DmCallRecord, DmCallView,
    HubApp, LiveAudioMediaHandle, live_audio_media_channel,
};
use hub_core::ids::AudioSessionId;
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex as AsyncMutex, broadcast, watch};

use crate::voice_audio::{VoiceAudioError, VoiceAudioStreams, VoiceDeviceSelection};

use super::scoped_voice::shutdown_streams;
use super::settings_file::{read_settings_file, write_settings_file};
use super::{DesktopState, DesktopStateError, encode_id, parse_account_id};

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
    /// No call has media to mute or deafen.
    NotInCall,
    InvalidCallId,
    Unavailable,
}

impl DmCallErrorKind {
    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::AlreadyInCall => "already_in_call",
            Self::NotAContact => "dm_call_not_a_contact",
            Self::NetworkUnavailable => "dm_call_network_unavailable",
            Self::UnknownCall => "dm_call_unknown",
            Self::NotInCall => "dm_call_not_in_call",
            Self::InvalidCallId => "dm_call_invalid_id",
            Self::Unavailable => "dm_call_unavailable",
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
    })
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
}

/// A call's media and the devices open on it.
struct CallMedia {
    id: u64,
    call_id: DmCallId,
    handle: Arc<LiveAudioMediaHandle>,
    /// `None` while the devices did not open, or reopen.
    streams: Option<Box<dyn VoiceAudioStreams>>,
    error: Option<VoiceAudioError>,
}

impl DesktopDmCalls {
    /// This desktop's DM calls over `app`, the call log read back from the
    /// data directory; every call that ends from now on is logged.
    pub(super) fn open(app: &Arc<HubApp>) -> Arc<Self> {
        let log = Arc::new(CallLog::open(app.store().data_dir().join(CALL_LOG_FILE)));
        let sink = Arc::clone(&log);
        app.dm_calls()
            .set_record_sink(move |record| sink.append(log_entry(record)));
        Arc::new(Self {
            log,
            media: AsyncMutex::new(None),
            attachments: AtomicU64::new(0),
            changes: watch::Sender::new(0),
        })
    }

    fn changed(&self) {
        self.changes
            .send_modify(|changes| *changes = changes.wrapping_add(1));
    }

    /// The media attached as `id` stopped -- its call ended, or a device
    /// fault stopped it: its devices shut down. Nothing when it was replaced
    /// first.
    async fn media_stopped(&self, id: u64) {
        let mut media = self.media.lock().await;
        let Some(stopped) = media.take_if(|media| media.id == id) else {
            return;
        };
        if let Some(streams) = stopped.streams {
            let _ = shutdown_streams(streams).await;
        }
        drop(media);
        self.changed();
    }
}

/// This device's call log (see the module doc's "Call log").
struct CallLog {
    path: PathBuf,
    entries: Mutex<Vec<DmCallLogEntry>>,
    ended: broadcast::Sender<DmCallLogEntry>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct CallLogFile {
    entries: Vec<DmCallLogEntry>,
}

impl CallLog {
    fn open(path: PathBuf) -> Self {
        let entries = match read_settings_file::<CallLogFile>(&path) {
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

    /// Logs one ended call and announces it.
    fn append(&self, entry: DmCallLogEntry) {
        {
            let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
            entries.push(entry.clone());
            let excess = entries.len().saturating_sub(MAX_CALL_LOG_ENTRIES);
            entries.drain(..excess);
            let file = CallLogFile {
                entries: entries.clone(),
            };
            if let Err(error) = write_settings_file(&self.path, &file) {
                eprintln!("Hub desktop call log was not saved: {error}");
            }
        }
        let _ = self.ended.send(entry);
    }

    /// The calls with `peer_account_id`, oldest first.
    fn with_peer(&self, peer_account_id: &str) -> Vec<DmCallLogEntry> {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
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
/// `mediaActive` is whether the devices are open on the call's media, and
/// `mediaError` why they are not.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DmCallStateResponse {
    call: Option<DmCallDto>,
    media_active: bool,
    media_error: Option<&'static str>,
    muted: bool,
    deafened: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DmCallDto {
    call_id: String,
    peer_account_id: String,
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
    Busy,
    Unavailable,
    Cancelled,
    AnsweredElsewhere,
    Failed,
}

/// One call of the call log, as it persists, as `dm_call_log` lists it and
/// as the `dm-call-ended` event carries it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DmCallLogEntry {
    call_id: String,
    peer_account_id: String,
    direction: DmCallDirectionDto,
    outcome: DmCallOutcomeDto,
    started_at_ms: u64,
    connected_at_ms: Option<u64>,
    ended_at_ms: u64,
    /// How long the call's media ran; 0 for a call that never connected.
    duration_ms: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DmCallLogResponse {
    entries: Vec<DmCallLogEntry>,
}

/// The `dm-call-incoming` event's payload: a ring started here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DmCallIncomingDto {
    call_id: String,
    peer_account_id: String,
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
        call_id: encode_id(view.call_id.as_bytes()),
        peer_account_id: encode_id(view.peer_account_id.as_bytes()),
        ringing_since_ms: view.started_at_ms,
    })
}

fn log_entry(record: DmCallRecord) -> DmCallLogEntry {
    DmCallLogEntry {
        call_id: encode_id(record.call_id.as_bytes()),
        peer_account_id: encode_id(record.peer_account_id.as_bytes()),
        direction: direction_dto(record.direction),
        outcome: match record.outcome {
            DmCallOutcome::Completed => DmCallOutcomeDto::Completed,
            DmCallOutcome::Missed => DmCallOutcomeDto::Missed,
            DmCallOutcome::NoAnswer => DmCallOutcomeDto::NoAnswer,
            DmCallOutcome::Declined => DmCallOutcomeDto::Declined,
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
    /// Calls `peer_account_id`, ringing every device of it (see
    /// `dm_calls.rs`'s module doc), and opens the selected devices for the
    /// call. Refused `already_in_call` in a voice channel or another call.
    pub async fn dm_call_start(
        &self,
        peer_account_id: String,
    ) -> Result<DmCallStateResponse, DesktopStateError> {
        let peer_account_id = parse_account_id(&peer_account_id)?;
        self.dm_call_account().await?;
        let devices = self.voice.selected_devices().await;
        let mut media = self.dm_calls.media.lock().await;
        let (handle, io) = live_audio_media_channel();
        let view = self
            .app
            .dm_calls()
            .start(peer_account_id, io)
            .map_err(map_dm_call_error)?;
        self.dm_call_open_media(&mut media, view.call_id, Arc::new(handle), &devices)
            .await;
        Ok(self.dm_call_state_response(media.as_ref()))
    }

    /// Accepts call `call_id`, which rings here, and opens the selected
    /// devices for it. Refused `already_in_call` in a voice channel.
    pub async fn dm_call_accept(
        &self,
        call_id: String,
    ) -> Result<DmCallStateResponse, DesktopStateError> {
        let call_id = parse_call_id(&call_id)?;
        self.dm_call_account().await?;
        let devices = self.voice.selected_devices().await;
        let mut media = self.dm_calls.media.lock().await;
        let (handle, io) = live_audio_media_channel();
        self.app
            .dm_calls()
            .accept(call_id, io)
            .map_err(map_dm_call_error)?;
        self.dm_call_open_media(&mut media, call_id, Arc::new(handle), &devices)
            .await;
        Ok(self.dm_call_state_response(media.as_ref()))
    }

    /// Declines call `call_id`, which rings here.
    pub async fn dm_call_decline(
        &self,
        call_id: String,
    ) -> Result<DmCallStateResponse, DesktopStateError> {
        let call_id = parse_call_id(&call_id)?;
        self.app
            .dm_calls()
            .decline(call_id)
            .map_err(map_dm_call_error)?;
        self.dm_call_state().await
    }

    /// Hangs up the current call, whatever its phase; nothing without one.
    pub async fn dm_call_hang_up(&self) -> Result<DmCallStateResponse, DesktopStateError> {
        self.app.dm_calls().hang_up();
        self.dm_call_state().await
    }

    /// Mutes and deafens the current call's media. Refused `dm_call_not_in_call`
    /// without a call that has media.
    pub async fn dm_call_set_flags(
        &self,
        muted: bool,
        deafened: bool,
    ) -> Result<DmCallStateResponse, DesktopStateError> {
        let media = self.dm_calls.media.lock().await;
        let current = self.app.dm_calls().current();
        let call_media = media
            .as_ref()
            .filter(|media| current.is_some_and(|view| view.call_id == media.call_id))
            .ok_or(DesktopStateError::DmCall(DmCallErrorKind::NotInCall))?;
        call_media.handle.set_muted(muted);
        call_media.handle.set_deafened(deafened);
        self.dm_calls.changed();
        Ok(self.dm_call_state_response(media.as_ref()))
    }

    /// The current call and its media.
    pub async fn dm_call_state(&self) -> Result<DmCallStateResponse, DesktopStateError> {
        let media = self.dm_calls.media.lock().await;
        Ok(self.dm_call_state_response(media.as_ref()))
    }

    /// This device's calls with `peer_account_id`, oldest first.
    pub fn dm_call_log(
        &self,
        peer_account_id: String,
    ) -> Result<DmCallLogResponse, DesktopStateError> {
        let peer_account_id = parse_account_id(&peer_account_id)?;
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

    /// Every call's log entry as it ends.
    #[must_use]
    pub(crate) fn subscribe_dm_call_ended(&self) -> broadcast::Receiver<DmCallLogEntry> {
        self.dm_calls.log.ended.subscribe()
    }

    /// Opens `devices` anew on the current call's media, after the voice
    /// settings selected them (`scoped_voice_select_devices`).
    pub(super) async fn dm_call_reopen_devices(&self, devices: &VoiceDeviceSelection) {
        let mut media = self.dm_calls.media.lock().await;
        let Some(call_media) = media.as_mut() else {
            return;
        };
        if let Some(streams) = call_media.streams.take() {
            let _ = shutdown_streams(streams).await;
        }
        if call_media.handle.is_stopped() {
            return;
        }
        match self.voice.open_streams(devices, &call_media.handle).await {
            Ok(streams) => {
                call_media.streams = Some(streams);
                call_media.error = None;
            }
            Err(error) => call_media.error = Some(error),
        }
        drop(media);
        self.dm_calls.changed();
    }

    /// The ready account, checked under `self.operations`.
    async fn dm_call_account(&self) -> Result<(), DesktopStateError> {
        let _operation = self.operations.lock().await;
        self.ready_account().map(|_| ())
    }

    /// Opens `devices` on `handle`, call `call_id`'s media, replacing any
    /// earlier call's media still here, and shuts them down once the media
    /// stops.
    async fn dm_call_open_media(
        &self,
        media: &mut Option<CallMedia>,
        call_id: DmCallId,
        handle: Arc<LiveAudioMediaHandle>,
        devices: &VoiceDeviceSelection,
    ) {
        if let Some(previous) = media.take() {
            previous.handle.stop();
            if let Some(streams) = previous.streams {
                let _ = shutdown_streams(streams).await;
            }
        }
        let (streams, error) = match self.voice.open_streams(devices, &handle).await {
            Ok(streams) => (Some(streams), None),
            Err(error) => (None, Some(error)),
        };
        let id = self.dm_calls.attachments.fetch_add(1, Ordering::AcqRel) + 1;
        *media = Some(CallMedia {
            id,
            call_id,
            handle: Arc::clone(&handle),
            streams,
            error,
        });
        let calls = Arc::clone(&self.dm_calls);
        tokio::spawn(async move {
            handle.stopped().await;
            calls.media_stopped(id).await;
        });
        self.dm_calls.changed();
    }

    fn dm_call_state_response(&self, media: Option<&CallMedia>) -> DmCallStateResponse {
        let view = self.app.dm_calls().current();
        let media = media.filter(|media| view.is_some_and(|view| view.call_id == media.call_id));
        DmCallStateResponse {
            call: view.map(dm_call_dto),
            media_active: media.is_some_and(|media| media.streams.is_some()),
            media_error: media
                .and_then(|media| media.error)
                .map(VoiceAudioError::code),
            muted: media.is_some_and(|media| media.handle.is_muted()),
            deafened: media.is_some_and(|media| media.handle.is_deafened()),
        }
    }
}

#[cfg(test)]
mod tests {
    use hub_core::ids::AccountId;

    use super::*;

    fn record(peer: u8, outcome: DmCallOutcome, ended_at_ms: u64) -> DmCallRecord {
        DmCallRecord {
            call_id: AudioSessionId::from_bytes([ended_at_ms as u8; 16]),
            peer_account_id: AccountId::from_bytes([peer; 32]),
            direction: DmCallDirection::Incoming,
            outcome,
            started_at_ms: ended_at_ms - 10,
            connected_at_ms: None,
            ended_at_ms,
            duration_ms: 0,
        }
    }

    #[test]
    fn a_log_entry_crosses_the_bridge_with_exactly_its_keys() {
        let entry = serde_json::to_value(log_entry(DmCallRecord {
            direction: DmCallDirection::Outgoing,
            connected_at_ms: Some(1_500),
            duration_ms: 61_000,
            ..record(7, DmCallOutcome::Completed, 70)
        }))
        .unwrap();
        assert_eq!(entry["callId"], "46".repeat(16));
        assert_eq!(entry["peerAccountId"], "07".repeat(32));
        assert_eq!(entry["direction"], "outgoing");
        assert_eq!(entry["outcome"], "completed");
        assert_eq!(entry["connectedAtMs"], 1_500);
        assert_eq!(entry["durationMs"], 61_000);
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
            ]
        );
        for (outcome, code) in [
            (DmCallOutcome::Missed, "missed"),
            (DmCallOutcome::NoAnswer, "no_answer"),
            (DmCallOutcome::Declined, "declined"),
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
        log.append(log_entry(record(1, DmCallOutcome::Missed, 100)));
        log.append(log_entry(record(2, DmCallOutcome::Declined, 200)));
        log.append(log_entry(record(1, DmCallOutcome::Completed, 300)));
        assert_eq!(
            ended.try_recv().unwrap(),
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
        write_settings_file(reopened.path(), &full).unwrap();
        let newest = log_entry(record(5, DmCallOutcome::Completed, 9_000));
        CallLog::open(reopened.path().to_path_buf()).append(newest);
        let kept = CallLog::open(reopened.path().to_path_buf());
        let busy = kept.with_peer(&"04".repeat(32));
        assert_eq!(busy.len(), MAX_CALL_LOG_ENTRIES - 1);
        assert_eq!(busy[0].ended_at_ms, 1_001, "the oldest went");
        assert_eq!(kept.with_peer(&"05".repeat(32)).len(), 1);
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
            call_id: AudioSessionId::from_bytes([10; 16]),
            peer_account_id: AccountId::from_bytes([11; 32]),
            direction: DmCallDirection::Incoming,
            phase: DmCallPhase::Ringing,
            started_at_ms: 1_234,
            connected_at_ms: None,
            peer_ringing: false,
        };
        assert_eq!(
            serde_json::to_value(incoming_ring(Some(view))).unwrap(),
            serde_json::json!({
                "callId": "0a".repeat(16),
                "peerAccountId": "0b".repeat(32),
                "ringingSinceMs": 1_234,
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
            call_id: AudioSessionId::from_bytes([10; 16]),
            peer_account_id: AccountId::from_bytes([11; 32]),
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
            })
        );
    }

    #[tokio::test]
    async fn dm_call_commands_refuse_bad_input_and_a_call_without_the_network() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();

        assert!(matches!(
            state.dm_call_start("short".to_owned()).await,
            Err(DesktopStateError::InvalidAccountId)
        ));
        assert!(matches!(
            state.dm_call_accept("0".repeat(31)).await,
            Err(DesktopStateError::DmCall(DmCallErrorKind::InvalidCallId))
        ));
        assert!(matches!(
            state.dm_call_decline("G".repeat(32)).await,
            Err(DesktopStateError::DmCall(DmCallErrorKind::InvalidCallId))
        ));
        assert!(matches!(
            state.dm_call_accept("0a".repeat(16)).await,
            Err(DesktopStateError::DmCall(DmCallErrorKind::UnknownCall))
        ));
        assert!(matches!(
            state.dm_call_set_flags(true, false).await,
            Err(DesktopStateError::DmCall(DmCallErrorKind::NotInCall))
        ));
        assert!(matches!(
            state.dm_call_start("0b".repeat(32)).await,
            Err(DesktopStateError::DmCall(
                DmCallErrorKind::NetworkUnavailable
            ))
        ));
        let idle = serde_json::to_value(state.dm_call_hang_up().await.unwrap()).unwrap();
        assert_eq!(
            idle,
            serde_json::json!({
                "call": null,
                "mediaActive": false,
                "mediaError": null,
                "muted": false,
                "deafened": false,
            })
        );
        assert!(
            state
                .dm_call_log("0b".repeat(32))
                .map(|log| log.entries.is_empty())
                .unwrap()
        );
        assert_eq!(DmCallErrorKind::AlreadyInCall.code(), "already_in_call");
    }
}
