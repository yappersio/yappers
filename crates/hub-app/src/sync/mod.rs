mod account;
mod authorization;
mod catch_up;
mod document;
mod network;
mod publication;
mod registry;
mod relationship_registry;
mod relationship_session;
mod room_admission;
pub(crate) use room_admission::load_account_governance_guard;
mod room_authority;
mod room_branding_provider;
mod room_content_provider;
mod room_durability;
mod room_provider;
mod room_registry;
#[cfg(test)]
mod room_registry_tests;
mod room_session;
#[cfg(test)]
mod room_session_tests;
mod session;
mod space_blob_preflight;

pub(crate) use account::{DocumentOwnerError, DocumentOwners, RoomOwners};
pub(crate) use authorization::AccountAuthorityOwner;
pub use authorization::{AuthorizedPeerContext, AuthorizedPeerError, NegotiatedSyncBudget};
pub use catch_up::{AuthorizedDocumentSyncOffer, DocumentCatchUpError, DocumentCatchUpPlan};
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
pub use room_admission::{AdmittedRoomDocument, RoomDocumentAdmissionError};
pub(crate) use room_admission::{
    admit_local_room_channel_index_update, admit_local_room_core_update, admit_local_room_creation,
    admit_local_room_segment_update, load_local_accepted_room_authority,
    rebind_local_room_authority, recover_persisted_room,
};
pub use room_authority::{
    CurrentAcceptedRoomDocument, CurrentRoomAuthority, RoomAuthorityRegistryError,
};
pub(crate) use room_authority::{CurrentRoomChannelHistory, RoomAuthorityRegistry};
pub use room_branding_provider::RoomBrandingProviderError;
pub(crate) use room_branding_provider::{
    apply_room_branding_provider_claim, author_room_branding_provider_claim,
};
pub use room_content_provider::RoomContentProviderError;
pub(crate) use room_content_provider::{
    active_local_attachment_provider_binding, apply_room_content_provider_claim,
    author_room_content_provider_claim,
};
pub use room_durability::RoomDurabilityAdmissionError;
pub(crate) use room_durability::{
    apply_room_durability_claim, author_room_durability_claim, reconcile_room_durability_outbox,
};
pub use room_provider::RoomProviderLifecycleError;
pub(crate) use room_provider::{
    apply_room_provider_hint, author_room_provider_hint, revalidate_room_authority_route,
    room_authority_route, room_authority_route_for_device, room_sibling_authority_route,
};
pub use room_registry::{
    AcceptedRoomDocument, PersistedRoomDocument, RoomDocumentCommit, RoomDocumentRegistry,
    RoomDocumentRegistryError,
};
pub use room_session::{
    AuthorizedRoomSyncPeer, PendingRoomDocumentSync, RoomDocumentSyncReceive,
    RoomDocumentSyncSession, RoomDocumentSyncSessionError, RoomSyncPeerAuthorizationError,
    RoomSyncPeerAuthorizer,
};
pub use session::{
    DocumentSyncProgress, DocumentSyncReceive, DocumentSyncSession, DocumentSyncSessionError,
};
pub(crate) use space_blob_preflight::revalidate_space_blob_permit_authority;
pub use space_blob_preflight::{
    SpaceBlobPeerAuthorization, SpaceBlobPreflightAuthorityService, SpaceBlobProviderPreparation,
};
