mod account;
// Pure snapshot-bound targets; authorers/producer remain on their legacy paths.
#[allow(dead_code)]
pub(crate) mod account_core_target;
mod authorization;
mod cache;
mod catch_up;
pub(crate) mod cpu_lane;
mod document;
mod network;
mod publication;
mod registry;
// Prepared memory candidates only; no registry/ingress/recovery activation yet.
mod relationship_registry;
mod relationship_session;
#[allow(dead_code)]
pub(crate) mod rotation_preparation;
mod session;

pub(crate) use account::{DocumentOwnerError, DocumentOwners, RoomOwners};
pub use account_core_target::AccountCoreAuthoringError;
pub(crate) use authorization::AccountAuthorityOwner;
pub use authorization::{AuthorizedPeerContext, AuthorizedPeerError, NegotiatedSyncBudget};
#[cfg(feature = "scale-lab")]
pub use cache::DocumentSchemaCacheWork;
pub(crate) use cache::VerifiedDocumentCache;
pub use catch_up::{AuthorizedDocumentSyncOffer, DocumentCatchUpError, DocumentCatchUpPlan};
#[cfg(feature = "scale-lab")]
pub use cpu_lane::DocumentCpuWork;
pub use document::{
    AccountDocumentDescriptor, AppendOutcome, DocumentActor, DocumentError, DocumentLimits,
    DocumentMetrics, ExtractedDocument, RejectedDocumentOperation, RejectedDocumentOperationReason,
    SignedOpDocument,
};
pub use network::{
    AccountViewPublicationErrorDetail, DeviceSyncAppliedDocument, DeviceSyncClient,
    DeviceSyncErrorDetail, DeviceSyncHandler, DeviceSyncNetworkError, DeviceSyncReport,
    DeviceSyncRuntimeConfig, DeviceSyncTarget,
};
pub use publication::{
    LocalDocumentUseCases, LocalPublishOutcome, MAX_RECOVERY_BATCH_RECORDS, PublicationError,
    RecoveryReport,
};
pub use registry::{DocumentRegistry, DocumentRegistryError, PersistedSignedOpDocument};
pub use relationship_registry::{
    PersistedRelationshipDocument, RelationshipDocumentRegistry, RelationshipDocumentRegistryError,
};
pub use relationship_session::{RelationshipSyncSession, RelationshipSyncSessionError};
pub use session::{
    DocumentSyncProgress, DocumentSyncReceive, DocumentSyncSession, DocumentSyncSessionError,
};
