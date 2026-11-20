//! Preserve canonical future DM payload fields before the archive's semantic reducer.

use hub_core::{
    codec::{CanonicalWireError, decode_canonical_body},
    direct_message::*,
};

/// Whether a DM body of `content_type` carries a part this build does not know (a critical
/// ext field, an unknown kind): such a DM is receipted and parked for a later format level,
/// never refused (P-FORWARD-COMPAT). Review H3: every DM kind is listed, the GIF included,
/// on the mailbox and the direct path alike. Another content type is never unknown here.
pub fn direct_message_body_has_unknown(
    content_type: &str,
    plaintext: &[u8],
) -> Result<bool, CanonicalWireError> {
    let result = match content_type {
        DIRECT_MESSAGE_CONTENT_TYPE => {
            decode_canonical_body::<DirectMessage>(plaintext).map(|_| ())
        }
        DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE => {
            decode_canonical_body::<DirectMessageAttachments>(plaintext).map(|_| ())
        }
        DIRECT_MESSAGE_GIF_CONTENT_TYPE => {
            decode_canonical_body::<DirectMessageGif>(plaintext).map(|_| ())
        }
        DIRECT_MESSAGE_EDIT_CONTENT_TYPE => {
            decode_canonical_body::<DirectMessageEdit>(plaintext).map(|_| ())
        }
        DIRECT_MESSAGE_DELETE_CONTENT_TYPE => {
            decode_canonical_body::<DirectMessageDelete>(plaintext).map(|_| ())
        }
        DIRECT_MESSAGE_REACTION_CONTENT_TYPE => {
            decode_canonical_body::<DirectMessageReaction>(plaintext).map(|_| ())
        }
        DIRECT_MESSAGE_PIN_CONTENT_TYPE => {
            decode_canonical_body::<DirectMessagePin>(plaintext).map(|_| ())
        }
        DIRECT_MESSAGE_POLL_CONTENT_TYPE => {
            decode_canonical_body::<DirectMessagePoll>(plaintext).map(|_| ())
        }
        DIRECT_MESSAGE_POLL_VOTE_CONTENT_TYPE => {
            decode_canonical_body::<DirectMessagePollVote>(plaintext).map(|_| ())
        }
        DIRECT_MESSAGE_POLL_END_CONTENT_TYPE => {
            decode_canonical_body::<DirectMessagePollEnd>(plaintext).map(|_| ())
        }
        _ => return Ok(false),
    };
    match result {
        Ok(()) => Ok(false),
        Err(CanonicalWireError::Unknown(_)) => Ok(true),
        Err(error) => Err(error),
    }
}
