//! Canonical authenticated live-audio session handshake bodies.

use crate::codec::{CanonicalShapeError, canonical_body, extensions};
use crate::wire::{closed_u16_registry, open_u16_registry};
use serde::{Deserialize, Serialize};

use crate::{
    audio::{AudioControlShapeError, AudioParticipant, AudioSessionContext},
    codec::{CanonicalWireError, WireBody, encode_canonical_body},
    domains::IdentifierDomain,
    ids::{CapabilityId, IrohEndpointId, PacketId},
    limits::{
        AUDIO_JITTER_BUFFER_FRAMES, AUDIO_MAX_DURATION_MS, AUDIO_RECEIVER_REPORT_FRAMES,
        AUDIO_RECEIVER_REPORT_INTERVAL_MAX_MS, AUDIO_RECEIVER_REPORT_INTERVAL_MIN_MS,
        AUDIO_RECEIVER_REPORT_JITTER_US, AUDIO_SESSION_BODY_BYTES,
    },
    message::MessageType,
    wire::{
        AudioAdmissionSecret, AudioSessionExporterDigest, AudioSessionNonce,
        AudioSessionTranscriptId, Ed25519PublicKey, Ed25519Signature, WireVersion,
        derive_audio_admission_capability_id,
    },
};

pub const AUDIO_SESSION_EXPORTER_LABEL: &[u8] = b"EXPORTER-hub-live-audio-v1";

closed_u16_registry!(
    AudioSessionRole {
        INITIATOR = 1,
        RESPONDER = 2,
    }
    error: AudioSessionShapeError = |_| AudioSessionShapeError::UnknownRole
);

open_u16_registry!(
    /// Why a live-audio session offer was denied. Open: a code this build
    /// does not know is read as `PROTOCOL`.
    AudioSessionDenyReason {
        UNAUTHORIZED = 1,
        EXPIRED = 2,
        BUSY = 3,
        RESOURCE_LIMIT = 4,
        PROTOCOL = 5,
    }
);

impl AudioSessionDenyReason {
    /// This reason, or `PROTOCOL` for a code a later build named.
    #[must_use]
    pub const fn effective(self) -> Self {
        if self.is_known() {
            self
        } else {
            Self::PROTOCOL
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioSessionParticipantBinding {
    pub participant: AudioParticipant,
    pub endpoint_id: IrohEndpointId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioSessionParameters {
    pub context: AudioSessionContext,
    pub offer_packet_id: PacketId,
    pub admission_capability_id: CapabilityId,
    pub offerer: AudioSessionParticipantBinding,
    pub answerer: AudioSessionParticipantBinding,
    pub selected_bitrate_bps: u32,
    pub transport_epoch: u32,
    pub accepted_at_ms: u64,
    pub absolute_deadline_ms: u64,
}

extensions! {
    /// Optional call hints. Even fields are ignored by older callers (P-FORWARD-COMPAT).
    pub struct AudioSessionHelloExtensions {
        /// The caller asks for a video call; a presence flag, as voice presence carries it.
        2 => video: (),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioSessionHello {
    pub version: WireVersion,
    pub role: AudioSessionRole,
    pub parameters: AudioSessionParameters,
    pub connection_nonce: AudioSessionNonce,
    pub ext: AudioSessionHelloExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioSessionHelloTranscript {
    pub version: WireVersion,
    pub initiator_hello: AudioSessionHello,
    pub responder_hello: AudioSessionHello,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioSessionTranscript {
    pub version: WireVersion,
    pub hello_transcript: AudioSessionHelloTranscript,
    pub tls_exporter_digest: AudioSessionExporterDigest,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioSessionProofUnsigned {
    pub version: WireVersion,
    pub role: AudioSessionRole,
    pub transcript_id: AudioSessionTranscriptId,
    pub admission_secret: Option<AudioAdmissionSecret>,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioSessionProof {
    pub version: WireVersion,
    pub unsigned: AudioSessionProofUnsigned,
    pub signing_public_key: Ed25519PublicKey,
    pub device_signature: Ed25519Signature,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioSessionReady {
    pub version: WireVersion,
    pub transcript_id: AudioSessionTranscriptId,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioSessionDeny {
    pub version: WireVersion,
    pub session_id: crate::ids::AudioSessionId,
    pub transport_epoch: u32,
    pub reason: AudioSessionDenyReason,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioReceiverReport {
    pub version: WireVersion,
    pub session_id: crate::ids::AudioSessionId,
    pub transport_epoch: u32,
    pub report_sequence: u64,
    pub highest_sequence: u64,
    pub interval_ms: u16,
    pub received_frames: u16,
    pub lost_frames: u16,
    pub late_frames: u16,
    pub queue_depth_frames: u16,
    pub jitter_us: u32,
}

impl AudioSessionParticipantBinding {
    pub fn validate_shape(self) -> Result<(), AudioSessionShapeError> {
        self.participant
            .validate_shape()
            .map_err(|_| AudioSessionShapeError::InvalidParticipant)?;
        if is_zero(self.endpoint_id.as_bytes()) {
            return Err(AudioSessionShapeError::InvalidParticipant);
        }
        Ok(())
    }
}

impl AudioSessionParameters {
    pub fn validate_shape(self) -> Result<(), AudioSessionShapeError> {
        self.context.validate_shape().map_err(|error| match error {
            AudioControlShapeError::UnknownScope(code) => {
                AudioSessionShapeError::UnknownScope(code)
            }
            _ => AudioSessionShapeError::InvalidContext,
        })?;
        self.offerer.validate_shape()?;
        self.answerer.validate_shape()?;
        if self.offerer.participant != self.context.offerer
            || self.answerer.participant != self.context.answerer
        {
            return Err(AudioSessionShapeError::ParticipantMismatch);
        }
        if self.offerer.endpoint_id == self.answerer.endpoint_id
            || is_zero(self.offer_packet_id.as_bytes())
            || is_zero(self.admission_capability_id.as_bytes())
        {
            return Err(AudioSessionShapeError::InvalidParticipant);
        }
        if self.selected_bitrate_bps < self.context.min_bitrate_bps
            || self.selected_bitrate_bps > self.context.max_bitrate_bps
        {
            return Err(AudioSessionShapeError::InvalidCodec);
        }
        if self.transport_epoch == 0
            || self.accepted_at_ms == 0
            || self.context.max_duration_ms > AUDIO_MAX_DURATION_MS
            || self
                .accepted_at_ms
                .checked_add(self.context.max_duration_ms)
                != Some(self.absolute_deadline_ms)
        {
            return Err(AudioSessionShapeError::InvalidLifetime);
        }
        Ok(())
    }

    pub fn validate_exact(self, expected: Self) -> Result<(), AudioSessionShapeError> {
        self.validate_shape()?;
        expected.validate_shape()?;
        if self.context.session_id != expected.context.session_id {
            return Err(AudioSessionShapeError::SessionMismatch);
        }
        if self.offer_packet_id != expected.offer_packet_id {
            return Err(AudioSessionShapeError::OfferMismatch);
        }
        if self.context.offerer.account_id != expected.context.offerer.account_id
            || self.context.answerer.account_id != expected.context.answerer.account_id
        {
            return Err(AudioSessionShapeError::AccountMismatch);
        }
        if self.context.offerer.device_id != expected.context.offerer.device_id
            || self.context.answerer.device_id != expected.context.answerer.device_id
        {
            return Err(AudioSessionShapeError::DeviceMismatch);
        }
        if self.context.offerer.device_generation != expected.context.offerer.device_generation
            || self.context.answerer.device_generation
                != expected.context.answerer.device_generation
        {
            return Err(AudioSessionShapeError::GenerationMismatch);
        }
        if self.context.offerer.manifest_id != expected.context.offerer.manifest_id
            || self.context.answerer.manifest_id != expected.context.answerer.manifest_id
        {
            return Err(AudioSessionShapeError::ManifestMismatch);
        }
        if self.context.scope != expected.context.scope {
            return Err(AudioSessionShapeError::ScopeMismatch);
        }
        if self.context.codec_profile != expected.context.codec_profile
            || self.context.channels != expected.context.channels
            || self.context.sample_rate_hz != expected.context.sample_rate_hz
            || self.context.frame_duration_ms != expected.context.frame_duration_ms
            || self.context.min_bitrate_bps != expected.context.min_bitrate_bps
            || self.context.max_bitrate_bps != expected.context.max_bitrate_bps
            || self.selected_bitrate_bps != expected.selected_bitrate_bps
        {
            return Err(AudioSessionShapeError::CodecMismatch);
        }
        if self.offerer.endpoint_id != expected.offerer.endpoint_id
            || self.answerer.endpoint_id != expected.answerer.endpoint_id
        {
            return Err(AudioSessionShapeError::EndpointMismatch);
        }
        if self.transport_epoch != expected.transport_epoch {
            return Err(AudioSessionShapeError::TransportEpochMismatch);
        }
        if self.accepted_at_ms != expected.accepted_at_ms
            || self.absolute_deadline_ms != expected.absolute_deadline_ms
            || self.context.max_duration_ms != expected.context.max_duration_ms
        {
            return Err(AudioSessionShapeError::DeadlineMismatch);
        }
        if self.admission_capability_id != expected.admission_capability_id {
            return Err(AudioSessionShapeError::AdmissionCapabilityMismatch);
        }
        Ok(())
    }
}

impl AudioSessionHello {
    pub fn validate_shape(&self) -> Result<(), AudioSessionShapeError> {
        validate_version(self.version)?;
        AudioSessionRole::from_code(self.role.code())?;
        self.parameters.validate_shape()?;
        if is_zero(self.connection_nonce.as_bytes()) {
            return Err(AudioSessionShapeError::ZeroNonce);
        }
        Ok(())
    }
}

impl AudioSessionHelloTranscript {
    pub fn validate_shape(&self) -> Result<(), AudioSessionShapeError> {
        validate_version(self.version)?;
        self.initiator_hello.validate_shape()?;
        self.responder_hello.validate_shape()?;
        if self.initiator_hello.role != AudioSessionRole::INITIATOR
            || self.responder_hello.role != AudioSessionRole::RESPONDER
        {
            return Err(AudioSessionShapeError::RoleMismatch);
        }
        if self.initiator_hello.parameters != self.responder_hello.parameters {
            return Err(AudioSessionShapeError::ParametersMismatch);
        }
        if self.initiator_hello.connection_nonce == self.responder_hello.connection_nonce {
            return Err(AudioSessionShapeError::NonceReuse);
        }
        Ok(())
    }

    pub fn validate_exact(
        &self,
        expected: AudioSessionParameters,
    ) -> Result<(), AudioSessionShapeError> {
        self.validate_shape()?;
        self.initiator_hello.parameters.validate_exact(expected)
    }
}

impl AudioSessionTranscript {
    pub fn validate_shape(&self) -> Result<(), AudioSessionShapeError> {
        validate_version(self.version)?;
        self.hello_transcript.validate_shape()?;
        if is_zero(self.tls_exporter_digest.as_bytes()) {
            return Err(AudioSessionShapeError::ZeroExporter);
        }
        Ok(())
    }

    pub fn validate_exact(
        &self,
        expected: AudioSessionParameters,
        expected_exporter: AudioSessionExporterDigest,
    ) -> Result<(), AudioSessionShapeError> {
        self.validate_shape()?;
        self.hello_transcript.validate_exact(expected)?;
        if self.tls_exporter_digest != expected_exporter {
            return Err(AudioSessionShapeError::ExporterMismatch);
        }
        Ok(())
    }

    pub fn transcript_id(&self) -> Result<AudioSessionTranscriptId, CanonicalWireError> {
        derive_audio_session_transcript_id(self)
    }
}

impl AudioSessionProofUnsigned {
    pub fn validate_shape(&self) -> Result<(), AudioSessionShapeError> {
        validate_version(self.version)?;
        AudioSessionRole::from_code(self.role.code())?;
        if is_zero(self.transcript_id.as_bytes()) {
            return Err(AudioSessionShapeError::ZeroIdentifier);
        }
        match (self.role, self.admission_secret.as_ref()) {
            (AudioSessionRole::INITIATOR, Some(secret)) if !is_zero(secret.as_bytes()) => Ok(()),
            (AudioSessionRole::RESPONDER, None) => Ok(()),
            _ => Err(AudioSessionShapeError::InvalidAdmissionProof),
        }
    }
}

impl AudioSessionProof {
    pub fn validate_shape(&self) -> Result<(), AudioSessionShapeError> {
        validate_version(self.version)?;
        self.unsigned.validate_shape()?;
        if is_zero(self.signing_public_key.as_bytes()) || is_zero(self.device_signature.as_bytes())
        {
            return Err(AudioSessionShapeError::InvalidSignature);
        }
        Ok(())
    }

    pub fn validate_exact(
        &self,
        transcript: &AudioSessionTranscript,
        expected_role: AudioSessionRole,
        expected_public_key: Ed25519PublicKey,
    ) -> Result<(), AudioSessionShapeError> {
        self.validate_shape()?;
        if self.unsigned.role != expected_role {
            return Err(AudioSessionShapeError::RoleMismatch);
        }
        let transcript_id = transcript
            .transcript_id()
            .map_err(|_| AudioSessionShapeError::TranscriptMismatch)?;
        if self.unsigned.transcript_id != transcript_id {
            return Err(AudioSessionShapeError::TranscriptMismatch);
        }
        if self.signing_public_key != expected_public_key {
            return Err(AudioSessionShapeError::SigningKeyMismatch);
        }
        if let Some(secret) = self.unsigned.admission_secret.as_ref()
            && derive_audio_admission_capability_id(secret)
                != transcript
                    .hello_transcript
                    .initiator_hello
                    .parameters
                    .admission_capability_id
        {
            return Err(AudioSessionShapeError::AdmissionCapabilityMismatch);
        }
        Ok(())
    }
}

impl AudioSessionReady {
    pub fn validate_shape(&self) -> Result<(), AudioSessionShapeError> {
        validate_version(self.version)?;
        if is_zero(self.transcript_id.as_bytes()) {
            return Err(AudioSessionShapeError::ZeroIdentifier);
        }
        Ok(())
    }

    pub fn validate_exact(
        &self,
        expected_transcript_id: AudioSessionTranscriptId,
    ) -> Result<(), AudioSessionShapeError> {
        self.validate_shape()?;
        if self.transcript_id != expected_transcript_id {
            return Err(AudioSessionShapeError::TranscriptMismatch);
        }
        Ok(())
    }
}

impl AudioSessionDeny {
    pub fn validate_shape(&self) -> Result<(), AudioSessionShapeError> {
        validate_version(self.version)?;
        if is_zero(self.session_id.as_bytes()) || self.transport_epoch == 0 {
            return Err(AudioSessionShapeError::ZeroIdentifier);
        }
        Ok(())
    }

    pub fn validate_exact(
        &self,
        expected: AudioSessionParameters,
    ) -> Result<(), AudioSessionShapeError> {
        self.validate_shape()?;
        if self.session_id != expected.context.session_id {
            return Err(AudioSessionShapeError::SessionMismatch);
        }
        if self.transport_epoch != expected.transport_epoch {
            return Err(AudioSessionShapeError::TransportEpochMismatch);
        }
        Ok(())
    }
}

impl AudioReceiverReport {
    pub fn validate_shape(self) -> Result<(), AudioSessionShapeError> {
        validate_version(self.version)?;
        let observed = self
            .received_frames
            .checked_add(self.lost_frames)
            .ok_or(AudioSessionShapeError::InvalidReport)?;
        if is_zero(self.session_id.as_bytes())
            || self.transport_epoch == 0
            || self.report_sequence == 0
            || self.highest_sequence == 0
            || !(AUDIO_RECEIVER_REPORT_INTERVAL_MIN_MS..=AUDIO_RECEIVER_REPORT_INTERVAL_MAX_MS)
                .contains(&self.interval_ms)
            || observed == 0
            || observed > AUDIO_RECEIVER_REPORT_FRAMES
            || self.late_frames > observed
            || self.queue_depth_frames > AUDIO_JITTER_BUFFER_FRAMES
            || self.jitter_us > AUDIO_RECEIVER_REPORT_JITTER_US
        {
            return Err(AudioSessionShapeError::InvalidReport);
        }
        Ok(())
    }

    pub fn validate_exact(
        &self,
        expected: AudioSessionParameters,
    ) -> Result<(), AudioSessionShapeError> {
        self.validate_shape()?;
        if self.session_id != expected.context.session_id {
            return Err(AudioSessionShapeError::SessionMismatch);
        }
        if self.transport_epoch != expected.transport_epoch {
            return Err(AudioSessionShapeError::TransportEpochMismatch);
        }
        Ok(())
    }
}

pub fn derive_audio_session_transcript_id(
    transcript: &AudioSessionTranscript,
) -> Result<AudioSessionTranscriptId, CanonicalWireError> {
    let canonical = encode_canonical_body(transcript)?;
    Ok(AudioSessionTranscriptId::from_bytes(blake3::derive_key(
        IdentifierDomain::AudioSessionTranscript.as_str(),
        &canonical,
    )))
}

/// A shape error, with an unknown audio scope code reported as the unknown
/// kind it is (critical) rather than as a malformed body.
fn session_shape_error(error: AudioSessionShapeError) -> CanonicalShapeError {
    match error {
        AudioSessionShapeError::UnknownScope(code) => CanonicalShapeError::unknown(code),
        _ => CanonicalShapeError::new("invalid audio-session body"),
    }
}

fn validate_version(version: WireVersion) -> Result<(), AudioSessionShapeError> {
    if version == WireVersion::new() {
        Ok(())
    } else {
        Err(AudioSessionShapeError::UnsupportedVersion)
    }
}

fn is_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

canonical_body!(
    AudioSessionHello,
    "audio-session-hello-v1",
    AUDIO_SESSION_BODY_BYTES,
    |value: &AudioSessionHello| (AudioSessionHello::validate_shape)(value) => session_shape_error;
    ext = crate::limits::FRAME_EXTENSION_BYTES
);
canonical_body!(
    AudioSessionHelloTranscript,
    "audio-session-hello-transcript-v1",
    AUDIO_SESSION_BODY_BYTES,
    |value: &AudioSessionHelloTranscript| (AudioSessionHelloTranscript::validate_shape)(value) => session_shape_error;
    nested = |value: &AudioSessionHelloTranscript| {
crate::codec::validate_nested_body(&value.initiator_hello)?;
crate::codec::validate_nested_body(&value.responder_hello)?;
Ok(())
}
);
canonical_body!(
    AudioSessionTranscript,
    "audio-session-transcript-v1",
    AUDIO_SESSION_BODY_BYTES,
    |value: &AudioSessionTranscript| (AudioSessionTranscript::validate_shape)(value) => session_shape_error;
    nested = |value: &AudioSessionTranscript| crate::codec::validate_nested_body(&value.hello_transcript)
);
canonical_body!(
    AudioSessionProofUnsigned,
    "audio-session-proof-unsigned-v1",
    AUDIO_SESSION_BODY_BYTES,
    |value: &AudioSessionProofUnsigned| (AudioSessionProofUnsigned::validate_shape)(value);
    ext = crate::limits::FRAME_EXTENSION_BYTES
);
canonical_body!(
    AudioSessionProof,
    "audio-session-proof-v1",
    AUDIO_SESSION_BODY_BYTES,
    |value: &AudioSessionProof| (AudioSessionProof::validate_shape)(value);
    nested = |value: &AudioSessionProof| crate::codec::validate_nested_body(&value.unsigned)
);
canonical_body!(
    AudioSessionReady,
    "audio-session-ready-v1",
    AUDIO_SESSION_BODY_BYTES,
    |value: &AudioSessionReady| (AudioSessionReady::validate_shape)(value);
    ext = crate::limits::FRAME_EXTENSION_BYTES
);
canonical_body!(
    AudioSessionDeny,
    "audio-session-deny-v1",
    AUDIO_SESSION_BODY_BYTES,
    |value: &AudioSessionDeny| (AudioSessionDeny::validate_shape)(value);
    ext = crate::limits::FRAME_EXTENSION_BYTES
);
canonical_body!(
    AudioReceiverReport,
    "audio-receiver-report-v1",
    AUDIO_SESSION_BODY_BYTES,
    |value: &AudioReceiverReport| (AudioReceiverReport::validate_shape)(*value)
);

macro_rules! wire_body {
    ($($type:ty),+ $(,)?) => {
        $(impl WireBody for $type {
            const MESSAGE_TYPE: MessageType = MessageType::LiveAudio;
        })+
    };
}

wire_body!(
    AudioSessionHello,
    AudioSessionProof,
    AudioSessionReady,
    AudioSessionDeny,
    AudioReceiverReport,
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AudioSessionShapeError {
    #[error("live-audio session version is unsupported")]
    UnsupportedVersion,
    #[error("live-audio session role is unknown")]
    UnknownRole,
    #[error("live-audio session audio scope kind {0} is unknown to this build")]
    UnknownScope(u16),
    #[error("live-audio session contains a zero identifier")]
    ZeroIdentifier,
    #[error("live-audio session participant binding is invalid")]
    InvalidParticipant,
    #[error("live-audio durable context is invalid")]
    InvalidContext,
    #[error("live-audio participant does not match durable context")]
    ParticipantMismatch,
    #[error("live-audio codec selection is invalid")]
    InvalidCodec,
    #[error("live-audio epoch or deadline is invalid")]
    InvalidLifetime,
    #[error("live-audio session nonce must not be zero")]
    ZeroNonce,
    #[error("live-audio hello roles are invalid")]
    RoleMismatch,
    #[error("live-audio hellos bind different parameters")]
    ParametersMismatch,
    #[error("live-audio hellos reuse one nonce")]
    NonceReuse,
    #[error("live-audio TLS exporter digest must not be zero")]
    ZeroExporter,
    #[error("live-audio session id differs from accepted controls")]
    SessionMismatch,
    #[error("live-audio offer packet differs from accepted controls")]
    OfferMismatch,
    #[error("live-audio account binding differs from accepted controls")]
    AccountMismatch,
    #[error("live-audio device binding differs from accepted controls")]
    DeviceMismatch,
    #[error("live-audio device generation differs from accepted controls")]
    GenerationMismatch,
    #[error("live-audio manifest differs from accepted controls")]
    ManifestMismatch,
    #[error("live-audio scope differs from accepted controls")]
    ScopeMismatch,
    #[error("live-audio codec differs from accepted controls")]
    CodecMismatch,
    #[error("live-audio stable/current EndpointId mismatch")]
    EndpointMismatch,
    #[error("live-audio transport epoch differs from expected epoch")]
    TransportEpochMismatch,
    #[error("live-audio deadline differs from accepted controls")]
    DeadlineMismatch,
    #[error("live-audio admission capability differs from accepted controls")]
    AdmissionCapabilityMismatch,
    #[error("live-audio exporter differs from current connection")]
    ExporterMismatch,
    #[error("live-audio admission proof is invalid for its role")]
    InvalidAdmissionProof,
    #[error("live-audio proof key or signature is invalid")]
    InvalidSignature,
    #[error("live-audio proof transcript differs from current connection")]
    TranscriptMismatch,
    #[error("live-audio proof signing key differs from current manifest")]
    SigningKeyMismatch,
    #[error("live-audio receiver report is outside limits")]
    InvalidReport,
}
