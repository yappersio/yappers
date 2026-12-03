//! Plan slice S44a (ADR 0055 owner decision 82): the device-signed typing
//! signal one member's device sends to the other readers of a text channel
//! while its user types there.
//!
//! A [`SignedTypingSignal`] travels only in `RoomScopedFrameKind::Typing`
//! frames on its channel's topic, to peers that read the channel, and is
//! never stored anywhere. A device repeats it while its user keeps typing
//! and ends it with [`TypingFlags::STOPPED`]. It is signed because third
//! parties relay it.
//!
//! A receiver keeps or forwards a signal only after checking its device
//! signature (`hub_crypto::verify_typing_signal_signature`) against the
//! author's current manifest, the author's standing in the channel,
//! [`TypingSignalUnsigned::is_fresh_at`] and its own per-device watermark.
//! These carriers check shape only: a decoded signal proves nothing about
//! its signature, the author's authority or standing, or its freshness.

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::{
    codec::{CanonicalBody, CanonicalShapeError, CanonicalWireError, private},
    ids::{AccountId, DeviceId, RoomChannelId, RoomId, RoomScopeId},
    limits::{
        ALLOWED_CLOCK_SKEW_MS, SIGNED_TYPING_SIGNAL_BYTES, TYPING_MAX_AGE_MS,
        TYPING_SIGNAL_UNSIGNED_BYTES,
    },
    room_scope::{RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    wire::{Ed25519Signature, WireVersion},
};

/// A typing signal's closed flag set, one byte on the wire; a byte with any
/// other bit set does not decode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TypingFlags(u8);

impl TypingFlags {
    pub const NONE: Self = Self(0);
    /// The user stopped typing: sent the message or cleared the draft.
    pub const STOPPED: Self = Self(1);
    const KNOWN_BITS: u8 = Self::STOPPED.0;

    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }

    pub const fn from_bits(bits: u8) -> Result<Self, TypingSignalShapeError> {
        if bits & !Self::KNOWN_BITS != 0 {
            return Err(TypingSignalShapeError::UnknownFlags);
        }
        Ok(Self(bits))
    }

    /// Whether every flag of `flags` is set here.
    #[must_use]
    pub const fn contains(self, flags: Self) -> bool {
        self.0 & flags.0 == flags.0
    }
}

impl Serialize for TypingFlags {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u8(self.0)
    }
}

impl<'de> Deserialize<'de> for TypingFlags {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_bits(u8::deserialize(deserializer)?).map_err(de::Error::custom)
    }
}

/// What a typing member's device signs: who it is, in which channel, and
/// whether the user types or stopped.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypingSignalUnsigned {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub channel_id: RoomChannelId,
    pub account_id: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub flags: TypingFlags,
    /// The signing device's clock when it made this signal; a receiver's
    /// per-device watermark orders signals by it.
    pub created_at_ms: u64,
    pub ext: TypingSignalExt,
}

crate::codec::extensions! {
    /// A typing signal's extension region.
    pub struct TypingSignalExt {
        /// docs/design/threads.md: the thread the author types in, by the
        /// thread id its messages name; absent for the channel itself. Even:
        /// an older build shows the typer in the channel.
        2 => thread: crate::ids::RoomOperationId,
    }
}

impl TypingSignalUnsigned {
    pub fn validate_shape(&self) -> Result<(), TypingSignalShapeError> {
        if all_zero(self.room_id.as_bytes()) {
            return Err(TypingSignalShapeError::ZeroRoomId);
        }
        if all_zero(self.channel_id.as_bytes()) {
            return Err(TypingSignalShapeError::ZeroChannelId);
        }
        if all_zero(self.account_id.as_bytes()) {
            return Err(TypingSignalShapeError::ZeroAccountId);
        }
        if all_zero(self.device_id.as_bytes()) {
            return Err(TypingSignalShapeError::ZeroDeviceId);
        }
        if self.device_generation == 0 {
            return Err(TypingSignalShapeError::ZeroDeviceGeneration);
        }
        if self.created_at_ms == 0 {
            return Err(TypingSignalShapeError::ZeroCreatedAt);
        }
        Ok(())
    }

    /// The gossip topic this signal travels on (ADR 0055 owner decision 37):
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

    /// Whether this signal is fresh at the receiver's `now_ms`: at most
    /// [`TYPING_MAX_AGE_MS`] old and at most [`ALLOWED_CLOCK_SKEW_MS`] ahead
    /// of `now_ms`, both bounds inclusive.
    #[must_use]
    pub fn is_fresh_at(&self, now_ms: u64) -> bool {
        now_ms.saturating_sub(self.created_at_ms) <= TYPING_MAX_AGE_MS
            && self.created_at_ms.saturating_sub(now_ms) <= ALLOWED_CLOCK_SKEW_MS
    }
}

/// A typing signal with its author device's Ed25519 signature under
/// `SignatureDomain::TypingSignal`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedTypingSignal {
    pub version: WireVersion,
    pub unsigned: TypingSignalUnsigned,
    pub device_signature: Ed25519Signature,
}

impl SignedTypingSignal {
    pub fn validate_shape(&self) -> Result<(), TypingSignalShapeError> {
        self.unsigned.validate_shape()?;
        if all_zero(self.device_signature.as_bytes()) {
            return Err(TypingSignalShapeError::ZeroSignature);
        }
        Ok(())
    }
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

impl private::Sealed for TypingSignalUnsigned {}
impl CanonicalBody for TypingSignalUnsigned {
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    const BODY_NAME: &'static str = "typing-signal-unsigned-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = TYPING_SIGNAL_UNSIGNED_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        TypingSignalUnsigned::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid typing signal"))
    }
}

impl private::Sealed for SignedTypingSignal {}
impl CanonicalBody for SignedTypingSignal {
    fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        let value = self;
        crate::codec::validate_nested_body(&value.unsigned)?;
        Ok(())
    }

    const BODY_NAME: &'static str = "signed-typing-signal-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = SIGNED_TYPING_SIGNAL_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        SignedTypingSignal::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid signed typing signal"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TypingSignalShapeError {
    #[error("typing signal version does not match the current wire version")]
    VersionMismatch,
    #[error("typing signal room id must not be zero")]
    ZeroRoomId,
    #[error("typing signal channel id must not be zero")]
    ZeroChannelId,
    #[error("typing signal account id must not be zero")]
    ZeroAccountId,
    #[error("typing signal device id must not be zero")]
    ZeroDeviceId,
    #[error("typing signal device generation must be nonzero")]
    ZeroDeviceGeneration,
    #[error("typing signal flags carry an unknown bit")]
    UnknownFlags,
    #[error("typing signal creation time must be nonzero")]
    ZeroCreatedAt,
    #[error("typing signal device signature must not be zero")]
    ZeroSignature,
}
