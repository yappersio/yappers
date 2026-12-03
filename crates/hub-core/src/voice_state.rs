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
//! state's [`VoiceStateExt::tracks`] shows every reader of the channel which
//! media tracks the participant publishes (T13); a state without it, or a
//! leaving one, ends the badges. Nothing about a stream is stored.
//!
//! A receiver keeps or forwards a state only after checking its device
//! signature (`hub_crypto::verify_voice_state_signature`) against the
//! participant's current manifest, the participant's current standing in the
//! channel, [`VoiceStateUnsigned::is_fresh_at`] and
//! [`VoiceStateUnsigned::supersedes`] against the state it already holds.
//! These carriers check shape only: a decoded state proves nothing about its
//! signature, the participant's authority or standing, or its freshness.
//!
//! P-VOICE-FORWARDERS: a state ends in an extension region ([`VoiceStateExt`])
//! that says what the participant's build does in a large call -- whether it
//! takes forwarded audio, how many listeners it can feed and whether it
//! forwards now -- and when its join began. Every field there is ignorable,
//! and so is every flag bit this build does not know: an older build keeps
//! and forwards a state whatever a newer one adds to it.

use std::ops::BitOr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, ExtensionRegion, extensions,
        private,
    },
    ids::{AccountId, DeviceId, RoomChannelId, RoomId, RoomScopeId},
    limits::{
        ALLOWED_CLOCK_SKEW_MS, MAX_EXTENSION_ENTRIES, SIGNED_VOICE_STATE_BYTES,
        VOICE_STATE_EXTENSION_BYTES, VOICE_STATE_MAX_AGE_MS, VOICE_STATE_UNSIGNED_BYTES,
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

/// A voice state's flag set, one byte on the wire. A bit this build does not
/// know is kept, so the signed state stays as signed, and means nothing here
/// (P-FORWARD-COMPAT D3).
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
    /// Retired: bit 3 was the live-streaming flag, now carried by
    /// [`VoiceStateExt::tracks`]. It is never assigned again.
    pub const RESERVED_BITS: u8 = 1 << 3;
    const KNOWN_BITS: u8 = Self::SELF_MUTED.0 | Self::SELF_DEAFENED.0 | Self::LEAVING.0;

    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Every bit as given, known or not.
    #[must_use]
    pub const fn from_bits(bits: u8) -> Self {
        Self(bits)
    }

    /// These flags with every bit this build does not know cleared.
    #[must_use]
    pub const fn known(self) -> Self {
        Self(self.0 & Self::KNOWN_BITS)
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
        Ok(Self::from_bits(u8::deserialize(deserializer)?))
    }
}

/// What a participant's build supports in a voice call, a bit set. A bit this
/// build does not know is kept and means nothing here.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct VoiceFeatures(u16);

impl VoiceFeatures {
    pub const NONE: Self = Self(0);
    /// The build takes its audio from a forwarder in a large call
    /// (P-VOICE-FORWARDERS): it attaches to one and plays signed bundles.
    pub const FORWARDED_RECEIVE: Self = Self(1);

    #[must_use]
    pub const fn bits(self) -> u16 {
        self.0
    }

    #[must_use]
    pub const fn from_bits(bits: u16) -> Self {
        Self(bits)
    }

    /// Whether every feature of `features` is set here.
    #[must_use]
    pub const fn contains(self, features: Self) -> bool {
        self.0 & features.0 == features.0
    }
}

/// The media tracks one participant publishes, a bit set: bit 0 the camera,
/// bit 1 the screen, bit 2 the screen's sound. A bit this build does not know
/// is kept and means nothing here. A `u32`, so later tracks need no wire
/// change.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PublishedTracks(u32);

impl PublishedTracks {
    pub const NONE: Self = Self(0);
    pub const CAMERA: Self = Self(1);
    pub const SCREEN: Self = Self(1 << 1);
    pub const SCREEN_SOUND: Self = Self(1 << 2);

    #[must_use]
    pub const fn bits(self) -> u32 {
        self.0
    }

    #[must_use]
    pub const fn from_bits(bits: u32) -> Self {
        Self(bits)
    }

    #[must_use]
    pub const fn contains(self, tracks: Self) -> bool {
        self.0 & tracks.0 == tracks.0
    }

    /// `self` without `tracks`' bits.
    #[must_use]
    pub const fn without(self, tracks: Self) -> Self {
        Self(self.0 & !tracks.0)
    }

    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl BitOr for PublishedTracks {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

extensions! {
    /// A voice state's extension region (P-VOICE-FORWARDERS, section 5.1). Every field is
    /// ignorable; a state without one is a build that takes part only in a mesh.
    /// Field 10, the retired video flag, is never reused.
    pub struct VoiceStateExt {
        /// What the participant's build supports in a voice call.
        2 => voice_features: VoiceFeatures,
        /// How many listeners the device can feed as a forwarder now, a capacity step; absent
        /// means none.
        4 => forward_capacity: u8,
        /// The device forwards in this call now.
        6 => forwarding: (),
        /// The signing device's clock when this join began, the same in every state of the join.
        8 => joined_at_ms: u64,
        /// The media tracks this participation publishes. Even, so an older
        /// build ignores the set and keeps showing the participant as online.
        12 => tracks: PublishedTracks,
    }
}

impl VoiceStateExt {
    /// Retired extension fields; they are never assigned again.
    pub const RESERVED_FIELDS: &'static [u16] = &[10];

    /// The participant's features, none when the field is absent.
    #[must_use]
    pub fn features(&self) -> VoiceFeatures {
        self.voice_features.unwrap_or_default()
    }

    /// The participant's forwarding capacity, 0 when the field is absent.
    #[must_use]
    pub fn capacity(&self) -> u8 {
        self.forward_capacity.unwrap_or(0)
    }

    /// Whether the participant claims to forward now.
    #[must_use]
    pub const fn is_forwarding(&self) -> bool {
        self.forwarding.is_some()
    }

    /// The tracks the participant publishes, none when the field is absent.
    #[must_use]
    pub fn tracks(&self) -> PublishedTracks {
        self.tracks.unwrap_or_default()
    }
}

/// What a participant's device signs: who it is, where, which participation
/// and which state of it, and last its extension region.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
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
    pub ext: VoiceStateExt,
}

impl VoiceStateUnsigned {
    pub fn validate_shape(&self) -> Result<(), VoiceStateShapeError> {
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
        if leaving && self.flags.known() != VoiceStateFlags::LEAVING {
            return Err(VoiceStateShapeError::LeavingWithMediaFlags);
        }
        if self.created_at_ms == 0 {
            return Err(VoiceStateShapeError::ZeroCreatedAt);
        }
        if self.ext.joined_at_ms == Some(0) {
            return Err(VoiceStateShapeError::ZeroJoinedAt);
        }
        // Checked here too, so a state inside a signed one or a frame keeps
        // the bound its own body has.
        if self.ext.encoded_len() > VOICE_STATE_EXTENSION_BYTES
            || self.ext.entries() > MAX_EXTENSION_ENTRIES
        {
            return Err(VoiceStateShapeError::ExtensionTooLarge);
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
/// `SignatureDomain::VoiceState`. The signature follows the state, so the
/// state's extension region sits inside this body with its length prefix: one
/// zero byte when it is empty.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedVoiceState {
    pub version: WireVersion,
    pub unsigned: VoiceStateUnsigned,
    pub device_signature: Ed25519Signature,
}

impl SignedVoiceState {
    pub fn validate_shape(&self) -> Result<(), VoiceStateShapeError> {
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
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = VOICE_STATE_UNSIGNED_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = VOICE_STATE_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        VoiceStateUnsigned::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid voice state"))
    }
}

impl private::Sealed for SignedVoiceState {}
impl CanonicalBody for SignedVoiceState {
    fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        crate::codec::validate_nested_body(&self.unsigned)
    }

    const BODY_NAME: &'static str = "signed-voice-state-v1";
    /// bound: object -- the size of one item; nothing accumulates.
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
    #[error("a leaving voice state carries no mute or deafen flag")]
    LeavingWithMediaFlags,
    #[error("voice state creation time must be nonzero")]
    ZeroCreatedAt,
    #[error("voice state join time must be nonzero")]
    ZeroJoinedAt,
    #[error("voice state extension region is over its caps")]
    ExtensionTooLarge,
    #[error("voice state device signature must not be zero")]
    ZeroSignature,
}
