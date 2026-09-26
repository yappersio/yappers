//! Plan slice S44a (ADR 0055 owner decision 77): the device-signed presence
//! state one device announces to the other members of a Space -- online
//! presence, not voice.
//!
//! Presence is ephemeral on the wire. A [`SignedPresenceState`] travels only
//! in `RoomScopedFrameKind::PresenceState` frames on its Space's governance
//! topic, to peers that read that topic, and never enters the operation log,
//! the outbox or a mailbox; a receiver may keep an account's newest one as
//! last-seen evidence (owner decision 79). A device draws a fresh random
//! [`PresenceIncarnation`] each time its network starts and numbers the
//! states of that incarnation from 1, strictly increasing; it repeats its
//! current state as a heartbeat, and a state with [`PresenceFlags::OFFLINE`]
//! ends its presence.
//!
//! A receiver keeps or forwards a state only after checking its device
//! signature (`hub_crypto::verify_presence_state_signature`) against the
//! author's current manifest, the author's current membership,
//! [`PresenceStateUnsigned::is_fresh_at`] and
//! [`PresenceStateUnsigned::supersedes`] against the state it already holds.
//! These carriers check shape only: a decoded state proves nothing about its
//! signature, the author's authority or membership, or its freshness.

use std::ops::BitOr;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::{
    codec::{CanonicalBody, CanonicalShapeError, CanonicalWireError, private},
    ids::{AccountId, DeviceId, RoomId, RoomScopeId},
    limits::{
        ALLOWED_CLOCK_SKEW_MS, PRESENCE_MAX_AGE_MS, PRESENCE_STATE_UNSIGNED_BYTES,
        SIGNED_PRESENCE_STATE_BYTES,
    },
    room_scope::{RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    wire::{Ed25519Signature, WireVersion},
};

/// A random 16-byte presence incarnation: one device's one network run, from
/// its start to its stop or expiry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PresenceIncarnation([u8; 16]);

impl PresenceIncarnation {
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }
}

/// A presence state's closed flag set, one byte on the wire; a byte with any
/// other bit set does not decode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PresenceFlags(u8);

impl PresenceFlags {
    pub const NONE: Self = Self(0);
    /// The device goes offline cleanly; this state ends its presence.
    pub const OFFLINE: Self = Self(1);
    /// The device turned status sharing off: receivers erase its account's
    /// last seen. Only valid together with [`Self::OFFLINE`].
    pub const HIDDEN: Self = Self(1 << 1);
    const KNOWN_BITS: u8 = Self::OFFLINE.0 | Self::HIDDEN.0;

    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }

    pub const fn from_bits(bits: u8) -> Result<Self, PresenceStateShapeError> {
        if bits & !Self::KNOWN_BITS != 0 {
            return Err(PresenceStateShapeError::UnknownFlags);
        }
        Ok(Self(bits))
    }

    /// Whether every flag of `flags` is set here.
    #[must_use]
    pub const fn contains(self, flags: Self) -> bool {
        self.0 & flags.0 == flags.0
    }
}

impl BitOr for PresenceFlags {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl Serialize for PresenceFlags {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u8(self.0)
    }
}

impl<'de> Deserialize<'de> for PresenceFlags {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_bits(u8::deserialize(deserializer)?).map_err(de::Error::custom)
    }
}

/// What a member's device signs: who it is, in which Space, which
/// incarnation and which state of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresenceStateUnsigned {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub account_id: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub incarnation: PresenceIncarnation,
    /// Strictly increasing within `incarnation`, starting at 1.
    pub sequence: u64,
    pub flags: PresenceFlags,
    /// The signing device's clock when it made this state.
    pub created_at_ms: u64,
}

impl PresenceStateUnsigned {
    pub fn validate_shape(&self) -> Result<(), PresenceStateShapeError> {
        if self.version.code() != WireVersion::new().code() {
            return Err(PresenceStateShapeError::VersionMismatch);
        }
        if all_zero(self.room_id.as_bytes()) {
            return Err(PresenceStateShapeError::ZeroRoomId);
        }
        if all_zero(self.account_id.as_bytes()) {
            return Err(PresenceStateShapeError::ZeroAccountId);
        }
        if all_zero(self.device_id.as_bytes()) {
            return Err(PresenceStateShapeError::ZeroDeviceId);
        }
        if self.device_generation == 0 {
            return Err(PresenceStateShapeError::ZeroDeviceGeneration);
        }
        if all_zero(self.incarnation.as_bytes()) {
            return Err(PresenceStateShapeError::ZeroIncarnation);
        }
        if self.sequence == 0 {
            return Err(PresenceStateShapeError::ZeroSequence);
        }
        if self.flags.contains(PresenceFlags::HIDDEN)
            && !self.flags.contains(PresenceFlags::OFFLINE)
        {
            return Err(PresenceStateShapeError::HiddenWithoutOffline);
        }
        if self.created_at_ms == 0 {
            return Err(PresenceStateShapeError::ZeroCreatedAt);
        }
        Ok(())
    }

    /// The gossip topic this state travels on (ADR 0055 owner decision 37):
    /// its Space's governance scope id.
    pub fn topic(&self) -> Result<RoomScopeId, CanonicalWireError> {
        derive_room_scope_id(&RoomScopeIdBody {
            version: WireVersion::new(),
            kind: RoomScopeKind::SPACE_GOVERNANCE,
            room_id: self.room_id,
            channel_id: None,
            subject_account_id: None,
            authority_grant_id: None,
        })
    }

    /// Whether this state is fresh at the receiver's `now_ms`: at most
    /// [`PRESENCE_MAX_AGE_MS`] old and at most [`ALLOWED_CLOCK_SKEW_MS`]
    /// ahead of `now_ms`, both bounds inclusive.
    #[must_use]
    pub fn is_fresh_at(&self, now_ms: u64) -> bool {
        now_ms.saturating_sub(self.created_at_ms) <= PRESENCE_MAX_AGE_MS
            && self.created_at_ms.saturating_sub(now_ms) <= ALLOWED_CLOCK_SKEW_MS
    }

    /// Whether this state replaces `held`, the state a receiver holds for the
    /// same device. Presence is per device of an account in a Space, so
    /// states of another room, account or device never supersede each other.
    /// Within one incarnation, a higher sequence supersedes; a state reusing
    /// the incarnation under another device generation supersedes nothing.
    /// Across incarnations, the later `created_at_ms` supersedes, and on a
    /// tie the greater incarnation.
    #[must_use]
    pub fn supersedes(&self, held: &Self) -> bool {
        if self.room_id != held.room_id
            || self.account_id != held.account_id
            || self.device_id != held.device_id
        {
            return false;
        }
        if self.incarnation == held.incarnation {
            return self.device_generation == held.device_generation
                && self.sequence > held.sequence;
        }
        (self.created_at_ms, self.incarnation) > (held.created_at_ms, held.incarnation)
    }
}

/// A presence state with its author device's Ed25519 signature under
/// `SignatureDomain::PresenceState`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedPresenceState {
    pub version: WireVersion,
    pub unsigned: PresenceStateUnsigned,
    pub device_signature: Ed25519Signature,
}

impl SignedPresenceState {
    pub fn validate_shape(&self) -> Result<(), PresenceStateShapeError> {
        if self.version.code() != WireVersion::new().code() {
            return Err(PresenceStateShapeError::VersionMismatch);
        }
        self.unsigned.validate_shape()?;
        if all_zero(self.device_signature.as_bytes()) {
            return Err(PresenceStateShapeError::ZeroSignature);
        }
        Ok(())
    }
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

impl private::Sealed for PresenceStateUnsigned {}
impl CanonicalBody for PresenceStateUnsigned {
    const BODY_NAME: &'static str = "presence-state-unsigned-v1";
    const MAX_BODY_BYTES: usize = PRESENCE_STATE_UNSIGNED_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        PresenceStateUnsigned::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid presence state"))
    }
}

impl private::Sealed for SignedPresenceState {}
impl CanonicalBody for SignedPresenceState {
    const BODY_NAME: &'static str = "signed-presence-state-v1";
    const MAX_BODY_BYTES: usize = SIGNED_PRESENCE_STATE_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        SignedPresenceState::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid signed presence state"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PresenceStateShapeError {
    #[error("presence state version does not match the current wire version")]
    VersionMismatch,
    #[error("presence state room id must not be zero")]
    ZeroRoomId,
    #[error("presence state account id must not be zero")]
    ZeroAccountId,
    #[error("presence state device id must not be zero")]
    ZeroDeviceId,
    #[error("presence state device generation must be nonzero")]
    ZeroDeviceGeneration,
    #[error("presence state incarnation must not be zero")]
    ZeroIncarnation,
    #[error("presence state sequence must start at 1")]
    ZeroSequence,
    #[error("presence state flags carry an unknown bit")]
    UnknownFlags,
    #[error("a hidden presence state must also be offline")]
    HiddenWithoutOffline,
    #[error("presence state creation time must be nonzero")]
    ZeroCreatedAt,
    #[error("presence state device signature must not be zero")]
    ZeroSignature,
}
