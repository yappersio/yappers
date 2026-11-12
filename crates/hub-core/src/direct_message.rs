//! Direct-message replies (test round 1, T20): the friend-packet content a DM
//! carries when it answers an earlier DM of the same conversation.
//!
//! A DM that answers nothing stays exactly what it always was: a generic
//! inline `text/plain; charset=utf-8` packet whose plaintext is the bare
//! UTF-8 text, so every DM sent before replies existed, and every one sent
//! without a reply since, is byte for byte unchanged. A reply travels under
//! its own content type, [`DIRECT_MESSAGE_REPLY_CONTENT_TYPE`], whose
//! plaintext is one canonical [`DirectMessageReply`]: the text plus the
//! delivery id of the DM it answers -- the id both ends archive a DM under
//! (`hub_store`'s message archive keys each record by it), so the sender's
//! and the recipient's copy of a conversation name the same message the same
//! way. Which conversation the target lies in is checked by the author
//! before it sends and by each reader against what it holds, never here.
//!
//! A DM that carries files (test round 1, T29h) travels under
//! [`DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE`], whose plaintext is one
//! canonical [`DirectMessageAttachments`]: an optional caption, the DM it
//! answers if any, and one [`DirectMessageAttachment`] per file. Each names
//! the file's encrypted container (content id, ciphertext hash and size), the
//! key that opens it, the file's name, media type and size, and the sender's
//! device that serves it. The key rides inside the DM's own end-to-end
//! encryption, as a Signal attachment's does, so a device that can read the
//! DM can fetch and open the file and nothing else can; the ciphertext itself
//! never travels through the mailbox.
//!
//! An author edits or deletes one of its own DMs (P-MULTI-DEVICE-DM, D4)
//! with [`DIRECT_MESSAGE_EDIT_CONTENT_TYPE`] and
//! [`DIRECT_MESSAGE_DELETE_CONTENT_TYPE`], whose plaintexts are one canonical
//! [`DirectMessageEdit`] or [`DirectMessageDelete`] naming the target DM's
//! delivery id. What depends on the target -- that its author sent the edit,
//! that an attachments DM's new caption fits
//! [`DIRECT_MESSAGE_ATTACHMENTS_TEXT_BYTES`], and that the target is not the
//! edit's own delivery -- is checked where the target is known, never here.
//!
//! Every content body ends with its extension region (P-FORWARD-COMPAT): a
//! newer sender's ignorable fields are kept and ignored, and a critical one
//! makes the body unknown. Each body's bound is its core worst case plus
//! [`FRAME_EXTENSION_BYTES`].

use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::{
    bounded::{BoundedString, BoundedVec},
    codec::{CanonicalBody, CanonicalShapeError, ExtensionRegion, OpaqueExtensions, private},
    content::{CONTENT_MAX_CIPHERTEXT_BYTES, CONTENT_MAX_PLAINTEXT_BYTES, ContentFileName},
    ids::{CiphertextBlobHash, ContentId, DeliveryId, DeviceId},
    limits::{FRAME_EXTENSION_BYTES, ROOM_ATTACHMENT_REFS},
    wire::{ContentType, WireVersion},
};

/// The friend-packet content type of a DM that answers an earlier one.
pub const DIRECT_MESSAGE_REPLY_CONTENT_TYPE: &str = "application/vnd.hub.direct-message-reply.v1";

/// A reply's text bound: the device-local message archive's own bound on one
/// archived DM's UTF-8 text (`hub_crypto::MAX_LOCAL_MESSAGE_BYTES`), so every
/// reply that decodes also archives.
pub const DIRECT_MESSAGE_TEXT_BYTES: usize = 16 * 1024;
const _: () = assert!(
    4 * crate::limits::MESSAGE_TEXT_CHARS <= DIRECT_MESSAGE_TEXT_BYTES,
    "a DM's text of the most characters fits its byte bound, four bytes a character"
);

/// One encoded [`DirectMessageReply`]'s exact worst case: `version` (1) +
/// `reply_to` (16, fixed array) + the text's Postcard length varint (3 bytes
/// at 16384, the first length past the 2-byte range `[128, 16383]`) + the
/// text itself (16384). 1 + 16 + 3 + 16384 = 16404.
pub const DIRECT_MESSAGE_REPLY_BYTES: usize = 16_404;

/// A reply's text.
pub type DirectMessageText = BoundedString<DIRECT_MESSAGE_TEXT_BYTES>;

/// A DM that answers an earlier DM of its conversation: `reply_to` is that
/// DM's delivery id, `text` this reply's own, never empty -- a reply always
/// says something, as a plain DM does.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectMessageReply {
    pub version: WireVersion,
    pub reply_to: DeliveryId,
    pub text: DirectMessageText,
    pub ext: OpaqueExtensions,
}

impl DirectMessageReply {
    pub fn validate_shape(&self) -> Result<(), DirectMessageReplyError> {
        crate::bounded::check_characters(self.text.as_str(), crate::limits::MESSAGE_TEXT_CHARS)
            .map_err(|_| DirectMessageReplyError::TextTooLong)?;
        if self.reply_to.as_bytes() == &[0; DeliveryId::BYTE_LEN] {
            return Err(DirectMessageReplyError::InvalidTarget);
        }
        if self.text.is_empty() {
            return Err(DirectMessageReplyError::EmptyText);
        }
        Ok(())
    }
}

impl private::Sealed for DirectMessageReply {}
impl CanonicalBody for DirectMessageReply {
    const BODY_NAME: &'static str = "direct-message-reply-v1";
    const MAX_BODY_BYTES: usize = DIRECT_MESSAGE_REPLY_BYTES + FRAME_EXTENSION_BYTES;
    const MAX_EXTENSION_BYTES: usize = FRAME_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid direct message reply"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DirectMessageReplyError {
    #[error("message text exceeds 4000 characters")]
    TextTooLong,
    #[error("direct message reply names no delivery")]
    InvalidTarget,
    #[error("direct message reply text is empty")]
    EmptyText,
}

/// The friend-packet content type of a DM that carries files (test round 1,
/// T29h).
pub const DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE: &str =
    "application/vnd.hub.direct-message-attachments.v1";

/// How many files one DM carries: as many as a Space message
/// ([`ROOM_ATTACHMENT_REFS`]), so one picker serves both.
pub const DIRECT_MESSAGE_ATTACHMENTS: usize = ROOM_ATTACHMENT_REFS;

/// The text bound of a DM that carries files: a plain DM's, so 4,000
/// characters of four bytes each fit a caption too, and any edit's text fits
/// any DM it edits.
pub const DIRECT_MESSAGE_ATTACHMENTS_TEXT_BYTES: usize = DIRECT_MESSAGE_TEXT_BYTES;

/// The length of a DM file's key.
pub const DIRECT_MESSAGE_CONTENT_KEY_BYTES: usize = 32;

/// One encoded [`DirectMessageAttachment`]'s worst case: `content_id` (32) +
/// `ciphertext_blob_hash` (32) + `ciphertext_bytes` and `plaintext_bytes`
/// (6 each: Postcard varints of values below 2^42, and both bounds are below
/// 2^37) + `content_key` (32) + `file_name` (2-byte varint + 255) +
/// `media_type` (1-byte varint + 127) + `provider_device_id` (32) +
/// `provider_device_generation` (5, a `u32` varint). 32 + 32 + 6 + 6 + 32 +
/// 257 + 128 + 32 + 5 = 530.
const DIRECT_MESSAGE_ATTACHMENT_BYTES: usize = 530;

/// One encoded [`DirectMessageAttachments`]'s exact worst case: `version`
/// (1), `reply_to` (1 + 16), the text (3-byte varint at 16384, and 16384)
/// and the files (1-byte count, and 8 * 530): 1 + 17 + 16387 + 4241 = 20646.
pub const DIRECT_MESSAGE_ATTACHMENTS_BYTES: usize = 1
    + 1
    + DeliveryId::BYTE_LEN
    + 3
    + DIRECT_MESSAGE_ATTACHMENTS_TEXT_BYTES
    + 1
    + DIRECT_MESSAGE_ATTACHMENTS * DIRECT_MESSAGE_ATTACHMENT_BYTES;

/// The largest plaintext any DM content type carries, its extension region
/// included: a DM with files at its worst case. A device archives and copies
/// to its siblings any DM body up to this bound
/// (`hub_crypto::MAX_LOCAL_MESSAGE_BYTES`,
/// `crate::dm_history::DM_HISTORY_MESSAGE_BODY_BYTES`).
pub const DIRECT_MESSAGE_BODY_BYTES: usize =
    DIRECT_MESSAGE_ATTACHMENTS_BYTES + FRAME_EXTENSION_BYTES;
const _: () = assert!(
    DIRECT_MESSAGE_REPLY_BYTES <= DIRECT_MESSAGE_ATTACHMENTS_BYTES
        && DIRECT_MESSAGE_EDIT_BYTES <= DIRECT_MESSAGE_ATTACHMENTS_BYTES,
    "a DM with files is the largest DM body"
);

/// The text of a DM that carries files; empty when it only carries files.
pub type DirectMessageAttachmentsText = BoundedString<DIRECT_MESSAGE_ATTACHMENTS_TEXT_BYTES>;

/// The key that opens one DM file's encrypted container, zeroed on drop and
/// never printed.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct DirectMessageContentKey([u8; DIRECT_MESSAGE_CONTENT_KEY_BYTES]);

impl DirectMessageContentKey {
    #[must_use]
    pub const fn from_bytes(bytes: [u8; DIRECT_MESSAGE_CONTENT_KEY_BYTES]) -> Self {
        Self(bytes)
    }

    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; DIRECT_MESSAGE_CONTENT_KEY_BYTES] {
        &self.0
    }
}

impl std::fmt::Debug for DirectMessageContentKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("DirectMessageContentKey([REDACTED])")
    }
}

/// One file a DM carries. `content_id`, `ciphertext_blob_hash` and
/// `ciphertext_bytes` name its encrypted container exactly, which a recipient
/// fetches from `provider_device_id` at `provider_device_generation` -- the
/// sender's device that imported it -- and verifies against these values
/// alone. `content_key` opens it; `file_name`, `media_type` and
/// `plaintext_bytes` are the sender's claims, shown but never trusted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectMessageAttachment {
    pub content_id: ContentId,
    pub ciphertext_blob_hash: CiphertextBlobHash,
    pub ciphertext_bytes: u64,
    pub plaintext_bytes: u64,
    pub content_key: DirectMessageContentKey,
    pub file_name: ContentFileName,
    pub media_type: ContentType,
    pub provider_device_id: DeviceId,
    pub provider_device_generation: u32,
}

impl DirectMessageAttachment {
    pub fn validate_shape(&self) -> Result<(), DirectMessageAttachmentsError> {
        if self.content_id.as_bytes() == &[0; ContentId::BYTE_LEN]
            || self.content_key.as_bytes() == &[0; DIRECT_MESSAGE_CONTENT_KEY_BYTES]
            || self.file_name.is_empty()
            || self.provider_device_generation == 0
        {
            return Err(DirectMessageAttachmentsError::InvalidAttachment);
        }
        if self.plaintext_bytes > CONTENT_MAX_PLAINTEXT_BYTES
            || self.ciphertext_bytes > CONTENT_MAX_CIPHERTEXT_BYTES
            || self.plaintext_bytes >= self.ciphertext_bytes
        {
            return Err(DirectMessageAttachmentsError::InvalidSize);
        }
        Ok(())
    }
}

/// A DM that carries files: `reply_to` the DM it answers, if any, `text` its
/// caption, possibly empty, and at least one file, each at most once.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectMessageAttachments {
    pub version: WireVersion,
    pub reply_to: Option<DeliveryId>,
    pub text: DirectMessageAttachmentsText,
    pub attachments: BoundedVec<DirectMessageAttachment, DIRECT_MESSAGE_ATTACHMENTS>,
    pub ext: OpaqueExtensions,
}

impl DirectMessageAttachments {
    pub fn validate_shape(&self) -> Result<(), DirectMessageAttachmentsError> {
        crate::bounded::check_characters(self.text.as_str(), crate::limits::MESSAGE_TEXT_CHARS)
            .map_err(|_| DirectMessageAttachmentsError::TextTooLong)?;
        if self
            .reply_to
            .is_some_and(|reply_to| reply_to.as_bytes() == &[0; DeliveryId::BYTE_LEN])
        {
            return Err(DirectMessageAttachmentsError::InvalidTarget);
        }
        let attachments = self.attachments.as_slice();
        if attachments.is_empty() {
            return Err(DirectMessageAttachmentsError::NoAttachments);
        }
        for (index, attachment) in attachments.iter().enumerate() {
            attachment.validate_shape()?;
            if attachments[..index]
                .iter()
                .any(|earlier| earlier.content_id == attachment.content_id)
            {
                return Err(DirectMessageAttachmentsError::DuplicateAttachment);
            }
        }
        Ok(())
    }
}

impl private::Sealed for DirectMessageAttachments {}
impl CanonicalBody for DirectMessageAttachments {
    const BODY_NAME: &'static str = "direct-message-attachments-v1";
    const MAX_BODY_BYTES: usize = DIRECT_MESSAGE_ATTACHMENTS_BYTES + FRAME_EXTENSION_BYTES;
    const MAX_EXTENSION_BYTES: usize = FRAME_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid direct message attachments"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DirectMessageAttachmentsError {
    #[error("message text exceeds 4000 characters")]
    TextTooLong,
    #[error("direct message attachments answer no delivery")]
    InvalidTarget,
    #[error("direct message attachments carry no file")]
    NoAttachments,
    #[error("direct message attachments carry one file twice")]
    DuplicateAttachment,
    #[error("direct message attachment names no content, key, file name or device")]
    InvalidAttachment,
    #[error("direct message attachment sizes are out of bounds")]
    InvalidSize,
}

/// The friend-packet content type of an edit of an earlier DM.
pub const DIRECT_MESSAGE_EDIT_CONTENT_TYPE: &str = "application/vnd.hub.direct-message-edit.v1";

/// The friend-packet content type of a delete-for-everyone of an earlier DM.
pub const DIRECT_MESSAGE_DELETE_CONTENT_TYPE: &str = "application/vnd.hub.direct-message-delete.v1";
/// Hyphenated deliberately: older readers park this type without a DM placeholder.
pub const DIRECT_MESSAGE_REACTION_CONTENT_TYPE: &str =
    "application/vnd.hub.direct-message-reaction.v1";
pub const DIRECT_MESSAGE_REACTION_BYTES: usize =
    1 + DeliveryId::BYTE_LEN + 1 + crate::channel_reaction::CHANNEL_REACTION_EMOJI_BYTES + 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectMessageReaction {
    pub version: WireVersion,
    pub target: DeliveryId,
    pub emoji: crate::channel_reaction::ChannelReactionEmoji,
    pub present: bool,
    pub ext: OpaqueExtensions,
}
impl DirectMessageReaction {
    pub fn validate_shape(&self) -> Result<(), DirectMessageReactionError> {
        if self.target.as_bytes() == &[0; DeliveryId::BYTE_LEN] {
            return Err(DirectMessageReactionError::InvalidTarget);
        }
        crate::channel_reaction::validate_reaction_emoji(self.emoji.as_str())
            .map_err(|_| DirectMessageReactionError::InvalidEmoji)
    }
}
impl private::Sealed for DirectMessageReaction {}
impl CanonicalBody for DirectMessageReaction {
    const BODY_NAME: &'static str = "direct-message-reaction-v1";
    const MAX_BODY_BYTES: usize = DIRECT_MESSAGE_REACTION_BYTES + FRAME_EXTENSION_BYTES;
    const MAX_EXTENSION_BYTES: usize = FRAME_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid direct message reaction"))
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DirectMessageReactionError {
    #[error("direct message reaction names no delivery")]
    InvalidTarget,
    #[error("direct message reaction emoji is invalid")]
    InvalidEmoji,
}

/// One encoded [`DirectMessageEdit`]'s exact worst case, laid out as a
/// reply's: `version` (1) + `target` (16) + the text's length varint (3) + the
/// text (16384). 1 + 16 + 3 + 16384 = 16404.
pub const DIRECT_MESSAGE_EDIT_BYTES: usize = 16_404;

/// One encoded [`DirectMessageDelete`]'s exact size: `version` (1) +
/// `target` (16).
pub const DIRECT_MESSAGE_DELETE_BYTES: usize = 1 + DeliveryId::BYTE_LEN;

/// An edit of the DM delivered as `target`: its new text, never empty or
/// blank, and for a DM that carries files its new caption.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectMessageEdit {
    pub version: WireVersion,
    pub target: DeliveryId,
    pub text: DirectMessageText,
    pub ext: OpaqueExtensions,
}

impl DirectMessageEdit {
    pub fn validate_shape(&self) -> Result<(), DirectMessageEditError> {
        crate::bounded::check_characters(self.text.as_str(), crate::limits::MESSAGE_TEXT_CHARS)
            .map_err(|_| DirectMessageEditError::TextTooLong)?;
        if self.target.as_bytes() == &[0; DeliveryId::BYTE_LEN] {
            return Err(DirectMessageEditError::InvalidTarget);
        }
        if self.text.as_str().trim().is_empty() {
            return Err(DirectMessageEditError::EmptyText);
        }
        Ok(())
    }
}

impl private::Sealed for DirectMessageEdit {}
impl CanonicalBody for DirectMessageEdit {
    const BODY_NAME: &'static str = "direct-message-edit-v1";
    const MAX_BODY_BYTES: usize = DIRECT_MESSAGE_EDIT_BYTES + FRAME_EXTENSION_BYTES;
    const MAX_EXTENSION_BYTES: usize = FRAME_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid direct message edit"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DirectMessageEditError {
    #[error("message text exceeds 4000 characters")]
    TextTooLong,
    #[error("direct message edit names no delivery")]
    InvalidTarget,
    #[error("direct message edit text is empty")]
    EmptyText,
}

/// A delete for everyone of the DM delivered as `target`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectMessageDelete {
    pub version: WireVersion,
    pub target: DeliveryId,
    pub ext: OpaqueExtensions,
}

impl DirectMessageDelete {
    pub fn validate_shape(&self) -> Result<(), DirectMessageDeleteError> {
        if self.target.as_bytes() == &[0; DeliveryId::BYTE_LEN] {
            return Err(DirectMessageDeleteError::InvalidTarget);
        }
        Ok(())
    }
}

impl private::Sealed for DirectMessageDelete {}
impl CanonicalBody for DirectMessageDelete {
    const BODY_NAME: &'static str = "direct-message-delete-v1";
    const MAX_BODY_BYTES: usize = DIRECT_MESSAGE_DELETE_BYTES + FRAME_EXTENSION_BYTES;
    const MAX_EXTENSION_BYTES: usize = FRAME_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid direct message delete"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DirectMessageDeleteError {
    #[error("direct message delete names no delivery")]
    InvalidTarget,
}
