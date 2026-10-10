//! Default Hub resolver and durable mailbox service.

#[cfg(test)]
extern crate self as hub_mailbox;

#[cfg(test)]
#[path = "../tests/support/mod.rs"]
mod test_support;

mod config;
mod health;
mod observability;
mod policy;
mod protocol;
mod route_file;
mod service;
mod store;
mod telemetry;

pub use config::{
    HUB_MAILBOX_DATA_DIR_ENV, MailboxConfigError, MailboxServiceConfig, MailboxServiceMode,
};
pub use health::{MailboxHealth, MailboxHealthSnapshot};
pub use observability::{
    DEFAULT_MAILBOX_OBSERVABILITY_ADDR, MailboxObservabilityError, MailboxObservabilityServer,
};
pub use policy::{
    AdaptiveProofOfWorkPolicy, MailboxAbusePolicy, MailboxPolicyError,
    MailboxProofOfWorkRequirement, MailboxSubmitSource,
};
pub use route_file::{MAX_MAILBOX_ROUTE_FILE_BYTES, MailboxRouteFile, MailboxRouteFileError};
pub use service::{MailboxService, MailboxServiceError, MailboxTransportReadinessError};
pub use store::{
    LeaseAckOutcome, LeaseIndexProgress, MailboxAuditReport, MailboxControlOutcome,
    MailboxFetchLease, MailboxQueueItem, MailboxRecoveryEvidence, MailboxRecoveryPages,
    MailboxStore, MailboxStoreError, MailboxStoreHealthSnapshot, QueueExpiryWork,
    QueueItemSnapshot, QueueSubmitOutcome, ResolverLookup, ResolverPutOutcome, ResolverSnapshot,
    ValidatedResolverRecord,
};
