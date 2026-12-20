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
//!
//! A personal sound ("My sounds", [`crate::personal_sounds`]) names the
//! personal pack (code 3) and carries its reference in the play's extension
//! region, field 2 ([`SoundboardPlayExt::personal`]): the clip by content, its
//! name and emoji. It belongs to the signed sender and may play in any scope.
//! A build that does not know code 3 decodes the play and ignores it.

use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{self, SeqAccess, Visitor},
    ser::SerializeTuple,
};
use std::fmt;

use crate::{
    codec::{CanonicalShapeError, ExtensionRegion, extensions},
    ids::{AccountId, AudioSessionId, DeviceId, RoomChannelId, RoomId, RoomOperationId},
    limits::{
        SOUNDBOARD_PLAY_BYTES, SOUNDBOARD_PLAY_EXTENSION_BYTES,
        SOUNDBOARD_PLAY_SENT_EXTENSION_BYTES, SOUNDBOARD_PLAY_UNSIGNED_BYTES,
    },
    personal_sounds::PersonalSoundPlayRef,
    room_scoped_control::RoomSoundName,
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
    /// A scope tag this build does not know. Only decoding produces it; the
    /// play is ignored rather than treated as malformed (P-FORWARD-COMPAT).
    Unknown {
        tag: u16,
        room_id: RoomId,
        channel_id: RoomChannelId,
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
            Self::Direct { .. } | Self::Unknown { .. } => None,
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
            Self::Unknown { tag, .. } => return Err(SoundboardShapeError::UnknownScope(tag)),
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
            Self::Unknown {
                tag,
                room_id,
                channel_id,
                session_id,
            } => {
                tuple.serialize_element(tag)?;
                tuple.serialize_element(room_id)?;
                tuple.serialize_element(channel_id)?;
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
                    tag => Ok(SoundboardScope::Unknown {
                        tag,
                        room_id: room,
                        channel_id: channel,
                        session_id: session,
                    }),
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

    /// The sender's own library ("My sounds"); the sound rides the play's extension region.
    pub const PERSONAL: Self = Self {
        code: 3,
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
        self.code == 1 || self.code == 2 || self.code == 3
    }

    #[must_use]
    pub const fn is_personal(self) -> bool {
        self.code == 3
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
            (1 | 3, room) if room == &[0; 32] => Ok(()),
            (2, room) if room != &[0; 32] => Ok(()),
            (1..=3, _) => Err(SoundboardShapeError::InvalidPack),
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

    /// A sound of the sender's own library: the reference itself carries nothing, the play's
    /// extension region names the sound ([`SoundboardPlayExt::personal`]).
    #[must_use]
    pub const fn personal() -> Self {
        Self {
            code: 3,
            default_id: 0,
            space_id: RoomOperationId::from_bytes([0; 32]),
        }
    }

    #[must_use]
    pub const fn code(self) -> u16 {
        self.code
    }

    #[must_use]
    pub const fn is_known(self) -> bool {
        self.code == 1 || self.code == 2 || self.code == 3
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
            (3, 0, space) if space == &[0; 32] => Ok(()),
            (1..=3, _, _) => Err(SoundboardShapeError::InvalidSound),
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

extensions! {
    /// P-FORWARD-COMPAT: what a play gained after its core. Even fields only, so an older
    /// reader keeps the play (and ignores a personal pack it does not know).
    pub struct SoundboardPlayExt {
        /// A personal sound's reference: present exactly when the play names the personal
        /// pack.
        2 => personal: PersonalSoundPlayRef,
    }
}

impl SoundboardPlayExt {
    /// What a play of `personal` is signed with: the reference, its name
    /// shortened with an ellipsis when the region would pass
    /// [`SOUNDBOARD_PLAY_SENT_EXTENSION_BYTES`]. The clip and the emoji always
    /// fit. A forwarder relays a signed play as it is, so only the sender can
    /// keep it readable for every listener.
    #[must_use]
    pub fn of_personal(personal: PersonalSoundPlayRef) -> Self {
        const CUT: char = '\u{2026}';
        let mut ext = Self {
            personal: Some(personal),
            ..Self::default()
        };
        let over = ext
            .encoded_len()
            .saturating_sub(SOUNDBOARD_PLAY_SENT_EXTENSION_BYTES);
        if over > 0
            && let Some(personal) = &mut ext.personal
        {
            let full = personal.name.as_str();
            let mut end = full.len().saturating_sub(over + CUT.len_utf8());
            while !full.is_char_boundary(end) {
                end -= 1;
            }
            let short = format!("{}{CUT}", full[..end].trim_end());
            personal.name = RoomSoundName::new(short).expect("a shortened sound name is one");
        }
        ext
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
    pub ext: SoundboardPlayExt,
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
        // The registries are open: only two codes this build knows can
        // disagree. A future code is kept for a consumer that knows it.
        if self.pack.is_known() && self.sound.is_known() && self.pack.code != self.sound.code {
            return Err(SoundboardShapeError::PackSoundMismatch);
        }
        // A personal sound carries its reference, and only a personal sound does.
        match (&self.ext.personal, self.pack.is_personal()) {
            (Some(personal), true) => personal
                .validate_shape()
                .map_err(|_| SoundboardShapeError::InvalidPersonalSound)?,
            (None, true) | (Some(_), false) => {
                return Err(SoundboardShapeError::InvalidPersonalSound);
            }
            (None, false) => {}
        }
        // The default pack and the sender's own library play in any scope.
        if self.pack.is_known() && self.pack != SoundPackRef::DEFAULT && !self.pack.is_personal() {
            match self.scope {
                SoundboardScope::Space { room_id, .. } if self.pack.room_id() == Some(room_id) => {}
                SoundboardScope::Space { .. } | SoundboardScope::Direct { .. } => {
                    return Err(SoundboardShapeError::PackScopeMismatch);
                }
                SoundboardScope::Unknown { .. } => {}
            }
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
    #[error("soundboard play pack belongs to another scope")]
    PackScopeMismatch,
    #[error("soundboard play personal sound reference is missing or malformed")]
    InvalidPersonalSound,
    #[error("soundboard play scope kind {0} is unknown to this build")]
    UnknownScope(u16),
    #[error("soundboard play signature is zero")]
    Signature,
}

/// Reports an unknown scope kind as the codec's `Unknown`, so a newer scope
/// makes the play ignorable rather than malformed.
fn soundboard_shape_error(error: SoundboardShapeError) -> CanonicalShapeError {
    match error {
        SoundboardShapeError::UnknownScope(tag) => CanonicalShapeError::unknown(tag),
        _ => CanonicalShapeError::new("invalid soundboard play"),
    }
}

crate::codec::canonical_body!(
    SoundboardPlayUnsigned,
    "soundboard-play-unsigned-v1",
    SOUNDBOARD_PLAY_UNSIGNED_BYTES,
    SoundboardPlayUnsigned::validate_shape => soundboard_shape_error;
    ext = SOUNDBOARD_PLAY_EXTENSION_BYTES
);
crate::codec::canonical_body!(
    SoundboardPlay,
    "soundboard-play-v1",
    SOUNDBOARD_PLAY_BYTES,
    SoundboardPlay::validate_shape => soundboard_shape_error;
    nested = |value: &SoundboardPlay| crate::codec::validate_nested_body(&value.unsigned)
);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{
        CanonicalWireError, UnknownPart, decode_canonical_body, encode_canonical_body,
    };

    fn unsigned() -> SoundboardPlayUnsigned {
        SoundboardPlayUnsigned {
            version: WireVersion::new(),
            scope: SoundboardScope::space(
                RoomId::from_bytes([1; 32]),
                RoomChannelId::from_bytes([2; 32]),
            ),
            sender_account_id: AccountId::from_bytes([3; 32]),
            sender_device_id: DeviceId::from_bytes([4; 32]),
            sender_device_generation: 1,
            run_id: SoundboardRunId::from_bytes([5; 16]),
            sequence: 1,
            created_at_ms: 1_790_000_000_000,
            pack: SoundPackRef::space(RoomId::from_bytes([1; 32])),
            sound: SoundRef::space(RoomOperationId::from_bytes([6; 32])),
            ext: SoundboardPlayExt::default(),
        }
    }

    fn personal_ref() -> PersonalSoundPlayRef {
        PersonalSoundPlayRef {
            clip: crate::room_scoped_control::RoomSoundClipRef {
                version: WireVersion::new(),
                format: crate::room_scoped_control::RoomSoundFormat::OGG_OPUS,
                blob_hash: [11; 32],
                bytes: 1_000,
                duration_ms: 1_500,
            },
            name: crate::room_scoped_control::RoomSoundName::new("Gong".to_owned()).unwrap(),
            emoji: None,
        }
    }

    fn personal(scope: SoundboardScope) -> SoundboardPlayUnsigned {
        let mut play = unsigned();
        play.scope = scope;
        play.pack = SoundPackRef::PERSONAL;
        play.sound = SoundRef::personal();
        play.ext.personal = Some(personal_ref());
        play
    }

    /// Golden vector: a personal play in a direct call. Its core as before with the personal
    /// pack (3, zero room) and sound (3, 0, zero id), then the extension region: one entry,
    /// field 2, holding the clip reference, the name and no emoji.
    #[test]
    fn a_personal_play_golden_vector_is_pinned() {
        let mut play = personal(SoundboardScope::direct(AudioSessionId::from_bytes([8; 16])));
        play.created_at_ms = 1;
        let bytes = encode_canonical_body(&play).unwrap();
        let mut entry = vec![1, 1];
        entry.extend([11; 32]);
        entry.extend([0xe8, 0x07, 0xdc, 0x0b]);
        entry.extend([4, b'G', b'o', b'n', b'g', 0]);
        let mut region = vec![2, entry.len() as u8];
        region.extend(&entry);
        let mut tail = vec![3];
        tail.extend([0; 32]);
        tail.extend([3, 0]);
        tail.extend([0; 32]);
        tail.push(region.len() as u8);
        tail.extend(&region);
        assert!(bytes.ends_with(&tail), "{bytes:02x?}");
        let mut golden = vec![1, 2];
        golden.extend([0; 32]);
        golden.extend([0; 32]);
        golden.extend([8; 16]);
        golden.extend([3; 32]);
        golden.extend([4; 32]);
        golden.push(1);
        golden.extend([5; 16]);
        golden.extend([1, 1]);
        golden.extend(&tail);
        assert_eq!(bytes, golden);
        assert_eq!(
            decode_canonical_body::<SoundboardPlayUnsigned>(&golden).unwrap(),
            play
        );
    }

    #[test]
    fn a_personal_sound_plays_in_any_scope_and_only_with_its_reference() {
        let space = SoundboardScope::space(
            RoomId::from_bytes([1; 32]),
            RoomChannelId::from_bytes([2; 32]),
        );
        let direct = SoundboardScope::direct(AudioSessionId::from_bytes([8; 16]));
        assert!(personal(space).validate_shape().is_ok());
        assert!(personal(direct).validate_shape().is_ok());

        let mut missing = personal(space);
        missing.ext.personal = None;
        assert_eq!(
            missing.validate_shape(),
            Err(SoundboardShapeError::InvalidPersonalSound)
        );

        let mut stray = unsigned();
        stray.ext.personal = Some(personal_ref());
        assert_eq!(
            stray.validate_shape(),
            Err(SoundboardShapeError::InvalidPersonalSound)
        );

        let mut wrong_sound = personal(space);
        wrong_sound.sound = SoundRef::default_pack(1);
        assert!(wrong_sound.validate_shape().is_err());

        let mut roomed = personal(space);
        roomed.pack = SoundPackRef {
            code: 3,
            room_id: RoomId::from_bytes([1; 32]),
        };
        assert_eq!(
            roomed.validate_shape(),
            Err(SoundboardShapeError::InvalidPack)
        );
    }

    /// A personal play with the longest name and emoji fits the play's bound and the voice
    /// link frame.
    #[test]
    fn a_maximal_personal_play_fits_its_bound() {
        let mut play = personal(SoundboardScope::space(
            RoomId::from_bytes([1; 32]),
            RoomChannelId::from_bytes([2; 32]),
        ));
        play.sender_device_generation = u32::MAX;
        play.sequence = u64::MAX;
        play.created_at_ms = u64::MAX;
        let mut reference = personal_ref();
        reference.clip.bytes = crate::limits::SOUND_CLIP_MAX_BYTES;
        reference.clip.duration_ms = crate::limits::SOUND_CLIP_MAX_MS;
        reference.name = crate::room_scoped_control::RoomSoundName::new(
            "n".repeat(crate::limits::ROOM_SOUND_NAME_BYTES),
        )
        .unwrap();
        reference.emoji = Some(
            crate::room_scoped_control::RoomSoundEmoji::new(
                "\u{1F3F3}\u{FE0F}\u{200D}\u{1F308}".to_owned(),
            )
            .unwrap(),
        );
        play.ext.personal = Some(reference);
        let bytes = encode_canonical_body(&play).unwrap();
        assert!(bytes.len() <= SOUNDBOARD_PLAY_UNSIGNED_BYTES);
        let signed = SoundboardPlay {
            version: WireVersion::new(),
            unsigned: play,
            device_signature: Ed25519Signature::from_bytes([7; 64]),
        };
        assert!(encode_canonical_body(&signed).unwrap().len() <= SOUNDBOARD_PLAY_BYTES);
    }

    /// 0.0.2 caps a play's extension region at 128 bytes and closes the link
    /// on a longer one: the sender shortens the name, and only then.
    #[test]
    fn a_personal_play_is_signed_within_the_region_0_0_2_reads() {
        use crate::room_scoped_control::{RoomSoundEmoji, RoomSoundName};

        let emoji = RoomSoundEmoji::new("\u{1F3F3}\u{FE0F}\u{200D}\u{1F308}".to_owned()).unwrap();
        for emoji in [None, Some(emoji)] {
            for name in [
                "n".repeat(100),
                "n".repeat(128),
                "\u{e9}".repeat(64),
                "\u{97f3}".repeat(42),
                format!("{} {}", "n".repeat(60), "m".repeat(60)),
            ] {
                let mut reference = personal_ref();
                reference.clip.bytes = crate::limits::SOUND_CLIP_MAX_BYTES;
                reference.clip.duration_ms = crate::limits::SOUND_CLIP_MAX_MS;
                reference.name = RoomSoundName::new(name.clone()).unwrap();
                reference.emoji = emoji.clone();
                let ext = SoundboardPlayExt::of_personal(reference.clone());
                assert!(ext.encoded_len() <= 128, "{name}: {}", ext.encoded_len());
                let sent = ext.personal.clone().unwrap();
                assert_eq!((sent.clip, &sent.emoji), (reference.clip, &reference.emoji));
                let kept = sent.name.as_str().strip_suffix('\u{2026}').unwrap();
                assert!(name.starts_with(kept) && kept.len() >= 48, "{kept}");

                let mut play =
                    personal(SoundboardScope::direct(AudioSessionId::from_bytes([8; 16])));
                play.ext = ext;
                let bytes = encode_canonical_body(&play).unwrap();
                assert_eq!(
                    decode_canonical_body::<SoundboardPlayUnsigned>(&bytes).unwrap(),
                    play
                );
            }
        }
        // A name that fits is sent as it is, up to the last byte.
        let mut longest = personal_ref();
        let fixed = SoundboardPlayExt::of_personal(longest.clone()).encoded_len() - 4;
        longest.name = RoomSoundName::new("n".repeat(128 - fixed)).unwrap();
        let ext = SoundboardPlayExt::of_personal(longest.clone());
        assert_eq!(ext.encoded_len(), 128);
        assert_eq!(ext.personal, Some(longest));
    }

    fn play() -> SoundboardPlay {
        SoundboardPlay {
            version: WireVersion::new(),
            unsigned: unsigned(),
            device_signature: Ed25519Signature::from_bytes([7; 64]),
        }
    }

    #[test]
    fn a_future_scope_tag_is_unknown_not_malformed() {
        let mut bytes = encode_canonical_body(&play()).unwrap();
        // The play's version, the unsigned version, then the scope tag.
        assert_eq!(bytes[2], 1);
        bytes[2] = 3;
        assert!(matches!(
            decode_canonical_body::<SoundboardPlay>(&bytes),
            Err(CanonicalWireError::Unknown(UnknownPart::Kind(3)))
        ));
    }

    #[test]
    fn a_space_play_may_only_name_its_own_or_the_default_pack() {
        let other_room = RoomId::from_bytes([9; 32]);
        let mut other_space = unsigned();
        other_space.pack = SoundPackRef::space(other_room);
        other_space.sound = SoundRef::space(RoomOperationId::from_bytes([10; 32]));
        assert!(other_space.validate_shape().is_err());

        let mut direct = unsigned();
        direct.scope = SoundboardScope::direct(AudioSessionId::from_bytes([8; 16]));
        direct.pack = SoundPackRef::space(other_room);
        direct.sound = SoundRef::space(RoomOperationId::from_bytes([10; 32]));
        assert!(direct.validate_shape().is_err());

        let mut own_space = unsigned();
        own_space.pack = SoundPackRef::space(RoomId::from_bytes([1; 32]));
        own_space.sound = SoundRef::space(RoomOperationId::from_bytes([10; 32]));
        assert!(own_space.validate_shape().is_ok());

        let mut default_in_space = unsigned();
        default_in_space.pack = SoundPackRef::DEFAULT;
        default_in_space.sound = SoundRef::default_pack(1);
        assert!(default_in_space.validate_shape().is_ok());

        let mut default_direct = unsigned();
        default_direct.scope = SoundboardScope::direct(AudioSessionId::from_bytes([8; 16]));
        default_direct.pack = SoundPackRef::DEFAULT;
        default_direct.sound = SoundRef::default_pack(1);
        assert!(default_direct.validate_shape().is_ok());
    }

    #[test]
    fn the_play_bound_costs_open_registry_codes_at_their_maximum_varint() {
        let mut play = unsigned();
        play.sender_device_generation = u32::MAX;
        play.sequence = u64::MAX;
        play.created_at_ms = u64::MAX;
        play.pack = SoundPackRef {
            code: 20_000,
            room_id: RoomId::from_bytes([9; 32]),
        };
        play.sound = SoundRef {
            code: 20_000,
            default_id: u16::MAX,
            space_id: RoomOperationId::from_bytes([10; 32]),
        };
        // Field 4 is not known yet: a full region of it (the region's two-byte length, the
        // field's tag and two-byte length, then the value).
        play.ext
            .unknown
            .push(4, vec![0xaa; SOUNDBOARD_PLAY_EXTENSION_BYTES - 5]);
        let bytes = encode_canonical_body(&play).expect("a maximal play fits its bound");
        assert!(bytes.len() <= SOUNDBOARD_PLAY_UNSIGNED_BYTES);
        assert!(decode_canonical_body::<SoundboardPlayUnsigned>(&bytes).is_ok());
    }

    #[test]
    fn a_future_sound_code_in_a_known_pack_is_not_a_mismatch() {
        let mut default_pack = unsigned();
        default_pack.pack = SoundPackRef::DEFAULT;
        default_pack.sound = SoundRef {
            code: 4,
            default_id: 0,
            space_id: RoomOperationId::from_bytes([8; 32]),
        };
        assert!(default_pack.validate_shape().is_ok());

        let mut space_pack = unsigned();
        space_pack.sound = SoundRef {
            code: 4,
            default_id: 0,
            space_id: RoomOperationId::from_bytes([8; 32]),
        };
        assert!(space_pack.validate_shape().is_ok());
        assert!(
            decode_canonical_body::<SoundboardPlayUnsigned>(
                &encode_canonical_body(&space_pack).unwrap()
            )
            .is_ok()
        );
    }
}
