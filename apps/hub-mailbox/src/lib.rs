//! Default Hub resolver and durable mailbox service.

mod config;
mod service;
mod store;

pub use config::{HUB_MAILBOX_DATA_DIR_ENV, MailboxConfigError, MailboxServiceConfig};
pub use service::{MailboxService, MailboxServiceError};
pub use store::{
    MailboxStore, MailboxStoreError, ResolverPutOutcome, ResolverSnapshot, ValidatedResolverRecord,
};
