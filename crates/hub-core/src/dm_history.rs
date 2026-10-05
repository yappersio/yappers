//! The DM history log session (P-MULTI-DEVICE-DM, D2): how the current
//! devices of one account hand each other the DMs, edits, deletes, clears and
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
//! Shapes only are checked here. A [`DmHistoryEntry::Message`] body is the
//! plaintext of its original content type, which the receiver validates as
//! packet admission does before it seals the record with its own device key;
//! who may author an edit or delete is checked against the archived target.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalBody, CanonicalShapeError, WireBody, private},
    direct_message::{
        DIRECT_MESSAGE_ATTACHMENTS_BYTES, DIRECT_MESSAGE_REPLY_BYTES, DIRECT_MESSAGE_TEXT_BYTES,
        DirectMessageText,
    },
    ids::{AccountId, DeliveryId, PacketId},
    limits::{
        DM_HISTORY_HELLO_BODY_BYTES, DM_HISTORY_PAGE_BODY_BYTES, DM_HISTORY_PAGE_ENTRIES,
        DM_HISTORY_WANT_BODY_BYTES,
    },
    message::MessageType,
    wire::{ActivityDirection, ContentType, WireVersion},
};

/// The length of a history log's id.
pub const DM_HISTORY_LOG_ID_BYTES: usize = 16;

/// The bound of one copied DM's body: the largest plaintext a DM content type
/// carries, a reply's ([`DIRECT_MESSAGE_REPLY_BYTES`]), so every DM a device
/// admitted from a packet fits one entry.
pub const DM_HISTORY_MESSAGE_BODY_BYTES: usize = DIRECT_MESSAGE_REPLY_BYTES;

const _: () = assert!(
    DIRECT_MESSAGE_TEXT_BYTES <= DM_HISTORY_MESSAGE_BODY_BYTES
        && DIRECT_MESSAGE_ATTACHMENTS_BYTES <= DM_HISTORY_MESSAGE_BODY_BYTES
);

/// A history log's random id; a changed id tells a sibling to restart its
/// cursor from 0.
pub type DmHistoryLogId = [u8; DM_HISTORY_LOG_ID_BYTES];

/// One copied DM's body: exactly the plaintext of its content type.
pub type DmHistoryMessageBody = BoundedBytes<DM_HISTORY_MESSAGE_BODY_BYTES>;

/// The first frame each side sends: its log and the newest `seq` in it, 0 for
/// an empty log.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmHistoryHello {
    pub version: WireVersion,
    pub log_id: DmHistoryLogId,
    pub head_seq: u64,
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
}

impl DmHistoryPage {
    pub fn validate_shape(&self) -> Result<(), DmHistoryShapeError> {
        validate_log_id(&self.log_id)?;
        let mut previous = 0;
        for entry in self.entries.as_slice() {
            entry.validate_shape()?;
            if entry.seq() <= previous {
                return Err(DmHistoryShapeError::EntriesNotAscending);
            }
            previous = entry.seq();
        }
        if self.next_seq < previous || self.head_seq < self.next_seq {
            return Err(DmHistoryShapeError::InvalidCursor);
        }
        Ok(())
    }
}

/// One history log row. `peer` names the conversation; `seq` is the row's
/// place in the serving device's log, never 0.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DmHistoryEntry {
    /// A DM the serving device holds, under the delivery and packet ids both
    /// ends archive it by: `SENT` by this account or `RECEIVED` from `peer`.
    Message {
        seq: u64,
        peer: AccountId,
        direction: ActivityDirection,
        delivery_id: DeliveryId,
        packet_id: PacketId,
        created_at_ms: u64,
        content_type: ContentType,
        body: DmHistoryMessageBody,
    },
    /// The newest edit of `target`, itself delivered as
    /// `edit_delivery_id` in packet `edit_packet_id`.
    Edit {
        seq: u64,
        peer: AccountId,
        target: DeliveryId,
        edit_delivery_id: DeliveryId,
        edit_packet_id: PacketId,
        edited_at_ms: u64,
        text: DirectMessageText,
    },
    /// `target` was deleted for everyone.
    Delete {
        seq: u64,
        peer: AccountId,
        target: DeliveryId,
        deleted_at_ms: u64,
    },
    /// The conversation was cleared through this creation time.
    Clear {
        seq: u64,
        peer: AccountId,
        through_created_at_ms: u64,
    },
    /// The conversation was read through this creation time.
    Read {
        seq: u64,
        peer: AccountId,
        through_created_at_ms: u64,
    },
}

impl DmHistoryEntry {
    #[must_use]
    pub fn seq(&self) -> u64 {
        match self {
            Self::Message { seq, .. }
            | Self::Edit { seq, .. }
            | Self::Delete { seq, .. }
            | Self::Clear { seq, .. }
            | Self::Read { seq, .. } => *seq,
        }
    }

    #[must_use]
    pub fn peer(&self) -> AccountId {
        match self {
            Self::Message { peer, .. }
            | Self::Edit { peer, .. }
            | Self::Delete { peer, .. }
            | Self::Clear { peer, .. }
            | Self::Read { peer, .. } => *peer,
        }
    }

    pub fn validate_shape(&self) -> Result<(), DmHistoryShapeError> {
        if self.seq() == 0 || all_zero(self.peer().as_bytes()) {
            return Err(DmHistoryShapeError::InvalidEntry);
        }
        let valid = match self {
            Self::Message {
                delivery_id,
                packet_id,
                created_at_ms,
                ..
            } => {
                !all_zero(delivery_id.as_bytes())
                    && !all_zero(packet_id.as_bytes())
                    && *created_at_ms != 0
            }
            Self::Edit {
                target,
                edit_delivery_id,
                edit_packet_id,
                edited_at_ms,
                text,
                ..
            } => {
                !all_zero(target.as_bytes())
                    && !all_zero(edit_delivery_id.as_bytes())
                    && !all_zero(edit_packet_id.as_bytes())
                    && target != edit_delivery_id
                    && *edited_at_ms != 0
                    && !text.as_str().trim().is_empty()
            }
            Self::Delete {
                target,
                deleted_at_ms,
                ..
            } => !all_zero(target.as_bytes()) && *deleted_at_ms != 0,
            Self::Clear {
                through_created_at_ms,
                ..
            }
            | Self::Read {
                through_created_at_ms,
                ..
            } => *through_created_at_ms != 0,
        };
        if !valid {
            return Err(DmHistoryShapeError::InvalidEntry);
        }
        Ok(())
    }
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

macro_rules! canonical {
    ($type:ty, $name:literal, $max:expr, $message_type:expr) => {
        impl private::Sealed for $type {}
        impl CanonicalBody for $type {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = $max;
            fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
                self.validate_shape()
                    .map_err(|_| CanonicalShapeError::new(concat!("invalid ", $name)))
            }
        }
        impl WireBody for $type {
            const MESSAGE_TYPE: MessageType = $message_type;
        }
    };
}

canonical!(
    DmHistoryHello,
    "dm-history-hello-v1",
    DM_HISTORY_HELLO_BODY_BYTES,
    MessageType::DmHistoryHello
);
canonical!(
    DmHistoryWant,
    "dm-history-want-v1",
    DM_HISTORY_WANT_BODY_BYTES,
    MessageType::DmHistoryWant
);
canonical!(
    DmHistoryPage,
    "dm-history-page-v1",
    DM_HISTORY_PAGE_BODY_BYTES,
    MessageType::DmHistoryPage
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
