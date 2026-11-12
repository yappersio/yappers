//! Framed message plaintext: text plus attachment references (ADR 0055 plan
//! slice S23, owner decision 21).
//!
//! Before this slice, a `MESSAGE_CREATED`/`MESSAGE_EDITED` channel object's
//! encrypted plaintext was the canonical identity prefix
//! (`channel_object::ChannelObjectIdentity`) followed by bare UTF-8 text.
//! Decision 21 frames the part *after* that prefix instead:
//! [`ChannelMessagePayload`] carries the text and a bounded list of
//! [`ChannelMessageAttachmentReference`]s, each binding one attachment's own
//! immutable `ATTACHMENT` channel-object publication without ever letting its
//! file name, media type or size travel outside the message key.
//!
//! This module only defines the body's shape. It decodes nothing from a
//! `SignedRoomScopedOperation` -- unlike `channel_publication`/
//! `channel_tombstone`, this body never *is* a scoped operation's own
//! `operation_body`; it lives inside the encrypted payload a channel object's
//! commitment merely hashes, so only the layer that has decrypted that
//! payload ever has bytes to hand `decode_canonical_body` here. It also
//! establishes no authority, key possession or attachment-origin admission:
//! see `hub_room::scoped_space::authorize_attachment` and
//! `ScopedSpaceState::attachment_origin` for the admission half of this
//! slice, and that function's doc comment for exactly which questions about
//! a reference stay unanswered on purpose until decryption.
//!
//! # Replies (test round 1, T20)
//!
//! A message may answer an earlier one: [`ChannelMessageBody`] is the
//! payload followed, only when the message is a reply, by one
//! [`ChannelMessageReplyReference`] naming the replied-to message's create
//! operation in the same channel. The reference is a trailing extension, not
//! a payload field, so a message without one encodes to exactly the bytes of
//! its bare [`ChannelMessagePayload`]. Like the attachment
//! references, the reference stays inside the encrypted body; which channel
//! its target lies in is checked where it can be, by the author before it
//! signs and by each reader against what it holds, never by admission.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedString, BoundedVec},
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, decode_canonical_body,
        encode_canonical_body, private,
    },
    content::{
        CONTENT_AEAD_TAG_BYTES, CONTENT_CONTAINER_PREFIX_BYTES, ContentFileName,
        content_chunk_count,
    },
    ids::{CiphertextBlobHash, ContentId, RoomOperationId},
    limits::{CHANNEL_MESSAGE_EXTENSION_BYTES, CHANNEL_OBJECT_PLAINTEXT_BYTES},
    wire::{ContentType, WireVersion},
};

/// One encoded [`ChannelMessageAttachmentReference`]'s exact worst case:
/// `version` (1, a fixed `WireVersion`) + `origin_operation_id` (32, fixed
/// array) + `content_id` (32, fixed array) + `ciphertext_blob_hash` (32,
/// fixed array) + `ciphertext_bytes` (a `u64` Postcard varint, 6 bytes at
/// its ceiling -- see `ChannelMessageAttachmentReference::validate_shape`,
/// whose exact-arithmetic check ties it to `plaintext_bytes` and so to the
/// same `crate::content` container ceiling) + `plaintext_bytes` (a `u64`
/// varint, 6 bytes at `crate::content::CONTENT_MAX_PLAINTEXT_BYTES`) +
/// `file_name` (`ContentFileName`: a 2-byte Postcard string-length varint at
/// its own 255-byte ceiling, plus the 255 bytes themselves) + `media_type`
/// (`ContentType`: a 1-byte length varint at its own 127-byte ceiling, plus
/// the 127 bytes themselves). 1+32+32+32+6+6+(2+255)+(1+127) = 494.
pub const CHANNEL_MESSAGE_ATTACHMENT_REFERENCE_BYTES: usize = 494;

/// Per-message attachment-reference count ceiling. Matches the pre-ADR-0055
/// `limits::ROOM_ATTACHMENT_REFS` product choice -- a chat message
/// rarely wants more attachments than a typical single album/gallery share
/// -- re-derived independently here rather than importing that constant:
/// this type belongs to the ADR 0055 scoped protocol this slice is building,
/// not the plaintext `RoomMessageAction` world owner decision 21 supersedes,
/// and the two bounds' lifecycles should not be coupled.
pub const CHANNEL_MESSAGE_ATTACHMENT_REFS: usize = 8;

/// The largest a message's own text may be in UTF-8 bytes: 4,000 characters
/// of four bytes each ([`crate::limits::MESSAGE_TEXT_CHARS`]) fit in full, so
/// the character limit is the only one a user ever meets.
pub const CHANNEL_MESSAGE_TEXT_BYTES: usize = 16_000;
const _: () = assert!(
    4 * crate::limits::MESSAGE_TEXT_CHARS <= CHANNEL_MESSAGE_TEXT_BYTES
        && CHANNEL_MESSAGE_TEXT_BYTES < 1 << 14,
    "the most characters fit, and the text's length is a two-byte varint"
);

/// [`ChannelMessagePayload`]'s exact worst case without its extension region:
/// `version` (1) + the `text` field's `Option` tag (1) + its two-byte length
/// varint and [`CHANNEL_MESSAGE_TEXT_BYTES`] + the `attachments` count (1,
/// at most 8) + [`CHANNEL_MESSAGE_ATTACHMENT_REFS`] references at
/// [`CHANNEL_MESSAGE_ATTACHMENT_REFERENCE_BYTES`] each. 1 + 1 + 2 + 16000 +
/// 1 + 3952 = 19957, checked by the `payload.maximum` wire vector.
pub const CHANNEL_MESSAGE_PAYLOAD_CORE_BYTES: usize = 1
    + 1
    + 2
    + CHANNEL_MESSAGE_TEXT_BYTES
    + 1
    + CHANNEL_MESSAGE_ATTACHMENT_REFS * CHANNEL_MESSAGE_ATTACHMENT_REFERENCE_BYTES;

/// [`ChannelMessagePayload`]'s own ceiling: its core worst case plus its whole
/// extension region ([`CHANNEL_MESSAGE_EXTENSION_BYTES`]), 24053.
pub const CHANNEL_MESSAGE_PAYLOAD_BYTES: usize =
    CHANNEL_MESSAGE_PAYLOAD_CORE_BYTES + CHANNEL_MESSAGE_EXTENSION_BYTES;

/// A reply reference's core size with its empty region omitted: version and target.
pub const CHANNEL_MESSAGE_REPLY_REFERENCE_BYTES: usize = 33;

/// A reply reference's extension region cap, its length prefix included.
pub const CHANNEL_MESSAGE_REPLY_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;

/// [`ChannelMessageBody`]'s ceiling: a payload and a reply reference, each at
/// its own worst case with a full region, 24342. Any message every body
/// bound admits therefore encodes; the channel object's plaintext
/// ([`CHANNEL_OBJECT_PLAINTEXT_BYTES`], 32 KiB) holds it with room to spare.
pub const CHANNEL_MESSAGE_BODY_BYTES: usize = CHANNEL_MESSAGE_PAYLOAD_BYTES
    + CHANNEL_MESSAGE_REPLY_REFERENCE_BYTES
    + CHANNEL_MESSAGE_REPLY_EXTENSION_BYTES;
const _: () = assert!(
    CHANNEL_MESSAGE_BODY_BYTES <= CHANNEL_OBJECT_PLAINTEXT_BYTES,
    "a full message body fits one channel object"
);

/// [`ChannelMessageBody`]'s own name in a [`CanonicalWireError`].
const CHANNEL_MESSAGE_BODY_NAME: &str = "channel-message-body-v1";

/// A message's own text, framed instead of bare UTF-8 (owner decision 21).
pub type ChannelMessageText = BoundedString<CHANNEL_MESSAGE_TEXT_BYTES>;

/// A message's bounded attachment-reference list.
pub type ChannelMessageAttachmentRefs =
    BoundedVec<ChannelMessageAttachmentReference, CHANNEL_MESSAGE_ATTACHMENT_REFS>;

/// A message's framed plaintext (owner decision 21): the canonical identity
/// prefix still comes first on the wire and is authenticated entirely
/// outside this type (see the module doc comment), so a value of this type
/// is only ever the bytes *after* that prefix.
///
/// `text` and `attachments` are never both empty -- see `validate_shape` --
/// so a message always carries something, exactly as the plaintext-UTF-8
/// predecessor this body replaces required non-empty text. `text` present
/// but an empty string is also rejected outright rather than treated as
/// "no text": `None` is the only canonical way to say that, so there is
/// never a second, redundant encoding of the same fact.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelMessagePayload {
    pub version: WireVersion,
    pub text: Option<ChannelMessageText>,
    pub attachments: ChannelMessageAttachmentRefs,
    pub ext: crate::codec::OpaqueExtensions,
}

/// One attachment's binding from inside a message's encrypted payload (owner
/// decision 21).
///
/// `origin_operation_id` binds the attachment's own immutable `ATTACHMENT`
/// channel-object publication -- resolving it against admitted state, and
/// confirming it really is an admitted attachment origin in this message's
/// own channel and still live, is
/// `hub_room::scoped_space::ScopedSpaceState::attachment_origin`'s job, not
/// this type's (see that function's doc comment for the exact boundary).
/// `content_id`, `ciphertext_blob_hash` and `ciphertext_bytes` are what a
/// reader needs to fetch and verify the blob -- `ciphertext_blob_hash` is
/// plain BLAKE3 of the ciphertext, the same hash iroh-blobs uses, so it
/// already names the blob without any separate commitment lookup.
/// `plaintext_bytes` is the real, decrypted file size a reader wants before
/// spending the work to decrypt it. `file_name` and `media_type` are the
/// only display facts decision 21 allows outside the origin publication
/// itself, and every field here stays inside this encrypted body -- none of
/// it is ever mirrored onto a signed carrier in plaintext (see the module
/// doc comment and `hub_room::scoped_space::authorize_attachment`'s doc
/// comment for why that would leak file names and sizes outside the message
/// key).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelMessageAttachmentReference {
    pub version: WireVersion,
    pub origin_operation_id: RoomOperationId,
    pub content_id: ContentId,
    pub ciphertext_blob_hash: CiphertextBlobHash,
    pub ciphertext_bytes: u64,
    pub plaintext_bytes: u64,
    pub file_name: ContentFileName,
    pub media_type: ContentType,
}

/// The message a reply answers (test round 1, T20): its `MESSAGE_CREATED`
/// operation id, in the reply's own channel. Only the create names a
/// message for good -- an edit's operation id changes with every edit -- so
/// a reply always points at the create, and a reader shows whatever that
/// message's current revision is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelMessageReplyReference {
    pub version: WireVersion,
    pub target_operation_id: RoomOperationId,
    pub ext: crate::codec::OpaqueExtensions,
}

/// A message's whole framed plaintext after the identity prefix (test round
/// 1, T20): its [`ChannelMessagePayload`], then its reply reference when it
/// is a reply. Not itself a [`CanonicalBody`]: its encoding is the two
/// canonical bodies back to back, the second left out entirely for a
/// message that answers nothing (see the module doc's "Replies"), which a
/// single Postcard struct could not express without an `Option` tag byte
/// every reply-less message would then carry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelMessageBody {
    pub payload: ChannelMessagePayload,
    pub reply_to: Option<ChannelMessageReplyReference>,
}

impl ChannelMessageBody {
    /// The payload's canonical bytes, followed by the reply reference's when
    /// there is one. Each part is held to its own bound, so the two together
    /// never exceed [`CHANNEL_MESSAGE_BODY_BYTES`].
    pub fn encode(&self) -> Result<Vec<u8>, CanonicalWireError> {
        let mut encoded = encode_canonical_body(&self.payload)?;
        if let Some(reply_to) = &self.reply_to {
            encoded.extend_from_slice(&encode_canonical_body(reply_to)?);
        }
        if encoded.len() > CHANNEL_MESSAGE_BODY_BYTES {
            return Err(CanonicalWireError::BodyTooLarge {
                body_name: CHANNEL_MESSAGE_BODY_NAME,
                actual: encoded.len(),
                max: CHANNEL_MESSAGE_BODY_BYTES,
            });
        }
        Ok(encoded)
    }

    /// Reads [`Self::encode`]'s output back: a canonical payload, then
    /// nothing or exactly one canonical reply reference. Every failure of
    /// either part -- framing, shape, a non-canonical encoding, bytes after
    /// the reference -- refuses the whole body, as it would a bare payload.
    pub fn decode(bytes: &[u8]) -> Result<Self, CanonicalWireError> {
        if bytes.len() > CHANNEL_MESSAGE_BODY_BYTES {
            return Err(CanonicalWireError::BodyTooLarge {
                body_name: CHANNEL_MESSAGE_BODY_NAME,
                actual: bytes.len(),
                max: CHANNEL_MESSAGE_BODY_BYTES,
            });
        }
        // Find the core boundary first: a canonical empty region is absent.
        // A reply starts with V1 (1); a nonempty region needs at least two
        // entry bytes, so a length prefix of 1 cannot name a valid region.
        let (_, mut rest) = postcard::take_from_bytes::<(
            WireVersion,
            Option<ChannelMessageText>,
            ChannelMessageAttachmentRefs,
        )>(bytes)
        .map_err(CanonicalWireError::Decode)?;
        if !rest.is_empty() && rest[0] != 1 {
            let (_, after) = postcard::take_from_bytes::<crate::codec::OpaqueExtensions>(rest)
                .map_err(CanonicalWireError::Decode)?;
            rest = after;
        }
        let (payload_bytes, reply_bytes) = bytes.split_at(bytes.len() - rest.len());
        let payload = decode_canonical_body::<ChannelMessagePayload>(payload_bytes)?;
        let reply_to = match reply_bytes {
            [] => None,
            reply_bytes => Some(decode_canonical_body(reply_bytes)?),
        };
        Ok(Self { payload, reply_to })
    }
}

impl ChannelMessageReplyReference {
    /// A zero target names no operation.
    pub fn validate_shape(&self) -> Result<(), ChannelMessagePayloadError> {
        if self.target_operation_id.as_bytes() == &[0; 32] {
            return Err(ChannelMessagePayloadError::InvalidReplyReference);
        }
        Ok(())
    }
}

impl ChannelMessagePayload {
    /// Shared character check for every admission and opening.
    pub fn validate_text(&self) -> Result<(), crate::bounded::LimitError> {
        if let Some(text) = &self.text {
            crate::bounded::check_characters(text.as_str(), crate::limits::MESSAGE_TEXT_CHARS)?;
        }
        Ok(())
    }

    pub fn validate_shape(&self) -> Result<(), ChannelMessagePayloadError> {
        self.validate_text()
            .map_err(|_| ChannelMessagePayloadError::InvalidText)?;
        match &self.text {
            Some(text) if text.as_str().is_empty() => {
                return Err(ChannelMessagePayloadError::InvalidText);
            }
            None if self.attachments.is_empty() => {
                return Err(ChannelMessagePayloadError::EmptyPayload);
            }
            _ => {}
        }
        for reference in self.attachments.as_slice() {
            reference.validate_shape()?;
        }
        Ok(())
    }
}

impl ChannelMessageAttachmentReference {
    /// Checks everything this type alone can check: non-zero identity
    /// selectors, a non-empty, control-character-free file name, and
    /// `ciphertext_bytes` matching `plaintext_bytes` under the exact
    /// arithmetic `crate::content`'s chunked container framing guarantees
    /// (`CONTENT_CONTAINER_PREFIX_BYTES` plus the plaintext plus one AEAD
    /// tag per chunk -- see `content_chunk_count`, which this reuses instead
    /// of restating, and which also rejects a `plaintext_bytes` above the
    /// container's own ceiling). `media_type` needs no separate check here:
    /// `ContentType` cannot be constructed, on the wire or in memory,
    /// holding anything other than a non-empty, bounded ASCII value -- see
    /// its own `Deserialize` impl.
    pub fn validate_shape(&self) -> Result<(), ChannelMessagePayloadError> {
        if self.origin_operation_id.as_bytes() == &[0; 32]
            || self.content_id.as_bytes() == &[0; 32]
            || self.ciphertext_blob_hash.as_bytes() == &[0; 32]
        {
            return Err(ChannelMessagePayloadError::InvalidAttachmentIdentity);
        }
        let name = self.file_name.as_str();
        if name.is_empty() || name.chars().any(|character| character.is_control()) {
            return Err(ChannelMessagePayloadError::InvalidAttachmentFileName);
        }
        if self.plaintext_bytes == 0 {
            return Err(ChannelMessagePayloadError::InvalidAttachmentSize);
        }
        let chunk_count = content_chunk_count(self.plaintext_bytes)
            .map_err(|_| ChannelMessagePayloadError::InvalidAttachmentSize)?;
        let expected_ciphertext_bytes = chunk_count
            .checked_mul(CONTENT_AEAD_TAG_BYTES as u64)
            .and_then(|tags| tags.checked_add(self.plaintext_bytes))
            .and_then(|sum| sum.checked_add(CONTENT_CONTAINER_PREFIX_BYTES as u64))
            .ok_or(ChannelMessagePayloadError::InvalidAttachmentSize)?;
        if self.ciphertext_bytes != expected_ciphertext_bytes {
            return Err(ChannelMessagePayloadError::InvalidAttachmentSize);
        }
        Ok(())
    }
}

impl private::Sealed for ChannelMessagePayload {}
impl CanonicalBody for ChannelMessagePayload {
    const MAX_EXTENSION_BYTES: usize = CHANNEL_MESSAGE_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    const BODY_NAME: &'static str = "channel-message-payload-v1";
    const MAX_BODY_BYTES: usize = CHANNEL_MESSAGE_PAYLOAD_BYTES;
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid channel message payload"))
    }
}

impl private::Sealed for ChannelMessageAttachmentReference {}
impl CanonicalBody for ChannelMessageAttachmentReference {
    const BODY_NAME: &'static str = "channel-message-attachment-reference-v1";
    const MAX_BODY_BYTES: usize = CHANNEL_MESSAGE_ATTACHMENT_REFERENCE_BYTES;
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid channel message attachment reference"))
    }
}

impl private::Sealed for ChannelMessageReplyReference {}
impl CanonicalBody for ChannelMessageReplyReference {
    const MAX_EXTENSION_BYTES: usize = CHANNEL_MESSAGE_REPLY_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    const BODY_NAME: &'static str = "channel-message-reply-reference-v1";
    const MAX_BODY_BYTES: usize =
        CHANNEL_MESSAGE_REPLY_REFERENCE_BYTES + CHANNEL_MESSAGE_REPLY_EXTENSION_BYTES;
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid channel message reply reference"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ChannelMessagePayloadError {
    #[error("channel message payload carries neither text nor any attachment reference")]
    EmptyPayload,
    #[error("channel message text is invalid")]
    InvalidText,
    #[error("channel message attachment reference identity is invalid")]
    InvalidAttachmentIdentity,
    #[error("channel message attachment file name is invalid")]
    InvalidAttachmentFileName,
    #[error("channel message attachment ciphertext/plaintext sizes are inconsistent")]
    InvalidAttachmentSize,
    #[error("channel message reply reference names no operation")]
    InvalidReplyReference,
}
