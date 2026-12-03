//! Sticker markers: the small identity a sticker message carries beside its
//! normal attachment.
//!
//! A sticker's bytes are an ordinary encrypted attachment; the marker only
//! names the canonical WebP's identity -- a still one, or an animated one
//! within the frame bounds below -- so the same picture stays one
//! sticker across channels, DMs and key epochs, and so a receiver can verify
//! the bytes it decrypted before rendering them as a sticker. An absent or
//! invalid marker, a mismatched hash or a badly sized attachment falls back to
//! the normal attachment view.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::BoundedString,
    codec::{ExtensionRegion, extensions},
    ids::{AccountId, RoomOperationId},
};

/// A sticker title's byte bound.
pub const STICKER_TITLE_BYTES: usize = 64;

/// The largest width or height a sticker may claim, and the size the import
/// pipeline fits an image inside.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const STICKER_MAX_DIMENSION: u16 = 320;

/// The largest canonical WebP a sticker may be.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const STICKER_MAX_BYTES: u64 = 512 * 1024;

/// The most frames an animated sticker may have.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const STICKER_MAX_FRAMES: u32 = 60;

/// The longest one loop of an animated sticker may run, in milliseconds.
///
/// bound: object -- one time window or age; nothing accumulates.
pub const STICKER_MAX_DURATION_MS: u32 = 3_000;

/// The shortest time one frame of an animated sticker may show, in
/// milliseconds: at most 50 frames a second, never a zero-delay busy loop.
pub const STICKER_MIN_FRAME_MS: u32 = 20;

/// A sticker's title, at most 64 bytes, with control characters replaced by
/// spaces when it is built from a user's file name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StickerTitle(BoundedString<STICKER_TITLE_BYTES>);

impl StickerTitle {
    /// Replaces every control character with a space and truncates to the byte
    /// bound on a character boundary.
    #[must_use]
    pub fn sanitized(title: &str) -> Self {
        let mut cleaned = title
            .chars()
            .map(|character| {
                if character.is_control() {
                    ' '
                } else {
                    character
                }
            })
            .collect::<String>();
        while cleaned.len() > STICKER_TITLE_BYTES {
            cleaned.pop();
        }
        Self(BoundedString::new(cleaned).expect("a title cut to the bound fits it"))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

/// A public sticker pack's id, chosen at random by its author: unique per
/// author, never meaningful on its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct StickerPackId(pub [u8; 16]);

/// The public pack a sticker was sent from: who published it, which of their
/// packs, and BLAKE3 of the signed manifest the sender holds
/// ([`crate::sticker_pack::StickerPackManifest`]), so a reader can fetch and
/// verify exactly that manifest. It reveals only the author's account, which
/// the sender already shares with the reader; a sender never attaches one for
/// a private pack.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StickerPackRef {
    pub author: AccountId,
    pub pack_id: StickerPackId,
    pub manifest: [u8; 32],
}

extensions! {
    /// P-FORWARD-COMPAT: the fields a sticker marker gained after its core.
    pub struct StickerMarkerExt {
        /// The public pack the sticker was sent from. Even: a reader that
        /// does not know it shows the sticker without its pack.
        2 => pack: StickerPackRef,
    }
}

/// The largest encoded [`StickerMarkerExt`]: the pack reference (1-byte
/// field, 1-byte length, 32 + 16 + 32) with room for later fields, its
/// length prefix included.
pub const STICKER_MARKER_EXTENSION_BYTES: usize = 160;

/// The identity a sticker message carries beside its one attachment.
///
/// `sticker_id` is BLAKE3 of the canonical WebP plaintext, so it survives a
/// re-encryption: the same sticker sent in a DM and in several Space channels
/// keeps one identity while each context has its own ciphertext. `pack_item`
/// is provenance only -- the expressions-channel message the sticker came
/// from, when it came from a Space pack -- and is never fetched through.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StickerMarker {
    pub title: StickerTitle,
    pub width: u16,
    pub height: u16,
    pub sticker_id: [u8; 32],
    pub pack_item: Option<RoomOperationId>,
    pub ext: StickerMarkerExt,
}

impl StickerMarker {
    /// Checks what a marker alone can: a bounded title, nonzero dimensions
    /// inside the sticker bound, and a nonzero identity.
    pub fn validate(&self) -> Result<(), StickerMarkerError> {
        if self.title.as_str().chars().any(char::is_control) {
            return Err(StickerMarkerError::Title);
        }
        if self.width == 0
            || self.height == 0
            || self.width > STICKER_MAX_DIMENSION
            || self.height > STICKER_MAX_DIMENSION
        {
            return Err(StickerMarkerError::Dimensions);
        }
        if self.sticker_id == [0; 32] {
            return Err(StickerMarkerError::Identity);
        }
        if self
            .pack_item
            .is_some_and(|pack_item| pack_item.as_bytes() == &[0; 32])
        {
            return Err(StickerMarkerError::PackItem);
        }
        if self.ext.encoded_len() > STICKER_MARKER_EXTENSION_BYTES {
            return Err(StickerMarkerError::Extension);
        }
        if let Some(field) = self.ext.unknown_critical() {
            return Err(StickerMarkerError::Unknown(field));
        }
        if self.ext.pack.is_some_and(|pack| {
            pack.author.as_bytes() == &[0; 32]
                || pack.pack_id.0 == [0; 16]
                || pack.manifest == [0; 32]
        }) {
            return Err(StickerMarkerError::PackRef);
        }
        Ok(())
    }
}

/// Why a sticker marker is not usable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum StickerMarkerError {
    #[error("sticker title has a control character")]
    Title,
    #[error("sticker dimensions are out of bounds")]
    Dimensions,
    #[error("sticker identity is zero")]
    Identity,
    #[error("sticker pack item names no operation")]
    PackItem,
    #[error("sticker pack reference names no author, pack or manifest")]
    PackRef,
    #[error("sticker marker extension region is over its bound")]
    Extension,
    #[error("sticker marker has critical field {0} this build does not know")]
    Unknown(u16),
}
