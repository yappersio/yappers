//! Default Hub resolver and durable mailbox service.

#[cfg(test)]
extern crate self as hub_mailbox;

mod config;
mod health;
mod observability;
mod policy;
mod protocol;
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
pub use service::{MailboxService, MailboxServiceError, MailboxTransportReadinessError};
pub use store::{
    LeaseAckOutcome, MailboxControlOutcome, MailboxFetchLease, MailboxQueueItem, MailboxStore,
    MailboxStoreError, MailboxStoreHealthSnapshot, QueueItemSnapshot, QueueSubmitOutcome,
    ResolverLookup, ResolverPutOutcome, ResolverSnapshot, SpaceEntryPage, SpaceQueuedEntry,
    SpaceSlotAckOutcome, SpaceSubmitAdmission, SpaceSweepOutcome, ValidatedResolverRecord,
};
