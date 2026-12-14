//! "My sounds": a person's own soundboard library, playable in every call they join.
//!
//! The library is one account-core record (`PERSONAL_SOUNDS`), device-signed and latest-state:
//! the newest record of any of the account's devices is the library, so a sound added on one
//! device reaches the others through own-account sync. Each entry names its clip by content
//! (the same [`RoomSoundClipRef`] a Space sound uses: BLAKE3 of the Ogg Opus bytes, its length
//! and duration); the clip itself never rides the record. A device that lacks a clip fetches it
//! by hash from a device that holds it.
//!
//! A play of a personal sound names the personal pack and carries a [`PersonalSoundPlayRef`]
//! in the play's extension region (field 2): the clip reference, the name and the emoji, so a
//! listener can show the sound and fetch the clip from the player's device. The sound belongs
//! to the play's signed sender account.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::BoundedVec,
    codec::{CanonicalBody, CanonicalShapeError, extensions, private},
    limits::{
        PERSONAL_SOUND_LIBRARY_BODY_BYTES, PERSONAL_SOUND_LIBRARY_MAX, SMALL_EXTENSION_BYTES,
    },
    room_scoped_control::{RoomSoundClipRef, RoomSoundEmoji, RoomSoundName},
    wire::WireVersion,
};

/// One sound of the library.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonalSound {
    pub clip: RoomSoundClipRef,
    pub name: RoomSoundName,
    pub emoji: Option<RoomSoundEmoji>,
    /// When the person added it, in Unix milliseconds; the library keeps this order.
    pub added_at_ms: u64,
}

impl PersonalSound {
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.clip
            .validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid personal sound clip"))?;
        self.name
            .validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid personal sound name"))?;
        if let Some(emoji) = &self.emoji {
            emoji
                .validate_shape()
                .map_err(|_| CanonicalShapeError::new("invalid personal sound emoji"))?;
        }
        Ok(())
    }
}

extensions! {
    /// P-FORWARD-COMPAT: fields the library record gains later. Even fields only.
    pub struct PersonalSoundLibraryExt {}
}

/// The account's library: at most [`PERSONAL_SOUND_LIBRARY_MAX`] sounds, each clip once.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonalSoundLibrary {
    pub version: WireVersion,
    pub sounds: BoundedVec<PersonalSound, PERSONAL_SOUND_LIBRARY_MAX>,
    pub ext: PersonalSoundLibraryExt,
}

impl PersonalSoundLibrary {
    /// An empty library.
    #[must_use]
    pub fn empty() -> Self {
        Self {
            version: WireVersion::new(),
            sounds: BoundedVec::default(),
            ext: PersonalSoundLibraryExt::default(),
        }
    }

    /// The sound whose clip hashes to `clip_hash`, if the library holds it.
    #[must_use]
    pub fn sound(&self, clip_hash: &[u8; 32]) -> Option<&PersonalSound> {
        self.sounds
            .as_slice()
            .iter()
            .find(|sound| &sound.clip.blob_hash == clip_hash)
    }
}

impl private::Sealed for PersonalSoundLibrary {}
impl CanonicalBody for PersonalSoundLibrary {
    const BODY_NAME: &'static str = "personal-sound-library-v1";
    /// bound: live -- a live set; removing a sound frees its place.
    const MAX_BODY_BYTES: usize = PERSONAL_SOUND_LIBRARY_BODY_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        let mut seen = std::collections::BTreeSet::new();
        for sound in self.sounds.as_slice() {
            sound.validate_shape()?;
            if !seen.insert(sound.clip.blob_hash) {
                return Err(CanonicalShapeError::new(
                    "personal sound library repeats a clip",
                ));
            }
        }
        Ok(())
    }
}

/// What a play of a personal sound carries (the play's extension field 2): the clip by
/// content, so a listener can fetch and check it, and the name and emoji to show.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonalSoundPlayRef {
    pub clip: RoomSoundClipRef,
    pub name: RoomSoundName,
    pub emoji: Option<RoomSoundEmoji>,
}

impl PersonalSoundPlayRef {
    /// The reference a play of library sound `sound` carries.
    #[must_use]
    pub fn of(sound: &PersonalSound) -> Self {
        Self {
            clip: sound.clip,
            name: sound.name.clone(),
            emoji: sound.emoji.clone(),
        }
    }

    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.clip
            .validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid personal sound clip"))?;
        self.name
            .validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid personal sound name"))?;
        if let Some(emoji) = &self.emoji {
            emoji
                .validate_shape()
                .map_err(|_| CanonicalShapeError::new("invalid personal sound emoji"))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        codec::{decode_canonical_body, encode_canonical_body},
        room_scoped_control::RoomSoundFormat,
    };

    fn clip(marker: u8) -> RoomSoundClipRef {
        RoomSoundClipRef {
            version: WireVersion::new(),
            format: RoomSoundFormat::OGG_OPUS,
            blob_hash: [marker; 32],
            bytes: 1_000,
            duration_ms: 1_500,
        }
    }

    fn sound(marker: u8) -> PersonalSound {
        PersonalSound {
            clip: clip(marker),
            name: RoomSoundName::new("Gong".to_owned()).unwrap(),
            emoji: None,
            added_at_ms: 7,
        }
    }

    /// Golden vector: version 1, one sound (its clip reference, a four-byte name, no emoji and
    /// a one-byte time), and an empty extension region.
    #[test]
    fn library_golden_vector_is_pinned() {
        let library = PersonalSoundLibrary {
            version: WireVersion::new(),
            sounds: BoundedVec::new(vec![sound(1)]).unwrap(),
            ext: PersonalSoundLibraryExt::default(),
        };
        let mut golden = vec![1, 1];
        golden.extend([1, 1]);
        golden.extend([1; 32]);
        golden.extend([0xe8, 0x07, 0xdc, 0x0b]);
        golden.extend([4, b'G', b'o', b'n', b'g']);
        golden.extend([0, 7]);
        assert_eq!(encode_canonical_body(&library).unwrap(), golden);
        assert_eq!(
            decode_canonical_body::<PersonalSoundLibrary>(&golden).unwrap(),
            library
        );
    }

    #[test]
    fn a_library_holds_each_clip_once() {
        let mut library = PersonalSoundLibrary::empty();
        library.sounds = BoundedVec::new(vec![sound(1), sound(1)]).unwrap();
        assert!(encode_canonical_body(&library).is_err());
        library.sounds = BoundedVec::new(vec![sound(1), sound(2)]).unwrap();
        assert!(encode_canonical_body(&library).is_ok());
        assert_eq!(library.sound(&[2; 32]).unwrap().clip, clip(2));
        assert!(library.sound(&[3; 32]).is_none());
    }

    /// A full library of the longest names and emoji fits the account operation it rides.
    #[test]
    fn a_full_library_fits_its_bound() {
        let name = "n".repeat(crate::limits::ROOM_SOUND_NAME_BYTES);
        let sounds = (0..PERSONAL_SOUND_LIBRARY_MAX)
            .map(|index| PersonalSound {
                clip: RoomSoundClipRef {
                    blob_hash: {
                        let mut hash = [1; 32];
                        hash[..8].copy_from_slice(&(index as u64).to_le_bytes());
                        hash
                    },
                    bytes: crate::limits::SOUND_CLIP_MAX_BYTES,
                    duration_ms: crate::limits::SOUND_CLIP_MAX_MS,
                    ..clip(1)
                },
                name: RoomSoundName::new(name.clone()).unwrap(),
                emoji: Some(
                    RoomSoundEmoji::new("\u{1F3F3}\u{FE0F}\u{200D}\u{1F308}".to_owned()).unwrap(),
                ),
                added_at_ms: u64::MAX,
            })
            .collect();
        let library = PersonalSoundLibrary {
            sounds: BoundedVec::new(sounds).unwrap(),
            ..PersonalSoundLibrary::empty()
        };
        let bytes = encode_canonical_body(&library).unwrap();
        assert!(bytes.len() <= PERSONAL_SOUND_LIBRARY_BODY_BYTES);
    }
}
