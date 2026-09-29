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

use serde::{Deserialize, Serialize};

use crate::{
    bounded::BoundedString,
    codec::{CanonicalBody, CanonicalShapeError, private},
    ids::DeliveryId,
    wire::WireVersion,
};

/// The friend-packet content type of a DM that answers an earlier one.
pub const DIRECT_MESSAGE_REPLY_CONTENT_TYPE: &str = "application/vnd.hub.direct-message-reply.v1";

/// A reply's text bound: the device-local message archive's own bound on one
/// archived DM's UTF-8 text (`hub_crypto::MAX_LOCAL_MESSAGE_BYTES`), so every
/// reply that decodes also archives.
pub const DIRECT_MESSAGE_TEXT_BYTES: usize = 16 * 1024;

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
}

impl DirectMessageReply {
    pub fn validate_shape(&self) -> Result<(), DirectMessageReplyError> {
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
    const MAX_BODY_BYTES: usize = DIRECT_MESSAGE_REPLY_BYTES;
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid direct message reply"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DirectMessageReplyError {
    #[error("direct message reply names no delivery")]
    InvalidTarget,
    #[error("direct message reply text is empty")]
    EmptyText,
}
