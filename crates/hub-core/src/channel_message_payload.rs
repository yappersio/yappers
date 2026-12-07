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
//!
//! # References (#220)
//!
//! A `#channel`, `@person` or `@role` mention is a stable reference: the
//! text keeps a readable stand-in (`#name`, `@name`), and the payload's
//! extension region ([`ChannelMessagePayloadExt`]) carries, per mention, the
//! byte span of that stand-in and the id it names. Every field is ignorable
//! (even): a reader that does not know it shows the text as typed. Decoding
//! bounds only the counts; whether a span is usable is judged where it is
//! used ([`valid_text_refs`]), and an unusable one is skipped, never making
//! the message unreadable. Each reader resolves the references against what
//! it may see (`hub_app`'s scoped room projection), so a private channel's
//! name never reaches one who does not read it, and the author writes no
//! private channel's name into the text at all ([`CHANNEL_REF_NEUTRAL`]).

use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedString, BoundedVec},
    codec::extensions,
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, decode_canonical_body,
        encode_canonical_body, private,
    },
    content::{
        CONTENT_AEAD_TAG_BYTES, CONTENT_CONTAINER_PREFIX_BYTES, ContentFileName,
        content_chunk_count,
    },
    direct_message::PollMarker,
    giphy::ChannelMessageGif,
    ids::{AccountId, CiphertextBlobHash, ContentId, RoomChannelId, RoomOperationId},
    limits::{
        CHANNEL_MESSAGE_EXTENSION_BYTES, CHANNEL_OBJECT_PLAINTEXT_BYTES, DISPLAY_NAME_BYTES,
        ROOM_CHANNEL_NAME_BYTES,
    },
    wire::{ContentType, WireVersion},
};

/// One encoded [`ChannelMessageAttachmentReference`]'s exact worst case
/// without its region: `version` (1, a fixed `WireVersion`) +
/// `origin_operation_id` (32, fixed array) + `content_id` (32, fixed array) +
/// `ciphertext_blob_hash` (32, fixed array) + `ciphertext_bytes` (a `u64`
/// Postcard varint, 6 bytes at its ceiling -- see
/// `ChannelMessageAttachmentReference::validate_shape`, whose
/// exact-arithmetic check ties it to `plaintext_bytes` and so to the same
/// `crate::content` container ceiling) + `plaintext_bytes` (a `u64` varint, 6
/// bytes at `crate::content::CONTENT_MAX_PLAINTEXT_BYTES`) + `file_name`
/// (`ContentFileName`: a 2-byte Postcard string-length varint at its own
/// 255-byte ceiling, plus the 255 bytes themselves) + `media_type`
/// (`ContentType`: a 1-byte length varint at its own 127-byte ceiling, plus
/// the 127 bytes themselves). 1+32+32+32+6+6+(2+255)+(1+127) = 494.
pub const CHANNEL_MESSAGE_ATTACHMENT_REFERENCE_CORE_BYTES: usize = 494;

/// The file's own extension region cap.
pub const CHANNEL_MESSAGE_ATTACHMENT_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;

/// One encoded [`ChannelMessageAttachmentReference`]'s exact worst case with
/// its whole region: 494 + 256 = 750.
pub const CHANNEL_MESSAGE_ATTACHMENT_REFERENCE_BYTES: usize =
    CHANNEL_MESSAGE_ATTACHMENT_REFERENCE_CORE_BYTES + CHANNEL_MESSAGE_ATTACHMENT_EXTENSION_BYTES;

/// Per-message attachment-reference count ceiling. Matches the pre-ADR-0055
/// `limits::ROOM_ATTACHMENT_REFS` product choice -- a chat message
/// rarely wants more attachments than a typical single album/gallery share
/// -- re-derived independently here rather than importing that constant:
/// this type belongs to the ADR 0055 scoped protocol this slice is building,
/// not the plaintext `RoomMessageAction` world owner decision 21 supersedes,
/// and the two bounds' lifecycles should not be coupled.
pub const CHANNEL_MESSAGE_ATTACHMENT_REFS: usize = 8;

/// The version of what a message body this build reads may be: bumped
/// whenever [`ChannelMessageBody::decode`] (or the character limit a reader
/// holds a text to, [`crate::limits::MESSAGE_TEXT_CHARS`]) accepts or
/// refuses a body it did not before -- a payload or reply version, an
/// extension field, a field's kind or a bound. A device keeps a body it
/// cannot read as unreadable under this version only, so an updated app
/// fetches it again (`hub-app`'s Space flood reclaims). A test pins it to
/// the decoder's behaviour.
pub const BODY_RULES_VERSION: u32 = 1;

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
/// 1 + 6000 = 22005, checked by the `payload.maximum` wire vector.
pub const CHANNEL_MESSAGE_PAYLOAD_CORE_BYTES: usize = 1
    + 1
    + 2
    + CHANNEL_MESSAGE_TEXT_BYTES
    + 1
    + CHANNEL_MESSAGE_ATTACHMENT_REFS * CHANNEL_MESSAGE_ATTACHMENT_REFERENCE_BYTES;

/// [`ChannelMessagePayload`]'s own ceiling: its core worst case plus its whole
/// extension region ([`CHANNEL_MESSAGE_EXTENSION_BYTES`]), 26,101.
pub const CHANNEL_MESSAGE_PAYLOAD_BYTES: usize =
    CHANNEL_MESSAGE_PAYLOAD_CORE_BYTES + CHANNEL_MESSAGE_EXTENSION_BYTES;

/// A reply reference's core size with its empty region omitted: version and target.
pub const CHANNEL_MESSAGE_REPLY_REFERENCE_BYTES: usize = 33;

/// A reply reference's extension region cap, its length prefix included.
pub const CHANNEL_MESSAGE_REPLY_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;

/// [`ChannelMessageBody`]'s ceiling: a payload and a reply reference, each at
/// its own worst case with a full region, 26,390. Any message every body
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
    pub ext: ChannelMessagePayloadExt,
}

/// The most `#channel` references one message carries; a later mention is
/// plain text.
pub const CHANNEL_MESSAGE_CHANNEL_REFS: usize = 16;
/// The most `@person` references one message carries.
pub const CHANNEL_MESSAGE_MEMBER_REFS: usize = 16;
/// The most `@role` references one message carries.
pub const CHANNEL_MESSAGE_ROLE_REFS: usize = 8;

/// The neutral stand-in of a channel mention: what an author writes for a
/// mention of a private channel, whose name never travels, and what a reader
/// shows for a channel it may not see.
pub const CHANNEL_REF_NEUTRAL: &str = "#\u{2026}";

/// A `#channel` mention: `len` bytes of the text from byte `start` -- a `#`
/// and the channel's name as the author saw it, or [`CHANNEL_REF_NEUTRAL`]
/// -- naming `channel_id` of this message's Space. At most 3 + 3 + 32 bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelRef {
    pub start: u16,
    pub len: u16,
    pub channel_id: RoomChannelId,
}

/// An `@person` mention: the span of `@` and the person's name as the author
/// saw it, naming `account_id`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberRef {
    pub start: u16,
    pub len: u16,
    pub account_id: AccountId,
}

/// An `@role` mention: the span of `@` and the role's name as the author saw
/// it, naming the role its definition's operation `role_id` founded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleRef {
    pub start: u16,
    pub len: u16,
    pub role_id: RoomOperationId,
}

pub type ChannelRefs = BoundedVec<ChannelRef, CHANNEL_MESSAGE_CHANNEL_REFS>;
pub type MemberRefs = BoundedVec<MemberRef, CHANNEL_MESSAGE_MEMBER_REFS>;
pub type RoleRefs = BoundedVec<RoleRef, CHANNEL_MESSAGE_ROLE_REFS>;

extensions! {
    /// P-FORWARD-COMPAT: the fields a message payload gained after its core.
    /// Every one is ignorable: a reader that does not know it shows the
    /// fallback text or the normal attachment. With every field full the
    /// region is about 3 KiB of its 4,096 bytes.
    pub struct ChannelMessagePayloadExt {
        /// `#channel` references, ascending by `start`.
        2 => channel_refs: ChannelRefs,
        /// `@person` references, ascending by `start`.
        4 => member_refs: MemberRefs,
        /// `@role` references, ascending by `start`.
        6 => role_refs: RoleRefs,
        /// The message is the fallback of a poll; the definition travels as
        /// its own signed state. Even, so an older client shows the text.
        8 => poll: PollMarker,
        /// The GIPHY reference of a GIF message, whose text is the fallback
        /// line `GIF`. Even: an older client shows the fallback text.
        10 => gif: ChannelMessageGif,
        /// The sticker identity of a message that carries exactly one
        /// `.webp` attachment. Even: an older client shows the attachment.
        12 => sticker: crate::sticker::StickerMarker,
        /// The mini app (webxdc) instance this message starts: one of its
        /// attachments is the bundle, named by the BLAKE3 hash of its plaintext
        /// bytes. Even: an older build shows the bundle as a plain file. Usable
        /// only through [`ChannelMessagePayload::app`].
        14 => app: crate::webxdc::WebxdcAppMeta,
        /// The instance's mode ([`crate::webxdc_records::AppMode`]); absent is the shared
        /// mode. Read through [`ChannelMessagePayload::app_mode`].
        16 => app_mode: crate::webxdc_records::AppMode,
        /// Compaction: another attachment of this message is the state the instance starts
        /// from. Usable only through [`ChannelMessagePayload::app_carry`]. Fields 20 and 22
        /// stay reserved for future app metadata.
        18 => app_carry: crate::webxdc_records::AppCarryRef,
        /// The thread this message belongs to (docs/design/threads.md):
        /// `Some(anchor)` names the thread's id, a `MESSAGE_CREATED` of this
        /// channel; `None` makes this message the first of its own thread,
        /// whose id is this message's create. Only a create's value counts.
        /// Even: an older build shows the message inline in the channel.
        /// Read through [`ChannelMessagePayload::thread_of`].
        24 => thread: Option<RoomOperationId>,
        /// A slash command a member runs (docs/design/bot-accounts.md, "Commands"): the bot,
        /// the command and its typed options. The message's text is the readable fallback
        /// `/<name> <option>:<value> …`. Even: an older build shows the text.
        26 => bot_command: crate::bot_commands::BotInvocation,
        /// Up to three embed cards a bot's message carries (docs/design/bot-accounts.md,
        /// "Embeds and components"). Even: an older build shows the text.
        28 => embeds: crate::bot_messages::BotEmbeds,
        /// Up to three rows of buttons or a select menu a bot's message carries. Even: an
        /// older build shows the text.
        30 => components: crate::bot_messages::BotComponents,
        /// The author forwarded this message from another chat: a display-only label, never
        /// the original author or chat. Only a create's value counts. Even: an older build
        /// shows the message without the label.
        32 => forwarded: (),
        /// The preview of a link in the text, built by the sender (`crate::link_preview`); its
        /// thumbnail names one of the attachments by index. Only a create's value counts. Even:
        /// an older build shows the text and the thumbnail as a plain image.
        34 => link_preview: crate::link_preview::LinkPreview,
        /// The posters of the message's videos, built by the sender (`crate::video_poster`):
        /// pairs of attachment indexes, a video and its JPEG poster. Only a create's value
        /// counts. Even: an older build shows the poster as one more plain image.
        36 => video_posters: crate::video_poster::VideoPosters,
    }
}

/// What one reference names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextRefTarget {
    Channel(RoomChannelId),
    Member(AccountId),
    Role(RoomOperationId),
}

impl TextRefTarget {
    /// The character a mention of this kind starts with.
    #[must_use]
    pub const fn sigil(self) -> char {
        match self {
            Self::Channel(_) => '#',
            Self::Member(_) | Self::Role(_) => '@',
        }
    }

    /// The longest span a mention of this kind covers: its sigil and the
    /// longest name of its kind.
    const fn max_len(self) -> usize {
        match self {
            Self::Channel(_) | Self::Role(_) => 1 + ROOM_CHANNEL_NAME_BYTES,
            Self::Member(_) => 1 + DISPLAY_NAME_BYTES,
        }
    }

    fn is_zero(self) -> bool {
        let bytes = match &self {
            Self::Channel(id) => id.as_bytes(),
            Self::Member(id) => id.as_bytes(),
            Self::Role(id) => id.as_bytes(),
        };
        bytes == &[0; 32]
    }
}

/// One reference as the byte range `start..end` of a text, whatever its
/// kind: what [`valid_text_refs`] returns and what an author hands
/// [`ChannelMessagePayloadExt::set_text_refs`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextRef {
    pub start: usize,
    pub end: usize,
    pub target: TextRefTarget,
}

impl TextRef {
    /// Whether this reference is usable in `text`: inside it, on character
    /// boundaries, starting with its kind's sigil, at least one more byte
    /// after it and no longer than its kind's longest mention, naming a
    /// nonzero id.
    #[must_use]
    pub fn fits(&self, text: &str) -> bool {
        self.start < self.end
            && self.end <= text.len()
            && self.end - self.start >= 2
            && self.end - self.start <= self.target.max_len()
            && text.is_char_boundary(self.start)
            && text.is_char_boundary(self.end)
            && text[self.start..].starts_with(self.target.sigil())
            && !self.target.is_zero()
    }
}

/// The usable references of `ext` in `text`, ascending and never
/// overlapping. Within each kind's list, an entry that does not
/// [`TextRef::fits`], or starts before the previous kept one ends, is
/// skipped; across kinds, one overlapping an earlier kept one is skipped. An
/// unusable reference never makes a message unreadable: its span is plain
/// text.
#[must_use]
pub fn valid_text_refs(text: &str, ext: &ChannelMessagePayloadExt) -> Vec<TextRef> {
    fn keep(text: &str, refs: impl Iterator<Item = TextRef>, out: &mut Vec<TextRef>) {
        let mut end = 0;
        for reference in refs {
            if reference.start >= end && reference.fits(text) {
                end = reference.end;
                out.push(reference);
            }
        }
    }
    fn span(start: u16, len: u16, target: TextRefTarget) -> TextRef {
        let start = usize::from(start);
        TextRef {
            start,
            end: start + usize::from(len),
            target,
        }
    }
    let mut all = Vec::new();
    let channels = ext.channel_refs.iter().flat_map(BoundedVec::as_slice);
    keep(
        text,
        channels.map(|r| span(r.start, r.len, TextRefTarget::Channel(r.channel_id))),
        &mut all,
    );
    let members = ext.member_refs.iter().flat_map(BoundedVec::as_slice);
    keep(
        text,
        members.map(|r| span(r.start, r.len, TextRefTarget::Member(r.account_id))),
        &mut all,
    );
    let roles = ext.role_refs.iter().flat_map(BoundedVec::as_slice);
    keep(
        text,
        roles.map(|r| span(r.start, r.len, TextRefTarget::Role(r.role_id))),
        &mut all,
    );
    all.sort_by_key(|reference| reference.start);
    let mut kept: Vec<TextRef> = Vec::with_capacity(all.len());
    for reference in all {
        if kept.last().is_none_or(|last| reference.start >= last.end) {
            kept.push(reference);
        }
    }
    kept
}

impl ChannelMessagePayloadExt {
    /// Replaces this region's references with `refs`, usable in the text they
    /// go with and ascending: each kind keeps its first
    /// [`CHANNEL_MESSAGE_CHANNEL_REFS`], [`CHANNEL_MESSAGE_MEMBER_REFS`] or
    /// [`CHANNEL_MESSAGE_ROLE_REFS`], a later one is plain text, and a kind
    /// with none is absent. A span past `u16` is dropped (a text's bound is
    /// far below it). Every other field is kept.
    pub fn set_text_refs(&mut self, refs: &[TextRef]) {
        let mut channels = Vec::new();
        let mut members = Vec::new();
        let mut roles = Vec::new();
        for reference in refs {
            let (Ok(start), Ok(len)) = (
                u16::try_from(reference.start),
                u16::try_from(reference.end - reference.start),
            ) else {
                continue;
            };
            match reference.target {
                TextRefTarget::Channel(channel_id)
                    if channels.len() < CHANNEL_MESSAGE_CHANNEL_REFS =>
                {
                    channels.push(ChannelRef {
                        start,
                        len,
                        channel_id,
                    });
                }
                TextRefTarget::Member(account_id)
                    if members.len() < CHANNEL_MESSAGE_MEMBER_REFS =>
                {
                    members.push(MemberRef {
                        start,
                        len,
                        account_id,
                    });
                }
                TextRefTarget::Role(role_id) if roles.len() < CHANNEL_MESSAGE_ROLE_REFS => {
                    roles.push(RoleRef {
                        start,
                        len,
                        role_id,
                    });
                }
                _ => {}
            }
        }
        self.channel_refs = BoundedVec::new(channels)
            .ok()
            .filter(|refs| !refs.is_empty());
        self.member_refs = BoundedVec::new(members)
            .ok()
            .filter(|refs| !refs.is_empty());
        self.role_refs = BoundedVec::new(roles).ok().filter(|refs| !refs.is_empty());
    }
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
    /// The file's own extension region (P-FORWARD-COMPAT): none known yet.
    pub ext: crate::codec::OpaqueExtensions,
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
    pub fn validate_shape(&self) -> Result<(), ChannelMessagePayloadError> {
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
        if self
            .ext
            .poll
            .as_ref()
            .is_some_and(|marker| marker.validate_shape().is_err())
        {
            return Err(ChannelMessagePayloadError::InvalidPollMarker);
        }
        // A command message always carries its readable fallback, which an older build shows.
        if let Some(invocation) = &self.ext.bot_command
            && (self.text.is_none() || invocation.validate_shape().is_err())
        {
            return Err(ChannelMessagePayloadError::InvalidBotInvocation);
        }
        if let Some(embeds) = &self.ext.embeds {
            crate::bot_messages::validate_embeds(embeds, self.attachments.len())
                .map_err(ChannelMessagePayloadError::InvalidBotMessage)?;
        }
        if let Some(components) = &self.ext.components {
            crate::bot_messages::validate_components(components)
                .map_err(ChannelMessagePayloadError::InvalidBotMessage)?;
        }
        Ok(())
    }
}

impl ChannelMessagePayload {
    /// The thread a create of this payload belongs to, given the create's own
    /// operation id: its anchor, or the create itself for a thread's first
    /// message. `None` for a channel message. A zero anchor is no thread.
    #[must_use]
    pub fn thread_of(&self, create_operation_id: RoomOperationId) -> Option<RoomOperationId> {
        match self.ext.thread? {
            Some(anchor) if anchor.as_bytes() == &[0; 32] => None,
            Some(anchor) => Some(anchor),
            None => Some(create_operation_id),
        }
    }

    /// The mini app instance this message starts, when its extension names
    /// one that is well formed and whose bundle is one of the message's own
    /// attachments; otherwise the message is shown without an app (the field
    /// is ignorable, so an unusable one never makes the message unreadable).
    #[must_use]
    pub fn app(&self) -> Option<&crate::webxdc::WebxdcAppMeta> {
        let app = self.ext.app.as_ref()?;
        (app.validate_shape().is_ok()
            && self
                .attachments
                .as_slice()
                .iter()
                .any(|attachment| attachment.content_id == app.content_id))
        .then_some(app)
    }

    /// The mode of the instance this message starts: the shared mode unless the message names
    /// another. A mode this build does not support keeps the instance and never runs it.
    #[must_use]
    pub fn app_mode(&self) -> crate::webxdc_records::AppMode {
        self.ext.app_mode.unwrap_or_default()
    }

    /// The carried state the instance this message starts begins with: an attachment of
    /// this message other than the bundle (its bytes are checked against the reference's
    /// size and hash when read). `None` otherwise.
    #[must_use]
    pub fn app_carry(&self) -> Option<&crate::webxdc_records::AppCarryRef> {
        let app = self.app()?;
        let carry = self.ext.app_carry.as_ref()?;
        (carry.validate_shape().is_ok()
            && carry.content_id != app.content_id
            && self
                .attachments
                .as_slice()
                .iter()
                .any(|attachment| attachment.content_id == carry.content_id))
        .then_some(carry)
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
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = CHANNEL_MESSAGE_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    /// Each file's region is held to its cap, and a critical field this build
    /// does not know in any of them makes the message unknown.
    fn validate_nested_regions(&self) -> Result<(), CanonicalWireError> {
        for attachment in self.attachments.as_slice() {
            crate::codec::validate_nested_region(
                &attachment.ext,
                CHANNEL_MESSAGE_ATTACHMENT_EXTENSION_BYTES,
                "channel-message-attachment-reference-v1",
            )?;
        }
        crate::bot_messages::validate_bot_message_regions(
            self.ext.embeds.as_ref(),
            self.ext.components.as_ref(),
        )?;
        Ok(())
    }

    const BODY_NAME: &'static str = "channel-message-payload-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = CHANNEL_MESSAGE_PAYLOAD_BYTES;
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid channel message payload"))
    }
}

impl private::Sealed for ChannelMessageAttachmentReference {}
impl CanonicalBody for ChannelMessageAttachmentReference {
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = CHANNEL_MESSAGE_ATTACHMENT_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    const BODY_NAME: &'static str = "channel-message-attachment-reference-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = CHANNEL_MESSAGE_ATTACHMENT_REFERENCE_BYTES;
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid channel message attachment reference"))
    }
}

impl private::Sealed for ChannelMessageReplyReference {}
impl CanonicalBody for ChannelMessageReplyReference {
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = CHANNEL_MESSAGE_REPLY_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    const BODY_NAME: &'static str = "channel-message-reply-reference-v1";
    /// bound: object -- the size of one item; nothing accumulates.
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
    #[error("channel message poll marker is invalid")]
    InvalidPollMarker,
    #[error("channel message bot command invocation is invalid")]
    InvalidBotInvocation,
    #[error("channel message bot embeds or components are invalid: {0}")]
    InvalidBotMessage(crate::bot_messages::BotMessageShapeError),
}
