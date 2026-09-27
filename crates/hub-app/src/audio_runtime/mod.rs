//! Application admission for authenticated live-audio sessions and the
//! voice sessions that carry them, over DIRECT calls and Space voice links.

mod admission;
mod media_crypto;
pub use media_crypto::AudioMediaCipherError;
mod media_io;
mod responder;
mod space_link;
mod transport;
mod voice_activity;
mod voice_engine;
mod voice_session;

use admission::*;
pub use hub_audio::VoiceLinkId;
use media_crypto::*;
pub(crate) use media_io::LiveAudioMediaControls;
pub use media_io::{
    AudioCaptureFrame, AudioCaptureFrameError, AudioPlayoutFrame, LiveAudioMediaHandle,
    LiveAudioMediaIo, MediaQueuePush, VoiceReceiveTotals, live_audio_media_channel,
};
pub use responder::{
    HubLiveAudioResponder, IncomingAudioSession, IncomingAudioSessions, incoming_audio_responder,
};
pub(crate) use space_link::{SpaceLinkEnded, SpaceLinkSetup};
pub use transport::{
    LiveAudioSessionEnd, LiveAudioSessionReport, LiveAudioTransportError, run_live_audio_session,
};
pub use voice_engine::{MAX_VOICE_GATEWAY_LINKS, MAX_VOICE_PEER_LINKS, VoiceLinkKind};
pub(crate) use voice_session::VoiceDeviceClaims;
pub use voice_session::{VoiceSession, VoiceSessionLinks, VoiceSessionReport, start_voice_session};

use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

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
use hub_store::{AudioSessionRecord, AudioSessionRole};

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
    local_role: AudioSessionRole,
    accepted_record: AudioSessionRecord,
    local_device: Arc<DeviceKeyBundle>,
    peer_account_id: AccountId,
    peer_device: ActiveDeviceEntry,
}

pub struct HubAudioHandshakeAttempt {
    authority: HubAudioAuthority,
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
                authority: snapshot.authority(self.app.clone(), Arc::clone(&self.local_device)),
            },
        ))
    }

    async fn prove_responder(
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
        let current = load_snapshot(
            &self.app,
            self.local_account_id,
            self.accepted_record.session_id,
            self.local_role,
            now_ms,
            AdmissionPhase::Established,
        )
        .map_err(|error| match error {
            AdmissionError::Changed => AudioAuthorityError::Changed,
            AdmissionError::Unavailable => AudioAuthorityError::Unavailable,
            AdmissionError::RoomScopeUnsupported => AudioAuthorityError::RoomScopeUnsupported,
        })?;
        if current.record != self.accepted_record {
            return Err(AudioAuthorityError::Changed);
        }
        Ok(())
    }

    #[must_use]
    pub const fn record(&self) -> &AudioSessionRecord {
        &self.accepted_record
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
        AdmissionError::RoomScopeUnsupported => {
            AudioHandshakeError::Rejected("room-scoped audio is unsupported")
        }
    }
}

fn authority_handshake_error(error: AudioAuthorityError) -> AudioHandshakeError {
    match error {
        AudioAuthorityError::Changed => AudioHandshakeError::Rejected("audio authority changed"),
        AudioAuthorityError::Unavailable => {
            AudioHandshakeError::Rejected("audio authority unavailable")
        }
        AudioAuthorityError::RoomScopeUnsupported => {
            AudioHandshakeError::Rejected("room-scoped audio is unsupported")
        }
    }
}

fn unix_time_ms() -> Result<u64, AudioHandshakeError> {
    runtime_time_ms().map_err(|_| AudioHandshakeError::Clock)
}

fn runtime_time_ms() -> Result<u64, AudioRuntimeError> {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| AudioRuntimeError::ClockUnavailable)?
        .as_millis();
    u64::try_from(millis).map_err(|_| AudioRuntimeError::ClockUnavailable)
}

impl From<AdmissionError> for AudioRuntimeError {
    fn from(error: AdmissionError) -> Self {
        match error {
            AdmissionError::Changed => Self::SessionAuthorityChanged,
            AdmissionError::Unavailable => Self::AuthorityUnavailable,
            AdmissionError::RoomScopeUnsupported => Self::RoomScopeUnsupported,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum AudioAuthorityError {
    #[error("live-audio authority changed")]
    Changed,
    #[error("live-audio authority is unavailable")]
    Unavailable,
    #[error("room-scoped live audio is unsupported until scoped voice")]
    RoomScopeUnsupported,
}

#[derive(Debug, thiserror::Error)]
pub enum AudioRuntimeError {
    #[error("live-audio session authority changed")]
    SessionAuthorityChanged,
    #[error("live-audio authority is unavailable")]
    AuthorityUnavailable,
    #[error("room-scoped live audio is unsupported until scoped voice")]
    RoomScopeUnsupported,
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
