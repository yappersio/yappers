//! The DM history log session (P-MULTI-DEVICE-DM, D2): how the current
//! devices of one account hand each other the DMs, edits, deletes and
//! read markers each one holds, over `/hub/dm-history/1`.
//!
//! Each device keeps an append-only log over its message archive; every row
//! has the next `seq` of that log, and the log has a random 16-byte `log_id`
//! created with the store. The session is symmetric: each side sends one
//! [`DmHistoryHello`] naming its log and head, then pulls what it lacks with
//! [`DmHistoryWant`] and receives [`DmHistoryPage`]s, oldest first, at most
//! [`DM_HISTORY_PAGE_ENTRIES`] entries and [`DM_HISTORY_PAGE_BODY_BYTES`] each,
//! one outstanding Want per direction. Each frame has its own
//! [`MessageType`], so a reader tells a Want from a Page by its header.
//!
//! Shapes only are checked here. Each entry names its kind and carries that
//! kind's canonical payload, which ends with an extension region
//! (P-FORWARD-COMPAT). An entry of a kind this build does not know keeps its
//! payload as received and decodes as unknown, and the cursor moves past it.
//! A [`DmHistoryMessage`] body is the plaintext of its original content type,
//! which the receiver validates as packet admission does before it seals the
//! record with its own device key; who may author an edit or delete is
//! checked against the archived target.
//!
//! A row this device authored also travels without a session
//! (P-SIBLING-MAILBOX-CARRIER): one [`DmSiblingCopy`] in an own-addressed
//! packet of content type [`DM_SIBLING_COPY_CONTENT_TYPE`], through the
//! account's own mailbox inbox, to the siblings that did not take it live.
//! The account's own Space read positions ride the same log as one latest-state row
//! ([`DmHistoryEntryKind::SPACE_READS`]) that names the account itself as its `peer`.

use crate::codec::canonical_body;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{
        CanonicalWireError, OpaqueExtensions, UnknownPart, decode_canonical_body,
        encode_canonical_body, extensions,
    },
    direct_message::{
        DIRECT_MESSAGE_BODY_BYTES, DIRECT_MESSAGE_TEXT_BYTES, DirectMessageText, POLL_CHOICE_BITS,
        PollChoices, PollOptions, PollQuestion, validate_poll_options, validate_poll_question,
    },
    dm_history_share::{DmHistoryMessageExt, DmHistoryShareDecision},
    ids::{AccountId, DeliveryId, DeviceId, PacketId},
    limits::{
        DM_HISTORY_HELLO_BODY_BYTES, DM_HISTORY_PAGE_BODY_BYTES, DM_HISTORY_PAGE_ENTRIES,
        DM_HISTORY_WANT_BODY_BYTES, FRAME_EXTENSION_BYTES, INLINE_PLAINTEXT_PAYLOAD_BYTES,
        SMALL_EXTENSION_BYTES,
    },
    message::MessageType,
    wire::{ActivityDirection, ContentType, WireVersion},
};

/// The length of a history log's id.
pub const DM_HISTORY_LOG_ID_BYTES: usize = 16;

/// The bound of one copied DM's body: the largest plaintext a DM content type
/// carries ([`DIRECT_MESSAGE_BODY_BYTES`]), so every DM a device admitted
/// from a packet fits one entry.
pub const DM_HISTORY_MESSAGE_BODY_BYTES: usize = DIRECT_MESSAGE_BODY_BYTES;

/// One encoded [`DmHistoryMessage`]'s bound: direction (1) + delivery id
/// (16) + packet id (32) + creation time (a u64 varint, 10) + content type
/// (one-byte length, [`ContentType::MAX_BYTES`] being under 128, and the
/// type) + body (three-byte length and [`DM_HISTORY_MESSAGE_BODY_BYTES`]) +
/// the extension region.
pub const DM_HISTORY_MESSAGE_ENTRY_BYTES: usize = 1
    + DeliveryId::BYTE_LEN
    + PacketId::BYTE_LEN
    + 10
    + 1
    + ContentType::MAX_BYTES
    + 3
    + DM_HISTORY_MESSAGE_BODY_BYTES
    + SMALL_EXTENSION_BYTES;

/// One encoded [`DmHistoryEdit`]'s bound: target, edit delivery and edit
/// packet ids (16 + 16 + 32) + edit time (10) + text (three-byte length and
/// [`DIRECT_MESSAGE_TEXT_BYTES`]) + the extension region.
const DM_HISTORY_EDIT_ENTRY_BYTES: usize = 2 * DeliveryId::BYTE_LEN
    + PacketId::BYTE_LEN
    + 10
    + 3
    + DIRECT_MESSAGE_TEXT_BYTES
    + SMALL_EXTENSION_BYTES;

/// One encoded [`DmHistoryDelete`]'s bound: target (16) + time (10) + the
/// extension region.
const DM_HISTORY_DELETE_ENTRY_BYTES: usize = DeliveryId::BYTE_LEN + 10 + SMALL_EXTENSION_BYTES;
/// One encoded [`DmHistoryReaction`]'s bound: target and reaction delivery ids (16 + 16) +
/// reactor (32) + the set (a one-byte count and the emoji with their one-byte lengths) + the
/// revision and the reaction time (two u64 varints, 10 + 10) + the extension region.
pub const DM_HISTORY_REACTION_ENTRY_BYTES: usize = 2 * DeliveryId::BYTE_LEN
    + AccountId::BYTE_LEN
    + 1
    + crate::direct_message::MAX_DM_REACTION_EMOJI
        * (1 + crate::channel_reaction::CHANNEL_REACTION_EMOJI_BYTES)
    + 10
    + 10
    + SMALL_EXTENSION_BYTES;
/// One encoded [`DmHistoryPin`]'s bound: target and pin delivery ids (16 +
/// 16) + actor (32) + the pin flag (1) + the change time (10) + the extension
/// region.
pub const DM_HISTORY_PIN_ENTRY_BYTES: usize =
    2 * DeliveryId::BYTE_LEN + AccountId::BYTE_LEN + 1 + 10 + SMALL_EXTENSION_BYTES;
/// Polls: one encoded [`DmHistoryPoll`]'s bound: target and definition
/// delivery ids (16 + 16) + author (32) + the question (2 + 1,200) + the
/// options (1 + 10 * (2 + 320)) + the flags (1 + 1) + the scheduled end
/// (1 + 10) + the creation time (10) + the extension region.
pub const DM_HISTORY_POLL_ENTRY_BYTES: usize = 2 * DeliveryId::BYTE_LEN
    + AccountId::BYTE_LEN
    + 2
    + crate::direct_message::POLL_QUESTION_BYTES
    + 1
    + crate::direct_message::POLL_OPTIONS * (2 + crate::direct_message::POLL_OPTION_BYTES)
    + 1
    + 1
    + (1 + 10)
    + 10
    + SMALL_EXTENSION_BYTES;
/// Polls: one encoded [`DmHistoryPollVote`]'s bound: target and vote delivery
/// ids (16 + 16) + voter (32) + choices (2) + the vote time (10) + the
/// extension region.
pub const DM_HISTORY_POLL_VOTE_ENTRY_BYTES: usize =
    2 * DeliveryId::BYTE_LEN + AccountId::BYTE_LEN + 2 + 10 + SMALL_EXTENSION_BYTES;
/// Polls: one encoded [`DmHistoryPollEnd`]'s bound: target and end delivery
/// ids (16 + 16) + author (32) + the end time (10) + the extension region.
pub const DM_HISTORY_POLL_END_ENTRY_BYTES: usize =
    2 * DeliveryId::BYTE_LEN + AccountId::BYTE_LEN + 10 + SMALL_EXTENSION_BYTES;

/// One encoded [`DmHistoryRead`]'s bound: the time
/// (10) + the extension region.
const DM_HISTORY_THROUGH_ENTRY_BYTES: usize = 10 + SMALL_EXTENSION_BYTES;

/// One encoded [`DmHistoryAppUpdate`]'s bound: author account and device
/// (32 + 32) + signed time (a u64 varint, 10) + the update (three-byte length
/// and [`crate::webxdc::WEBXDC_UPDATE_BODY_BYTES`]) + the extension region.
pub const DM_HISTORY_APP_UPDATE_ENTRY_BYTES: usize = AccountId::BYTE_LEN
    + DeviceId::BYTE_LEN
    + 10
    + 3
    + crate::webxdc::WEBXDC_UPDATE_BODY_BYTES
    + SMALL_EXTENSION_BYTES;

/// The bound of one entry's payload, whatever its kind: a text DM's, or a
/// mini app update's (note 33, S3), whichever is larger, so a newer kind is
/// never refused on size before its kind is read.
pub const DM_HISTORY_ENTRY_PAYLOAD_BYTES: usize =
    if DM_HISTORY_MESSAGE_ENTRY_BYTES > DM_HISTORY_APP_UPDATE_ENTRY_BYTES {
        DM_HISTORY_MESSAGE_ENTRY_BYTES
    } else {
        DM_HISTORY_APP_UPDATE_ENTRY_BYTES
    };

const _: () = assert!(
    ContentType::MAX_BYTES < 128
        && DM_HISTORY_MESSAGE_BODY_BYTES < 1 << 21
        && DM_HISTORY_EDIT_ENTRY_BYTES <= DM_HISTORY_ENTRY_PAYLOAD_BYTES
        && DM_HISTORY_REACTION_ENTRY_BYTES <= DM_HISTORY_ENTRY_PAYLOAD_BYTES
        && DM_HISTORY_PIN_ENTRY_BYTES <= DM_HISTORY_ENTRY_PAYLOAD_BYTES
        && DM_HISTORY_POLL_ENTRY_BYTES <= DM_HISTORY_ENTRY_PAYLOAD_BYTES
        && DM_HISTORY_POLL_VOTE_ENTRY_BYTES <= DM_HISTORY_ENTRY_PAYLOAD_BYTES
        && DM_HISTORY_POLL_END_ENTRY_BYTES <= DM_HISTORY_ENTRY_PAYLOAD_BYTES
        && DM_HISTORY_APP_UPDATE_ENTRY_BYTES <= DM_HISTORY_ENTRY_PAYLOAD_BYTES
        && crate::webxdc::WEBXDC_UPDATE_BODY_BYTES < 1 << 21
);

/// A history log's random id; a changed id tells a sibling to restart its
/// cursor from 0.
pub type DmHistoryLogId = [u8; DM_HISTORY_LOG_ID_BYTES];

/// One copied DM's body: exactly the plaintext of its content type.
pub type DmHistoryMessageBody = BoundedBytes<DM_HISTORY_MESSAGE_BODY_BYTES>;

/// One entry's payload: the canonical body of its kind.
pub type DmHistoryEntryPayload = BoundedBytes<DM_HISTORY_ENTRY_PAYLOAD_BYTES>;

/// The content type of a [`DmSiblingCopy`] packet (P-SIBLING-MAILBOX-CARRIER): a `GENERIC`
/// packet one device of an account seals to its own account's siblings, schema 1, `INLINE`, with
/// no expiry. It is no friend-packet content, so friend ingress refuses it.
pub const DM_SIBLING_COPY_CONTENT_TYPE: &str = "application/vnd.hub.dm-sibling-copy.v1";

/// The framing a [`DmSiblingCopy`] adds around its entry's payload: version (1) + the entry's
/// `seq` (a u64 varint, 10), `peer` (32), `kind` (a u16 varint, 3) and the payload's length (3,
/// the payload bound being under 2^21) = 49, rounded up to 64.
const DM_SIBLING_COPY_FRAMING_BYTES: usize = 64;

/// One encoded [`DmSiblingCopy`]'s bound: its largest entry's payload, the framing, then the
/// extension region. About 26 KiB, far under the inline payload.
pub const DM_SIBLING_COPY_BODY_BYTES: usize =
    DM_HISTORY_ENTRY_PAYLOAD_BYTES + DM_SIBLING_COPY_FRAMING_BYTES + SMALL_EXTENSION_BYTES;

const _: () = assert!(
    1 + 10 + AccountId::BYTE_LEN + 3 + 3 <= DM_SIBLING_COPY_FRAMING_BYTES
        && DM_HISTORY_ENTRY_PAYLOAD_BYTES < 1 << 21
        && DM_SIBLING_COPY_BODY_BYTES <= INLINE_PLAINTEXT_PAYLOAD_BYTES
);

/// One history log row the sending device authored -- a sent DM, an edit, a delete, an own
/// reaction, or a read marker -- exactly as a live session serves it: `entry.seq` is its
/// place in the sender's log. The plaintext of a [`DM_SIBLING_COPY_CONTENT_TYPE`] packet, which
/// a sibling admits as it admits a live page's entry. An entry of a kind this build does not know
/// keeps the copy valid (P-FORWARD-COMPAT); the receiver decides what to do with it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmSiblingCopy {
    pub version: WireVersion,
    pub entry: DmHistoryEntry,
    pub ext: OpaqueExtensions,
}

impl DmSiblingCopy {
    pub fn validate_shape(&self) -> Result<(), DmHistoryShapeError> {
        self.entry.validate_shape()
    }
}

/// The first frame each side sends: its log and the newest `seq` in it, 0 for
/// an empty log.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmHistoryHello {
    pub version: WireVersion,
    pub log_id: DmHistoryLogId,
    pub head_seq: u64,
    pub ext: OpaqueExtensions,
}

impl DmHistoryHello {
    pub fn validate_shape(&self) -> Result<(), DmHistoryShapeError> {
        validate_log_id(&self.log_id)
    }
}

/// A pull: the entries of `log_id` after `after_seq`, at most `max_entries`
/// of them, between 1 and [`DM_HISTORY_PAGE_ENTRIES`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmHistoryWant {
    pub version: WireVersion,
    pub log_id: DmHistoryLogId,
    pub after_seq: u64,
    pub max_entries: u16,
    pub ext: OpaqueExtensions,
}

impl DmHistoryWant {
    pub fn validate_shape(&self) -> Result<(), DmHistoryShapeError> {
        validate_log_id(&self.log_id)?;
        if self.max_entries == 0 || usize::from(self.max_entries) > DM_HISTORY_PAGE_ENTRIES {
            return Err(DmHistoryShapeError::InvalidMaxEntries);
        }
        Ok(())
    }
}

/// The answer to one Want: entries in strictly ascending `seq`, the cursor
/// the next Want resumes after (`next_seq`, at least the last entry's `seq`)
/// and the log's head when the page was cut (at least `next_seq`). Rows a
/// newer event replaced leave gaps in `seq`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmHistoryPage {
    pub version: WireVersion,
    pub log_id: DmHistoryLogId,
    pub entries: BoundedVec<DmHistoryEntry, DM_HISTORY_PAGE_ENTRIES>,
    pub next_seq: u64,
    pub head_seq: u64,
    pub ext: OpaqueExtensions,
}

impl DmHistoryPage {
    pub fn validate_shape(&self) -> Result<(), DmHistoryShapeError> {
        validate_log_id(&self.log_id)?;
        let mut previous = 0;
        for entry in self.entries.as_slice() {
            entry.validate_shape()?;
            if entry.seq <= previous {
                return Err(DmHistoryShapeError::EntriesNotAscending);
            }
            previous = entry.seq;
        }
        if self.next_seq < previous || self.head_seq < self.next_seq {
            return Err(DmHistoryShapeError::InvalidCursor);
        }
        Ok(())
    }
}

/// What one history log row records. Open (P-FORWARD-COMPAT D3): a row of a
/// kind this build does not know keeps its payload as received, and the
/// cursor moves past it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DmHistoryEntryKind(u16);

impl DmHistoryEntryKind {
    pub const MESSAGE: Self = Self(1);
    pub const EDIT: Self = Self(2);
    pub const DELETE: Self = Self(3);
    pub const READ: Self = Self(5);
    pub const REACTION: Self = Self(6);
    /// #182: a friend device's local share decision. Even, so an older sibling skips it.
    pub const SHARE_DECISION: Self = Self(8);
    /// #142: a DM pin or unpin. Even, so an older sibling keeps the row's
    /// payload as received and moves its cursor past it.
    pub const PIN: Self = Self(10);
    /// Polls: a DM poll definition. Even, so an older sibling skips it.
    pub const POLL: Self = Self(12);
    /// Polls: a DM poll vote. Even, so an older sibling skips it.
    pub const POLL_VOTE: Self = Self(14);
    /// Polls: a DM poll end. Even, so an older sibling skips it.
    pub const POLL_END: Self = Self(16);
    /// The account's own newest Space read positions (owner decision 2026-11-21), latest-state:
    /// a [`crate::sibling_wake::SiblingWakeReads`] whose row names the account itself as its
    /// `peer`, since it is about no conversation. Even, so an older sibling skips it.
    pub const SPACE_READS: Self = Self(18);
    /// Note 33, S3: one mini app state update with its original author and
    /// signed time ([`DmHistoryAppUpdate`]), whichever side of the DM wrote it.
    /// Even, so an older sibling keeps the row's payload as received and moves
    /// its cursor past it.
    pub const APP_UPDATE: Self = Self(20);

    #[must_use]
    pub const fn code(self) -> u16 {
        self.0
    }

    /// Whether this build knows the kind.
    #[must_use]
    pub const fn is_known(self) -> bool {
        matches!(self.0, 1..=3 | 5 | 6 | 8 | 10 | 12 | 14 | 16 | 18 | 20)
    }
}

impl Serialize for DmHistoryEntryKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u16(self.0)
    }
}

impl<'de> Deserialize<'de> for DmHistoryEntryKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        u16::deserialize(deserializer).map(Self)
    }
}

/// One history log row: `seq`, its place in the serving device's log, never
/// 0; `peer`, the conversation; and `payload`, the canonical body of its
/// `kind` ([`DecodedDmHistoryEntry`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmHistoryEntry {
    pub seq: u64,
    pub peer: AccountId,
    pub kind: DmHistoryEntryKind,
    pub payload: DmHistoryEntryPayload,
}

impl DmHistoryEntry {
    /// The row at `seq` of `peer`'s conversation that records `entry`.
    pub fn encode(
        seq: u64,
        peer: AccountId,
        entry: &DecodedDmHistoryEntry,
    ) -> Result<Self, CanonicalWireError> {
        let (kind, payload) = match entry {
            DecodedDmHistoryEntry::Message(body) => {
                (DmHistoryEntryKind::MESSAGE, encode_canonical_body(body)?)
            }
            DecodedDmHistoryEntry::Edit(body) => {
                (DmHistoryEntryKind::EDIT, encode_canonical_body(body)?)
            }
            DecodedDmHistoryEntry::Delete(body) => {
                (DmHistoryEntryKind::DELETE, encode_canonical_body(body)?)
            }
            DecodedDmHistoryEntry::Read(body) => {
                (DmHistoryEntryKind::READ, encode_canonical_body(body)?)
            }
            DecodedDmHistoryEntry::Reaction(body) => {
                (DmHistoryEntryKind::REACTION, encode_canonical_body(body)?)
            }
            DecodedDmHistoryEntry::ShareDecision(body) => (
                DmHistoryEntryKind::SHARE_DECISION,
                encode_canonical_body(body)?,
            ),
            DecodedDmHistoryEntry::Pin(body) => {
                (DmHistoryEntryKind::PIN, encode_canonical_body(body)?)
            }
            DecodedDmHistoryEntry::Poll(body) => {
                (DmHistoryEntryKind::POLL, encode_canonical_body(body)?)
            }
            DecodedDmHistoryEntry::PollVote(body) => {
                (DmHistoryEntryKind::POLL_VOTE, encode_canonical_body(body)?)
            }
            DecodedDmHistoryEntry::PollEnd(body) => {
                (DmHistoryEntryKind::POLL_END, encode_canonical_body(body)?)
            }
            DecodedDmHistoryEntry::SpaceReads(body) => (
                DmHistoryEntryKind::SPACE_READS,
                encode_canonical_body(body)?,
            ),
            DecodedDmHistoryEntry::AppUpdate(body) => {
                (DmHistoryEntryKind::APP_UPDATE, encode_canonical_body(body)?)
            }
        };
        let actual = payload.len();
        Ok(Self {
            seq,
            peer,
            kind,
            payload: BoundedBytes::new(payload).map_err(|_| CanonicalWireError::BodyTooLarge {
                body_name: "dm-history-entry-payload-v1",
                actual,
                max: DM_HISTORY_ENTRY_PAYLOAD_BYTES,
            })?,
        })
    }

    /// What the row records. A kind, or a critical field, this build does not
    /// know is [`CanonicalWireError::Unknown`].
    pub fn decode(&self) -> Result<DecodedDmHistoryEntry, CanonicalWireError> {
        let payload = self.payload.as_slice();
        match self.kind {
            DmHistoryEntryKind::MESSAGE => {
                decode_canonical_body(payload).map(DecodedDmHistoryEntry::Message)
            }
            DmHistoryEntryKind::EDIT => {
                decode_canonical_body(payload).map(DecodedDmHistoryEntry::Edit)
            }
            DmHistoryEntryKind::DELETE => {
                decode_canonical_body(payload).map(DecodedDmHistoryEntry::Delete)
            }
            DmHistoryEntryKind::READ => {
                decode_canonical_body(payload).map(DecodedDmHistoryEntry::Read)
            }
            DmHistoryEntryKind::REACTION => {
                decode_canonical_body(payload).map(DecodedDmHistoryEntry::Reaction)
            }
            DmHistoryEntryKind::SHARE_DECISION => {
                decode_canonical_body(payload).map(DecodedDmHistoryEntry::ShareDecision)
            }
            DmHistoryEntryKind::PIN => {
                decode_canonical_body(payload).map(DecodedDmHistoryEntry::Pin)
            }
            DmHistoryEntryKind::POLL => {
                decode_canonical_body(payload).map(DecodedDmHistoryEntry::Poll)
            }
            DmHistoryEntryKind::POLL_VOTE => {
                decode_canonical_body(payload).map(DecodedDmHistoryEntry::PollVote)
            }
            DmHistoryEntryKind::POLL_END => {
                decode_canonical_body(payload).map(DecodedDmHistoryEntry::PollEnd)
            }
            DmHistoryEntryKind::SPACE_READS => {
                decode_canonical_body(payload).map(DecodedDmHistoryEntry::SpaceReads)
            }
            DmHistoryEntryKind::APP_UPDATE => {
                decode_canonical_body(payload).map(DecodedDmHistoryEntry::AppUpdate)
            }
            kind => Err(CanonicalWireError::Unknown(UnknownPart::Kind(kind.code()))),
        }
    }

    /// A nonzero `seq` and `peer`, and a payload that is its kind's, or one
    /// this build does not know.
    pub fn validate_shape(&self) -> Result<(), DmHistoryShapeError> {
        if self.seq == 0 || all_zero(self.peer.as_bytes()) {
            return Err(DmHistoryShapeError::InvalidEntry);
        }
        match self.decode() {
            Ok(_) | Err(CanonicalWireError::Unknown(_)) => Ok(()),
            Err(_) => Err(DmHistoryShapeError::InvalidEntry),
        }
    }
}

/// A history log row's record, by kind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DecodedDmHistoryEntry {
    Message(DmHistoryMessage),
    Edit(DmHistoryEdit),
    Delete(DmHistoryDelete),
    Read(DmHistoryRead),
    Reaction(DmHistoryReaction),
    Pin(DmHistoryPin),
    /// Polls: a poll definition with its options and settings.
    Poll(DmHistoryPoll),
    /// Polls: a vote's whole current choice set.
    PollVote(DmHistoryPollVote),
    /// Polls: an author's early end.
    PollEnd(DmHistoryPollEnd),
    /// Note 33, S3: one mini app state update with its original author, either
    /// side of the conversation.
    AppUpdate(DmHistoryAppUpdate),
    /// #182: a friend device's local share decision, never sent to the requester.
    ShareDecision(DmHistoryShareDecision),
    /// The account's own newest Space read positions; the row's `peer` is the account.
    SpaceReads(crate::sibling_wake::SiblingWakeReads),
}

/// One account's add/removal of one emoji. Conversation/actor authority,
/// target tombstone/pending state and time clamping are archive admission rules.
/// Yapps lane 2 (review 5.6): one mini app update as a device holds it, with
/// who wrote it. `author_account` is this account or the conversation's
/// peer; `author_device` and `update.serial` are the original author's, so a
/// copy dedupes on them whichever device served it; `signed_at_ms` is the
/// author's signed time, which a peer's update is paced on. `update` is the
/// canonical [`crate::webxdc::DirectMessageAppUpdate`] body.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmHistoryAppUpdate {
    pub author_account: AccountId,
    pub author_device: DeviceId,
    pub signed_at_ms: u64,
    pub update: BoundedBytes<{ crate::webxdc::WEBXDC_UPDATE_BODY_BYTES }>,
    pub ext: OpaqueExtensions,
}

impl DmHistoryAppUpdate {
    /// The entry of `update`, written by `author_device` of `author_account`
    /// at `signed_at_ms`.
    pub fn new(
        author_account: AccountId,
        author_device: DeviceId,
        signed_at_ms: u64,
        update: &crate::webxdc::DirectMessageAppUpdate,
    ) -> Result<Self, CanonicalWireError> {
        let encoded = encode_canonical_body(update)?;
        let actual = encoded.len();
        Ok(Self {
            author_account,
            author_device,
            signed_at_ms,
            update: BoundedBytes::new(encoded).map_err(|_| CanonicalWireError::BodyTooLarge {
                body_name: "dm-history-app-update-v1",
                actual,
                max: crate::webxdc::WEBXDC_UPDATE_BODY_BYTES,
            })?,
            ext: OpaqueExtensions::default(),
        })
    }

    /// The update itself.
    pub fn update(&self) -> Result<crate::webxdc::DirectMessageAppUpdate, CanonicalWireError> {
        decode_canonical_body(self.update.as_slice())
    }

    pub fn validate_shape(&self) -> Result<(), DmHistoryShapeError> {
        if all_zero(self.author_account.as_bytes())
            || all_zero(self.author_device.as_bytes())
            || self.signed_at_ms == 0
            || self.update().is_err()
        {
            return Err(DmHistoryShapeError::InvalidEntry);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmHistoryReaction {
    pub target: DeliveryId,
    pub reaction_delivery_id: DeliveryId,
    pub reactor: AccountId,
    /// The reactor's whole set ([`crate::direct_message::DirectMessageReaction`]).
    pub emojis: crate::direct_message::DirectMessageReactionSet,
    pub revision: u64,
    pub reacted_at_ms: u64,
    pub ext: OpaqueExtensions,
}
impl DmHistoryReaction {
    pub fn validate_shape(&self) -> Result<(), DmHistoryShapeError> {
        if all_zero(self.target.as_bytes())
            || all_zero(self.reaction_delivery_id.as_bytes())
            || all_zero(self.reactor.as_bytes())
            || self.target == self.reaction_delivery_id
            || self.reacted_at_ms == 0
            || self.revision == 0
            || self.revision > crate::direct_message::MAX_REACTION_REVISION
            || crate::direct_message::validate_reaction_set(&self.emojis).is_err()
        {
            return Err(DmHistoryShapeError::InvalidEntry);
        }
        Ok(())
    }
}

/// #142: one account's pin or unpin of one DM, as its own devices replay it.
/// `pin_delivery_id` is the pin packet's delivery id, the second half of the
/// `(changed_at_ms, pin_delivery_id)` order that decides the register.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmHistoryPin {
    pub target: DeliveryId,
    /// The delivery id of the pin packet itself.
    pub pin_delivery_id: DeliveryId,
    /// Who pinned or unpinned: this account or the peer.
    pub actor: AccountId,
    pub pinned: bool,
    pub changed_at_ms: u64,
    pub ext: OpaqueExtensions,
}

impl DmHistoryPin {
    pub fn validate_shape(&self) -> Result<(), DmHistoryShapeError> {
        if all_zero(self.target.as_bytes())
            || all_zero(self.pin_delivery_id.as_bytes())
            || all_zero(self.actor.as_bytes())
            || self.target == self.pin_delivery_id
            || self.changed_at_ms == 0
        {
            return Err(DmHistoryShapeError::InvalidEntry);
        }
        Ok(())
    }
}

/// Polls: one account's poll definition, as its own devices and shared
/// history replay it. `definition_delivery_id` is the definition packet's
/// delivery id; `author` is the poll message's author.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmHistoryPoll {
    pub target: DeliveryId,
    pub definition_delivery_id: DeliveryId,
    pub author: AccountId,
    pub question: PollQuestion,
    pub options: PollOptions,
    pub multiple: bool,
    pub show_voters: bool,
    pub ends_at_ms: Option<u64>,
    pub created_at_ms: u64,
    pub ext: OpaqueExtensions,
}

impl DmHistoryPoll {
    pub fn validate_shape(&self) -> Result<(), DmHistoryShapeError> {
        if all_zero(self.target.as_bytes())
            || all_zero(self.definition_delivery_id.as_bytes())
            || all_zero(self.author.as_bytes())
            || self.target == self.definition_delivery_id
            || self.created_at_ms == 0
            || self.ends_at_ms == Some(0)
            || validate_poll_question(&self.question).is_err()
            || validate_poll_options(&self.options).is_err()
        {
            return Err(DmHistoryShapeError::InvalidEntry);
        }
        Ok(())
    }
}

/// Polls: one voter's whole current choice set for a poll message, as the
/// voter's other devices and shared history replay it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmHistoryPollVote {
    pub target: DeliveryId,
    pub vote_delivery_id: DeliveryId,
    pub voter: AccountId,
    pub choices: PollChoices,
    pub voted_at_ms: u64,
    pub ext: OpaqueExtensions,
}

impl DmHistoryPollVote {
    pub fn validate_shape(&self) -> Result<(), DmHistoryShapeError> {
        if all_zero(self.target.as_bytes())
            || all_zero(self.vote_delivery_id.as_bytes())
            || all_zero(self.voter.as_bytes())
            || self.target == self.vote_delivery_id
            || self.voted_at_ms == 0
            || self.choices & !POLL_CHOICE_BITS != 0
        {
            return Err(DmHistoryShapeError::InvalidEntry);
        }
        Ok(())
    }
}

/// Polls: one author's early end of a poll message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmHistoryPollEnd {
    pub target: DeliveryId,
    pub end_delivery_id: DeliveryId,
    pub author: AccountId,
    pub ended_at_ms: u64,
    pub ext: OpaqueExtensions,
}

impl DmHistoryPollEnd {
    pub fn validate_shape(&self) -> Result<(), DmHistoryShapeError> {
        if all_zero(self.target.as_bytes())
            || all_zero(self.end_delivery_id.as_bytes())
            || all_zero(self.author.as_bytes())
            || self.target == self.end_delivery_id
            || self.ended_at_ms == 0
        {
            return Err(DmHistoryShapeError::InvalidEntry);
        }
        Ok(())
    }
}

/// A DM the serving device holds, under the delivery and packet ids both
/// ends archive it by: `SENT` by this account or `RECEIVED` from the peer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmHistoryMessage {
    pub direction: ActivityDirection,
    pub delivery_id: DeliveryId,
    pub packet_id: PacketId,
    pub created_at_ms: u64,
    pub content_type: ContentType,
    pub body: DmHistoryMessageBody,
    pub ext: DmHistoryMessageExt,
}

impl DmHistoryMessage {
    /// #182: whether this message is a copy a friend shared, not a delivered message.
    #[must_use]
    pub fn is_friend_copy(&self) -> bool {
        self.ext.is_friend_copy()
    }

    pub fn validate_shape(&self) -> Result<(), DmHistoryShapeError> {
        if all_zero(self.delivery_id.as_bytes())
            || all_zero(self.packet_id.as_bytes())
            || self.created_at_ms == 0
        {
            return Err(DmHistoryShapeError::InvalidEntry);
        }
        Ok(())
    }
}

extensions! {
    pub struct DmHistoryEditExt {
        /// Routing/sealing context supplied by an authenticated current sibling.
        2 => direction: ActivityDirection,
        /// CLK-A17: the edit's revision of its DM
        /// ([`crate::direct_message::DirectMessageEditExt`]); absent reads as 0.
        4 => revision: u64,
    }
}

/// The newest edit of `target`, itself delivered as `edit_delivery_id` in
/// packet `edit_packet_id`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmHistoryEdit {
    pub target: DeliveryId,
    pub edit_delivery_id: DeliveryId,
    pub edit_packet_id: PacketId,
    pub edited_at_ms: u64,
    pub text: DirectMessageText,
    pub ext: DmHistoryEditExt,
}

impl DmHistoryEdit {
    pub fn validate_shape(&self) -> Result<(), DmHistoryShapeError> {
        if all_zero(self.target.as_bytes())
            || all_zero(self.edit_delivery_id.as_bytes())
            || all_zero(self.edit_packet_id.as_bytes())
            || self.target == self.edit_delivery_id
            || self.edited_at_ms == 0
            || self.text.as_str().trim().is_empty()
        {
            return Err(DmHistoryShapeError::InvalidEntry);
        }
        Ok(())
    }
}

/// `target` was deleted for everyone. `direction` is the side that authored
/// the deleted message: `SENT` for the account itself, `RECEIVED` for the
/// peer. A sibling applies the delete only to a message of that side.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmHistoryDelete {
    pub target: DeliveryId,
    pub direction: ActivityDirection,
    pub deleted_at_ms: u64,
    pub ext: OpaqueExtensions,
}

impl DmHistoryDelete {
    pub fn validate_shape(&self) -> Result<(), DmHistoryShapeError> {
        if all_zero(self.target.as_bytes())
            || self.deleted_at_ms == 0
            || (self.direction != ActivityDirection::SENT
                && self.direction != ActivityDirection::RECEIVED)
        {
            return Err(DmHistoryShapeError::InvalidEntry);
        }
        Ok(())
    }
}

/// The conversation was read through this creation time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmHistoryRead {
    pub through_created_at_ms: u64,
    pub ext: OpaqueExtensions,
}

impl DmHistoryRead {
    pub fn validate_shape(&self) -> Result<(), DmHistoryShapeError> {
        validate_through(self.through_created_at_ms)
    }
}

fn validate_through(through_created_at_ms: u64) -> Result<(), DmHistoryShapeError> {
    if through_created_at_ms == 0 {
        return Err(DmHistoryShapeError::InvalidEntry);
    }
    Ok(())
}

fn validate_log_id(log_id: &DmHistoryLogId) -> Result<(), DmHistoryShapeError> {
    if all_zero(log_id) {
        return Err(DmHistoryShapeError::InvalidLogId);
    }
    Ok(())
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

canonical_body!(
    DmHistoryHello,
    "dm-history-hello-v1",
    DM_HISTORY_HELLO_BODY_BYTES,
    DmHistoryHello::validate_shape;
    ext = FRAME_EXTENSION_BYTES;
    wire = MessageType::DmHistoryHello
);
canonical_body!(
    DmHistoryWant,
    "dm-history-want-v1",
    DM_HISTORY_WANT_BODY_BYTES,
    DmHistoryWant::validate_shape;
    ext = FRAME_EXTENSION_BYTES;
    wire = MessageType::DmHistoryWant
);
canonical_body!(
    DmHistoryPage,
    "dm-history-page-v1",
    DM_HISTORY_PAGE_BODY_BYTES,
    DmHistoryPage::validate_shape;
    ext = FRAME_EXTENSION_BYTES;
    wire = MessageType::DmHistoryPage
);
canonical_body!(
    DmHistoryMessage,
    "dm-history-message-v1",
    DM_HISTORY_MESSAGE_ENTRY_BYTES,
    DmHistoryMessage::validate_shape;
    ext = SMALL_EXTENSION_BYTES
);
canonical_body!(
    DmHistoryEdit,
    "dm-history-edit-v1",
    DM_HISTORY_EDIT_ENTRY_BYTES,
    DmHistoryEdit::validate_shape;
    ext = SMALL_EXTENSION_BYTES
);
canonical_body!(
    DmHistoryDelete,
    "dm-history-delete-v1",
    DM_HISTORY_DELETE_ENTRY_BYTES,
    DmHistoryDelete::validate_shape;
    ext = SMALL_EXTENSION_BYTES
);
canonical_body!(
    DmHistoryRead,
    "dm-history-read-v1",
    DM_HISTORY_THROUGH_ENTRY_BYTES,
    DmHistoryRead::validate_shape;
    ext = SMALL_EXTENSION_BYTES
);
canonical_body!(
    DmHistoryReaction,
    "dm-history-reaction-v1",
    DM_HISTORY_REACTION_ENTRY_BYTES,
    DmHistoryReaction::validate_shape;
    ext = SMALL_EXTENSION_BYTES
);
canonical_body!(
    DmHistoryPin,
    "dm-history-pin-v1",
    DM_HISTORY_PIN_ENTRY_BYTES,
    DmHistoryPin::validate_shape;
    ext = SMALL_EXTENSION_BYTES
);
canonical_body!(
    DmHistoryPoll,
    "dm-history-poll-v1",
    DM_HISTORY_POLL_ENTRY_BYTES,
    DmHistoryPoll::validate_shape;
    ext = SMALL_EXTENSION_BYTES
);
canonical_body!(
    DmHistoryPollVote,
    "dm-history-poll-vote-v1",
    DM_HISTORY_POLL_VOTE_ENTRY_BYTES,
    DmHistoryPollVote::validate_shape;
    ext = SMALL_EXTENSION_BYTES
);
canonical_body!(
    DmHistoryPollEnd,
    "dm-history-poll-end-v1",
    DM_HISTORY_POLL_END_ENTRY_BYTES,
    DmHistoryPollEnd::validate_shape;
    ext = SMALL_EXTENSION_BYTES
);
canonical_body!(
    DmHistoryAppUpdate,
    "dm-history-app-update-v1",
    DM_HISTORY_APP_UPDATE_ENTRY_BYTES,
    DmHistoryAppUpdate::validate_shape;
    ext = SMALL_EXTENSION_BYTES
);
canonical_body!(
    DmSiblingCopy,
    "dm-sibling-copy-v1",
    DM_SIBLING_COPY_BODY_BYTES,
    DmSiblingCopy::validate_shape;
    ext = SMALL_EXTENSION_BYTES
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DmHistoryShapeError {
    #[error("DM history log id is zero")]
    InvalidLogId,
    #[error("DM history want asks for no entries or more than a page")]
    InvalidMaxEntries,
    #[error("DM history entry names no sequence, conversation, delivery or time")]
    InvalidEntry,
    #[error("DM history page entries are not in strictly ascending sequence")]
    EntriesNotAscending,
    #[error("DM history page cursor is behind its entries or ahead of its head")]
    InvalidCursor,
}
