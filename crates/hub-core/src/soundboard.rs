//! Soundboard: a sender-signed "play sound" control carried on a call's
//! reliable control stream (2026-11-18 design, section 1.3). Every listener
//! decodes the clip locally from its pack and mixes it into its own output,
//! so a listener's mute and volume are independent of the sender's voice.
//!
//! The play names the call scope, its sender device and generation, the run
//! it belongs to, a strictly increasing sequence and the pack sound. It is
//! signed under [`crate::domains::SignatureDomain::SoundboardPlay`]; shape and
//! bounds only, a receiver checks the signature, standing, freshness, replay
//! and pack membership.

use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{self, SeqAccess, Visitor},
    ser::SerializeTuple,
};
use std::fmt;

use crate::{
    codec::OpaqueExtensions,
    ids::{AccountId, AudioSessionId, DeviceId, RoomChannelId, RoomId, RoomOperationId},
    limits::{
        SOUNDBOARD_PLAY_BYTES, SOUNDBOARD_PLAY_EXTENSION_BYTES, SOUNDBOARD_PLAY_UNSIGNED_BYTES,
    },
    wire::{Ed25519Signature, WireVersion},
};

/// A per-call sound run: strictly increasing sequences belong to one run, and
/// a new join or call starts a new one. A Space play uses its voice join id's
/// bytes; a direct call draws one per call.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SoundboardRunId([u8; 16]);

impl SoundboardRunId {
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }
}

/// The call a play belongs to: one Space voice channel or one direct call.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SoundboardScope {
    Space {
        room_id: RoomId,
        channel_id: RoomChannelId,
    },
    Direct {
        session_id: AudioSessionId,
    },
}

impl SoundboardScope {
    #[must_use]
    pub const fn space(room_id: RoomId, channel_id: RoomChannelId) -> Self {
        Self::Space {
            room_id,
            channel_id,
        }
    }

    #[must_use]
    pub const fn direct(session_id: AudioSessionId) -> Self {
        Self::Direct { session_id }
    }

    /// The Space this play belongs to, if any.
    #[must_use]
    pub const fn room_id(self) -> Option<RoomId> {
        match self {
            Self::Space { room_id, .. } => Some(room_id),
            Self::Direct { .. } => None,
        }
    }

    fn validate_shape(self) -> Result<(), SoundboardShapeError> {
        match self {
            Self::Space {
                room_id,
                channel_id,
            } => {
                if room_id.as_bytes() == &[0; 32] || channel_id.as_bytes() == &[0; 32] {
                    return Err(SoundboardShapeError::ZeroIdentifier);
                }
            }
            Self::Direct { session_id } => {
                if session_id.as_bytes() == &[0; 16] {
                    return Err(SoundboardShapeError::ZeroIdentifier);
                }
            }
        }
        Ok(())
    }
}

impl Serialize for SoundboardScope {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut tuple = serializer.serialize_tuple(4)?;
        match self {
            Self::Space {
                room_id,
                channel_id,
            } => {
                tuple.serialize_element(&1_u16)?;
                tuple.serialize_element(room_id)?;
                tuple.serialize_element(channel_id)?;
                tuple.serialize_element(&AudioSessionId::from_bytes([0; 16]))?;
            }
            Self::Direct { session_id } => {
                tuple.serialize_element(&2_u16)?;
                tuple.serialize_element(&RoomId::from_bytes([0; 32]))?;
                tuple.serialize_element(&RoomChannelId::from_bytes([0; 32]))?;
                tuple.serialize_element(session_id)?;
            }
        }
        tuple.end()
    }
}

impl<'de> Deserialize<'de> for SoundboardScope {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ScopeVisitor;
        impl<'de> Visitor<'de> for ScopeVisitor {
            type Value = SoundboardScope;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a tagged soundboard scope")
            }

            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut sequence: A,
            ) -> Result<Self::Value, A::Error> {
                let tag = sequence
                    .next_element::<u16>()?
                    .ok_or_else(|| de::Error::invalid_length(0, &self))?;
                let room = sequence
                    .next_element::<RoomId>()?
                    .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                let channel = sequence
                    .next_element::<RoomChannelId>()?
                    .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                let session = sequence
                    .next_element::<AudioSessionId>()?
                    .ok_or_else(|| de::Error::invalid_length(3, &self))?;
                match tag {
                    1 if session.as_bytes() == &[0; 16] => Ok(SoundboardScope::Space {
                        room_id: room,
                        channel_id: channel,
                    }),
                    2 if room.as_bytes() == &[0; 32] && channel.as_bytes() == &[0; 32] => {
                        Ok(SoundboardScope::Direct {
                            session_id: session,
                        })
                    }
                    _ => Err(de::Error::custom("invalid soundboard scope")),
                }
            }
        }
        deserializer.deserialize_tuple(4, ScopeVisitor)
    }
}

/// Which pack a play names: the app's default pack or one Space's pack.
/// Open: a code this build does not know decodes and is ignored, so a newer
/// pack kind never makes the control malformed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SoundPackRef {
    code: u16,
    room_id: RoomId,
}

impl SoundPackRef {
    pub const DEFAULT: Self = Self {
        code: 1,
        room_id: RoomId::from_bytes([0; 32]),
    };

    #[must_use]
    pub const fn space(room_id: RoomId) -> Self {
        Self { code: 2, room_id }
    }

    #[must_use]
    pub const fn code(self) -> u16 {
        self.code
    }

    #[must_use]
    pub const fn is_known(self) -> bool {
        self.code == 1 || self.code == 2
    }

    #[must_use]
    pub const fn room_id(self) -> Option<RoomId> {
        if self.code == 2 {
            Some(self.room_id)
        } else {
            None
        }
    }

    fn validate_shape(self) -> Result<(), SoundboardShapeError> {
        match (self.code, self.room_id.as_bytes()) {
            (1, room) if room == &[0; 32] => Ok(()),
            (2, room) if room != &[0; 32] => Ok(()),
            (1, _) | (2, _) => Err(SoundboardShapeError::InvalidPack),
            _ => Ok(()),
        }
    }
}

impl Serialize for SoundPackRef {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut tuple = serializer.serialize_tuple(2)?;
        tuple.serialize_element(&self.code)?;
        tuple.serialize_element(&self.room_id)?;
        tuple.end()
    }
}

impl<'de> Deserialize<'de> for SoundPackRef {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct PackVisitor;
        impl<'de> Visitor<'de> for PackVisitor {
            type Value = SoundPackRef;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a tagged sound pack reference")
            }

            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut sequence: A,
            ) -> Result<Self::Value, A::Error> {
                let code = sequence
                    .next_element::<u16>()?
                    .ok_or_else(|| de::Error::invalid_length(0, &self))?;
                let room_id = sequence
                    .next_element::<RoomId>()?
                    .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                Ok(SoundPackRef { code, room_id })
            }
        }
        deserializer.deserialize_tuple(2, PackVisitor)
    }
}

/// Which sound a play names: a stable id in the default pack or a Space
/// sound's `SPACE_SOUND_ADDED` operation. Open like [`SoundPackRef`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SoundRef {
    code: u16,
    default_id: u16,
    space_id: RoomOperationId,
}

impl SoundRef {
    /// A stable id in the app's default pack, from 1.
    #[must_use]
    pub const fn default_pack(sound_id: u16) -> Self {
        Self {
            code: 1,
            default_id: sound_id,
            space_id: RoomOperationId::from_bytes([0; 32]),
        }
    }

    /// A Space pack sound, named by its `SPACE_SOUND_ADDED` operation.
    #[must_use]
    pub const fn space(sound_id: RoomOperationId) -> Self {
        Self {
            code: 2,
            default_id: 0,
            space_id: sound_id,
        }
    }

    #[must_use]
    pub const fn code(self) -> u16 {
        self.code
    }

    #[must_use]
    pub const fn default_id(self) -> Option<u16> {
        if self.code == 1 {
            Some(self.default_id)
        } else {
            None
        }
    }

    #[must_use]
    pub const fn space_id(self) -> Option<RoomOperationId> {
        if self.code == 2 {
            Some(self.space_id)
        } else {
            None
        }
    }

    fn validate_shape(self) -> Result<(), SoundboardShapeError> {
        match (self.code, self.default_id, self.space_id.as_bytes()) {
            (1, id, space) if id != 0 && space == &[0; 32] => Ok(()),
            (2, 0, sound_id) if sound_id != &[0; 32] => Ok(()),
            (1, _, _) | (2, _, _) => Err(SoundboardShapeError::InvalidSound),
            _ => Ok(()),
        }
    }
}

impl Serialize for SoundRef {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut tuple = serializer.serialize_tuple(3)?;
        tuple.serialize_element(&self.code)?;
        tuple.serialize_element(&self.default_id)?;
        tuple.serialize_element(&self.space_id)?;
        tuple.end()
    }
}

impl<'de> Deserialize<'de> for SoundRef {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct SoundVisitor;
        impl<'de> Visitor<'de> for SoundVisitor {
            type Value = SoundRef;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a tagged sound reference")
            }

            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut sequence: A,
            ) -> Result<Self::Value, A::Error> {
                let code = sequence
                    .next_element::<u16>()?
                    .ok_or_else(|| de::Error::invalid_length(0, &self))?;
                let default_id = sequence
                    .next_element::<u16>()?
                    .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                let space_id = sequence
                    .next_element::<RoomOperationId>()?
                    .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                Ok(SoundRef {
                    code,
                    default_id,
                    space_id,
                })
            }
        }
        deserializer.deserialize_tuple(3, SoundVisitor)
    }
}

/// What one device signs when its person presses a sound tile.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoundboardPlayUnsigned {
    pub version: WireVersion,
    pub scope: SoundboardScope,
    pub sender_account_id: AccountId,
    pub sender_device_id: DeviceId,
    pub sender_device_generation: u32,
    pub run_id: SoundboardRunId,
    /// Strictly increasing within one `(scope, sender account, run id)`,
    /// from 1.
    pub sequence: u64,
    pub created_at_ms: u64,
    pub pack: SoundPackRef,
    pub sound: SoundRef,
    pub ext: OpaqueExtensions,
}

impl SoundboardPlayUnsigned {
    pub fn validate_shape(&self) -> Result<(), SoundboardShapeError> {
        self.scope.validate_shape()?;
        if self.sender_account_id.as_bytes() == &[0; 32]
            || self.sender_device_id.as_bytes() == &[0; 32]
            || self.run_id.as_bytes() == &[0; 16]
        {
            return Err(SoundboardShapeError::ZeroIdentifier);
        }
        if self.sender_device_generation == 0 {
            return Err(SoundboardShapeError::ZeroGeneration);
        }
        if self.sequence == 0 {
            return Err(SoundboardShapeError::ZeroSequence);
        }
        if self.created_at_ms == 0 {
            return Err(SoundboardShapeError::ZeroCreationTime);
        }
        self.pack.validate_shape()?;
        self.sound.validate_shape()?;
        if self.pack == SoundPackRef::DEFAULT && self.sound.code != 1
            || self.pack.code == 2 && self.sound.code != 2
        {
            return Err(SoundboardShapeError::PackSoundMismatch);
        }
        Ok(())
    }
}

/// One signed play, as the two carriers in [`crate::voice_link`] and
/// [`crate::audio_media`] carry it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoundboardPlay {
    pub version: WireVersion,
    pub unsigned: SoundboardPlayUnsigned,
    pub device_signature: Ed25519Signature,
}

impl SoundboardPlay {
    pub fn validate_shape(&self) -> Result<(), SoundboardShapeError> {
        self.unsigned.validate_shape()?;
        if self.device_signature.as_bytes() == &[0; 64] {
            return Err(SoundboardShapeError::Signature);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SoundboardShapeError {
    #[error("soundboard play identifier is zero")]
    ZeroIdentifier,
    #[error("soundboard play device generation is zero")]
    ZeroGeneration,
    #[error("soundboard play sequence is zero")]
    ZeroSequence,
    #[error("soundboard play creation time is zero")]
    ZeroCreationTime,
    #[error("soundboard play pack reference is malformed")]
    InvalidPack,
    #[error("soundboard play sound reference is malformed")]
    InvalidSound,
    #[error("soundboard play pack and sound references disagree")]
    PackSoundMismatch,
    #[error("soundboard play signature is zero")]
    Signature,
}

crate::codec::canonical_body!(
    SoundboardPlayUnsigned,
    "soundboard-play-unsigned-v1",
    SOUNDBOARD_PLAY_UNSIGNED_BYTES,
    SoundboardPlayUnsigned::validate_shape;
    ext = SOUNDBOARD_PLAY_EXTENSION_BYTES
);
crate::codec::canonical_body!(
    SoundboardPlay,
    "soundboard-play-v1",
    SOUNDBOARD_PLAY_BYTES,
    SoundboardPlay::validate_shape;
    nested = |value: &SoundboardPlay| crate::codec::validate_nested_body(&value.unsigned)
);
