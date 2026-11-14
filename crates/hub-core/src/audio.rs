//! Canonical durable controls for live-audio sessions.

use crate::codec::{CanonicalShapeError, canonical_body};
use serde::{Deserialize, Serialize};

pub use crate::wire::{
    AudioAdmissionSecret, AudioCodecProfile, AudioRejectReason, AudioScopeKind, AudioStopReason,
    derive_audio_admission_capability_id,
};

use crate::{
    ids::{AccountId, AudioSessionId, CapabilityId, DeviceId, ManifestId, PacketId, RoomId},
    limits::{
        AUDIO_CHANNELS, AUDIO_CONTROL_BODY_BYTES, AUDIO_CONTROL_TTL_MS, AUDIO_FRAME_DURATION_MS,
        AUDIO_MAX_BITRATE_BPS, AUDIO_MAX_DURATION_MS, AUDIO_MIN_BITRATE_BPS, AUDIO_SAMPLE_RATE_HZ,
    },
    room_operation::RoomAuthorityReference,
    wire::WireVersion,
};

pub const AUDIO_OFFER_CONTENT_TYPE: &str = "application/vnd.hub.audio-offer.v1";
pub const AUDIO_ACCEPT_CONTENT_TYPE: &str = "application/vnd.hub.audio-accept.v1";
pub const AUDIO_REJECT_CONTENT_TYPE: &str = "application/vnd.hub.audio-reject.v1";
pub const AUDIO_STOP_CONTENT_TYPE: &str = "application/vnd.hub.audio-stop.v1";

#[must_use]
pub fn is_audio_control_content_type(content_type: &str) -> bool {
    matches!(
        content_type,
        AUDIO_OFFER_CONTENT_TYPE
            | AUDIO_ACCEPT_CONTENT_TYPE
            | AUDIO_REJECT_CONTENT_TYPE
            | AUDIO_STOP_CONTENT_TYPE
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioParticipant {
    pub account_id: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub manifest_id: ManifestId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioScope {
    pub kind: AudioScopeKind,
    pub room_id: Option<RoomId>,
    pub room_authority: Option<RoomAuthorityReference>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioSessionContext {
    pub session_id: AudioSessionId,
    pub offerer: AudioParticipant,
    pub answerer: AudioParticipant,
    pub scope: AudioScope,
    pub codec_profile: AudioCodecProfile,
    pub channels: u16,
    pub sample_rate_hz: u32,
    pub frame_duration_ms: u16,
    pub min_bitrate_bps: u32,
    pub max_bitrate_bps: u32,
    pub max_duration_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioOffer {
    pub version: WireVersion,
    pub context: AudioSessionContext,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioAccept {
    pub version: WireVersion,
    pub context: AudioSessionContext,
    pub offer_packet_id: PacketId,
    pub selected_bitrate_bps: u32,
    pub admission_secret: AudioAdmissionSecret,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioReject {
    pub version: WireVersion,
    pub context: AudioSessionContext,
    pub offer_packet_id: PacketId,
    pub actor: AudioParticipant,
    pub reason: AudioRejectReason,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioStop {
    pub version: WireVersion,
    pub context: AudioSessionContext,
    pub offer_packet_id: PacketId,
    pub actor: AudioParticipant,
    pub reason: AudioStopReason,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
    pub ext: crate::codec::OpaqueExtensions,
}

impl AudioParticipant {
    pub fn validate_shape(self) -> Result<(), AudioControlShapeError> {
        if is_zero(self.account_id.as_bytes())
            || is_zero(self.device_id.as_bytes())
            || self.device_generation == 0
            || is_zero(self.manifest_id.as_bytes())
        {
            return Err(AudioControlShapeError::ZeroIdentifier);
        }
        Ok(())
    }
}

impl AudioScope {
    pub fn validate_shape(self) -> Result<(), AudioControlShapeError> {
        if AudioScopeKind::is_reserved(self.kind.code()) {
            return Err(AudioControlShapeError::InvalidScope);
        }
        if self.kind != AudioScopeKind::DIRECT {
            return Err(AudioControlShapeError::UnknownScopeKind(self.kind.code()));
        }
        match (self.room_id, self.room_authority) {
            (None, None) => Ok(()),
            _ => Err(AudioControlShapeError::InvalidScope),
        }
    }
}

impl AudioSessionContext {
    pub fn validate_shape(self) -> Result<(), AudioControlShapeError> {
        if is_zero(self.session_id.as_bytes()) {
            return Err(AudioControlShapeError::ZeroIdentifier);
        }
        self.offerer.validate_shape()?;
        self.answerer.validate_shape()?;
        if self.offerer.account_id == self.answerer.account_id {
            return Err(AudioControlShapeError::SameAccount);
        }
        self.scope.validate_shape()?;
        if self.codec_profile != AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS
            || self.channels != AUDIO_CHANNELS
            || self.sample_rate_hz != AUDIO_SAMPLE_RATE_HZ
            || self.frame_duration_ms != AUDIO_FRAME_DURATION_MS
        {
            return Err(AudioControlShapeError::InvalidCodecProfile);
        }
        if self.min_bitrate_bps < AUDIO_MIN_BITRATE_BPS
            || self.max_bitrate_bps > AUDIO_MAX_BITRATE_BPS
            || self.min_bitrate_bps > self.max_bitrate_bps
        {
            return Err(AudioControlShapeError::InvalidBitrate);
        }
        if self.max_duration_ms == 0 || self.max_duration_ms > AUDIO_MAX_DURATION_MS {
            return Err(AudioControlShapeError::InvalidDuration);
        }
        Ok(())
    }
}

impl AudioOffer {
    pub fn validate_shape(&self) -> Result<(), AudioControlShapeError> {
        validate_control(
            self.version,
            self.context,
            self.created_at_ms,
            self.expires_at_ms,
        )
    }
}

impl AudioAccept {
    #[must_use]
    pub fn admission_capability_id(&self) -> CapabilityId {
        derive_audio_admission_capability_id(&self.admission_secret)
    }

    pub fn validate_shape(&self) -> Result<(), AudioControlShapeError> {
        validate_follow_up(
            self.version,
            self.context,
            self.offer_packet_id,
            self.created_at_ms,
            self.expires_at_ms,
        )?;
        if is_zero(self.admission_secret.as_bytes()) {
            return Err(AudioControlShapeError::ZeroIdentifier);
        }
        if self.selected_bitrate_bps < self.context.min_bitrate_bps
            || self.selected_bitrate_bps > self.context.max_bitrate_bps
        {
            return Err(AudioControlShapeError::InvalidBitrate);
        }
        Ok(())
    }
}

impl AudioReject {
    pub fn validate_shape(&self) -> Result<(), AudioControlShapeError> {
        validate_follow_up(
            self.version,
            self.context,
            self.offer_packet_id,
            self.created_at_ms,
            self.expires_at_ms,
        )?;
        if self.actor != self.context.answerer {
            return Err(AudioControlShapeError::InvalidActor);
        }
        if AudioRejectReason::is_reserved(self.reason.code()) {
            return Err(AudioControlShapeError::InvalidReason);
        }
        Ok(())
    }
}

impl AudioStop {
    pub fn validate_shape(&self) -> Result<(), AudioControlShapeError> {
        validate_follow_up(
            self.version,
            self.context,
            self.offer_packet_id,
            self.created_at_ms,
            self.expires_at_ms,
        )?;
        if self.actor != self.context.offerer && self.actor != self.context.answerer {
            return Err(AudioControlShapeError::InvalidActor);
        }
        if AudioStopReason::is_reserved(self.reason.code()) {
            return Err(AudioControlShapeError::InvalidReason);
        }
        Ok(())
    }
}

fn validate_follow_up(
    version: WireVersion,
    context: AudioSessionContext,
    offer_packet_id: PacketId,
    created_at_ms: u64,
    expires_at_ms: u64,
) -> Result<(), AudioControlShapeError> {
    validate_control(version, context, created_at_ms, expires_at_ms)?;
    if is_zero(offer_packet_id.as_bytes()) {
        return Err(AudioControlShapeError::ZeroIdentifier);
    }
    Ok(())
}

fn validate_control(
    version: WireVersion,
    context: AudioSessionContext,
    created_at_ms: u64,
    expires_at_ms: u64,
) -> Result<(), AudioControlShapeError> {
    if version != WireVersion::new() {
        return Err(AudioControlShapeError::UnsupportedVersion);
    }
    context.validate_shape()?;
    if created_at_ms == 0
        || expires_at_ms <= created_at_ms
        || expires_at_ms - created_at_ms > AUDIO_CONTROL_TTL_MS
    {
        return Err(AudioControlShapeError::InvalidExpiry);
    }
    Ok(())
}

fn is_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

canonical_body!(
    AudioOffer,
    "audio-offer-v1",
    AUDIO_CONTROL_BODY_BYTES,
    |value: &AudioOffer| (AudioOffer::validate_shape)(value)
    => |error| audio_shape_error("invalid audio-offer-v1", error)
; ext = crate::limits::SMALL_EXTENSION_BYTES
);
canonical_body!(
    AudioAccept,
    "audio-accept-v1",
    AUDIO_CONTROL_BODY_BYTES,
    |value: &AudioAccept| (AudioAccept::validate_shape)(value)
    => |error| audio_shape_error("invalid audio-accept-v1", error)
; ext = crate::limits::SMALL_EXTENSION_BYTES
);
canonical_body!(
    AudioReject,
    "audio-reject-v1",
    AUDIO_CONTROL_BODY_BYTES,
    |value: &AudioReject| (AudioReject::validate_shape)(value)
    => |error| audio_shape_error("invalid audio-reject-v1", error)
; ext = crate::limits::SMALL_EXTENSION_BYTES
);
canonical_body!(
    AudioStop,
    "audio-stop-v1",
    AUDIO_CONTROL_BODY_BYTES,
    |value: &AudioStop| (AudioStop::validate_shape)(value)
    => |error| audio_shape_error("invalid audio-stop-v1", error)
; ext = crate::limits::SMALL_EXTENSION_BYTES
);

fn audio_shape_error(reason: &'static str, error: AudioControlShapeError) -> CanonicalShapeError {
    match error {
        AudioControlShapeError::UnknownScopeKind(kind) => CanonicalShapeError::unknown(kind),
        _ => CanonicalShapeError::new(reason),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AudioControlShapeError {
    #[error("audio control version is unsupported")]
    UnsupportedVersion,
    #[error("audio control contains a zero identifier or generation")]
    ZeroIdentifier,
    #[error("audio participants must use different accounts")]
    SameAccount,
    #[error("audio scope is invalid")]
    InvalidScope,
    #[error("audio scope kind {0} is unknown to this build")]
    UnknownScopeKind(u16),
    #[error("audio codec profile is invalid")]
    InvalidCodecProfile,
    #[error("audio bitrate is outside the negotiated profile")]
    InvalidBitrate,
    #[error("audio session duration is invalid")]
    InvalidDuration,
    #[error("audio control expiry is invalid")]
    InvalidExpiry,
    #[error("audio control actor does not have the required role")]
    InvalidActor,
    #[error("audio control reason is invalid")]
    InvalidReason,
}
