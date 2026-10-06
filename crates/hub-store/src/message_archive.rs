//! Device-local encrypted message history. The archive keeps every DM it admits (R-STORE-1):
//! it has no age, count or byte limit, and only the user removes messages.

mod admission;
mod attachments;
mod audit;
mod codec;
mod history;
mod keys;
mod model;
mod rebuild;
mod repair;
mod repository;
mod usage;

pub use model::{
    ArchivedAttachmentAudience, ArchivedAttachmentRef, ArchivedMessage, ArchivedMessageBody,
    AttachmentIndexBackfill, CopiedArchiveMessage, MAX_MESSAGE_ARCHIVE_PAGE,
    MESSAGE_ARCHIVE_CONTENT_TYPE, MessageArchiveCursor, MessageArchiveHistoryEntry,
    MessageArchiveHistoryPage, MessageArchiveInsertOutcome, MessageArchivePage,
    MessageArchiveRepository, MessageArchiveStoreError, MessageArchiveUsage,
};

#[cfg(test)]
pub(crate) use admission::insert_in_write;
pub(crate) use admission::{apply_prepared_in_write_default, prepare_insert};
pub(crate) use attachments::dm_source_revision;
pub(crate) use audit::audit;
pub(crate) use history::migrate_to_76_in_write;
pub(crate) use rebuild::migrate_to_77_in_write;
pub(crate) use repair::repair;
pub(crate) use usage::initialize_in_write;

#[cfg(test)]
mod tests;
