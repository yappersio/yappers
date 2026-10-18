//! A reaction's emoji (ADR 0055 plan slice S42a). Since #51 a Space or group
//! reaction travels as a latest-state record (`crate::room_scoped_reaction`)
//! that seals the reactor's whole set of these.

use unicode_segmentation::UnicodeSegmentation;

use crate::bounded::BoundedString;

/// Bound on one reaction's emoji: one extended grapheme cluster, which even
/// the longest emoji ZWJ sequences stay well inside.
pub const CHANNEL_REACTION_EMOJI_BYTES: usize = 64;
const _: () = assert!(
    CHANNEL_REACTION_EMOJI_BYTES < 1 << 7,
    "an emoji's length prefix must stay one Postcard varint byte"
);

/// One reaction's emoji: exactly one extended grapheme cluster free of
/// whitespace and control characters (see [`validate_reaction_emoji`]).
pub type ChannelReactionEmoji = BoundedString<CHANNEL_REACTION_EMOJI_BYTES>;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ChannelReactionError {
    #[error("channel reaction emoji must be one grapheme free of whitespace and controls")]
    InvalidEmoji,
    /// #51: a reactor's set on one message is full.
    #[error("a reactor holds at most 20 emoji on one message")]
    TooManyEmoji,
}
