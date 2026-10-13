//! Device-local encrypted message history. The archive keeps every DM it admits (R-STORE-1):
//! it has no age, count or byte limit, and only the user removes messages.

mod admission;
mod attachments;
mod audit;
mod carrier;
mod changes;
mod codec;
mod copied_tombstones;
mod history;
pub(crate) use history::record_cursor_in_write;
mod keys;
mod model;
mod pending_cleanup;
mod rebuild;
// Inactive until complete pending/history and audit/repair wiring is reviewed.
#[allow(dead_code)]
mod reactions;
mod repair;
mod repository;
mod sibling_changes;
mod usage;

pub use carrier::{
    DM_SIBLING_CARRIER_MAX_INTENTS, DmSiblingCarrierIntent, DmSiblingCarrierSubject,
};
pub use pending_cleanup::PendingArchiveCleanupProgress;
pub use reactions::ArchivedReaction;

pub use model::{
    ArchivedAttachmentAudience, ArchivedAttachmentRef, ArchivedEdit, ArchivedMessage,
    ArchivedMessageBody, AttachmentIndexBackfill, CopiedArchiveMessage, MAX_MESSAGE_ARCHIVE_PAGE,
    MESSAGE_ARCHIVE_CONTENT_TYPE, MessageArchiveCursor, MessageArchiveHistoryEntry,
    MessageArchiveHistoryPage, MessageArchiveInsertOutcome, MessageArchivePage,
    MessageArchiveRepository, MessageArchiveStoreError, MessageArchiveUsage,
};

#[cfg(test)]
pub(crate) use admission::insert_in_write;
pub(crate) use admission::{apply_prepared_direct_message_in_write, prepare_direct_message};
pub(crate) use attachments::dm_source_revision;
pub(crate) use audit::audit;
pub(crate) use carrier::{carrier_mark_in_write, note_carrier_in_write};
pub(crate) use changes::ChangeOutcome;
pub(crate) use copied_tombstones::migrate_to_99_in_write;
pub(crate) use history::migrate_to_76_in_write;
pub(crate) use rebuild::migrate_to_77_in_write;
pub(crate) use repair::repair;
pub(crate) use sibling_changes::{mark_legacy_incoming_tips_in_write, migrate_to_97_in_write};
pub(crate) use usage::initialize_in_write;

#[cfg(test)]
mod tests;

/// Same durable archive writer settings for category parking + cursor commits.
pub(crate) fn durable_archive_write(
    write: &mut redb::WriteTransaction,
) -> Result<(), MessageArchiveStoreError> {
    usage::durable_write(write)
}
