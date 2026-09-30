//! Plan milestone M12 (ADR 0055 owner decision 43): the device-signed voice
//! state one participant of a Space voice channel announces to the channel's
//! other readers -- presence, not media.
//!
//! Presence is ephemeral. A [`SignedVoiceState`] travels only in
//! `RoomScopedFrameKind::VoiceState` frames on its channel's topic, to peers
//! that may read the channel, and never enters the operation log, the outbox,
//! a mailbox or the store. A device draws a fresh random [`VoiceJoinId`] each
//! time it joins a voice channel and numbers the states of that participation
//! from 1, strictly increasing; it repeats its current state as a heartbeat,
//! and a state with [`VoiceStateFlags::LEAVING`] ends the participation. A
//! state with [`VoiceStateFlags::STREAMING`] shows every reader of the
//! channel that the participant shares its screen (T13); a state without it,
//! or a leaving one, ends that badge. Nothing about a stream is stored.
//!
//! A receiver keeps or forwards a state only after checking its device
//! signature (`hub_crypto::verify_voice_state_signature`) against the
//! participant's current manifest, the participant's current standing in the
//! channel, [`VoiceStateUnsigned::is_fresh_at`] and
//! [`VoiceStateUnsigned::supersedes`] against the state it already holds.
//! These carriers check shape only: a decoded state proves nothing about its
//! signature, the participant's authority or standing, or its freshness.

use std::ops::BitOr;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::{
    codec::{CanonicalBody, CanonicalShapeError, CanonicalWireError, private},
    ids::{AccountId, DeviceId, RoomChannelId, RoomId, RoomScopeId},
    limits::{
        ALLOWED_CLOCK_SKEW_MS, SIGNED_VOICE_STATE_BYTES, VOICE_STATE_MAX_AGE_MS,
        VOICE_STATE_UNSIGNED_BYTES,
    },
    room_scope::{RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    wire::{Ed25519Signature, WireVersion},
};

/// A random 16-byte participation incarnation: one device's one stay in one
/// voice channel, from its join to its leave or expiry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct VoiceJoinId([u8; 16]);

impl VoiceJoinId {
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }
}

/// A voice state's closed flag set, one byte on the wire; a byte with any
/// other bit set does not decode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VoiceStateFlags(u8);

impl VoiceStateFlags {
    pub const NONE: Self = Self(0);
    /// The participant muted its own microphone.
    pub const SELF_MUTED: Self = Self(1);
    /// The participant stopped listening; peers send it no audio.
    pub const SELF_DEAFENED: Self = Self(1 << 1);
    /// The participant leaves the channel; this state ends its join.
    pub const LEAVING: Self = Self(1 << 2);
    /// The participant shares its screen (T13): it is live.
    pub const STREAMING: Self = Self(1 << 3);
    const KNOWN_BITS: u8 =
        Self::SELF_MUTED.0 | Self::SELF_DEAFENED.0 | Self::LEAVING.0 | Self::STREAMING.0;

    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }

    pub const fn from_bits(bits: u8) -> Result<Self, VoiceStateShapeError> {
        if bits & !Self::KNOWN_BITS != 0 {
            return Err(VoiceStateShapeError::UnknownFlags);
        }
        Ok(Self(bits))
    }

    /// Whether every flag of `flags` is set here.
    #[must_use]
    pub const fn contains(self, flags: Self) -> bool {
        self.0 & flags.0 == flags.0
    }

    /// These flags with every flag of `flags` cleared.
    #[must_use]
    pub const fn without(self, flags: Self) -> Self {
        Self(self.0 & !flags.0)
    }
}

impl BitOr for VoiceStateFlags {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl Serialize for VoiceStateFlags {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u8(self.0)
    }
}

impl<'de> Deserialize<'de> for VoiceStateFlags {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_bits(u8::deserialize(deserializer)?).map_err(de::Error::custom)
    }
}

/// What a participant's device signs: who it is, where, which participation
/// and which state of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceStateUnsigned {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub channel_id: RoomChannelId,
    pub account_id: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub join_id: VoiceJoinId,
    /// Strictly increasing within `join_id`, starting at 1.
    pub sequence: u64,
    pub flags: VoiceStateFlags,
    /// The signing device's clock when it made this state.
    pub created_at_ms: u64,
}

impl VoiceStateUnsigned {
    pub fn validate_shape(&self) -> Result<(), VoiceStateShapeError> {
        if self.version.code() != WireVersion::new().code() {
            return Err(VoiceStateShapeError::VersionMismatch);
        }
        if all_zero(self.room_id.as_bytes()) {
            return Err(VoiceStateShapeError::ZeroRoomId);
        }
        if all_zero(self.channel_id.as_bytes()) {
            return Err(VoiceStateShapeError::ZeroChannelId);
        }
        if all_zero(self.account_id.as_bytes()) {
            return Err(VoiceStateShapeError::ZeroAccountId);
        }
        if all_zero(self.device_id.as_bytes()) {
            return Err(VoiceStateShapeError::ZeroDeviceId);
        }
        if self.device_generation == 0 {
            return Err(VoiceStateShapeError::ZeroDeviceGeneration);
        }
        if all_zero(self.join_id.as_bytes()) {
            return Err(VoiceStateShapeError::ZeroJoinId);
        }
        if self.sequence == 0 {
            return Err(VoiceStateShapeError::ZeroSequence);
        }
        let leaving = self.flags.contains(VoiceStateFlags::LEAVING);
        if leaving && self.flags != VoiceStateFlags::LEAVING {
            return Err(VoiceStateShapeError::LeavingWithMediaFlags);
        }
        if self.created_at_ms == 0 {
            return Err(VoiceStateShapeError::ZeroCreatedAt);
        }
        Ok(())
    }

    /// The gossip topic this state travels on (ADR 0055 owner decision 37):
    /// its channel's authority scope id.
    pub fn topic(&self) -> Result<RoomScopeId, CanonicalWireError> {
        derive_room_scope_id(&RoomScopeIdBody {
            version: WireVersion::new(),
            kind: RoomScopeKind::CHANNEL_AUTHORITY,
            room_id: self.room_id,
            channel_id: Some(self.channel_id),
            subject_account_id: None,
            authority_grant_id: None,
        })
    }

    /// Whether this state is fresh at the receiver's `now_ms`: at most
    /// [`VOICE_STATE_MAX_AGE_MS`] old and at most [`ALLOWED_CLOCK_SKEW_MS`]
    /// ahead of `now_ms`, both bounds inclusive.
    #[must_use]
    pub fn is_fresh_at(&self, now_ms: u64) -> bool {
        now_ms.saturating_sub(self.created_at_ms) <= VOICE_STATE_MAX_AGE_MS
            && self.created_at_ms.saturating_sub(now_ms) <= ALLOWED_CLOCK_SKEW_MS
    }

    /// Whether this state replaces `held`, the state a receiver holds for the
    /// same participant. A participant is an account in a Space, which has at
    /// most one live voice presence there, so states of another room or
    /// account never supersede each other. Within one join, a higher sequence
    /// supersedes; a state reusing the join id on another device, device
    /// generation or channel supersedes nothing. Across joins, the later
    /// `created_at_ms` supersedes, and on a tie the greater join id.
    #[must_use]
    pub fn supersedes(&self, held: &Self) -> bool {
        if self.room_id != held.room_id || self.account_id != held.account_id {
            return false;
        }
        if self.join_id == held.join_id {
            return self.device_id == held.device_id
                && self.device_generation == held.device_generation
                && self.channel_id == held.channel_id
                && self.sequence > held.sequence;
        }
        (self.created_at_ms, self.join_id) > (held.created_at_ms, held.join_id)
    }
}

/// A voice state with its participant device's Ed25519 signature under
/// `SignatureDomain::VoiceState`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedVoiceState {
    pub version: WireVersion,
    pub unsigned: VoiceStateUnsigned,
    pub device_signature: Ed25519Signature,
}

impl SignedVoiceState {
    pub fn validate_shape(&self) -> Result<(), VoiceStateShapeError> {
        if self.version.code() != WireVersion::new().code() {
            return Err(VoiceStateShapeError::VersionMismatch);
        }
        self.unsigned.validate_shape()?;
        if all_zero(self.device_signature.as_bytes()) {
            return Err(VoiceStateShapeError::ZeroSignature);
        }
        Ok(())
    }
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

impl private::Sealed for VoiceStateUnsigned {}
impl CanonicalBody for VoiceStateUnsigned {
    const BODY_NAME: &'static str = "voice-state-unsigned-v1";
    const MAX_BODY_BYTES: usize = VOICE_STATE_UNSIGNED_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        VoiceStateUnsigned::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid voice state"))
    }
}

impl private::Sealed for SignedVoiceState {}
impl CanonicalBody for SignedVoiceState {
    const BODY_NAME: &'static str = "signed-voice-state-v1";
    const MAX_BODY_BYTES: usize = SIGNED_VOICE_STATE_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        SignedVoiceState::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid signed voice state"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum VoiceStateShapeError {
    #[error("voice state version does not match the current wire version")]
    VersionMismatch,
    #[error("voice state room id must not be zero")]
    ZeroRoomId,
    #[error("voice state channel id must not be zero")]
    ZeroChannelId,
    #[error("voice state account id must not be zero")]
    ZeroAccountId,
    #[error("voice state device id must not be zero")]
    ZeroDeviceId,
    #[error("voice state device generation must be nonzero")]
    ZeroDeviceGeneration,
    #[error("voice state join id must not be zero")]
    ZeroJoinId,
    #[error("voice state sequence must start at 1")]
    ZeroSequence,
    #[error("voice state flags carry an unknown bit")]
    UnknownFlags,
    #[error("a leaving voice state carries no mute, deafen or streaming flag")]
    LeavingWithMediaFlags,
    #[error("voice state creation time must be nonzero")]
    ZeroCreatedAt,
    #[error("voice state device signature must not be zero")]
    ZeroSignature,
}
