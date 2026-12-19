mod account;
pub(crate) mod account_core_target;
mod authorization;
mod cache;
mod catch_up;
mod change_chunks;
pub(crate) mod cpu_lane;
mod document;
mod network;
mod publication;
mod registry;
mod relationship_registry;
mod relationship_session;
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
pub(crate) use network::DeviceSyncPass;
pub use network::{
    DeviceSyncAppliedDocument, DeviceSyncClient, DeviceSyncErrorDetail, DeviceSyncHandler,
    DeviceSyncNetworkError, DeviceSyncReport, DeviceSyncRuntimeConfig, DeviceSyncTarget,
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
#[cfg(test)]
pub(crate) use session::set_commit_admitted_hook_for_app;
pub use session::{
    DocumentSyncProgress, DocumentSyncReceive, DocumentSyncSession, DocumentSyncSessionError,
};
