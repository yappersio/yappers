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
//! Polls are two records: a normal text DM whose exact fallback line is
//! `Poll: <question> (update to vote)` and whose [`DirectMessageExt`] field 8
//! carries a [`PollMarker`], plus a [`DirectMessagePoll`] definition of its
//! own content type naming that message. Votes and the author's early end are
//! [`DirectMessagePollVote`] and [`DirectMessagePollEnd`]. The marker is an
//! even, ignorable field, so an older client accepts the message and shows
//! its fallback; the three other content types are hyphenated like a
//! reaction's, so an older client parks them without a timeline row.
//!
//! A message-creating DM (text, files or a GIF) carries 16 random bytes,
//! `id_salt`, and its delivery id is [`dm_delivery_id`] of its author and
//! that salt (A1). Every admission recomputes it from the author the
//! conversation names, so no account can have a message admitted under a
//! delivery id that belongs to the other side of the conversation.
//!
//! Every content body ends with its extension region (P-FORWARD-COMPAT): a
//! newer sender's ignorable fields are kept and ignored, and a critical one
//! makes the body unknown. Each body's bound is its core worst case plus
//! [`FRAME_EXTENSION_BYTES`].

use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::{
    bounded::{BoundedString, BoundedVec, check_characters},
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, ExtensionRegion, OpaqueExtensions,
        encode_canonical_body, extensions, private,
    },
    content::{CONTENT_MAX_CIPHERTEXT_BYTES, CONTENT_MAX_PLAINTEXT_BYTES, ContentFileName},
    giphy::{GIPHY_GIF_BYTES, GiphyGif},
    ids::{AccountId, CiphertextBlobHash, ContentId, DeliveryId, DeviceId},
    limits::{
        FRAME_EXTENSION_BYTES, MAX_EXTENSION_ENTRIES, ROOM_ATTACHMENT_REFS, SMALL_EXTENSION_BYTES,
    },
    sticker::StickerMarker,
    wire::{ContentType, WireVersion},
};

/// The friend-packet content type of a DM with text and no files.
pub const DIRECT_MESSAGE_CONTENT_TYPE: &str = "application/vnd.hub.direct-message.v1";

/// The length of a message-creating DM's random id part (A1).
pub const DELIVERY_ID_SALT_BYTES: usize = 16;

/// The random part a message-creating DM's delivery id commits to.
pub type DeliveryIdSalt = [u8; DELIVERY_ID_SALT_BYTES];

/// The BLAKE3 key-derivation context of a message-creating DM's delivery id.
pub const DM_DELIVERY_ID_CONTEXT: &str = "hub.dm-delivery-id.v1";

/// The delivery id of a message-creating DM `author` wrote with `id_salt`:
/// `BLAKE3-derive-key(DM_DELIVERY_ID_CONTEXT, author || id_salt)`, truncated to
/// the delivery id's 16 bytes.
#[must_use]
pub fn dm_delivery_id(author: AccountId, id_salt: &DeliveryIdSalt) -> DeliveryId {
    let mut hasher = blake3::Hasher::new_derive_key(DM_DELIVERY_ID_CONTEXT);
    hasher.update(author.as_bytes());
    hasher.update(id_salt);
    let mut id = [0; DeliveryId::BYTE_LEN];
    hasher.finalize_xof().fill(&mut id);
    DeliveryId::from_bytes(id)
}

/// The delivery id `author` must use for the DM `plaintext` of `content_type`
/// when it is message-creating (text, files or a GIF); `None` for every other
/// content type. A plaintext that does not decode as its content type is the
/// decode error.
pub fn bound_delivery_id(
    content_type: &str,
    author: AccountId,
    plaintext: &[u8],
) -> Result<Option<DeliveryId>, CanonicalWireError> {
    let salt = match content_type {
        DIRECT_MESSAGE_CONTENT_TYPE => {
            crate::codec::decode_canonical_body::<DirectMessage>(plaintext)?.id_salt
        }
        DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE => {
            crate::codec::decode_canonical_body::<DirectMessageAttachments>(plaintext)?.id_salt
        }
        DIRECT_MESSAGE_GIF_CONTENT_TYPE => {
            crate::codec::decode_canonical_body::<DirectMessageGif>(plaintext)?.id_salt
        }
        _ => return Ok(None),
    };
    Ok(Some(dm_delivery_id(author, &salt)))
}

/// A DM's text bound: 4,000 characters of four bytes each fit, so the
/// character limit is the only one a user meets.
pub const DIRECT_MESSAGE_TEXT_BYTES: usize = 16 * 1024;
const _: () = assert!(
    4 * crate::limits::MESSAGE_TEXT_CHARS <= DIRECT_MESSAGE_TEXT_BYTES,
    "a DM's text of the most characters fits its byte bound, four bytes a character"
);

/// One encoded [`DirectMessage`]'s exact worst case without its extension
/// region: `version` (1) + `id_salt` (16) + `reply_to` (an `Option` tag and
/// 16) + the text's Postcard length varint (3 bytes at 16384, the first length
/// past the 2-byte range `[128, 16383]`) + the text itself (16384).
/// 1 + 16 + 17 + 3 + 16384 = 16421.
pub const DIRECT_MESSAGE_BYTES: usize =
    1 + DELIVERY_ID_SALT_BYTES + 1 + DeliveryId::BYTE_LEN + 3 + DIRECT_MESSAGE_TEXT_BYTES;

/// A DM's text.
pub type DirectMessageText = BoundedString<DIRECT_MESSAGE_TEXT_BYTES>;

/// A DM with text and no files: `reply_to` is the delivery id of the DM of
/// its conversation it answers, if any, and `text` is never empty -- a DM
/// always says something; one that only carries files is a
/// [`DirectMessageAttachments`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectMessage {
    pub version: WireVersion,
    /// The random part of this DM's delivery id ([`dm_delivery_id`]).
    pub id_salt: DeliveryIdSalt,
    pub reply_to: Option<DeliveryId>,
    pub text: DirectMessageText,
    pub ext: DirectMessageExt,
}

impl DirectMessage {
    /// The canonical plaintext of a DM saying `text`, answering `reply_to`
    /// when given, with `id_salt` and an empty extension region. A text over
    /// [`DIRECT_MESSAGE_TEXT_BYTES`] is [`CanonicalWireError::BodyTooLarge`];
    /// every other refusal is the body's own.
    pub fn encode_text(
        text: &str,
        reply_to: Option<DeliveryId>,
        id_salt: DeliveryIdSalt,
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
            id_salt,
            reply_to,
            text,
            ext: DirectMessageExt::default(),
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
        self.ext
            .validate_shape()
            .map_err(|_| DirectMessageError::InvalidPollMarker)?;
        Ok(())
    }
}

impl private::Sealed for DirectMessage {}
impl CanonicalBody for DirectMessage {
    const BODY_NAME: &'static str = "direct-message-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = DIRECT_MESSAGE_BYTES + FRAME_EXTENSION_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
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
    #[error("direct message poll marker is invalid")]
    InvalidPollMarker,
}

/// The extension field number of a DM poll marker. Even, so an older client
/// keeps the marker as an ignorable field and shows the fallback text.
pub const DIRECT_MESSAGE_POLL_MARKER_FIELD: u16 = 8;

/// A poll marker: the one-byte version of the poll protocol the fallback
/// message was authored for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PollMarker {
    pub version: WireVersion,
}

impl PollMarker {
    pub fn validate_shape(&self) -> Result<(), PollMarkerError> {
        if self.version.code() != WireVersion::new().code() {
            return Err(PollMarkerError::VersionMismatch);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PollMarkerError {
    #[error("poll marker version does not match the current wire version")]
    VersionMismatch,
}

extensions! {
    /// A DM's extension region. Every field a later build adds takes an even,
    /// ignorable number.
    pub struct DirectMessageExt {
        /// The message is the fallback of a poll; the definition travels as
        /// its own content type (see [`DIRECT_MESSAGE_POLL_CONTENT_TYPE`]).
        /// Field 8, the even one named by [`DIRECT_MESSAGE_POLL_MARKER_FIELD`].
        8 => poll: PollMarker,
        /// The author forwarded this DM from another chat: a display-only label, never the
        /// original author or chat. Even: an older build shows the DM without the label.
        32 => forwarded: (),
        /// The preview of a link in the text, built by the sender (`crate::link_preview`). A
        /// text DM's preview carries no thumbnail. Even: an older build shows the text alone.
        34 => link_preview: crate::link_preview::LinkPreview,
        /// The author's AI agent wrote this DM for them through one of their bots
        /// ([`AiSentMark`]). Signed with the DM, so a reader can show who wrote it; it never
        /// travels beside a link preview. Even: an older build shows the text alone.
        38 => ai_sent: AiSentMark,
    }
}

/// The field number of [`DirectMessageExt::ai_sent`].
pub const DIRECT_MESSAGE_AI_SENT_FIELD: u16 = 38;

/// The most bytes of the bot's display name an [`AiSentMark`] carries.
pub const AI_SENT_BOT_NAME_BYTES: usize = 64;

/// A bot's display name as an [`AiSentMark`] carries it.
pub type AiSentBotName = BoundedString<AI_SENT_BOT_NAME_BYTES>;

/// "Sent by `bot_name` for the author": the author let an AI agent that operates their bot
/// `bot` reply in this conversation (docs/bots-ai-agent.md, "Reply for me"). The author's own
/// device signs the DM, mark included, so a recipient sees the author vouching that an agent
/// wrote it; the name is what the author's app called the bot when it sent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiSentMark {
    pub bot: AccountId,
    pub bot_name: AiSentBotName,
}

const _: () = assert!(
    // The entry's field number (1) and value length (2) beside a mark with the longest name
    // (32 + 1 + 64), a forwarded label (2) and a poll marker (3) fit the region with its
    // 2-byte prefix; a marked DM carries no link preview.
    2 + 3 + 32 + 1 + AI_SENT_BOT_NAME_BYTES + 2 + 3 <= FRAME_EXTENSION_BYTES,
    "an AI-sent mark fits a DM's extension region"
);

impl DirectMessageExt {
    pub fn validate_shape(&self) -> Result<(), PollMarkerError> {
        if let Some(marker) = &self.poll {
            marker.validate_shape()?;
        }
        Ok(())
    }
}

/// The most characters a poll question may hold.
pub const POLL_QUESTION_CHARS: usize = 300;

/// A poll question's byte bound: 300 four-byte characters fit, so the
/// character limit is the only one a user meets.
pub const POLL_QUESTION_BYTES: usize = 1_200;

/// The most characters one poll option may hold.
pub const POLL_OPTION_CHARS: usize = 80;

/// A poll option's byte bound: 80 four-byte characters fit, so the
/// character limit is the only one a user meets.
pub const POLL_OPTION_BYTES: usize = 320;

/// The most options one poll offers.
pub const POLL_OPTIONS: usize = 10;

/// The fewest options a poll offers.
pub const POLL_MIN_OPTIONS: usize = 2;

/// A poll question.
pub type PollQuestion = BoundedString<POLL_QUESTION_BYTES>;

/// One poll option.
pub type PollOption = BoundedString<POLL_OPTION_BYTES>;

/// A poll's options, in display order.
pub type PollOptions = BoundedVec<PollOption, POLL_OPTIONS>;

/// The choices a vote selects: bit `i` means option `i`.
pub type PollChoices = u16;

/// Only the low [`POLL_OPTIONS`] bits name an option; every other bit is
/// outside every poll.
pub const POLL_CHOICE_BITS: PollChoices = (1 << POLL_OPTIONS) - 1;

/// The exact fallback line a poll message's text carries. It is fixed English:
/// the line is wire content an older client may show without any locale
/// catalog of the sender's.
#[must_use]
pub fn poll_fallback_text(question: &str) -> String {
    format!("Poll: {question} (update to vote)")
}

/// The question named by a poll's fallback line, when `text` is exactly one.
#[must_use]
pub fn poll_question_from_fallback(text: &str) -> Option<&str> {
    text.strip_prefix("Poll: ")?
        .strip_suffix(" (update to vote)")
}

extensions! {
    /// A poll definition's extension region. Every field a later build adds
    /// takes an even, ignorable number.
    pub struct PollExt {}
}

/// The friend-packet content type of a DM poll definition. Hyphenated after
/// `direct-message` deliberately: an older client parks it without a DM
/// placeholder, as it parks a reaction.
pub const DIRECT_MESSAGE_POLL_CONTENT_TYPE: &str = "application/vnd.hub.direct-message-poll.v1";

/// One encoded [`DirectMessagePoll`]'s exact worst case without its extension
/// region: `1 + 16 + (2 + 1,200) + 1 + 10 * (2 + 320) + 1 + 1 + (1 + 10) =
/// 4,453`.
pub const DIRECT_MESSAGE_POLL_CORE_BYTES: usize = 1
    + DeliveryId::BYTE_LEN
    + (2 + POLL_QUESTION_BYTES)
    + 1
    + POLL_OPTIONS * (2 + POLL_OPTION_BYTES)
    + 1
    + 1
    + (1 + 10);

/// [`DirectMessagePoll`]'s ceiling: its core worst case plus its whole
/// extension region.
pub const DIRECT_MESSAGE_POLL_BYTES: usize = DIRECT_MESSAGE_POLL_CORE_BYTES + SMALL_EXTENSION_BYTES;

const _: () = assert!(
    DIRECT_MESSAGE_POLL_CORE_BYTES == 4_453 && DIRECT_MESSAGE_POLL_BYTES == 4_709,
    "a poll definition's stated wire bounds"
);

/// A DM poll definition: the question and options behind a marked fallback
/// message. It is not a message and never appears in a timeline on its own;
/// `target` names the fallback message it belongs to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectMessagePoll {
    pub version: WireVersion,
    pub target: DeliveryId,
    pub question: PollQuestion,
    pub options: PollOptions,
    pub multiple: bool,
    pub show_voters: bool,
    /// An absolute millisecond time on the author's clock, or no scheduled end.
    pub ends_at_ms: Option<u64>,
    pub ext: PollExt,
}

impl DirectMessagePoll {
    pub fn validate_shape(&self) -> Result<(), DirectMessagePollError> {
        if self.version.code() != WireVersion::new().code() {
            return Err(DirectMessagePollError::VersionMismatch);
        }
        if self.target.as_bytes() == &[0; DeliveryId::BYTE_LEN] {
            return Err(DirectMessagePollError::InvalidTarget);
        }
        validate_poll_question(&self.question)?;
        validate_poll_options(&self.options)?;
        if self.ends_at_ms == Some(0) {
            return Err(DirectMessagePollError::InvalidEnd);
        }
        if self
            .options
            .as_slice()
            .windows(2)
            .any(|pair| pair[0] == pair[1])
        {
            return Err(DirectMessagePollError::DuplicateOption);
        }
        if self.ext.encoded_len() > SMALL_EXTENSION_BYTES
            || self.ext.entries() > MAX_EXTENSION_ENTRIES
        {
            return Err(DirectMessagePollError::ExtensionTooLarge);
        }
        Ok(())
    }
}

/// Checks a poll question's character and byte bounds and non-emptiness.
pub fn validate_poll_question(question: &PollQuestion) -> Result<(), DirectMessagePollError> {
    if question.is_empty() {
        return Err(DirectMessagePollError::InvalidQuestion);
    }
    check_characters(question.as_str(), POLL_QUESTION_CHARS)
        .map_err(|_| DirectMessagePollError::InvalidQuestion)
}

/// Checks a poll's option count, each option's bound and non-emptiness, and
/// that no two options are byte-identical.
pub fn validate_poll_options(options: &PollOptions) -> Result<(), DirectMessagePollError> {
    let options = options.as_slice();
    if !(POLL_MIN_OPTIONS..=POLL_OPTIONS).contains(&options.len()) {
        return Err(DirectMessagePollError::InvalidOption);
    }
    for option in options {
        if option.is_empty() || check_characters(option.as_str(), POLL_OPTION_CHARS).is_err() {
            return Err(DirectMessagePollError::InvalidOption);
        }
    }
    for (index, option) in options.iter().enumerate() {
        if options[..index].iter().any(|earlier| earlier == option) {
            return Err(DirectMessagePollError::DuplicateOption);
        }
    }
    Ok(())
}

impl private::Sealed for DirectMessagePoll {}
impl CanonicalBody for DirectMessagePoll {
    const BODY_NAME: &'static str = "direct-message-poll-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = DIRECT_MESSAGE_POLL_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid direct message poll"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DirectMessagePollError {
    #[error("poll definition version does not match the current wire version")]
    VersionMismatch,
    #[error("poll definition names no delivery")]
    InvalidTarget,
    #[error("poll question is empty or over its character bound")]
    InvalidQuestion,
    #[error("poll options are fewer than two, more than ten, empty or over their character bound")]
    InvalidOption,
    #[error("poll names one option twice")]
    DuplicateOption,
    #[error("poll scheduled end must be nonzero")]
    InvalidEnd,
    #[error("poll definition extension region is over its caps")]
    ExtensionTooLarge,
}

/// The friend-packet content type of a DM poll vote. Hyphenated like the
/// definition's, so an older client parks it silently.
pub const DIRECT_MESSAGE_POLL_VOTE_CONTENT_TYPE: &str =
    "application/vnd.hub.direct-message-poll-vote.v1";

/// One encoded [`DirectMessagePollVote`]'s exact size without its extension
/// region: `1 + 16 + 2 = 19`.
pub const DIRECT_MESSAGE_POLL_VOTE_CORE_BYTES: usize = 1 + DeliveryId::BYTE_LEN + 2;

/// [`DirectMessagePollVote`]'s ceiling.
pub const DIRECT_MESSAGE_POLL_VOTE_BYTES: usize =
    DIRECT_MESSAGE_POLL_VOTE_CORE_BYTES + FRAME_EXTENSION_BYTES;

/// A DM poll vote: the voter's whole current choice set for the poll message
/// `target`. An empty set withdraws the vote and stays, so a stale peer cannot
/// bring an older vote back.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectMessagePollVote {
    pub version: WireVersion,
    pub target: DeliveryId,
    pub choices: PollChoices,
    pub ext: OpaqueExtensions,
}

impl DirectMessagePollVote {
    pub fn validate_shape(&self) -> Result<(), DirectMessagePollVoteError> {
        if self.version.code() != WireVersion::new().code() {
            return Err(DirectMessagePollVoteError::VersionMismatch);
        }
        if self.target.as_bytes() == &[0; DeliveryId::BYTE_LEN] {
            return Err(DirectMessagePollVoteError::InvalidTarget);
        }
        if self.choices & !POLL_CHOICE_BITS != 0 {
            return Err(DirectMessagePollVoteError::InvalidChoices);
        }
        Ok(())
    }
}

impl private::Sealed for DirectMessagePollVote {}
impl CanonicalBody for DirectMessagePollVote {
    const BODY_NAME: &'static str = "direct-message-poll-vote-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = DIRECT_MESSAGE_POLL_VOTE_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = FRAME_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid direct message poll vote"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DirectMessagePollVoteError {
    #[error("poll vote version does not match the current wire version")]
    VersionMismatch,
    #[error("poll vote names no delivery")]
    InvalidTarget,
    #[error("poll vote sets a choice bit past the largest poll")]
    InvalidChoices,
}

/// The friend-packet content type of a DM poll end. Hyphenated like the
/// definition's, so an older client parks it silently.
pub const DIRECT_MESSAGE_POLL_END_CONTENT_TYPE: &str =
    "application/vnd.hub.direct-message-poll-end.v1";

/// One encoded [`DirectMessagePollEnd`]'s exact size without its extension
/// region: `1 + 16 = 17`.
pub const DIRECT_MESSAGE_POLL_END_CORE_BYTES: usize = 1 + DeliveryId::BYTE_LEN;

/// [`DirectMessagePollEnd`]'s ceiling.
pub const DIRECT_MESSAGE_POLL_END_BYTES: usize =
    DIRECT_MESSAGE_POLL_END_CORE_BYTES + FRAME_EXTENSION_BYTES;

/// A DM poll end: the author closed the poll message `target` early. The
/// packet's signed creation time is `ended_at_ms`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectMessagePollEnd {
    pub version: WireVersion,
    pub target: DeliveryId,
    pub ext: OpaqueExtensions,
}

impl DirectMessagePollEnd {
    pub fn validate_shape(&self) -> Result<(), DirectMessagePollEndError> {
        if self.version.code() != WireVersion::new().code() {
            return Err(DirectMessagePollEndError::VersionMismatch);
        }
        if self.target.as_bytes() == &[0; DeliveryId::BYTE_LEN] {
            return Err(DirectMessagePollEndError::InvalidTarget);
        }
        Ok(())
    }
}

impl private::Sealed for DirectMessagePollEnd {}
impl CanonicalBody for DirectMessagePollEnd {
    const BODY_NAME: &'static str = "direct-message-poll-end-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = DIRECT_MESSAGE_POLL_END_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = FRAME_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid direct message poll end"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DirectMessagePollEndError {
    #[error("poll end version does not match the current wire version")]
    VersionMismatch,
    #[error("poll end names no delivery")]
    InvalidTarget,
}

/// The friend-packet content type of a DM carrying one GIPHY GIF reference.
/// Dotted deliberately: an older reader recognizes the
/// `application/vnd.hub.direct-message.` prefix and shows its visible
/// "needs a newer version" row.
pub const DIRECT_MESSAGE_GIF_CONTENT_TYPE: &str = "application/vnd.hub.direct-message.gif.v1";

/// One encoded [`DirectMessageGif`]'s exact worst case without its extension
/// region: `version` (1) + `id_salt` (16) + the reply `Option` tag and
/// delivery id (17) + one [`GIPHY_GIF_BYTES`] GIF (1,299) = 1,333.
pub const DIRECT_MESSAGE_GIF_BYTES: usize =
    1 + DELIVERY_ID_SALT_BYTES + 1 + DeliveryId::BYTE_LEN + GIPHY_GIF_BYTES;

/// A DM carrying one GIPHY GIF reference: the delivery it answers when it is
/// a reply, and the GIF. Its text is empty by construction; the UI shows the
/// localized "GIF".
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectMessageGif {
    pub version: WireVersion,
    /// The random part of this DM's delivery id ([`dm_delivery_id`]).
    pub id_salt: DeliveryIdSalt,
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
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = DIRECT_MESSAGE_GIF_BYTES + FRAME_EXTENSION_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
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
    /// A DM's own extension region.
    pub struct DirectMessageAttachmentsExt {
        /// Marks a message whose one attachment is a sticker. Even: an older
        /// client shows the ordinary `.webp` attachment, and this build does
        /// the same when the marker does not validate or the bytes do not
        /// match it.
        2 => sticker: StickerMarker,
        /// The mini app instance this DM starts (note 33, S3): one of its
        /// files is the bundle, named by the BLAKE3 hash of its plaintext bytes.
        /// Even: a build that does not know it keeps the DM and shows the bundle
        /// as a plain attachment.
        4 => app: crate::webxdc::WebxdcAppMeta,
        /// The instance's mode ([`crate::webxdc_records::AppMode`]); absent is the shared
        /// mode. Only with `app`.
        6 => app_mode: crate::webxdc_records::AppMode,
        /// Compaction: a second attachment of this DM is the state the instance starts from
        /// (its first update). Only with `app`. Fields 10 to 30 stay reserved for future app
        /// metadata.
        8 => app_carry: crate::webxdc_records::AppCarryRef,
        /// The author forwarded this DM from another chat: a display-only label, never the
        /// original author or chat. Even: an older build shows the DM without the label.
        32 => forwarded: (),
        /// The preview of a link in the caption, built by the sender (`crate::link_preview`);
        /// its thumbnail names one of the files. Even: an older build shows the caption and the
        /// thumbnail as a plain image.
        34 => link_preview: crate::link_preview::LinkPreview,
        /// The posters of the DM's videos, built by the sender (`crate::video_poster`): pairs of
        /// file indexes, a video and its JPEG poster. Even: an older build shows the poster as
        /// one more plain image.
        36 => video_posters: crate::video_poster::VideoPosters,
    }
}

/// One encoded [`DirectMessageAttachments`]'s exact worst case: `version`
/// (1), `id_salt` (16), `reply_to` (1 + 16), the text (3-byte varint at
/// 16384, and 16384) and the files (1-byte count, and 8 * 786):
/// 1 + 16 + 17 + 16387 + 6289 = 22710.
pub const DIRECT_MESSAGE_ATTACHMENTS_BYTES: usize = 1
    + DELIVERY_ID_SALT_BYTES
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
    /// The random part of this DM's delivery id ([`dm_delivery_id`]).
    pub id_salt: DeliveryIdSalt,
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
        if let Some(app) = &self.ext.app {
            app.validate_shape()
                .map_err(|_| DirectMessageAttachmentsError::InvalidApp)?;
            if !attachments
                .iter()
                .any(|attachment| attachment.content_id == app.content_id)
            {
                return Err(DirectMessageAttachmentsError::InvalidApp);
            }
        }
        if self.ext.app_mode.is_some() && self.ext.app.is_none() {
            return Err(DirectMessageAttachmentsError::InvalidApp);
        }
        if let Some(carry) = &self.ext.app_carry {
            // The blob's size and hash are checked on the bytes read.
            let carried = attachments
                .iter()
                .find(|attachment| attachment.content_id == carry.content_id);
            if carry.validate_shape().is_err()
                || self
                    .ext
                    .app
                    .as_ref()
                    .is_none_or(|app| app.content_id == carry.content_id)
                || carried.is_none()
            {
                return Err(DirectMessageAttachmentsError::InvalidApp);
            }
        }
        Ok(())
    }
}

impl private::Sealed for DirectMessageAttachments {}
impl CanonicalBody for DirectMessageAttachments {
    const BODY_NAME: &'static str = "direct-message-attachments-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = DIRECT_MESSAGE_ATTACHMENTS_BYTES + FRAME_EXTENSION_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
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
    #[error("direct message app metadata is invalid or names no carried bundle")]
    InvalidApp,
}

/// The friend-packet content type of an edit of an earlier DM.
pub const DIRECT_MESSAGE_EDIT_CONTENT_TYPE: &str = "application/vnd.hub.direct-message-edit.v1";

/// The friend-packet content type of a delete-for-everyone of an earlier DM.
pub const DIRECT_MESSAGE_DELETE_CONTENT_TYPE: &str = "application/vnd.hub.direct-message-delete.v1";
/// Hyphenated deliberately: older readers park this type without a DM placeholder.
pub const DIRECT_MESSAGE_REACTION_CONTENT_TYPE: &str =
    "application/vnd.hub.direct-message-reaction.v1";
/// The emoji one reactor may have on one DM at a time.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_DM_REACTION_EMOJI: usize = 20;
/// One reactor's whole emoji set on one DM: ascending byte order, no repeats.
pub type DirectMessageReactionSet =
    BoundedVec<crate::channel_reaction::ChannelReactionEmoji, MAX_DM_REACTION_EMOJI>;
/// A reaction record's bound: version (1) + target (16) + the set (a one-byte count and
/// [`MAX_DM_REACTION_EMOJI`] emoji with their one-byte lengths) + the revision (a u64 varint,
/// 10).
pub const DIRECT_MESSAGE_REACTION_BYTES: usize = 1
    + DeliveryId::BYTE_LEN
    + 1
    + MAX_DM_REACTION_EMOJI * (1 + crate::channel_reaction::CHANNEL_REACTION_EMOJI_BYTES)
    + 10;

/// REL-9: the highest reaction revision a receiver takes. One above it is refused, so a set
/// pinned at `u64::MAX` never outranks the reactor's next honest set by saturation.
///
/// bound: counter -- a reaction revision's width: one above the reactor's last set, so 2^32
/// changes of one reactor's set on one DM are far past any real use.
pub const MAX_REACTION_REVISION: u64 = 1 << 32;

/// D1-01: one reactor's complete reaction set on one DM, a latest-state record. A newer record
/// replaces the older one whole, by (`revision`, the record's delivery id); a withdrawal is a set
/// without that emoji, so a device that missed records converges on the newest it receives.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectMessageReaction {
    pub version: WireVersion,
    pub target: DeliveryId,
    /// The reactor's whole set; empty when every reaction is withdrawn.
    pub emojis: DirectMessageReactionSet,
    /// One more than the highest revision of this reactor's set the signing device held.
    pub revision: u64,
    pub ext: OpaqueExtensions,
}
impl DirectMessageReaction {
    pub fn validate_shape(&self) -> Result<(), DirectMessageReactionError> {
        if self.target.as_bytes() == &[0; DeliveryId::BYTE_LEN] {
            return Err(DirectMessageReactionError::InvalidTarget);
        }
        if self.revision == 0 || self.revision > MAX_REACTION_REVISION {
            return Err(DirectMessageReactionError::InvalidRevision);
        }
        validate_reaction_set(&self.emojis)
    }

    /// Whether `emoji` is in the set.
    #[must_use]
    pub fn contains(&self, emoji: &str) -> bool {
        self.emojis
            .as_slice()
            .iter()
            .any(|held| held.as_str() == emoji)
    }
}

/// Checks a reaction set: every emoji valid, in ascending byte order without repeats.
pub fn validate_reaction_set(
    emojis: &DirectMessageReactionSet,
) -> Result<(), DirectMessageReactionError> {
    for emoji in emojis.as_slice() {
        crate::channel_reaction::validate_reaction_emoji(emoji.as_str())
            .map_err(|_| DirectMessageReactionError::InvalidEmoji)?;
    }
    if emojis
        .as_slice()
        .windows(2)
        .any(|pair| matches!(pair, [first, second] if first.as_str() >= second.as_str()))
    {
        return Err(DirectMessageReactionError::UnorderedSet);
    }
    Ok(())
}
impl private::Sealed for DirectMessageReaction {}
impl CanonicalBody for DirectMessageReaction {
    const BODY_NAME: &'static str = "direct-message-reaction-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = DIRECT_MESSAGE_REACTION_BYTES + FRAME_EXTENSION_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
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
    #[error("direct message reaction set is not in ascending order without repeats")]
    UnorderedSet,
    #[error("direct message reaction revision is zero or past its bound")]
    InvalidRevision,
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
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = DIRECT_MESSAGE_PIN_BYTES + FRAME_EXTENSION_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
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

extensions! {
    /// An edit's extension region. Every field a later build adds takes an even, ignorable
    /// number.
    pub struct DirectMessageEditExt {
        /// CLK-A17: the edit's revision of its DM, one above the edit that won on its author's
        /// device when it was written. Edits of one DM rank by revision first and by signed
        /// time only within one, so an edit signed on a clock running ahead never outranks the
        /// edits written after it, and those never wait for that clock to come round. Absent
        /// reads as 0.
        2 => revision: u64,
    }
}

/// CLK-A17: the highest edit revision a receiver takes. One above it is refused, so an edit
/// pinned at `u64::MAX` never outranks the next honest edit by saturation.
///
/// bound: counter -- an edit revision's width: one above the winning edit, so 2^32 edits of one DM
/// are far past any real use.
pub const MAX_EDIT_REVISION: u64 = 1 << 32;

/// An edit of the DM delivered as `target`: its new text, never empty or
/// blank, and for a DM that carries files its new caption.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectMessageEdit {
    pub version: WireVersion,
    pub target: DeliveryId,
    pub text: DirectMessageText,
    pub ext: DirectMessageEditExt,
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
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = DIRECT_MESSAGE_EDIT_BYTES + FRAME_EXTENSION_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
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
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = DIRECT_MESSAGE_DELETE_BYTES + FRAME_EXTENSION_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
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
