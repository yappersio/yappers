//! Application admission for authenticated live-audio sessions and the
//! voice sessions that carry them, over DIRECT calls and Space voice links.
//!
//! A DIRECT session is admitted against its durable accepted audio controls,
//! or -- a DM call ring (`ring_admission.rs`, `docs/design/dm-calls.md`) --
//! against the accepted contact before anyone answers. The responder tells
//! them apart by the store: a session id whose durable audio session record
//! was answered is the former, any other the latter. An offer nobody answered
//! admits no session, so it must not stand in the way of a ring either.

pub(crate) mod admission;
mod media_crypto;
pub use media_crypto::AudioMediaCipherError;
mod media_io;
mod media_settings;
mod responder;
mod ring_admission;
mod screen_share;
mod soundboard;
mod space_link;
mod transport;
mod voice_activity;
mod voice_engine;
mod voice_forwarding;
mod voice_session;

use admission::*;
pub use hub_audio::{
    MAX_GATE_SENSITIVITY, MAX_PEER_GAIN_PERCENT, MeterReading, PeerVolume, VoiceLinkId, VoiceTuning,
};
use media_crypto::*;
pub(crate) use media_io::LiveAudioMediaControls;
pub use media_io::{
    AudioCaptureFrame, AudioCaptureFrameError, AudioPlayoutFrame, LiveAudioMediaHandle,
    LiveAudioMediaIo, MediaQueuePush, MediaSpeaking, VoiceReceiveTotals, live_audio_media_channel,
};
pub use media_settings::VoiceMediaSettings;
pub use responder::{
    HubLiveAudioResponder, IncomingAudioSession, IncomingAudioSessions, incoming_audio_responder,
};
pub(crate) use ring_admission::{
    RingTargetsError, dm_call_current_authority, dm_call_ring_targets, prepare_ring,
};
#[cfg(feature = "swarm-hooks")]
pub use screen_share::remote_control_swarm_probe;
pub use screen_share::{
    CameraEncoding, ControlAvailability, ControlBlocked, ControlEnd, ControlPlatform,
    ControlStatus, Controls, DrawPoint, DrawStatus, Drawers, DrawnStroke, EncodedVideoFrame,
    EncoderTargets, IdleSource, InjectError, InjectEvent, InputInjector, LiveShare, LiveViewer,
    LockStopped, MonitorRect, PushOutcome, RelaySettings, RemoteControl, ScreenShareError,
    ScreenShareState, ScreenShareUseCases, ShareBestFor, ShareEnd, ShareFrameRate, ShareQuality,
    ShareResolution, ShareSession, ShareSettings, SharerEvent, SharerNotice, StreamAudioFrame,
    StreamInfo, StreamPeer, StreamSettings, StrokeInput, TrackKind, VideoDecoders, VideoSummary,
    ViewerEvent, ViewerFrame, ViewerNotice, WatchAsk, WatchEnd, WatchParent, WatchSession,
    WatchStatus, WatchTotals, WindowJudge, camera_encodings,
};
#[cfg(any(test, feature = "swarm-hooks"))]
pub use screen_share::{FakeIdle, FakeInjector, FakeWindows};
pub(crate) use screen_share::{ScreenShareRuntime, ShareScope, ShareScopeKey, VoiceLinkCarrier};
pub use soundboard::{
    DEFAULT_SOUND_IDS, PersonalClipOutcome, SoundboardCounters, SoundboardPlayError,
    SoundboardPlayed,
};
pub(crate) use soundboard::{
    PersonalClipWant, SoundboardAuthority, SoundboardClips, SoundboardSetup,
};
mod forward_control;
pub(crate) use forward_control::{
    ForwardAdmission, ForwardControlInbox, ForwardControlReceiver, ForwardReplyWriter,
    RECEIVER_REPORT_BURST, STREAM_CONTROL_BURST, forward_control_inbox,
};
pub(crate) use space_link::{ForwardInbound, SpaceLinkEnded, SpaceLinkSetup};
pub use transport::{
    LiveAudioSessionEnd, LiveAudioSessionReport, LiveAudioTransportError, run_live_audio_session,
};
pub(crate) use voice_engine::VoiceSpeaker;
pub use voice_engine::{MAX_VOICE_GATEWAY_LINKS, MAX_VOICE_PEER_LINKS, VoiceLinkKind};
pub(crate) use voice_forwarding::{
    CallMember,
    capacity::{
        ForwardingSettings, relayed_slots, reported_capacity, voice_reserve, voice_upload_bps,
    },
    election::{
        CallMode, ClaimStep, ForwarderElection, HomeCandidate, JoinVerdict, ModeTracker,
        home_order, join_verdict, over_the_cap,
    },
    plan::{Directed, ForwardEvent, ForwardingPlan, LinkRole, LocalSpeech},
};
pub(crate) use voice_session::VoiceDeviceClaims;
pub use voice_session::{VoiceSession, VoiceSessionLinks, VoiceSessionReport};
pub(crate) use voice_session::{spawn_voice_session, start_voice_session};

use std::sync::Arc;

use hub_core::{
    audio_session::{
        AudioSessionHello, AudioSessionProof, AudioSessionRole as HandshakeRole,
        AudioSessionTranscript,
    },
    ids::{AccountId, AudioSessionId},
    manifest::ActiveDeviceEntry,
    wire::{AudioAdmissionSecret, AudioSessionNonce},
};
use hub_crypto::{
    AudioSessionExporterSecret, DeviceKeyBundle, EntropySource, OsEntropy,
    create_audio_session_proof, verify_audio_session_proof,
};
use hub_net::{
    AuthenticatedTransportPeer, IrohEndpointAddr, endpoint_addr_from_id,
    live_audio::{
        AudioHandshakeAttempt, AudioHandshakeError, AudioSessionInitiatorAuth,
        AudioSessionResponderAuth, PreparedAudioResponder,
    },
};
use hub_store::{AudioSessionRecord, AudioSessionRole, AudioSessionState};

use crate::HubApp;

pub struct AudioSessionResponderAuthService {
    app: Arc<HubApp>,
    local_account_id: AccountId,
    local_device: Arc<DeviceKeyBundle>,
}

pub struct AudioSessionInitiatorAuthService {
    app: Arc<HubApp>,
    local_account_id: AccountId,
    local_device: Arc<DeviceKeyBundle>,
    session_id: AudioSessionId,
    transport_epoch: u32,
    admission_secret: AudioAdmissionSecret,
}

pub struct PreparedAudioSession {
    pub hello: AudioSessionHello,
    pub destination: IrohEndpointAddr,
    pub authorization: AudioSessionInitiatorAuthService,
}

#[derive(Clone)]
pub struct HubAudioAuthority {
    app: Arc<HubApp>,
    local_account_id: AccountId,
    local_device: Arc<DeviceKeyBundle>,
    peer_account_id: AccountId,
    peer_device: ActiveDeviceEntry,
    basis: AuthorityBasis,
}

/// What a DIRECT session's authority was admitted against, and is
/// rechecked against while it runs.
// Keep the admission basis Copy for by-value revalidation and const record access.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Copy)]
enum AuthorityBasis {
    /// The durable accepted audio controls of this record.
    Accepted {
        local_role: AudioSessionRole,
        record: AudioSessionRecord,
    },
    /// A DM call ring: the accepted contact and both devices' places in
    /// their accounts' current manifests.
    Ring,
}

pub struct HubAudioHandshakeAttempt {
    authority: HubAudioAuthority,
    replay_deadline_ms: u64,
}

impl AudioSessionResponderAuthService {
    #[must_use]
    pub fn new(
        app: Arc<HubApp>,
        local_account_id: AccountId,
        local_device: Arc<DeviceKeyBundle>,
    ) -> Self {
        Self {
            app,
            local_account_id,
            local_device,
        }
    }

    /// Whether `session_id` is a DM call ring: no durable audio session is
    /// recorded for it, or only an offer (see the module doc).
    fn is_ring(&self, session_id: AudioSessionId) -> Result<bool, AudioHandshakeError> {
        self.app
            .store()
            .audio_sessions()
            .get(self.local_account_id, session_id)
            .map(|record| record.is_none_or(|record| record.state == AudioSessionState::Offered))
            .map_err(|_| AudioHandshakeError::Rejected("audio authority unavailable"))
    }

    fn current_snapshot(
        &self,
        transcript: &AudioSessionTranscript,
    ) -> Result<AdmissionSnapshot, AudioHandshakeError> {
        let parameters = transcript.hello_transcript.initiator_hello.parameters;
        let snapshot = load_snapshot(
            &self.app,
            self.local_account_id,
            parameters.context.session_id,
            AudioSessionRole::Answerer,
            unix_time_ms()?,
            AdmissionPhase::Start,
        )
        .map_err(handshake_admission_error)?;
        require_local_device(&snapshot, &self.local_device)
            .map_err(|_| AudioHandshakeError::Rejected("local device authority changed"))?;
        require_current_transcript(&snapshot, transcript, parameters.transport_epoch)?;
        Ok(snapshot)
    }
}

impl AudioSessionInitiatorAuthService {
    fn current_snapshot(
        &self,
        transcript: &AudioSessionTranscript,
    ) -> Result<AdmissionSnapshot, AudioHandshakeError> {
        if transcript
            .hello_transcript
            .initiator_hello
            .parameters
            .context
            .session_id
            != self.session_id
        {
            return Err(AudioHandshakeError::Rejected("audio session changed"));
        }
        let snapshot = load_snapshot(
            &self.app,
            self.local_account_id,
            self.session_id,
            AudioSessionRole::Offerer,
            unix_time_ms()?,
            AdmissionPhase::Start,
        )
        .map_err(handshake_admission_error)?;
        require_local_device(&snapshot, &self.local_device)
            .map_err(|_| AudioHandshakeError::Rejected("local device authority changed"))?;
        require_current_transcript(&snapshot, transcript, self.transport_epoch)?;
        Ok(snapshot)
    }
}

pub fn prepare_audio_session(
    app: Arc<HubApp>,
    local_account_id: AccountId,
    local_device: Arc<DeviceKeyBundle>,
    session_id: AudioSessionId,
) -> Result<PreparedAudioSession, AudioRuntimeError> {
    let now_ms = runtime_time_ms()?;
    let snapshot = load_snapshot(
        &app,
        local_account_id,
        session_id,
        AudioSessionRole::Offerer,
        now_ms,
        AdmissionPhase::Start,
    )?;
    require_local_device(&snapshot, &local_device)?;
    let admission_secret = recover_admission_secret(&app, &snapshot, &local_device, now_ms)?;
    let transport_epoch = fresh_transport_epoch(&mut OsEntropy)?;
    let hello = expected_hello(
        &snapshot,
        HandshakeRole::INITIATOR,
        fresh_nonce(&mut OsEntropy)?,
        transport_epoch,
    );
    let destination = endpoint_addr_from_id(snapshot.answerer_entry.iroh_endpoint_id)?;
    Ok(PreparedAudioSession {
        hello,
        destination,
        authorization: AudioSessionInitiatorAuthService {
            app,
            local_account_id,
            local_device,
            session_id,
            transport_epoch,
            admission_secret,
        },
    })
}

impl AudioSessionResponderAuth for AudioSessionResponderAuthService {
    type Authorization = HubAudioAuthority;
    type Attempt = HubAudioHandshakeAttempt;

    async fn prepare_responder(
        &self,
        peer: AuthenticatedTransportPeer,
        initiator: &AudioSessionHello,
    ) -> Result<PreparedAudioResponder<Self::Attempt>, AudioHandshakeError> {
        if self.is_ring(initiator.parameters.context.session_id)? {
            let (responder, attempt) = ring_admission::ring_responder(
                Arc::clone(&self.app),
                self.app.dm_calls().network_endpoint(),
                self.local_account_id,
                Arc::clone(&self.local_device),
                peer,
                initiator,
            )
            .await?;
            return Ok(PreparedAudioResponder::new(responder, attempt));
        }
        let snapshot = load_snapshot(
            &self.app,
            self.local_account_id,
            initiator.parameters.context.session_id,
            AudioSessionRole::Answerer,
            unix_time_ms()?,
            AdmissionPhase::Start,
        )
        .map_err(handshake_admission_error)?;
        require_local_device(&snapshot, &self.local_device)
            .map_err(|_| AudioHandshakeError::Rejected("local device authority changed"))?;
        require_exact_hello(
            &snapshot,
            initiator,
            HandshakeRole::INITIATOR,
            initiator.parameters.transport_epoch,
        )?;
        if peer.endpoint_id() != snapshot.offerer_entry.iroh_endpoint_id {
            return Err(AudioHandshakeError::EndpointOrRoleMismatch);
        }
        let responder = expected_hello(
            &snapshot,
            HandshakeRole::RESPONDER,
            fresh_nonce(&mut OsEntropy)
                .map_err(|_| AudioHandshakeError::Rejected("entropy unavailable"))?,
            initiator.parameters.transport_epoch,
        );
        Ok(PreparedAudioResponder::new(
            responder,
            HubAudioHandshakeAttempt {
                replay_deadline_ms: initiator.parameters.absolute_deadline_ms,
                authority: snapshot.authority(self.app.clone(), Arc::clone(&self.local_device)),
            },
        ))
    }

    async fn prove_responder(
        &self,
        transcript: &AudioSessionTranscript,
        exporter: &AudioSessionExporterSecret,
    ) -> Result<AudioSessionProof, AudioHandshakeError> {
        let parameters = transcript.hello_transcript.initiator_hello.parameters;
        if self.is_ring(parameters.context.session_id)? {
            return ring_admission::prove_ring_responder(
                &self.app,
                self.local_account_id,
                &self.local_device,
                transcript,
                exporter,
            );
        }
        let snapshot = self.current_snapshot(transcript)?;
        create_audio_session_proof(
            &self.local_device,
            &snapshot.local_manifest,
            parameters,
            transcript,
            HandshakeRole::RESPONDER,
            exporter,
            None,
        )
        .map_err(|_| AudioHandshakeError::InvalidProof)
    }

    async fn authorize_initiator(
        &self,
        peer: AuthenticatedTransportPeer,
        transcript: &AudioSessionTranscript,
        exporter: &AudioSessionExporterSecret,
        proof: &AudioSessionProof,
    ) -> Result<Self::Authorization, AudioHandshakeError> {
        let session_id = transcript
            .hello_transcript
            .initiator_hello
            .parameters
            .context
            .session_id;
        if self.is_ring(session_id)? {
            return ring_admission::authorize_ring_initiator(
                Arc::clone(&self.app),
                self.local_account_id,
                Arc::clone(&self.local_device),
                peer,
                transcript,
                exporter,
                proof,
            );
        }
        let snapshot = self.current_snapshot(transcript)?;
        if peer.endpoint_id() != snapshot.offerer_entry.iroh_endpoint_id {
            return Err(AudioHandshakeError::EndpointOrRoleMismatch);
        }
        let secret = proof
            .unsigned
            .admission_secret
            .as_ref()
            .ok_or(AudioHandshakeError::InvalidProof)?;
        let parameters = transcript.hello_transcript.initiator_hello.parameters;
        verify_audio_session_proof(
            parameters,
            transcript,
            HandshakeRole::INITIATOR,
            exporter,
            &snapshot.peer_manifest,
            proof,
        )
        .map_err(|_| AudioHandshakeError::InvalidProof)?;
        if hub_core::wire::derive_audio_admission_capability_id(secret)
            != parameters.admission_capability_id
        {
            return Err(AudioHandshakeError::InvalidProof);
        }
        Ok(snapshot.authority(self.app.clone(), Arc::clone(&self.local_device)))
    }
}

impl AudioSessionInitiatorAuth for AudioSessionInitiatorAuthService {
    type Authorization = HubAudioAuthority;
    type Attempt = HubAudioHandshakeAttempt;

    async fn begin_initiator(
        &self,
        initiator: &AudioSessionHello,
    ) -> Result<Self::Attempt, AudioHandshakeError> {
        let snapshot = load_snapshot(
            &self.app,
            self.local_account_id,
            self.session_id,
            AudioSessionRole::Offerer,
            unix_time_ms()?,
            AdmissionPhase::Start,
        )
        .map_err(handshake_admission_error)?;
        require_local_device(&snapshot, &self.local_device)
            .map_err(|_| AudioHandshakeError::Rejected("local device authority changed"))?;
        require_exact_hello(
            &snapshot,
            initiator,
            HandshakeRole::INITIATOR,
            self.transport_epoch,
        )?;
        Ok(HubAudioHandshakeAttempt {
            replay_deadline_ms: initiator.parameters.absolute_deadline_ms,
            authority: snapshot.authority(self.app.clone(), Arc::clone(&self.local_device)),
        })
    }

    async fn authorize_responder(
        &self,
        peer: AuthenticatedTransportPeer,
        transcript: &AudioSessionTranscript,
        exporter: &AudioSessionExporterSecret,
        proof: &AudioSessionProof,
    ) -> Result<Self::Authorization, AudioHandshakeError> {
        let snapshot = self.current_snapshot(transcript)?;
        if peer.endpoint_id() != snapshot.answerer_entry.iroh_endpoint_id {
            return Err(AudioHandshakeError::EndpointOrRoleMismatch);
        }
        verify_audio_session_proof(
            transcript.hello_transcript.initiator_hello.parameters,
            transcript,
            HandshakeRole::RESPONDER,
            exporter,
            &snapshot.peer_manifest,
            proof,
        )
        .map_err(|_| AudioHandshakeError::InvalidProof)?;
        Ok(snapshot.authority(self.app.clone(), Arc::clone(&self.local_device)))
    }

    async fn prove_initiator(
        &self,
        transcript: &AudioSessionTranscript,
        exporter: &AudioSessionExporterSecret,
    ) -> Result<AudioSessionProof, AudioHandshakeError> {
        let snapshot = self.current_snapshot(transcript)?;
        create_audio_session_proof(
            &self.local_device,
            &snapshot.local_manifest,
            transcript.hello_transcript.initiator_hello.parameters,
            transcript,
            HandshakeRole::INITIATOR,
            exporter,
            Some(&self.admission_secret),
        )
        .map_err(|_| AudioHandshakeError::InvalidProof)
    }
}

impl AudioHandshakeAttempt for HubAudioHandshakeAttempt {
    fn replay_deadline_ms(&self) -> u64 {
        self.replay_deadline_ms
    }

    fn commit(&mut self, now_ms: u64) -> Result<(), AudioHandshakeError> {
        self.authority
            .revalidate_at(now_ms)
            .map_err(authority_handshake_error)
    }
}

impl HubAudioAuthority {
    pub fn revalidate(&self) -> Result<(), AudioAuthorityError> {
        self.revalidate_at(runtime_time_ms().map_err(|_| AudioAuthorityError::Unavailable)?)
    }

    fn revalidate_at(&self, now_ms: u64) -> Result<(), AudioAuthorityError> {
        let authority_error = |error| match error {
            AdmissionError::Changed => AudioAuthorityError::Changed,
            AdmissionError::Unavailable => AudioAuthorityError::Unavailable,
        };
        match self.basis {
            AuthorityBasis::Accepted { local_role, record } => {
                let current = load_snapshot(
                    &self.app,
                    self.local_account_id,
                    record.session_id,
                    local_role,
                    now_ms,
                    AdmissionPhase::Established,
                )
                .map_err(authority_error)?;
                if current.record != record {
                    return Err(AudioAuthorityError::Changed);
                }
            }
            AuthorityBasis::Ring => {
                let current = ring_admission::load_ring_snapshot(
                    &self.app,
                    self.local_account_id,
                    &self.local_device,
                    self.peer_account_id,
                    (
                        self.peer_device.device_id,
                        self.peer_device.device_generation,
                    ),
                )
                .map_err(|failed| authority_error(failed.error))?;
                if !current.keeps_peer_device(&self.peer_device) {
                    return Err(AudioAuthorityError::Changed);
                }
            }
        }
        Ok(())
    }

    /// The durable accepted record this session was admitted against;
    /// `None` for a DM call ring.
    #[must_use]
    pub const fn record(&self) -> Option<&AudioSessionRecord> {
        match &self.basis {
            AuthorityBasis::Accepted { record, .. } => Some(record),
            AuthorityBasis::Ring => None,
        }
    }

    /// Whether this session is a DM call ring (see the module doc).
    #[must_use]
    pub const fn is_ring(&self) -> bool {
        matches!(self.basis, AuthorityBasis::Ring)
    }

    #[must_use]
    pub const fn local_account_id(&self) -> AccountId {
        self.local_account_id
    }

    #[must_use]
    pub fn local_device(&self) -> Arc<DeviceKeyBundle> {
        Arc::clone(&self.local_device)
    }

    #[must_use]
    pub const fn peer_account_id(&self) -> AccountId {
        self.peer_account_id
    }

    #[must_use]
    pub const fn peer_device(&self) -> &ActiveDeviceEntry {
        &self.peer_device
    }
}

fn fresh_nonce(entropy: &mut impl EntropySource) -> Result<AudioSessionNonce, AudioRuntimeError> {
    let mut bytes = [0_u8; 32];
    entropy.fill(&mut bytes)?;
    if bytes.iter().all(|byte| *byte == 0) {
        return Err(AudioRuntimeError::InvalidEntropy);
    }
    Ok(AudioSessionNonce::from_bytes(bytes))
}

fn fresh_transport_epoch(entropy: &mut impl EntropySource) -> Result<u32, AudioRuntimeError> {
    let mut bytes = [0_u8; 4];
    entropy.fill(&mut bytes)?;
    let epoch = u32::from_le_bytes(bytes);
    if epoch == 0 {
        return Err(AudioRuntimeError::InvalidEntropy);
    }
    Ok(epoch)
}

fn handshake_admission_error(error: AdmissionError) -> AudioHandshakeError {
    match error {
        AdmissionError::Changed => AudioHandshakeError::Rejected("audio authority changed"),
        AdmissionError::Unavailable => AudioHandshakeError::Rejected("audio authority unavailable"),
    }
}

fn authority_handshake_error(error: AudioAuthorityError) -> AudioHandshakeError {
    match error {
        AudioAuthorityError::Changed => AudioHandshakeError::Rejected("audio authority changed"),
        AudioAuthorityError::Unavailable => {
            AudioHandshakeError::Rejected("audio authority unavailable")
        }
    }
}

fn unix_time_ms() -> Result<u64, AudioHandshakeError> {
    runtime_time_ms().map_err(|_| AudioHandshakeError::Clock)
}

fn runtime_time_ms() -> Result<u64, AudioRuntimeError> {
    hub_core::time::unix_now_ms().map_err(|_| AudioRuntimeError::ClockUnavailable)
}

impl From<AdmissionError> for AudioRuntimeError {
    fn from(error: AdmissionError) -> Self {
        match error {
            AdmissionError::Changed => Self::SessionAuthorityChanged,
            AdmissionError::Unavailable => Self::AuthorityUnavailable,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum AudioAuthorityError {
    #[error("live-audio authority changed")]
    Changed,
    #[error("live-audio authority is unavailable")]
    Unavailable,
}

#[derive(Debug, thiserror::Error)]
pub enum AudioRuntimeError {
    #[error("live-audio session authority changed")]
    SessionAuthorityChanged,
    #[error("live-audio authority is unavailable")]
    AuthorityUnavailable,
    #[error("local device is no longer authorized for the audio session")]
    LocalDeviceAuthorityChanged,
    #[error("accepted audio control packet is unavailable")]
    AcceptedPacketUnavailable,
    #[error("accepted audio control packet differs from durable state")]
    AcceptedPacketMismatch,
    #[error("system clock is unavailable")]
    ClockUnavailable,
    #[error("entropy produced an invalid live-audio identifier")]
    InvalidEntropy,
    #[error(transparent)]
    Endpoint(#[from] hub_net::EndpointHintError),
    #[error(transparent)]
    Inbox(#[from] hub_store::InboxStoreError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
    #[error(transparent)]
    Entropy(#[from] hub_crypto::EntropyError),
}
