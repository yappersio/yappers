//! Device-local encrypted message history. The archive keeps what it admits until the user
//! removes it, with one bound against a peer: its incoming records and declared file bytes are
//! capped per conversation, so an accepted sender cannot fill the disk alone. Local and outgoing
//! messages are never bounded.

mod admission;
mod attachments;
mod audit;
mod blocked;
pub(crate) use blocked::remove_blocked_items_in_write;
pub(crate) mod carrier;
pub(crate) mod changes;
pub(crate) mod codec;
pub(crate) mod copied_history;
mod copied_tombstones;
pub(crate) use copied_history::{
    CopiedHistorySource, PreparedCopiedHistory, apply_copied_history_in_write,
    prepare_copied_history,
};
mod history;
mod unknown_body;
pub use unknown_body::direct_message_body_has_unknown;
pub(crate) mod local_clear;
mod mailbox_source;
pub(crate) use history::{
    append_app_update_log_in_write, append_dm_history_share_decision_in_write,
    record_cursor_in_write, remove_app_update_in_write, remove_dm_history_share_decision_in_write,
};
pub(crate) use mailbox_source::current_history_source;
pub(crate) mod keys;
mod model;
mod pending_cleanup;
pub(crate) mod pins;
pub use pins::{ArchivedPin, DmPinCursor, DmPinnedPage, PinOutcome};
// Inactive until complete pending/history and audit/repair wiring is reviewed.
pub(crate) mod polls;
#[allow(dead_code)]
pub(crate) mod reactions;
mod read_receipts;
mod repair;
mod repository;
mod sibling_changes;
mod usage;

pub use carrier::{
    DM_SIBLING_CARRIER_MAX_INTENTS, DmSiblingCarrierIntent, DmSiblingCarrierSubject,
};
pub use pending_cleanup::PendingArchiveCleanupProgress;
pub use polls::{
    ArchivedPollDefinition, ArchivedPollEnd, ArchivedPollTally, ArchivedPollVote,
    MAX_DM_POLL_VOTES, OwedPollDefinition,
};
pub(crate) use polls::{prepare_owed_poll, put_owed_poll_in_write};
pub(crate) use reactions::incoming_history_suppressed;
pub use reactions::{ArchivedReaction, MAX_DM_REACTION_EMOJI, MAX_DM_REACTION_ROWS};

pub use model::{
    ArchivedAppUpdate, ArchivedAttachmentAudience, ArchivedAttachmentRef, ArchivedEdit,
    ArchivedMessage, ArchivedMessageBody, ArchivedMessageOrigin, AttachmentIndexBackfill,
    CopiedArchiveMessage, MAX_AUTOMATIC_DM_DOWNLOAD_BYTES, MAX_MESSAGE_ARCHIVE_PAGE,
    MessageArchiveCursor, MessageArchiveHistoryEntry, MessageArchiveHistoryPage,
    MessageArchiveInsertOutcome, MessageArchivePage, MessageArchiveRepository,
    MessageArchiveStoreError, MessageArchiveUsage,
};

#[cfg(test)]
pub(crate) use admission::insert_in_write;
pub(crate) use admission::{
    PreparedDirectMessage, apply_prepared_direct_message_in_write, prepare_direct_message,
};
pub(crate) use attachments::{
    decode_audience_row as decode_dm_attachment_audience, dm_source_revision,
};
pub(crate) use audit::audit;
pub(crate) use carrier::{carrier_mark_in_write, note_carrier_in_write};
pub(crate) use changes::ChangeOutcome;
pub(crate) use repair::repair;
pub(crate) use usage::initialize_in_write;

#[cfg(test)]
pub(crate) mod tests;
