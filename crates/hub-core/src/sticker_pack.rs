//! Public sticker pack manifests: what "Add pack" fetches and copies.
//!
//! A manifest is a signed, content-addressed list of a pack's stickers. Its
//! author's device signs it under
//! [`crate::domains::SignatureDomain::StickerPackManifest`]; its identity is
//! BLAKE3 of the whole signed canonical body ([`StickerPackManifest::hash`]),
//! which a sticker's [`crate::sticker::StickerPackRef`] names. Each sticker is
//! named by BLAKE3 of its canonical WebP, so its bytes can come from any peer
//! that holds them and are still verified. Everything is bounded: the
//! manifest's bytes, its sticker count, and the declared size of every
//! sticker and of the whole pack. Signatures are `hub_crypto`'s to check;
//! that the signing device belongs to the author account is the caller's,
//! from the governance it already holds.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, ExtensionRegion, OpaqueExtensions,
        WireBody, encode_canonical_body, private,
    },
    ids::{AccountId, DeviceId},
    limits::FRAME_EXTENSION_BYTES,
    message::MessageType,
    sticker::{STICKER_MAX_BYTES, STICKER_MAX_DIMENSION, StickerPackId, StickerTitle},
    wire::{Ed25519Signature, WireVersion},
};

/// The most stickers one pack lists.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const STICKER_PACK_MAX_STICKERS: usize = 120;
/// A pack title's byte bound.
pub const STICKER_PACK_TITLE_BYTES: usize = 64;
/// One sticker's emoji keywords, at most this many bytes.
pub const STICKER_KEYWORDS_BYTES: usize = 32;
/// The most bytes all of a pack's stickers may declare together.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const STICKER_PACK_MAX_TOTAL_BYTES: u64 = 30 * 1024 * 1024;
/// The manifest's extension region cap, its length prefix included.
pub const STICKER_PACK_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;

/// One entry's worst case: id (32), title (1 + 64), keywords (1 + 32),
/// width and height (3 + 3), bytes (5).
const STICKER_PACK_ENTRY_BYTES: usize = 32 + 65 + 33 + 6 + 5;

/// The unsigned manifest's worst case: version (1), account (32), device
/// (32), generation (5), pack id (16), revision (10), title (1 + 64), cover
/// (1 + 32), the stickers (1-byte count varint at 120, and 120 entries) and
/// the extension region.
pub const STICKER_PACK_MANIFEST_UNSIGNED_BYTES: usize = 1
    + 32
    + 32
    + 5
    + 16
    + 10
    + 1
    + STICKER_PACK_TITLE_BYTES
    + 1
    + 32
    + 1
    + STICKER_PACK_MAX_STICKERS * STICKER_PACK_ENTRY_BYTES
    + STICKER_PACK_EXTENSION_BYTES;

/// The signed manifest's worst case: version (1), the unsigned body and the
/// signature (64).
pub const STICKER_PACK_MANIFEST_BYTES: usize = 1 + STICKER_PACK_MANIFEST_UNSIGNED_BYTES + 64;

const _: () = assert!(
    STICKER_PACK_MANIFEST_BYTES <= crate::limits::CONTENT_CONTROL_BODY_BYTES,
    "a manifest fits its signature transcript"
);

pub type StickerPackTitle = BoundedString<STICKER_PACK_TITLE_BYTES>;
pub type StickerKeywords = BoundedString<STICKER_KEYWORDS_BYTES>;

/// One sticker of a pack.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StickerPackEntry {
    /// BLAKE3 of the sticker's canonical WebP.
    pub sticker_id: [u8; 32],
    pub title: StickerTitle,
    /// Emoji the sticker matches in a search, as typed.
    pub keywords: StickerKeywords,
    pub width: u16,
    pub height: u16,
    /// The canonical WebP's length, which a fetch holds the bytes to.
    pub bytes: u32,
}

/// What the author's device signs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StickerPackManifestUnsigned {
    pub version: WireVersion,
    pub author_account_id: AccountId,
    pub author_device_id: DeviceId,
    pub author_device_generation: u32,
    pub pack_id: StickerPackId,
    /// Strictly increasing per pack: a reader keeps the highest it has seen.
    pub revision: u64,
    pub title: StickerPackTitle,
    /// One of the stickers, shown as the pack's cover.
    pub cover: Option<[u8; 32]>,
    pub stickers: BoundedVec<StickerPackEntry, STICKER_PACK_MAX_STICKERS>,
    pub ext: OpaqueExtensions,
}

/// Why a manifest is not usable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum StickerPackShapeError {
    #[error("sticker pack manifest names a zero identifier")]
    ZeroIdentifier,
    #[error("sticker pack manifest device generation is zero")]
    ZeroGeneration,
    #[error("sticker pack manifest lists no stickers")]
    Empty,
    #[error("sticker pack manifest lists a sticker twice")]
    Duplicate,
    #[error("sticker pack manifest sticker is out of the sticker bounds")]
    StickerBounds,
    #[error("sticker pack manifest declares more than the pack byte bound")]
    TotalBytes,
    #[error("sticker pack manifest cover is not one of its stickers")]
    Cover,
    #[error("sticker pack manifest has a control character in a text field")]
    Text,
    #[error("sticker pack manifest signature is zero")]
    Signature,
}

impl StickerPackManifestUnsigned {
    pub fn validate_shape(&self) -> Result<(), StickerPackShapeError> {
        if self.author_account_id.as_bytes() == &[0; 32]
            || self.author_device_id.as_bytes() == &[0; 32]
            || self.pack_id.0 == [0; 16]
        {
            return Err(StickerPackShapeError::ZeroIdentifier);
        }
        if self.author_device_generation == 0 {
            return Err(StickerPackShapeError::ZeroGeneration);
        }
        if self.title.as_str().chars().any(char::is_control) {
            return Err(StickerPackShapeError::Text);
        }
        let stickers = self.stickers.as_slice();
        if stickers.is_empty() {
            return Err(StickerPackShapeError::Empty);
        }
        let mut seen = std::collections::HashSet::with_capacity(stickers.len());
        let mut total = 0_u64;
        for entry in stickers {
            if !seen.insert(entry.sticker_id) || entry.sticker_id == [0; 32] {
                return Err(StickerPackShapeError::Duplicate);
            }
            if entry.width == 0
                || entry.height == 0
                || entry.width > STICKER_MAX_DIMENSION
                || entry.height > STICKER_MAX_DIMENSION
                || entry.bytes == 0
                || u64::from(entry.bytes) > STICKER_MAX_BYTES
            {
                return Err(StickerPackShapeError::StickerBounds);
            }
            if entry.title.as_str().chars().any(char::is_control)
                || entry.keywords.as_str().chars().any(char::is_control)
            {
                return Err(StickerPackShapeError::Text);
            }
            total += u64::from(entry.bytes);
        }
        if total > STICKER_PACK_MAX_TOTAL_BYTES {
            return Err(StickerPackShapeError::TotalBytes);
        }
        if self.cover.is_some_and(|cover| !seen.contains(&cover)) {
            return Err(StickerPackShapeError::Cover);
        }
        Ok(())
    }
}

/// One signed manifest, as a reader fetches and keeps it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StickerPackManifest {
    pub version: WireVersion,
    pub unsigned: StickerPackManifestUnsigned,
    pub device_signature: Ed25519Signature,
}

impl StickerPackManifest {
    pub fn validate_shape(&self) -> Result<(), StickerPackShapeError> {
        self.unsigned.validate_shape()?;
        if self.device_signature.as_bytes() == &[0; 64] {
            return Err(StickerPackShapeError::Signature);
        }
        Ok(())
    }

    /// The manifest's identity: BLAKE3 of its signed canonical body, the
    /// value a [`crate::sticker::StickerPackRef`] carries.
    pub fn hash(&self) -> Result<[u8; 32], CanonicalWireError> {
        Ok(*blake3::hash(&encode_canonical_body(self)?).as_bytes())
    }
}

fn sticker_pack_shape_error(_: StickerPackShapeError) -> CanonicalShapeError {
    CanonicalShapeError::new("invalid sticker pack manifest")
}

crate::codec::canonical_body!(
    StickerPackManifestUnsigned,
    "sticker-pack-manifest-unsigned-v1",
    STICKER_PACK_MANIFEST_UNSIGNED_BYTES,
    StickerPackManifestUnsigned::validate_shape => sticker_pack_shape_error;
    ext = STICKER_PACK_EXTENSION_BYTES
);
crate::codec::canonical_body!(
    StickerPackManifest,
    "sticker-pack-manifest-v1",
    STICKER_PACK_MANIFEST_BYTES,
    StickerPackManifest::validate_shape => sticker_pack_shape_error;
    nested = |value: &StickerPackManifest| crate::codec::validate_nested_body(&value.unsigned)
);

/// What a public pack item request asks for. An open kind: a code this
/// build does not know is refused as unknown, never malformed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StickerPackItemKind(pub u16);

impl StickerPackItemKind {
    /// A signed manifest, by BLAKE3 of its canonical bytes.
    pub const MANIFEST: Self = Self(1);
    /// A sticker's canonical WebP, by its sticker id.
    pub const STICKER: Self = Self(2);
    /// A personal sound's Ogg Opus clip ("My sounds"), by its BLAKE3 hash: served only by a
    /// device whose account's library holds it.
    pub const PERSONAL_SOUND: Self = Self(3);
}

/// The largest item a holder serves: a manifest or a sticker.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const STICKER_PACK_ITEM_MAX_BYTES: usize =
    if STICKER_PACK_MANIFEST_BYTES > STICKER_MAX_BYTES as usize {
        STICKER_PACK_MANIFEST_BYTES
    } else {
        STICKER_MAX_BYTES as usize
    };

/// The request's worst case: version (1), kind (3), hash (32) and the
/// extension region.
pub const STICKER_PACK_REQUEST_BODY_BYTES: usize = 1 + 3 + 32 + FRAME_EXTENSION_BYTES;
/// The response's worst case: version (1), the item (1 + 3-byte varint +
/// the item) and the extension region.
pub const STICKER_PACK_RESPONSE_BODY_BYTES: usize =
    1 + 1 + 3 + STICKER_PACK_ITEM_MAX_BYTES + FRAME_EXTENSION_BYTES;

/// One public pack item, asked by its hash alone: the request names no
/// conversation, Space or sender.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StickerPackRequest {
    pub version: WireVersion,
    pub kind: StickerPackItemKind,
    pub hash: [u8; 32],
    pub ext: OpaqueExtensions,
}

/// The item's bytes when the holder serves it, else none. The requester
/// re-hashes them; nothing here is trusted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StickerPackResponse {
    pub version: WireVersion,
    pub item: Option<BoundedBytes<STICKER_PACK_ITEM_MAX_BYTES>>,
    pub ext: OpaqueExtensions,
}

impl private::Sealed for StickerPackRequest {}
impl CanonicalBody for StickerPackRequest {
    const BODY_NAME: &'static str = "sticker-pack-request-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = STICKER_PACK_REQUEST_BODY_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = FRAME_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.kind != StickerPackItemKind::MANIFEST
            && self.kind != StickerPackItemKind::STICKER
            && self.kind != StickerPackItemKind::PERSONAL_SOUND
        {
            return Err(CanonicalShapeError::unknown(self.kind.0));
        }
        if self.hash == [0; 32] {
            return Err(CanonicalShapeError::new(
                "sticker pack request names no item",
            ));
        }
        Ok(())
    }
}
impl WireBody for StickerPackRequest {
    const MESSAGE_TYPE: MessageType = MessageType::StickerPackRequest;
}

impl private::Sealed for StickerPackResponse {}
impl CanonicalBody for StickerPackResponse {
    const BODY_NAME: &'static str = "sticker-pack-response-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = STICKER_PACK_RESPONSE_BODY_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = FRAME_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self
            .item
            .as_ref()
            .is_some_and(|item| item.as_slice().is_empty())
        {
            return Err(CanonicalShapeError::new(
                "sticker pack response item is empty",
            ));
        }
        Ok(())
    }
}
impl WireBody for StickerPackResponse {
    const MESSAGE_TYPE: MessageType = MessageType::StickerPackResponse;
}
