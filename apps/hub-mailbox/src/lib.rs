//! Default Hub resolver and durable mailbox service.

mod config;
mod policy;
mod protocol;
mod service;
mod store;

pub use config::{
    HUB_MAILBOX_DATA_DIR_ENV, MailboxConfigError, MailboxServiceConfig, MailboxServiceMode,
};
pub use policy::{
    AdaptiveProofOfWorkPolicy, MailboxAbusePolicy, MailboxPolicyError,
    MailboxProofOfWorkRequirement, MailboxSubmitSource,
};
pub use service::{MailboxService, MailboxServiceError};
pub use store::{
    LeaseAckOutcome, MailboxControlOutcome, MailboxFetchLease, MailboxQueueItem, MailboxStore,
    MailboxStoreError, QueueItemSnapshot, QueueSubmitOutcome, ResolverPutOutcome, ResolverSnapshot,
    ValidatedResolverRecord,
};
