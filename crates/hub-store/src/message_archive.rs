//! Bounded device-local encrypted message history.

#[cfg_attr(not(test), allow(dead_code))]
mod admission;
mod audit;
#[cfg_attr(not(test), allow(dead_code))]
mod codec;
mod keys;
#[cfg_attr(not(test), allow(dead_code))]
mod model;
mod repository;
#[cfg_attr(not(test), allow(dead_code))]
mod retention;

pub use model::{
    ArchivedMessage, MAX_MESSAGE_ARCHIVE_BYTES, MAX_MESSAGE_ARCHIVE_PAGE,
    MAX_MESSAGE_ARCHIVE_RECORDS, MAX_MESSAGES_PER_CONVERSATION, MESSAGE_ARCHIVE_CONTENT_TYPE,
    MESSAGE_ARCHIVE_RETENTION_MS, MessageArchiveInsertOutcome, MessageArchivePage,
    MessageArchiveRepository, MessageArchiveStoreError, MessageArchiveUsage,
};

#[cfg(test)]
pub(crate) use admission::insert_in_write;
#[allow(unused_imports)]
pub(crate) use admission::{apply_prepared_in_write_default, prepare_insert};
pub(crate) use audit::audit;
pub(crate) use retention::initialize_or_audit_usage;

#[cfg(test)]
mod tests;
