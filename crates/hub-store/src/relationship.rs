//! Durable, fork-preserving relationship lane evidence.

mod audit;
mod codec;
mod keys;
mod reduction;
mod repository;
mod reservation;

pub(crate) use audit::audit;

pub use repository::{
    MAX_RELATIONSHIP_EVENT_BYTES_PER_ACCOUNT, MAX_RELATIONSHIP_EVENT_BYTES_PER_DIRECTORY,
    MAX_RELATIONSHIP_EVENT_BYTES_PER_DOCUMENT, MAX_RELATIONSHIP_EVENTS_PER_ACCOUNT,
    MAX_RELATIONSHIP_EVENTS_PER_DIRECTORY, MAX_RELATIONSHIP_EVENTS_PER_DOCUMENT,
    MAX_RELATIONSHIP_LANE_SELECTORS_PER_DIRECTION, MAX_RELATIONSHIP_PEERS_PER_ACCOUNT,
    MAX_RELATIONSHIP_PEERS_PER_DIRECTORY, RelationshipAppendOutcome, RelationshipLaneSnapshot,
    RelationshipRepository, RelationshipUsageSnapshot,
};

#[derive(Debug, thiserror::Error)]
pub enum RelationshipStoreError {
    #[error(transparent)]
    Store(#[from] crate::StoreError),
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
    #[error("relationship store is corrupt: {0}")]
    Corrupt(&'static str),
}
