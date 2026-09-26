//! A reaction's encrypted payload and its exact target (ADR 0055 plan slice
//! S42a). No authority or reaction effect is applied here.
//!
//! A reaction is a `REACTION` channel object publication in its reactor's
//! own writer lane: the publication names its target create in clear, as
//! its `original_create_operation_id`, and the object encrypted under the
//! channel epoch key carries a [`ChannelReactionPayload`] -- the emoji and
//! whether the reaction is present -- after the object's canonical identity
//! prefix, as a message revision carries its `ChannelMessagePayload`. For
//! each target, reacting account and emoji the reaction with the greatest
//! `(created_at_ms, operation_id)` decides whether that account's reaction
//! counts, so adding and removing one are the same publication.

use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation;

use crate::{
    bounded::BoundedString,
    channel_publication::{ChannelPublicationKind, decode_scoped_channel_publication},
    codec::{CanonicalBody, CanonicalShapeError, private},
    ids::RoomOperationId,
    room_scope::RoomScopeKind,
    room_scoped_operation::SignedRoomScopedOperation,
    wire::WireVersion,
};

/// Bound on one reaction's emoji: one extended grapheme cluster, which even
/// the longest emoji ZWJ sequences stay well inside.
pub const CHANNEL_REACTION_EMOJI_BYTES: usize = 64;

/// Exact maximum canonical [`ChannelReactionPayload`]: V1 byte + 32-byte
/// target create operation id + one-byte Postcard varint length prefix and a
/// bounded emoji ([`CHANNEL_REACTION_EMOJI_BYTES`], 64) + present byte =
/// 1 + 32 + 1 + 64 + 1 = 99.
pub const CHANNEL_REACTION_PAYLOAD_BYTES: usize = 1 + 32 + 1 + CHANNEL_REACTION_EMOJI_BYTES + 1;
const _: () = assert!(
    CHANNEL_REACTION_EMOJI_BYTES < 1 << 7,
    "an emoji's length prefix must stay one Postcard varint byte"
);

/// One reaction's emoji: exactly one extended grapheme cluster free of
/// whitespace and control characters (see [`validate_reaction_emoji`]).
pub type ChannelReactionEmoji = BoundedString<CHANNEL_REACTION_EMOJI_BYTES>;

/// A reaction's encrypted payload. `target_create_operation_id` repeats the
/// publication's own clear target, so a reader binds what it decrypted to
/// the publication that carried it; `present` false withdraws the reactor's
/// earlier reaction with the same emoji.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelReactionPayload {
    pub version: WireVersion,
    pub target_create_operation_id: RoomOperationId,
    pub emoji: ChannelReactionEmoji,
    pub present: bool,
}

impl ChannelReactionPayload {
    pub fn validate_shape(&self) -> Result<(), ChannelReactionError> {
        if self.target_create_operation_id.as_bytes() == &[0; 32] {
            return Err(ChannelReactionError::InvalidShape);
        }
        validate_reaction_emoji(self.emoji.as_str())
    }
}

/// Whether `emoji` is exactly one extended grapheme cluster (UAX #29), with
/// no whitespace or control character in it. A multi-codepoint ZWJ sequence,
/// a flag's regional indicator pair and a skin tone modifier each stay one
/// cluster; two emoji side by side, or none, do not.
pub fn validate_reaction_emoji(emoji: &str) -> Result<(), ChannelReactionError> {
    let mut graphemes = emoji.graphemes(true);
    let single = graphemes.next().is_some() && graphemes.next().is_none();
    let forbidden = |character: char| character.is_whitespace() || character.is_control();
    if !single || emoji.chars().any(forbidden) {
        return Err(ChannelReactionError::InvalidEmoji);
    }
    Ok(())
}

impl private::Sealed for ChannelReactionPayload {}
impl CanonicalBody for ChannelReactionPayload {
    const BODY_NAME: &'static str = "channel-reaction-payload-v1";
    const MAX_BODY_BYTES: usize = CHANNEL_REACTION_PAYLOAD_BYTES;
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid channel reaction payload"))
    }
}

/// Resolves a reaction's exact target: `reaction` is a `REACTION`
/// publication whose `original_create_operation_id` is `target`'s own id, and
/// `target` a `MESSAGE_CREATED` in a writer lane of the same room and
/// channel. Does not verify either signature, the reactor's permission or
/// access, either operation's admission, or whether the message is deleted.
pub fn validate_channel_reaction_context(
    reaction: &SignedRoomScopedOperation,
    target: &SignedRoomScopedOperation,
) -> Result<(), ChannelReactionError> {
    let reacted = decode_scoped_channel_publication(reaction)
        .map_err(|_| ChannelReactionError::InvalidReaction)?;
    if reacted.kind != ChannelPublicationKind::REACTION {
        return Err(ChannelReactionError::InvalidReaction);
    }
    let create = decode_scoped_channel_publication(target)
        .map_err(|_| ChannelReactionError::InvalidTargetReference)?;
    let reaction_scope = &reaction.unsigned.id_body.scope;
    let target_scope = &target.unsigned.id_body.scope;
    if create.kind != ChannelPublicationKind::MESSAGE_CREATED
        || reacted.original_create_operation_id != Some(target.unsigned.operation_id)
        || target_scope.kind != RoomScopeKind::WRITER_LANE
        || target_scope.room_id != reaction_scope.room_id
        || target_scope.channel_id != reaction_scope.channel_id
    {
        return Err(ChannelReactionError::InvalidTargetReference);
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ChannelReactionError {
    #[error("invalid channel reaction payload shape")]
    InvalidShape,
    #[error("channel reaction emoji must be one grapheme free of whitespace and controls")]
    InvalidEmoji,
    #[error("operation is not a channel reaction publication")]
    InvalidReaction,
    #[error("channel reaction does not name a message create of its own channel")]
    InvalidTargetReference,
}
