use super::*;
use crate::{
    limits::{
        ROOM_SOUND_CLIP_REF_BYTES, ROOM_SOUND_EMOJI_BYTES, ROOM_SOUND_NAME_BYTES,
        SOUND_CLIP_MAX_BYTES, SOUND_CLIP_MAX_MS, SOUND_CLIP_MIN_MS,
    },
    wire::open_u16_registry,
};
use unicode_segmentation::UnicodeSegmentation;

open_u16_registry!(
    /// A sound clip's container. Open: a newer author's format decodes, and
    /// the reference naming it is unusable to this build rather than
    /// malformed.
    RoomSoundFormat {
        OGG_OPUS = 1,
    }
);

/// A sound's display name: nonempty, trimmed and free of control characters,
/// at most [`ROOM_SOUND_NAME_BYTES`] UTF-8 bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RoomSoundName(BoundedString<ROOM_SOUND_NAME_BYTES>);

impl RoomSoundName {
    pub fn new(name: String) -> Result<Self, RoomScopedControlShapeError> {
        let name = Self(
            BoundedString::new(name).map_err(|_| RoomScopedControlShapeError::InvalidSoundName)?,
        );
        name.validate_shape()?;
        Ok(name)
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        let name = self.0.as_str();
        if name.is_empty() || name.trim() != name || name.chars().any(char::is_control) {
            return Err(RoomScopedControlShapeError::InvalidSoundName);
        }
        Ok(())
    }
}

impl private::Sealed for RoomSoundName {}
impl CanonicalBody for RoomSoundName {
    const BODY_NAME: &'static str = "RoomSoundName";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = 2 + ROOM_SOUND_NAME_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomSoundName::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid RoomSoundName"))
    }
}

/// A sound's emoji: one visible grapheme, trimmed and free of control
/// characters, at most [`ROOM_SOUND_EMOJI_BYTES`] UTF-8 bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RoomSoundEmoji(BoundedString<ROOM_SOUND_EMOJI_BYTES>);

impl RoomSoundEmoji {
    pub fn new(emoji: String) -> Result<Self, RoomScopedControlShapeError> {
        let emoji = Self(
            BoundedString::new(emoji)
                .map_err(|_| RoomScopedControlShapeError::InvalidSoundEmoji)?,
        );
        emoji.validate_shape()?;
        Ok(emoji)
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        let emoji = self.0.as_str();
        if emoji.is_empty()
            || emoji.trim() != emoji
            || emoji.chars().any(char::is_control)
            || emoji.graphemes(true).count() != 1
        {
            return Err(RoomScopedControlShapeError::InvalidSoundEmoji);
        }
        Ok(())
    }
}

impl private::Sealed for RoomSoundEmoji {}
impl CanonicalBody for RoomSoundEmoji {
    const BODY_NAME: &'static str = "RoomSoundEmoji";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = 1 + ROOM_SOUND_EMOJI_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomSoundEmoji::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid RoomSoundEmoji"))
    }
}

/// What a live sound names as its clip: the content-addressed Ogg Opus blob
/// and the real content length. The blob itself is never part of the signed
/// record.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomSoundClipRef {
    pub version: WireVersion,
    pub format: RoomSoundFormat,
    pub blob_hash: [u8; 32],
    pub bytes: u32,
    pub duration_ms: u16,
}

impl RoomSoundClipRef {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if !self.format.is_known() {
            return Err(RoomScopedControlShapeError::UnknownKind(self.format.code()));
        }
        if self.blob_hash == [0; 32] {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        if !(1..=SOUND_CLIP_MAX_BYTES).contains(&self.bytes) {
            return Err(RoomScopedControlShapeError::InvalidSoundClip);
        }
        if !(SOUND_CLIP_MIN_MS..=SOUND_CLIP_MAX_MS).contains(&self.duration_ms) {
            return Err(RoomScopedControlShapeError::InvalidSoundClip);
        }
        Ok(())
    }
}

impl private::Sealed for RoomSoundClipRef {}
impl CanonicalBody for RoomSoundClipRef {
    const BODY_NAME: &'static str = "room-sound-clip-ref-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = ROOM_SOUND_CLIP_REF_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomSoundClipRef::validate_shape(self)
            .map_err(|error| control_shape_error(error, "invalid room-sound-clip-ref-v1"))
    }
}

/// Adds a sound to a Space's pack. The operation's own id is the sound id,
/// exactly as a role's `ROLE_DEFINED` operation is its role id; the author is
/// the uploader.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomSpaceSoundAddedAction {
    pub version: WireVersion,
    pub name: RoomSoundName,
    pub emoji: Option<RoomSoundEmoji>,
    pub clip: RoomSoundClipRef,
    pub ext: OpaqueExtensions,
}

impl RoomSpaceSoundAddedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        self.name.validate_shape()?;
        if let Some(emoji) = &self.emoji {
            emoji.validate_shape()?;
        }
        self.clip.validate_shape()
    }
}

/// Renames a live sound or changes its emoji. The clip is immutable; a new
/// clip is a remove plus an add.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomSpaceSoundUpdatedAction {
    pub version: WireVersion,
    /// The sound's `SPACE_SOUND_ADDED` operation.
    pub sound_id: RoomOperationId,
    pub name: RoomSoundName,
    pub emoji: Option<RoomSoundEmoji>,
    pub ext: OpaqueExtensions,
}

impl RoomSpaceSoundUpdatedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.sound_id.as_bytes() == &[0; 32] {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        self.name.validate_shape()?;
        if let Some(emoji) = &self.emoji {
            emoji.validate_shape()?;
        }
        Ok(())
    }
}

/// Removes a sound from a Space's pack, terminal for that sound id.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomSpaceSoundRemovedAction {
    pub version: WireVersion,
    pub sound_id: RoomOperationId,
    pub ext: OpaqueExtensions,
}

impl RoomSpaceSoundRemovedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.sound_id.as_bytes() == &[0; 32] {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        Ok(())
    }
}

/// Whether a Space's members may play their own "My sounds" in its voice
/// channels. One latest-state record for the whole Space: the newest wins,
/// and a Space without one allows them, so no existing Space needs a record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpacePersonalSoundsSet {
    pub version: WireVersion,
    pub allowed: bool,
    pub ext: OpaqueExtensions,
}

impl SpacePersonalSoundsSet {
    /// Either value of the flag is well formed; nothing further to reject.
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        Ok(())
    }
}
