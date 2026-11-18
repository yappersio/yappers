//! Direct-message content: the friend-packet bodies a DM conversation carries.
//!
//! Every DM with text and no files travels under
//! [`DIRECT_MESSAGE_CONTENT_TYPE`], whose plaintext is one canonical
//! [`DirectMessage`]: the text, the delivery id of the DM it answers when it
//! is a reply, and its extension region. The delivery id is the one both ends
//! archive a DM under (`hub_store`'s message archive keys each record by it),
//! so the sender's and the recipient's copy of a conversation name the same
//! message the same way. Which conversation the target lies in is checked by
//! the author before it sends and by each reader against what it holds, never
//! here.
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
//! and that the target is not the edit's own delivery -- is checked where the
//! target is known, never here.
//!
//! Every content body ends with its extension region (P-FORWARD-COMPAT): a
//! newer sender's ignorable fields are kept and ignored, and a critical one
//! makes the body unknown. Each body's bound is its core worst case plus
//! [`FRAME_EXTENSION_BYTES`].

use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::{
    bounded::{BoundedString, BoundedVec},
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, ExtensionRegion, OpaqueExtensions,
        encode_canonical_body, extensions, private,
    },
    content::{CONTENT_MAX_CIPHERTEXT_BYTES, CONTENT_MAX_PLAINTEXT_BYTES, ContentFileName},
    giphy::{GIPHY_GIF_BYTES, GiphyGif},
    ids::{CiphertextBlobHash, ContentId, DeliveryId, DeviceId},
    limits::{FRAME_EXTENSION_BYTES, ROOM_ATTACHMENT_REFS},
    sticker::StickerMarker,
    wire::{ContentType, WireVersion},
};

/// The friend-packet content type of a DM with text and no files.
pub const DIRECT_MESSAGE_CONTENT_TYPE: &str = "application/vnd.hub.direct-message.v1";

/// A DM's text bound: 4,000 characters of four bytes each fit, so the
/// character limit is the only one a user meets.
pub const DIRECT_MESSAGE_TEXT_BYTES: usize = 16 * 1024;
const _: () = assert!(
    4 * crate::limits::MESSAGE_TEXT_CHARS <= DIRECT_MESSAGE_TEXT_BYTES,
    "a DM's text of the most characters fits its byte bound, four bytes a character"
);

/// One encoded [`DirectMessage`]'s exact worst case without its extension
/// region: `version` (1) + `reply_to` (an `Option` tag and 16) + the text's
/// Postcard length varint (3 bytes at 16384, the first length past the 2-byte
/// range `[128, 16383]`) + the text itself (16384). 1 + 17 + 3 + 16384 =
/// 16405.
pub const DIRECT_MESSAGE_BYTES: usize =
    1 + 1 + DeliveryId::BYTE_LEN + 3 + DIRECT_MESSAGE_TEXT_BYTES;

/// A DM's text.
pub type DirectMessageText = BoundedString<DIRECT_MESSAGE_TEXT_BYTES>;

/// A DM with text and no files: `reply_to` is the delivery id of the DM of
/// its conversation it answers, if any, and `text` is never empty -- a DM
/// always says something; one that only carries files is a
/// [`DirectMessageAttachments`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectMessage {
    pub version: WireVersion,
    pub reply_to: Option<DeliveryId>,
    pub text: DirectMessageText,
    pub ext: OpaqueExtensions,
}

impl DirectMessage {
    /// The canonical plaintext of a DM saying `text`, answering `reply_to`
    /// when given, with an empty extension region. A text over
    /// [`DIRECT_MESSAGE_TEXT_BYTES`] is [`CanonicalWireError::BodyTooLarge`];
    /// every other refusal is the body's own.
    pub fn encode_text(
        text: &str,
        reply_to: Option<DeliveryId>,
    ) -> Result<Vec<u8>, CanonicalWireError> {
        let text = DirectMessageText::new(text.to_owned()).map_err(|_| {
            CanonicalWireError::BodyTooLarge {
                body_name: <Self as CanonicalBody>::BODY_NAME,
                actual: text.len(),
                max: DIRECT_MESSAGE_TEXT_BYTES,
            }
        })?;
        encode_canonical_body(&Self {
            version: WireVersion::new(),
            reply_to,
            text,
            ext: OpaqueExtensions::default(),
        })
    }

    pub fn validate_shape(&self) -> Result<(), DirectMessageError> {
        if self
            .reply_to
            .is_some_and(|reply_to| reply_to.as_bytes() == &[0; DeliveryId::BYTE_LEN])
        {
            return Err(DirectMessageError::InvalidTarget);
        }
        if self.text.is_empty() {
            return Err(DirectMessageError::EmptyText);
        }
        Ok(())
    }
}

impl private::Sealed for DirectMessage {}
impl CanonicalBody for DirectMessage {
    const BODY_NAME: &'static str = "direct-message-v1";
    const MAX_BODY_BYTES: usize = DIRECT_MESSAGE_BYTES + FRAME_EXTENSION_BYTES;
    const MAX_EXTENSION_BYTES: usize = FRAME_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid direct message"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DirectMessageError {
    #[error("direct message answers no delivery")]
    InvalidTarget,
    #[error("direct message text is empty")]
    EmptyText,
}

/// The friend-packet content type of a DM carrying one GIPHY GIF reference.
/// Dotted deliberately: an older reader recognizes the
/// `application/vnd.hub.direct-message.` prefix and shows its visible
/// "needs a newer version" row.
pub const DIRECT_MESSAGE_GIF_CONTENT_TYPE: &str = "application/vnd.hub.direct-message.gif.v1";

/// One encoded [`DirectMessageGif`]'s exact worst case without its extension
/// region: `version` (1) + the reply `Option` tag and delivery id (17) + one
/// [`GIPHY_GIF_BYTES`] GIF (1,299) = 1,317.
pub const DIRECT_MESSAGE_GIF_BYTES: usize = 1 + 1 + DeliveryId::BYTE_LEN + GIPHY_GIF_BYTES;

/// A DM carrying one GIPHY GIF reference: the delivery it answers when it is
/// a reply, and the GIF. Its text is empty by construction; the UI shows the
/// localized "GIF".
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectMessageGif {
    pub version: WireVersion,
    pub reply_to: Option<DeliveryId>,
    pub gif: GiphyGif,
    pub ext: OpaqueExtensions,
}

impl DirectMessageGif {
    /// A zero reply target names no delivery. The GIF's URL grammar is
    /// checked by [`GiphyGif::validate`] where a GIF is authored and read, so
    /// one bad reference renders as "GIF unavailable" instead of making the
    /// DM undecodable.
    pub fn validate_shape(&self) -> Result<(), DirectMessageError> {
        if self
            .reply_to
            .is_some_and(|reply_to| reply_to.as_bytes() == &[0; DeliveryId::BYTE_LEN])
        {
            return Err(DirectMessageError::InvalidTarget);
        }
        Ok(())
    }
}

impl private::Sealed for DirectMessageGif {}
impl CanonicalBody for DirectMessageGif {
    const BODY_NAME: &'static str = "direct-message-gif-v1";
    const MAX_BODY_BYTES: usize = DIRECT_MESSAGE_GIF_BYTES + FRAME_EXTENSION_BYTES;
    const MAX_EXTENSION_BYTES: usize = FRAME_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid direct message gif"))
    }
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
/// `provider_device_generation` (5, a `u32` varint) + its own extension
/// region ([`DIRECT_MESSAGE_ATTACHMENT_EXTENSION_BYTES`], its length prefix
/// included; an empty region is that one zero byte, since the region is not
/// the body's last). 32 + 32 + 6 + 6 + 32 + 257 + 128 + 32 + 5 + 256 = 786.
const DIRECT_MESSAGE_ATTACHMENT_BYTES: usize = 530 + DIRECT_MESSAGE_ATTACHMENT_EXTENSION_BYTES;

/// The extension region cap of one [`DirectMessageAttachment`], its length
/// prefix included.
pub const DIRECT_MESSAGE_ATTACHMENT_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;

extensions! {
    /// A DM's own extension region. Its only field marks a message whose one
    /// attachment is a sticker. Even: an older client shows the ordinary
    /// `.webp` attachment, and this build does the same when the marker does
    /// not validate or the bytes do not match it.
    pub struct DirectMessageAttachmentsExt {
        2 => sticker: StickerMarker,
    }
}

/// One encoded [`DirectMessageAttachments`]'s exact worst case: `version`
/// (1), `reply_to` (1 + 16), the text (3-byte varint at 16384, and 16384)
/// and the files (1-byte count, and 8 * 786): 1 + 17 + 16387 + 6289 = 22694.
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
    DIRECT_MESSAGE_BYTES <= DIRECT_MESSAGE_ATTACHMENTS_BYTES
        && DIRECT_MESSAGE_EDIT_BYTES <= DIRECT_MESSAGE_ATTACHMENTS_BYTES
        && DIRECT_MESSAGE_GIF_BYTES <= DIRECT_MESSAGE_ATTACHMENTS_BYTES,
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
/// `plaintext_bytes` are the sender's claims, shown but never trusted. `ext`
/// is the file's own extension region (P-FORWARD-COMPAT): a newer sender's
/// ignorable per-file fields are kept, and a critical one makes the whole DM
/// unknown.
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
    pub ext: OpaqueExtensions,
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
    pub ext: DirectMessageAttachmentsExt,
}

impl DirectMessageAttachments {
    pub fn validate_shape(&self) -> Result<(), DirectMessageAttachmentsError> {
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
    /// Each file's region is held to its cap, and a critical field this
    /// build does not know in any of them makes the DM unknown.
    fn validate_nested_regions(&self) -> Result<(), CanonicalWireError> {
        for attachment in self.attachments.as_slice() {
            crate::codec::validate_nested_region(
                &attachment.ext,
                DIRECT_MESSAGE_ATTACHMENT_EXTENSION_BYTES,
                "direct-message-attachment-v1",
            )?;
        }
        Ok(())
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid direct message attachments"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DirectMessageAttachmentsError {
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

/// The friend-packet content type of a DM pin or unpin (#142). Hyphenated like
/// the reaction's type: an older reader parks it and shows no placeholder row.
pub const DIRECT_MESSAGE_PIN_CONTENT_TYPE: &str = "application/vnd.hub.direct-message-pin.v1";
/// A pin record's exact size without its extension region: `version` (1) +
/// `target` (16) + `pinned` (1).
pub const DIRECT_MESSAGE_PIN_BYTES: usize = 1 + DeliveryId::BYTE_LEN + 1;

/// A DM pin or unpin (#142): `target` is the delivery id of the DM,
/// `pinned` whether the record pins (`true`) or unpins (`false`) it. Pin and
/// unpin are one record with a flag, so the newest record wins by comparing
/// like with like.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectMessagePin {
    pub version: WireVersion,
    /// The delivery id of the DM this pins or unpins.
    pub target: DeliveryId,
    /// `true` pins, `false` unpins.
    pub pinned: bool,
    pub ext: OpaqueExtensions,
}

impl DirectMessagePin {
    pub fn validate_shape(&self) -> Result<(), DirectMessagePinError> {
        if self.target.as_bytes() == &[0; DeliveryId::BYTE_LEN] {
            return Err(DirectMessagePinError::InvalidTarget);
        }
        Ok(())
    }
}

impl private::Sealed for DirectMessagePin {}
impl CanonicalBody for DirectMessagePin {
    const BODY_NAME: &'static str = "direct-message-pin-v1";
    const MAX_BODY_BYTES: usize = DIRECT_MESSAGE_PIN_BYTES + FRAME_EXTENSION_BYTES;
    const MAX_EXTENSION_BYTES: usize = FRAME_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid direct message pin"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DirectMessagePinError {
    #[error("direct message pin names no delivery")]
    InvalidTarget,
}

/// One encoded [`DirectMessageEdit`]'s exact worst case: `version` (1) +
/// `target` (16) + the text's length varint (3) + the text (16384). 1 + 16 +
/// 3 + 16384 = 16404.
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
