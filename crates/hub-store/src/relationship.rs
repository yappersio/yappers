//! Durable, fork-preserving relationship lane evidence.

mod admission;
mod audit;
pub(crate) mod codec;
pub(crate) mod keys;
mod publication;
pub(crate) mod quarantine;
mod reduction;
mod repair;
mod repository;
pub(crate) mod request_nodes;
pub(crate) mod reservation;
pub(crate) mod retirement;
#[cfg(all(test, windows))]
mod retirement_tests;
mod sync;
pub use retirement::RelationshipSyncedInboundOrderPage;

pub(crate) use audit::audit;
pub(crate) use publication::{
    publish_authored_relationship_in_write, receipt_pin_for_publication_row,
};
pub(crate) use repair::rebuild_derived;
pub(crate) use repository::{persist_usage, read_account_usage, read_directory_usage};
pub(crate) use reservation::reserve_pairing_catalog_in_write;
pub(crate) use sync::apply_document_usage;

pub use admission::{
    PreparedRelationshipCatalogGrowthAdmission, PreparedRelationshipGrowthAdmission,
};
#[allow(unused_imports)]
pub use publication::{
    AuthoredRelationshipPublication, MAX_RELATIONSHIP_FREEZE_BYTES_PER_DOCUMENT,
    MAX_RELATIONSHIP_PUBLICATION_PAGE_RECORDS, MAX_RELATIONSHIP_SAVED_BYTES_PER_ACCOUNT,
    MAX_RELATIONSHIP_SAVED_BYTES_PER_DIRECTORY, PublishedRelationshipPublication,
    PublishedRelationshipRecovery, RelationshipHubCardReceiveError,
    RelationshipHubCardReceiveOutcome, RelationshipPublicationPage,
    RelationshipPublicationPageRecord, RelationshipStagingDisposition,
    StagedRelationshipPublication,
};
pub use quarantine::{
    MAX_LANE_QUARANTINE_PER_ACCOUNT, MAX_LANE_QUARANTINE_PER_DIRECTORY,
    MAX_SELECTOR_QUARANTINE_PER_ACCOUNT, MAX_SELECTOR_QUARANTINE_PER_DIRECTORY,
    RelationshipLaneQuarantineSnapshot, RelationshipQuarantineOutcome,
    RelationshipSelectorQuarantineSnapshot,
};
pub use repository::{
    MAX_RELATIONSHIP_EVENT_BYTES_PER_ACCOUNT, MAX_RELATIONSHIP_EVENT_BYTES_PER_DIRECTORY,
    MAX_RELATIONSHIP_EVENT_BYTES_PER_DOCUMENT, MAX_RELATIONSHIP_EVENTS_PER_ACCOUNT,
    MAX_RELATIONSHIP_EVENTS_PER_DIRECTORY, MAX_RELATIONSHIP_EVENTS_PER_DOCUMENT,
    MAX_RELATIONSHIP_LANE_SELECTORS_PER_DIRECTION, MAX_RELATIONSHIP_PEERS_PER_ACCOUNT,
    MAX_RELATIONSHIP_PEERS_PER_DIRECTORY, RelationshipAppendOutcome, RelationshipLaneSnapshot,
    RelationshipRepository, RelationshipUsageSnapshot,
};
pub use retirement::{
    PreparedRelationshipRetirement, RelationshipInboundOrderEntry, RelationshipInboundOrderPage,
    RelationshipRetirementOutcome,
};
pub use sync::SyncedRelationshipCommit;

#[derive(Debug, thiserror::Error)]
pub enum RelationshipStoreError {
    #[error("retired relationship storage is full; compaction is not available")]
    RetiredStorageQuota,
    #[error("relationship snapshot growth exceeds the encoded admission budget")]
    SnapshotSizeQuota,
    #[error("relationship retirement or admission evidence changed")]
    RetirementCasConflict,
    #[error(transparent)]
    Store(#[from] crate::StoreError),
    /// Pin failures retain their typed inbox cause. Boxed because inbox
    /// admission can itself carry a relationship error.
    #[error(transparent)]
    Inbox(Box<crate::InboxStoreError>),
    #[error(transparent)]
    Document(#[from] crate::DocumentStoreError),
    #[error(transparent)]
    Governance(#[from] crate::GovernanceStoreError),
    #[error(transparent)]
    PairingBootstrap(#[from] crate::PairingBootstrapStoreError),
    #[error(transparent)]
    ViewDocument(#[from] hub_viewbase::RelationshipDocumentError),
    #[error("peer-governance evidence could not be committed")]
    PeerGovernanceUnavailable,
    #[error("relationship lane contains no verified events")]
    EmptyLane,
    #[error("relationship reducer capability contains an invalid event")]
    InvalidVerifiedEvent,
    #[error("local account is outside the relationship selector")]
    LocalAccountOutsideSelector,
    #[error("relationship lane overflow must enter quarantine")]
    LaneOverflowRequiresQuarantine,
    #[error("relationship selector overflow must enter quarantine")]
    SelectorOverflowRequiresQuarantine,
    #[error("relationship lane reduction has no overflow witness")]
    MissingLaneOverflowWitness,
    #[error("relationship direction reduction has no overflow witness")]
    MissingSelectorOverflowWitness,
    #[error("relationship overflow capability omits persisted evidence")]
    StaleOverflowReduction,
    #[error("relationship quarantine requires an existing peer reservation")]
    MissingPeerReservation,
    #[error("relationship lane quarantine quota exceeded")]
    LaneQuarantineQuotaExceeded,
    #[error("relationship selector quarantine quota exceeded")]
    SelectorQuarantineQuotaExceeded,
    #[error("relationship quarantine frontier revision exhausted")]
    QuarantineFrontierRevisionExhausted,
    #[error("relationship publication gate count exhausted")]
    PublicationGateOverflow,
    #[error("relationship staging does not match verified lane authority")]
    InvalidStagingAuthority,
    #[error("relationship staging selectors do not match the received packet")]
    StagingPacketMismatch,
    #[error("relationship publication marker conflicts with persisted packet evidence")]
    PublicationConflict,
    #[error("relationship active publication quota exceeded")]
    PublicationQuotaExceeded,
    #[error("relationship staging quota exceeded")]
    StagingQuotaExceeded,
    #[error("relationship event publication quota exceeded")]
    EventPublicationQuotaExceeded,
    #[error("relationship document publication is invalid")]
    InvalidDocumentPublication,
    /// A synced relationship document failed the named check (test round #32/#43).
    #[error("synced relationship document rejected: {0}")]
    SyncedDocumentRejected(&'static str),
    #[error("relationship publication candidate changed")]
    PublicationCasConflict,
    /// AP-3: the peer's reservation carries a hold, so its document takes no sibling sync. Only
    /// this document is skipped; an account-sync pass goes on with the rest.
    #[error("relationship peer is held")]
    PeerHeld,
    #[error("relationship publication page request is invalid")]
    InvalidPageRequest,
    #[error("published relationship quarantine needs policy-publication validation")]
    PublishedQuarantineUnavailable,
    #[error("relationship lane reduction omits or changes persisted evidence")]
    StaleLaneReduction,
    #[error("relationship document event quota exceeded")]
    DocumentQuotaExceeded,
    #[error("relationship account or directory event count quota exceeded")]
    EventCountQuotaExceeded,
    #[error("relationship account or directory event byte quota exceeded")]
    EventByteQuotaExceeded,
    #[error("relationship peer reservation quota exceeded")]
    PeerQuotaExceeded,
    #[error("account document reserve for relationships is unavailable")]
    AccountDocumentReserveUnavailable,
    #[error("pairing catalog conflicts with durable relationship reservations")]
    PairingCatalogMismatch,
    #[error("relationship store is corrupt: {0}")]
    Corrupt(&'static str),
}

store_error_from_redb!(RelationshipStoreError);
