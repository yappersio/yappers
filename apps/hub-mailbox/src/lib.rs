//! Default Hub resolver and durable mailbox service.

/// Current mailbox service adapters; product startup is wired during integration.
pub mod mailbox_next;

#[cfg(test)]
extern crate self as hub_mailbox;

#[cfg(test)]
#[path = "../tests/support/mod.rs"]
mod test_support;

mod config;
mod database;
mod health;
mod observability;
mod policy;
mod policy_file;
mod protocol;
mod push;
mod route_file;
mod server_time;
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
    AdaptiveProofOfWorkPolicy, MAX_ACTIVE_LEASES, MAX_INACTIVE_INBOX_DAYS, MAX_INBOX_BYTES,
    MAX_INBOX_ITEMS, MAX_RECOVERY_BUDGET_BYTES, MAX_RESOLVER_BUDGET_BYTES, MAX_RESOLVER_RECORDS,
    MAX_SENDER_INBOX_BYTES, MAX_SENDER_INBOX_ITEMS, MAX_STORE_BUDGET_BYTES, MAX_STORE_BUDGET_ITEMS,
    MIN_INACTIVE_INBOX_DAYS, MIN_RECOVERY_BUDGET_BYTES, MIN_RESOLVER_BUDGET_BYTES,
    MailboxAbusePolicy, MailboxPolicy, MailboxPolicyError, MailboxProofOfWorkRequirement,
    MailboxStorageLimits, MailboxStoragePolicy, MailboxSubmitSource,
};
pub use policy_file::{
    MAX_MAILBOX_POLICY_FILE_BYTES, MailboxPolicyFileError, MailboxPolicySettings,
    load_mailbox_policy,
};
pub use push::{DEFAULT_PUSH_GATEWAY_URL, MailboxPushSettings};
pub use route_file::{MAX_MAILBOX_ROUTE_FILE_BYTES, MailboxRouteFile, MailboxRouteFileError};
pub use service::{MailboxService, MailboxServiceError, MailboxTransportReadinessError};
pub use store::{
    LeaseAckOutcome, MailboxAuditReport, MailboxBudgetReport, MailboxControlOutcome,
    MailboxFetchLease, MailboxQueueItem, MailboxRecoveryEvidence, MailboxRecoveryPages,
    MailboxStore, MailboxStoreError, MailboxStoreHealthSnapshot, QueueExpiryWork,
    QueueItemSnapshot, QueueSubmitOutcome, ResolverLookup, ResolverPutOutcome, ResolverSnapshot,
    SUBMIT_REFUSAL_REASONS, ValidatedResolverRecord,
};
