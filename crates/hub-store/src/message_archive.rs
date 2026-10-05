//! Bounded device-local encrypted message history.

mod admission;
mod audit;
mod codec;
mod history;
mod keys;
mod model;
mod repository;
mod retention;

pub use model::{
    ArchivedMessage, ArchivedMessageBody, CopiedArchiveMessage, MAX_MESSAGE_ARCHIVE_BYTES,
    MAX_MESSAGE_ARCHIVE_PAGE, MAX_MESSAGE_ARCHIVE_RECORDS, MAX_MESSAGES_PER_CONVERSATION,
    MESSAGE_ARCHIVE_CONTENT_TYPE, MESSAGE_ARCHIVE_RETENTION_MS, MessageArchiveCursor,
    MessageArchiveHistoryEntry, MessageArchiveHistoryPage, MessageArchiveInsertOutcome,
    MessageArchivePage, MessageArchiveRepository, MessageArchiveStoreError, MessageArchiveUsage,
};

#[cfg(test)]
pub(crate) use admission::insert_in_write;
pub(crate) use admission::{apply_prepared_in_write_default, prepare_insert};
pub(crate) use audit::audit;
pub(crate) use history::migrate_to_76_in_write;
pub(crate) use retention::initialize_or_audit_usage;

#[cfg(test)]
mod tests;
