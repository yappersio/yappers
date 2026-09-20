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
mod room_approval_join_network;
mod room_attachment_sync;
pub(crate) use room_admission::load_account_governance_guard;
mod room_authority;
mod room_authority_transfer;
mod room_branding_provider;
#[cfg(test)]
mod room_branding_provider_tests;
mod room_content_provider;
#[cfg(test)]
pub(crate) mod room_content_provider_tests;
mod room_durability;
#[cfg(test)]
mod room_durability_tests;
mod room_lifecycle_directory;
mod room_live_admission;
mod room_live_network;
mod room_network;
mod room_open_join;
mod room_open_join_network;
#[cfg(test)]
mod room_outbox_tests;
mod room_provider;
#[cfg(test)]
mod room_provider_tests;
mod room_recovery_budget;
mod room_registry;
#[cfg(test)]
mod room_registry_tests;
mod room_session;
#[cfg(test)]
mod room_session_tests;
mod room_sibling_auth;
mod room_sibling_network;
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
pub(crate) use room_admission::{
    AdmittedJoinedRoomClosure, AdmittedSiblingRoomClosure, JoinedRoomClosureAdmissionInput,
    SiblingRoomClosureAdmissionInput, admit_joined_room_closure,
    admit_local_room_channel_index_update, admit_local_room_core_update, admit_local_room_creation,
    admit_local_room_segment_update, admit_sibling_room_closure,
    load_local_accepted_room_authority, rebind_local_room_authority, recover_persisted_room,
};
pub use room_admission::{AdmittedRoomDocument, RoomDocumentAdmissionError};
pub use room_authority::{
    CurrentAcceptedRoomDocument, CurrentRoomAuthority, RoomAuthorityRegistryError,
};
pub(crate) use room_authority::{
    CurrentRoomChannelHistory, CurrentRoomSyncTarget, RoomAuthorityErrorScope,
    RoomAuthorityRegistry,
};
pub use room_branding_provider::RoomBrandingProviderError;
pub(crate) use room_branding_provider::{
    apply_room_branding_provider_claim, author_room_branding_provider_claim,
    author_room_branding_provider_claim_if_current,
    authorize_local_room_branding_provider_claim_send, current_local_room_branding_provider_route,
    has_exact_room_branding_custody, room_branding_provider_pages,
};
pub use room_content_provider::RoomContentProviderError;
pub(crate) use room_content_provider::{
    active_local_attachment_provider_binding, apply_room_content_provider_claim,
    author_room_content_provider_claim, room_content_provider_pages,
};
pub use room_durability::RoomDurabilityAdmissionError;
pub(crate) use room_durability::{
    apply_room_durability_claim, author_room_durability_claim, reconcile_room_durability_outbox,
    reconcile_room_durability_outbox_page,
};
pub(crate) use room_lifecycle_directory::{
    CurrentRoomLifecycleDial, CurrentRoomLifecycleDirectoryError, CurrentRoomLifecycleRoute,
    CurrentRoomSyncLifecycleDial, RoomLifecycleDirectoryPurpose, current_room_lifecycle_directory,
    recheck_room_lifecycle_route_for_dial, recheck_room_lifecycle_route_for_sync,
};
pub use room_live_network::{
    AuthorizedRoomLiveClientSession, AuthorizedRoomLiveResponderSession, RoomLiveIngressHandler,
    RoomLiveNetworkAuth, RoomLiveNetworkError, RoomLiveNetworkResponder, RoomLiveOperationSend,
    RoomLiveResponderSessionHandler,
};
#[cfg(test)]
pub(crate) use room_network::RoomSyncPreCommitGate;
#[cfg(test)]
pub(crate) use room_network::test_support::{
    AlternateProviderFixture, RoomBootstrapFixture, RoomNetworkFixture,
};
pub use room_network::{
    AuthorizedRoomBootstrapIoError, AuthorizedRoomBootstrapJoinerIoError,
    AuthorizedRoomBootstrapJoinerSession, AuthorizedRoomBootstrapMember,
    AuthorizedRoomBootstrapProviderSession, AuthorizedRoomBootstrapSource,
    AuthorizedRoomSyncIoError, AuthorizedRoomSyncSession, RecoveringRoomSyncSession,
    RoomBootstrapDriverError, RoomBootstrapDriverResponder, RoomBootstrapJoinOutcome,
    RoomBootstrapJoinerError, RoomBootstrapNetworkClientError, RoomBootstrapNetworkResponder,
    RoomBootstrapResponderSessionHandler, RoomSiblingDriverError, RoomSiblingDriverResponder,
    RoomSiblingReceiverDriverError, RoomSyncAncillaryRejectedCode, RoomSyncAncillaryResults,
    RoomSyncAncillaryStatus, RoomSyncAncillaryUnavailableCode, RoomSyncCompletion,
    RoomSyncCompletionEvidence, RoomSyncConvergedDocument, RoomSyncDriverError,
    RoomSyncDriverResponder, RoomSyncEqualityPage, RoomSyncEstablishedSession,
    RoomSyncInventoryError, RoomSyncNetworkAuth, RoomSyncNetworkClientError, RoomSyncNetworkError,
    RoomSyncNetworkResponder, RoomSyncProviderError, RoomSyncProviderFailure,
    RoomSyncProviderOutcome, RoomSyncRecoveryRecord, RoomSyncResponderSessionHandler,
    RoomSyncRunOutcome, RoomSyncUnacknowledgedStage, run_room_bootstrap_joiner,
    run_room_bootstrap_provider, run_room_sibling_provider, run_room_sibling_receiver,
    run_room_sync_initiator, run_room_sync_initiator_with_content_provider_catch_up,
    run_room_sync_recovery_initiator, run_room_sync_responder,
};
pub(crate) use room_network::{
    RoomSyncAddressLookup, RoomSyncExecutionPhase, RoomSyncProgressReporter,
    RoomSyncSessionProgress, current_room_sync_equality_page,
};
pub(crate) use room_network::{
    RoomTerminalGovernanceAcceptanceDriverResponder,
    RoomTerminalGovernanceAcceptanceNetworkClientError,
    RoomTerminalGovernanceAcceptanceNetworkResponder, RoomTerminalGovernanceDriverResponder,
    RoomTerminalGovernanceNetworkClientError, RoomTerminalGovernanceNetworkResponder,
    RoomTerminalGovernanceProviderOutcome, run_room_terminal_governance_acceptance_target,
    run_room_terminal_governance_provider,
};
#[cfg(test)]
pub(crate) use room_open_join_network::fail_next_open_result_after_commit;
pub(crate) use room_open_join_network::{RoomOpenJoinNetwork, RoomOpenJoinNetworkError};
pub(crate) use room_provider::{
    RoomAuthorityRoute, RoomAuthorityRouteSyncRecheck, apply_bootstrap_room_provider_hint,
    apply_room_provider_hint, author_room_provider_hint, revalidate_room_authority_route,
    revalidate_room_authority_route_for_sync, revalidate_room_provider_route, room_authority_route,
    room_authority_route_for_device, room_authority_route_is_stale_or_unavailable,
    room_provider_routes, room_sibling_authority_route,
};
pub use room_provider::{RoomProviderLifecycleError, RoomProviderRoute};
pub use room_recovery_budget::RoomRecoveryBusy;
// `pub(crate)`: `scoped_room::sync` (ADR 0055 plan slice S11b1) reuses this
// exact per-room inbound/outbound budget for its own, independent
// `RoomId`-keyed instances rather than inventing a parallel primitive, and
// `scoped_room::session_runtime` (S11c) reuses the same budget's outbound
// side plus its retry/deadline policy for its own dial scheduling; see each
// module's own doc comment. Not part of this crate's public API.
pub(crate) use room_recovery_budget::{
    RECOVERY_TOTAL_DEADLINE, RoomRecoveryBudget, RoomRecoveryPermit, RoomRecoveryRetrySchedule,
};
pub use room_registry::{
    AcceptedRoomDocument, PersistedRoomDocument, RoomDocumentCommit, RoomDocumentRegistry,
    RoomDocumentRegistryError,
};
pub use room_session::{
    AuthorizedRoomSyncPeer, PendingRoomDocumentSync, RecoveringRoomSyncPeer,
    RoomDocumentSyncReceive, RoomDocumentSyncSession, RoomDocumentSyncSessionError,
    RoomSyncPeerAccess, RoomSyncPeerAuthorizationError, RoomSyncPeerAuthorizer,
};
pub use room_sibling_auth::{
    AuthorizedRoomSiblingProvider, AuthorizedRoomSiblingReceiver, PreparedRoomSiblingProviderHello,
    PreparedRoomSiblingReceiverHello, RoomSiblingAuthError, RoomSiblingNetworkAuth,
};
pub use room_sibling_network::{
    AuthorizedRoomSiblingIoError, AuthorizedRoomSiblingProviderSession,
    AuthorizedRoomSiblingReceiverSession, RoomSiblingNetworkClient, RoomSiblingNetworkClientError,
    RoomSiblingNetworkResponder, RoomSiblingResponderSessionHandler,
};
pub use session::{
    DocumentSyncProgress, DocumentSyncReceive, DocumentSyncSession, DocumentSyncSessionError,
};
pub(crate) use space_blob_preflight::revalidate_space_blob_permit_authority;
pub use space_blob_preflight::{
    SpaceBlobPeerAuthorization, SpaceBlobPreflightAuthorityService, SpaceBlobProviderPreparation,
};
