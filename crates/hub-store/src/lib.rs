//! Durable source-chain, document, inbox, and outbox storage.

#[cfg(test)]
extern crate self as hub_store;

mod accepted_contact_manifest_adoption;
mod accepted_contact_route;
mod account_backup;
mod account_view;
mod activity_publication;
mod activity_retention;
mod audio_session;
mod authority_commit;
mod content_gc;
mod content_meta;
mod content_provider_store;
mod content_resource_policy;
mod content_staging;
mod data_dir;
mod db;
mod device_route;
mod document_recovery;
mod documents;
mod durable_fs;
mod error;
mod governance;
mod hub_card;
mod identity_init;
mod inbox;
mod local_diagnostics;
mod mailbox_receipt_obligation;
mod mailbox_terminal;
mod manifest;
mod manifest_adoption;
mod message_archive;
mod outbox;
mod packet_persistence;
mod pairing_bootstrap;
mod pairing_catch_up;
mod peer_destination;
mod peer_governance;
mod peer_governance_refresh;
mod room_scoped_admission;
pub use room_scoped_admission::{
    MAX_ROOM_SCOPED_ADMISSION_EPOCH_KEY_GRANTS, MAX_ROOM_SCOPED_ADMISSION_KEY_GRANTS,
    MAX_ROOM_SCOPED_ADMISSION_OBJECTS, MAX_ROOM_SCOPED_ADMISSION_OPERATIONS,
    MAX_ROOM_SCOPED_KNOWN_ROOMS, MAX_ROOM_SCOPED_KNOWN_SCOPES, RoomScopedAdmissionBatch,
    RoomScopedAdmissionError, RoomScopedAdmissionItem, RoomScopedAdmissionObject,
    RoomScopedAdmissionOutcome, RoomScopedAdmissionScopeHeads,
};
mod room_scoped_durable;
pub use room_scoped_durable::{RoomScopedDurableDocument, RoomScopedDurableStoreError};
mod room_scoped_join_request;
pub use room_scoped_join_request::{
    MAX_ROOM_SCOPED_JOIN_REQUESTS, MAX_ROOM_SCOPED_JOIN_REQUESTS_PER_ROOM, RoomScopedJoinRequest,
    RoomScopedJoinRequestError, RoomScopedJoinRequestPut,
};
mod room_scoped_read_marker;
pub use room_scoped_read_marker::{
    MAX_ROOM_SCOPED_READ_MARKERS, RoomScopedReadMarkerError, RoomScopedReadMarkerPosition,
};
mod room_support_staging;
pub use room_support_staging::{
    AcceptedRoomScopedCheckpoint, PredecessorEvidenceMismatch, RoomScopedCheckpointAcceptanceError,
    RoomScopedCheckpointPredecessorEvidence, RoomScopedCheckpointVerificationError,
    RoomScopedIntakeFetch, RoomScopedIntakeRound, RoomScopedOpenGenerationRecoveryCommitError,
    RoomScopedOpenGenerationRecoveryCommitOutcome, RoomScopedRecoveryCommitError,
    RoomScopedRecoveryCommitOutcome, RoomScopedSupportCompletion, RoomScopedSupportCompletionError,
    RoomScopedSupportCompletionInput, RoomScopedSupportCompletionSummary, RoomScopedSupportGap,
    RoomScopedSupportGapEntry, RoomScopedSupportGenerationEvidence,
    RoomScopedSupportGenerationOutcome, RoomScopedSupportIntakeError,
    RoomScopedSupportIntakeGenerationEvidence, RoomScopedSupportIntakeLimits,
    RoomScopedSupportIntakePredecessorEvidence, RoomScopedSupportIntakeRoundState,
    RoomScopedSupportIntakeTarget, RoomScopedSupportManifestBuild,
    RoomScopedSupportManifestBuilderError, RoomScopedSupportProductionResponder,
    RoomScopedWriterTransitionAdmissionError, RoomSupportCausalClosureError,
    RoomSupportCausalClosureSummary, RoomSupportDependencyError, RoomSupportDocumentLookup,
    RoomSupportDocumentSlot, RoomSupportFrontierError, RoomSupportOperationLookup,
    RoomSupportStagingError, RoomSupportStagingStatus, StagedRoomSupportDocumentError,
    StagedRoomSupportSignatureError, VerifiedRoomScopedCheckpoint,
    VerifiedRoomScopedWriterTransition,
};
mod physical_blobs;
mod pins;
mod profile_cache;
mod relationship;
mod repository_usage;
mod room_account_authority;
mod room_approval_join_attempt;
mod room_authority_guard;
mod room_branding;
mod room_branding_fetch_store;
mod room_branding_provider_store;
mod room_channel_catch_up;
mod room_channel_index;
mod room_core;
mod room_core_branding;
mod room_core_generation;
mod room_device_route;
mod room_durability_store;
mod room_existing_recovery;
mod room_freeze;
mod room_genesis_freeze;
mod room_invite_delivery;
mod room_join_grant;
mod room_join_intake;
mod room_join_request;
mod room_joined_closure;
mod room_lifecycle_health;
mod room_member_profile_cache;
mod room_open_join;
mod room_open_join_attempt;
mod room_outbox_store;
mod room_peer_sync_state;
mod room_provider_store;
mod room_retention_compaction;
mod room_retention_quarantine;
mod room_retention_store;
mod room_revision_audit;
mod room_segment;
mod room_sibling_authority_audit;
mod room_sibling_completion;
mod room_sibling_provider_route;
mod room_terminal_governance;
mod schema;
mod schema_init;
mod source_log;
mod space_attachment;
mod space_read_marker;
mod stream_resume;
mod stream_resume_ticket;
mod stream_session;
mod vault;

pub use accepted_contact_manifest_adoption::{
    AcceptedContactExactRouteAdoption, AcceptedContactExactRouteOutcome,
    AcceptedContactManifestAdoption, AcceptedContactManifestAdoptionError,
};
pub use accepted_contact_route::{
    AcceptedContactRouteAuthorityError, PreparedAcceptedContactRouteAuthority,
};
pub use account_backup::AccountBackupRepository;
pub use authority_commit::{
    AppendRevokeWithManifestAndFreezesInput, GovernanceManifestCommit,
    GovernanceManifestCommitError, RelationshipFreezePublication, RoomFreezePublication,
    RoomGenesisFreezePublication,
};
pub use content_gc::{ContentGcRepository, PhysicalBlobGcCompletion};
pub use content_meta::{
    ContentStagingToken, ContentTransferDirection, ContentTransferLease, ContentTransferLeaseToken,
    ContentTransferRecord, ContentTransferRepository, ContentTransferState,
    ContentTransferStoreError, MAX_CONTENT_TRANSFER_BYTES_TOTAL, MAX_CONTENT_TRANSFER_RECORDS,
};
pub use content_provider_store::{
    ContentProviderApply, ContentProviderBook, ContentProviderBookKey, ContentProviderBookPage,
    ContentProviderBookSnapshot, ContentProviderKey, ContentProviderRecord,
    ContentProviderRepository, ContentProviderStoreError, MAX_CONTENT_PROVIDER_BOOK_BYTES_TOTAL,
    MAX_CONTENT_PROVIDER_BOOK_PAGE, MAX_CONTENT_PROVIDER_BOOK_RECORD_BYTES,
    MAX_CONTENT_PROVIDER_BOOK_RECORDS, MAX_CONTENT_PROVIDER_CANDIDATES,
    MAX_CONTENT_PROVIDER_HIGH_WATER, PersistedContentProviderBook,
};
pub use content_resource_policy::{
    ContentResourceConditionPolicy, ContentResourcePolicy, ContentResourcePolicyRecord,
    ContentResourcePolicyRepository, ContentResourcePolicyStoreError,
};
pub use content_staging::{
    ContentSourceFile, ContentStagingCleanup, ContentStagingError, ContentStagingFailure,
    ContentStagingFile, PublishedContent, VerifiedContentStagingFile,
};
pub use data_dir::{DataDir, HUB_DATA_DIR_ENV};
pub use db::Store;
pub use device_route::{
    DeviceRouteCommitToken, DeviceRouteInstallOutcome, DeviceRouteRepository, DeviceRouteSelector,
    DeviceRouteState, DeviceRouteStoreError, MAX_DEVICE_ROUTE_BYTES_PER_ACCOUNT,
    MAX_DEVICE_ROUTE_BYTES_TOTAL, MAX_DEVICE_ROUTES_PER_ACCOUNT, MAX_DEVICE_ROUTES_TOTAL,
    SelectedDeviceRoute,
};
pub use document_recovery::{
    DocumentRecoveryCursor, DocumentRecoveryRepository, DocumentRecoveryStoreError,
};
pub use documents::{
    ActivityRetentionGcReport, CheckpointKind, CheckpointSnapshot, DocumentCatalogEntry,
    DocumentCatalogPage, DocumentDescriptor, DocumentHead, DocumentPage, DocumentPeerCommit,
    DocumentPeerLoad, DocumentRepository, DocumentSnapshot, DocumentStoreError, DocumentSummary,
    MAX_CHECKPOINT_BYTES, MAX_DOCUMENT_BYTES, MAX_DOCUMENT_HEADS, MAX_DOCUMENT_PAGE_RECORDS,
    MAX_DOCUMENTS_PER_ACCOUNT, MAX_DOCUMENTS_TOTAL, MAX_PEER_SYNC_STATE_BYTES,
    MAX_PEER_SYNC_STATES_PER_DOCUMENT, PeerCommitAuthority, PeerSyncKey, PeerSyncStateSnapshot,
    PeerSyncStateUpdate, RelationshipDocumentDescriptor, RelationshipDocumentPeerCommit,
    RelationshipDocumentPeerLoad, RelationshipDocumentSnapshot,
};
pub use error::{StoreError, StoreResult};
pub use governance::{
    GovernanceDeltaApplyError, GovernanceDeltaApplyOutcome, GovernanceDeltaPrepareError,
    GovernancePage, GovernanceRepository, GovernanceStoreError, MAX_GOVERNANCE_BYTES_PER_ACCOUNT,
    MAX_GOVERNANCE_FRONTIER, MAX_GOVERNANCE_OPERATIONS, MAX_GOVERNANCE_PAGE_BYTES,
    PreparedGovernanceDelta, PreparedGovernanceOperation,
};
pub use hub_card::{
    HubCardPutOutcome, HubCardRepository, HubCardSnapshot, HubCardStoreError,
    LocalRouteInstallOutcome, LocalTransportRouteInstallReport, MAILBOX_ROUTE_GRACE_MS,
    MAX_HUB_CARD_BYTES_PER_ACCOUNT, MAX_HUB_CARD_BYTES_TOTAL, MAX_HUB_CARDS_PER_ACCOUNT,
    MAX_HUB_CARDS_TOTAL, MailboxGraceRouteSnapshot, MailboxPollRoutesSnapshot,
    PreparedHubCardContact,
};
pub use identity_init::{
    InitialIdentity, LocalIdentity, LocalIdentityKind, PairedIdentity,
    PairingAttemptRecoverySnapshot, PairingAttemptSnapshot, PairingPublicationPermit,
};
pub use inbox::{
    InboxProcessingClaim, InboxReceiveContext, InboxReceiveKind, InboxReceiveOutcome,
    InboxRepository, InboxStoreError, ReplaySnapshot,
};
pub use mailbox_receipt_obligation::{
    MAX_MAILBOX_RECEIPT_OBLIGATION_PAGE, MAX_MAILBOX_RECEIPT_OBLIGATION_STORED_BYTES,
    MAX_MAILBOX_RECEIPT_OBLIGATION_VALUE_BYTES, MAX_MAILBOX_RECEIPT_OBLIGATIONS,
    MAX_MAILBOX_RECEIPT_OBLIGATIONS_PER_SENDER, MailboxReceiptObligation,
    MailboxReceiptObligationRecordOutcome, MailboxReceiptObligationRepository,
    MailboxReceiptObligationStoreError,
};
pub use mailbox_terminal::{
    MAX_MAILBOX_TERMINAL_ROWS, MAX_MAILBOX_TERMINAL_STORED_BYTES, MailboxTerminalFingerprint,
    MailboxTerminalLookup, MailboxTerminalRecordOutcome, MailboxTerminalRepository,
    MailboxTerminalStoreError,
};
pub use manifest::{
    MAX_MANIFEST_BYTES_PER_ACCOUNT, MAX_MANIFEST_CANDIDATE_BYTES_PER_ACCOUNT,
    MAX_MANIFEST_CANDIDATES_PER_ACCOUNT, MAX_MANIFEST_PAGE_RECORDS, MAX_MANIFESTS_PER_ACCOUNT,
    ManifestCandidateUsageSnapshot, ManifestPage, ManifestPutOutcome, ManifestRepository,
    ManifestStoreError, PreparedTrustedManifestGuard, TrustedManifestUsageSnapshot,
};
pub use manifest_adoption::{
    SameAccountDeviceRouteAdoption, SameAccountManifestAdoption, SameAccountManifestAdoptionError,
    SameAccountRouteOutcome,
};
pub use message_archive::{
    ArchivedMessage, MAX_MESSAGE_ARCHIVE_BYTES, MAX_MESSAGE_ARCHIVE_PAGE,
    MAX_MESSAGE_ARCHIVE_RECORDS, MAX_MESSAGES_PER_CONVERSATION, MESSAGE_ARCHIVE_CONTENT_TYPE,
    MESSAGE_ARCHIVE_RETENTION_MS, MessageArchiveInsertOutcome, MessageArchivePage,
    MessageArchiveRepository, MessageArchiveStoreError, MessageArchiveUsage,
};
pub use outbox::{
    AppliedOutboxDelivery, AppliedOutboxDeliveryOwner, MAX_ROOM_INVITE_PACKET_REVISIONS,
    MAX_ROOM_JOIN_GRANT_PACKET_REVISIONS, MAX_ROOM_JOIN_REQUEST_PACKET_REVISIONS, OutboxAllocation,
    OutboxAttempt, OutboxDelivery, OutboxMailboxCopyState, OutboxReceiptApplyOutcome,
    OutboxReceivedReceiptIdentity, OutboxRepository, OutboxState, OutboxStatus, OutboxStoreError,
    OutgoingRoomInviteDispatch, OutgoingRoomInviteDispatchStatus, OutgoingRoomInviteReceipt,
    OutgoingRoomInviteRevisionBinding, OutgoingRoomJoinGrantDispatch,
    OutgoingRoomJoinGrantDispatchStatus, OutgoingRoomJoinGrantReceipt,
    OutgoingRoomJoinGrantRevisionBinding, OutgoingRoomJoinRequestDispatch,
    OutgoingRoomJoinRequestDispatchStatus, OutgoingRoomJoinRequestReceipt,
    OutgoingRoomJoinRequestRevisionBinding, PendingRoomInviteDelivery,
    PendingRoomJoinGrantDelivery, PendingRoomJoinRequestDelivery, RoomInviteRefreshOutcome,
    RoomJoinGrantRefreshOutcome, RoomJoinRequestAcceptOutcome, RoomJoinRequestAcceptWrite,
    RoomJoinRequestDeliveryState, RoomJoinRequestRefreshOutcome, SenderSelector,
};
pub use packet_persistence::PacketPersistenceSnapshot;
pub use pairing_bootstrap::{
    PairingBootstrapInstallOutcome, PairingBootstrapRepository, PairingBootstrapSnapshot,
    PairingBootstrapStage, PairingBootstrapStoreError, PairingReadyState, PairingWriterAuthority,
    PairingWriterManifestOutcome,
};
pub use pairing_catch_up::{
    MAX_PAIRING_CATCH_UP_BYTES, PairingCatchUpEvidence, PairingCatchUpRepository,
    PairingCatchUpStoreError,
};
pub use peer_destination::{
    PeerDestinationRepository, PeerDestinationStoreError, PeerDialSelection,
    PreparedPeerDestinationAuthority,
};
pub use peer_governance::{
    ArtifactAuthorityIngressPrepareError, PeerGovernanceDeltaApplyError,
    PeerGovernanceDeltaApplyOutcome, PeerGovernanceDeltaPrepareError, PeerGovernanceFrontierGuard,
    PeerGovernanceRepository, PeerGovernanceSnapshot, PeerGovernanceStoreError,
    PreparedArtifactAuthorityIngress, PreparedPeerGovernanceDelta, PreparedPeerGovernanceExpected,
    PreparedPeerGovernanceOperation,
};
pub use peer_governance_refresh::{
    PeerGovernanceRefresh, PeerGovernanceRefreshRepository, PeerGovernanceRefreshState,
    PeerGovernanceRefreshStoreError,
};
pub use physical_blobs::{
    MAX_PHYSICAL_BLOB_BYTES_TOTAL, MAX_PHYSICAL_BLOB_GC_CANDIDATES, MAX_PHYSICAL_BLOB_LEASE_TTL_MS,
    MAX_PHYSICAL_BLOB_LEASES, MAX_PHYSICAL_BLOB_LEASES_PER_BLOB, MAX_PHYSICAL_BLOB_OWNERS,
    MAX_PHYSICAL_BLOB_RECORDS, MAX_PHYSICAL_BLOB_TAGS_PER_CLAIM, MAX_PHYSICAL_BLOB_TAGS_TOTAL,
    PHYSICAL_BLOB_GC_GRACE_MS, PhysicalBlobApply, PhysicalBlobClaimInput, PhysicalBlobGcClaim,
    PhysicalBlobGcClaimToken, PhysicalBlobKey, PhysicalBlobLease, PhysicalBlobLeaseInput,
    PhysicalBlobLeaseKind, PhysicalBlobLeaseScope, PhysicalBlobLeaseToken, PhysicalBlobOwner,
    PhysicalBlobOwnerKind, PhysicalBlobRecord, PhysicalBlobRepository, PhysicalBlobServeClass,
    PhysicalBlobStoreError, PhysicalBlobTag, SpaceAttachmentPreparationId,
};
pub use pins::{
    CONTENT_GC_GRACE_MS, CONTENT_QUARANTINE_RECORD_RESERVE, ContentLease, ContentLeaseKind,
    ContentLeaseToken, ContentPinOwnerId, ContentPinReason, ContentPinRecord, ContentPinReference,
    ContentPinRepository, ContentPinStoreError, MAX_CONTENT_CIPHERTEXT_BYTES_TOTAL,
    MAX_CONTENT_LEASE_RECORDS, MAX_CONTENT_LEASE_TTL_MS, MAX_CONTENT_LEASES_PER_CONTENT,
    MAX_CONTENT_PIN_RECORDS, MAX_CONTENT_PIN_RECORDS_TOTAL, MAX_CONTENT_PIN_REFERENCES,
};
pub use profile_cache::{
    MAX_PROFILE_CACHE_ENTRIES_PER_ACCOUNT, MAX_PROFILE_CACHE_ENTRIES_TOTAL,
    MAX_PROFILE_SEARCH_RESULTS, ProfileCachePutOutcome, ProfileCacheRepository,
    ProfileCacheSnapshot, ProfileCacheStoreError,
};
pub use relationship::{
    AuthoredRelationshipPublication, MAX_LANE_QUARANTINE_PER_ACCOUNT,
    MAX_LANE_QUARANTINE_PER_DIRECTORY, MAX_RELATIONSHIP_EVENT_BYTES_PER_ACCOUNT,
    MAX_RELATIONSHIP_EVENT_BYTES_PER_DIRECTORY, MAX_RELATIONSHIP_EVENT_BYTES_PER_DOCUMENT,
    MAX_RELATIONSHIP_EVENTS_PER_ACCOUNT, MAX_RELATIONSHIP_EVENTS_PER_DIRECTORY,
    MAX_RELATIONSHIP_EVENTS_PER_DOCUMENT, MAX_RELATIONSHIP_FREEZE_BYTES_PER_DOCUMENT,
    MAX_RELATIONSHIP_LANE_SELECTORS_PER_DIRECTION, MAX_RELATIONSHIP_PEERS_PER_ACCOUNT,
    MAX_RELATIONSHIP_PEERS_PER_DIRECTORY, MAX_RELATIONSHIP_PUBLICATION_PAGE_RECORDS,
    MAX_RELATIONSHIP_SAVED_BYTES_PER_ACCOUNT, MAX_RELATIONSHIP_SAVED_BYTES_PER_DIRECTORY,
    MAX_SELECTOR_QUARANTINE_PER_ACCOUNT, MAX_SELECTOR_QUARANTINE_PER_DIRECTORY,
    PublishedRelationshipPublication, PublishedRelationshipRecovery, RelationshipAppendOutcome,
    RelationshipHubCardReceiveError, RelationshipLaneQuarantineSnapshot, RelationshipLaneSnapshot,
    RelationshipPublicationPage, RelationshipPublicationPageRecord, RelationshipQuarantineOutcome,
    RelationshipRepository, RelationshipSelectorQuarantineSnapshot, RelationshipStoreError,
    RelationshipUsageSnapshot, StagedRelationshipPublication, SyncedRelationshipCommit,
};
pub use room_account_authority::{
    MAX_ROOM_ACCOUNT_AUTHORITIES_PER_ROOM, MAX_ROOM_ACCOUNT_AUTHORITY_GOVERNANCE_ROWS_TOTAL,
    MAX_ROOM_ACCOUNT_AUTHORITY_MANIFEST_ROWS_TOTAL, MAX_ROOM_ACCOUNT_AUTHORITY_STATE_ROWS,
    MAX_ROOM_ACCOUNT_AUTHORITY_STORED_BYTES_TOTAL, PreparedRoomAccountAuthorityCommit,
    RoomAccountAuthorityApplyOutcome, RoomAccountAuthorityRepository, RoomAccountAuthoritySnapshot,
    RoomAccountAuthorityStateToken, RoomAccountAuthorityStoreError,
};
pub use room_approval_join_attempt::{
    RoomApprovalJoinAttemptRecord, RoomApprovalJoinAttemptRecordOutcome,
    RoomApprovalJoinAttemptRepository, RoomApprovalJoinAttemptStoreError,
};
pub use room_authority_guard::{RoomAccountAuthorityGuard, RoomAuthorityGuardError};
pub use room_branding::{
    MAX_ROOM_BRANDING_ENCODED_BYTES_TOTAL, MAX_ROOM_BRANDING_METADATA_BYTES_TOTAL,
    MAX_ROOM_BRANDING_PIN_OWNERS, MAX_ROOM_BRANDING_PREPARATIONS, MAX_ROOM_BRANDING_PREPARED_PAGE,
    MAX_ROOM_BRANDING_RECONCILIATION_PAGE, MAX_ROOM_BRANDING_RECORD_BYTES,
    MAX_ROOM_BRANDING_RECORDS, MAX_ROOM_BRANDING_RELEASE_INTENTS, RoomBrandingApply,
    RoomBrandingBinding, RoomBrandingPinOwner, RoomBrandingPreparation, RoomBrandingPreparationId,
    RoomBrandingPreparationState, RoomBrandingPreparedEntry, RoomBrandingReconciliationCursor,
    RoomBrandingReconciliationEntry, RoomBrandingReconciliationPage, RoomBrandingRecord,
    RoomBrandingReleaseIntent, RoomBrandingReleaseIntentId, RoomBrandingReleaseTarget,
    RoomBrandingRepository, RoomBrandingStoreError,
};
pub use room_branding_fetch_store::{
    RoomBrandingFetchPromotion, RoomBrandingFetchPromotionOutcome, RoomBrandingFetchRepository,
    RoomBrandingFetchStoreError,
};
pub use room_branding_provider_store::{
    MAX_ROOM_BRANDING_PROVIDER_BOOK_BYTES, MAX_ROOM_BRANDING_PROVIDER_BOOK_BYTES_TOTAL,
    MAX_ROOM_BRANDING_PROVIDER_BOOK_PAGE, MAX_ROOM_BRANDING_PROVIDER_BOOKS,
    MAX_ROOM_BRANDING_PROVIDER_BOOKS_PER_ROOM, PersistedRoomBrandingProviderBook,
    RoomBrandingProviderBookKey, RoomBrandingProviderRepository, RoomBrandingProviderStoreError,
};
pub use room_channel_catch_up::{
    RoomChannelCatchUpCommit, RoomChannelCatchUpPeerCommitInput,
    RoomChannelCatchUpPeerCommitWithFreezesInput, RoomChannelCatchUpPreparedPeerCommitInput,
    RoomChannelCatchUpPreparedPeerCommitWithGenesisFreezesInput, RoomChannelCatchUpRepository,
    RoomChannelCatchUpStableState, RoomChannelCatchUpStoreError,
};
pub use room_channel_index::{
    MAX_ROOM_CHANNEL_INDEX_RECORDS, MAX_ROOM_CHANNEL_INDEX_STORED_BYTES_TOTAL,
    PersistedRoomChannelIndexSnapshot, RoomChannelIndexPeerCommitInput,
    RoomChannelIndexPeerCommitWithFreezesInput, RoomChannelIndexPendingRetentionCommitInput,
    RoomChannelIndexPreparedPeerCommitInput,
    RoomChannelIndexPreparedPeerCommitWithGenesisFreezesInput, RoomChannelIndexRepository,
    RoomChannelIndexStableState, RoomChannelIndexStoreError, RoomPendingRetentionCommit,
};
pub use room_core::{
    MAX_ROOM_CORE_RECORDS, MAX_ROOM_CORE_STORED_BYTES_TOTAL, PersistedRoomCoreSnapshot,
    RoomAuthorityRebindCommit, RoomAuthorityRebindDocumentAuthority,
    RoomAuthorityRebindStableState, RoomCoreCommitAuthority, RoomCoreRepository, RoomCoreScanEntry,
    RoomCoreScanPage, RoomCoreStoreError, RoomDocumentSyncStateSnapshot,
};
pub use room_core_branding::{
    RoomCoreBrandingCommit, RoomCoreBrandingPreparation, RoomCoreBrandingReleaseIds,
};
pub use room_core_generation::{
    AdmittedRoomCoreCheckpointAuthoring, MAX_ROOM_CORE_GENERATION_HISTORY_ENTRIES,
    PreparedRoomCoreCheckpointAuthoring, PreparedRoomCoreGenerationHistory,
    RoomCoreCheckpointAuthorFacts, RoomCoreCheckpointAuthoringContext,
    RoomCoreCheckpointAuthoringError, RoomCoreCheckpointAuthoringGuard,
    RoomCoreGenerationDocumentSummary, RoomCoreGenerationHistoryEntryInput,
    RoomCoreGenerationHistoryIndex, RoomCoreGenerationHistoryInput,
    RoomCoreGenerationHistoryRepository, RoomCoreGenerationHistoryStoreError,
    RoomCoreGenerationSyncDocument, StagedRoomCoreCheckpointAuthoring,
};
pub use room_device_route::{
    MAX_ROOM_DEVICE_ROUTE_BYTES_TOTAL, MAX_ROOM_DEVICE_ROUTES_PER_AUTHORITY,
    MAX_ROOM_DEVICE_ROUTES_TOTAL, RoomDeviceRouteAdmission, RoomDeviceRouteAvailability,
    RoomDeviceRouteInstallOutcome, RoomDeviceRouteRepository, RoomDeviceRouteSelection,
    RoomDeviceRouteStoreError,
};
pub use room_durability_store::{
    MAX_ROOM_DURABILITY_BOOK_BYTES_TOTAL, MAX_ROOM_DURABILITY_BOOK_RECORD_BYTES,
    MAX_ROOM_DURABILITY_BOOK_RECORDS, PersistedRoomDurabilityBook, RoomDurabilityCommitContext,
    RoomDurabilityRepository, RoomDurabilityStoreError,
};
pub use room_existing_recovery::{
    MAX_ROOM_EXISTING_RECOVERY_CLOSURE_DOCUMENTS, RoomExistingRecoveryAdmittedTarget,
    RoomExistingRecoveryClosure, RoomExistingRecoveryCommittedDocument,
    RoomExistingRecoveryDocument, RoomExistingRecoveryError, RoomExistingRecoveryInput,
    RoomExistingRecoveryPeer, RoomExistingRecoveryRepository, RoomExistingRecoveryResult,
    RoomExistingRecoverySealedBundle, RoomExistingRecoveryStableState,
    RoomExistingRecoveryStoreError, RoomOrdinaryAtomicInput, RoomOrdinaryAtomicResult,
    RoomOrdinaryAtomicSelection, RoomSyncAtomicStableResult, RoomSyncAttachmentAdmissionBatch,
    RoomSyncAttachmentAdmissionResult, RoomSyncAttachmentAuthority, RoomSyncCommittedDocumentRow,
    RoomSyncReadOnlyStableResult, RoomSyncRecoveryEvidenceReceiptId,
    RoomSyncRecoveryEvidenceReceiptKind, RoomSyncServedDocumentExpectation,
    RoomTerminalOrdinaryAtomicInput,
};
pub use room_freeze::{
    MAX_ROOM_FREEZE_OPENING_RECORDS, MAX_ROOM_FREEZE_OPENING_RECORDS_PER_ROOM,
    MAX_ROOM_FREEZE_OPENING_STORED_BYTES_TOTAL, ReceivedRoomFreezeCommit, RoomFreezeRepository,
    RoomFreezeStoreError,
};
pub use room_genesis_freeze::{
    MAX_ROOM_GENESIS_FREEZE_OPENING_RECORDS, MAX_ROOM_GENESIS_FREEZE_OPENING_RECORDS_PER_ROOM,
    MAX_ROOM_GENESIS_FREEZE_OPENING_STORED_BYTES_TOTAL, ReceivedRoomGenesisFreezeCommit,
    RoomGenesisFreezeRepository, RoomGenesisFreezeStoreError,
};
pub use room_invite_delivery::{
    AcceptedIncomingRoomInviteTargetCursor, AcceptedIncomingRoomInviteTargetPage,
    IncomingRoomInviteCursor, IncomingRoomInvitePage, MAX_ROOM_INVITE_DELIVERY_BYTES_TOTAL,
    MAX_ROOM_INVITE_DELIVERY_PAGE, MAX_ROOM_INVITE_DELIVERY_RECORD_BYTES,
    MAX_ROOM_INVITE_DELIVERY_RECORDS, OutgoingRoomInviteCursor, OutgoingRoomInviteIntent,
    OutgoingRoomInvitePage, OutgoingRoomInviteTargetCursor, OutgoingRoomInviteTargetPage,
    RoomInviteDeliveryRecord, RoomInviteDeliveryRepository, RoomInviteDeliveryStatus,
    RoomInviteDeliveryStoreError,
};
pub use room_join_grant::{
    MAX_OUTGOING_ROOM_JOIN_GRANT_INTENT_BYTES_TOTAL, MAX_OUTGOING_ROOM_JOIN_GRANT_INTENTS,
    MAX_ROOM_JOIN_BOOTSTRAP_CLAIMS, MAX_ROOM_JOIN_BOOTSTRAP_LEASE_MS,
    MAX_ROOM_JOIN_GRANT_BYTES_TOTAL, MAX_ROOM_JOIN_GRANT_RECORDS, MAX_ROOM_JOIN_GRANT_RESULTS,
    OutgoingRoomJoinGrantIntent, OutgoingRoomJoinGrantTargetCursor,
    OutgoingRoomJoinGrantTargetPage, RoomJoinBootstrapClaim, RoomJoinBootstrapRouteEvidence,
    RoomJoinBootstrapState, RoomJoinGrantCursor, RoomJoinGrantDirection,
    RoomJoinGrantInsertOutcome, RoomJoinGrantPage, RoomJoinGrantRecord, RoomJoinGrantRepository,
    RoomJoinGrantStoreError,
};
pub use room_join_intake::{
    MAX_ROOM_APPROVAL_BOOTSTRAP_LEASE_MS, PreparedRoomJoinIntakeAccept,
    PreparedRoomJoinIntakeRequesterAuthority, RoomApprovalBootstrapClaim,
    RoomApprovalBootstrapIntent, RoomApprovalBootstrapState, RoomJoinIntakeAdmitOutcome,
    RoomJoinIntakeAdmittingGuard, RoomJoinIntakeDenyOutcome, RoomJoinIntakeHistoricalResolution,
    RoomJoinIntakeMaintenance, RoomJoinIntakePage, RoomJoinIntakePendingCount,
    RoomJoinIntakePendingCursor, RoomJoinIntakePendingPage, RoomJoinIntakePendingRecord,
    RoomJoinIntakeRecord, RoomJoinIntakeRepository, RoomJoinIntakeResolverGuard,
    RoomJoinIntakeStoreError,
};
pub use room_join_request::{
    MAX_ROOM_JOIN_REQUEST_BYTES_TOTAL, MAX_ROOM_JOIN_REQUEST_RECORDS,
    MAX_ROOM_JOIN_REQUEST_RESULTS, RoomJoinApprovalCommit, RoomJoinRequestCursor,
    RoomJoinRequestInsertOutcome, RoomJoinRequestPage, RoomJoinRequestRecord,
    RoomJoinRequestRepository, RoomJoinRequestStatus, RoomJoinRequestStoreError,
};
pub use room_joined_closure::{
    InstalledJoinedRoomClosure, InstalledSiblingRoomClosure, RoomJoinedClosureRepository,
    RoomJoinedClosureStoreError, RoomRetentionTransitionState,
};
pub use room_lifecycle_health::{
    MAX_ROOM_LIFECYCLE_HEALTH_BYTES_TOTAL, MAX_ROOM_LIFECYCLE_HEALTH_RECORD_BYTES,
    RoomLifecycleHealthAuthority, RoomLifecycleHealthRepository, RoomLifecycleHealthSnapshot,
    RoomLifecycleHealthStoreError, RoomLifecycleHealthSweep, RoomLifecycleHealthUpdate,
};
pub use room_member_profile_cache::{
    MAX_ROOM_MEMBER_PROFILE_CACHE_ENTRIES_PER_ROOM, MAX_ROOM_MEMBER_PROFILE_CACHE_ENTRIES_TOTAL,
    MAX_ROOM_MEMBER_PROFILE_CACHE_STORED_BYTES_TOTAL, RoomMemberProfileCachePruneOutcome,
    RoomMemberProfileCachePutOutcome, RoomMemberProfileCacheRepository,
    RoomMemberProfileCacheSnapshot, RoomMemberProfileCacheStoreError,
};
pub use room_open_join::{
    MAX_ROOM_OPEN_JOIN_BYTES_TOTAL, MAX_ROOM_OPEN_JOIN_RESULT_BYTES, MAX_ROOM_OPEN_JOIN_RESULTS,
    MAX_ROOM_OPEN_JOIN_RESULTS_PER_ROOM, RoomOpenJoinResultRecord, RoomOpenJoinResultRepository,
    RoomOpenJoinStoreError,
};
pub use room_open_join_attempt::{
    MAX_ROOM_OPEN_JOIN_ATTEMPT_BYTES, MAX_ROOM_OPEN_JOIN_ATTEMPT_RECORDS,
    RoomOpenJoinAttemptRecord, RoomOpenJoinAttemptRecordOutcome, RoomOpenJoinAttemptRepository,
    RoomOpenJoinAttemptStoreError,
};
pub use room_outbox_store::{
    MAX_ROOM_OUTBOX_BYTES_TOTAL, MAX_ROOM_OUTBOX_QUERY_RECORDS, MAX_ROOM_OUTBOX_RECORD_BYTES,
    MAX_ROOM_OUTBOX_RECORDS, RoomOutboxEnqueueOutcome, RoomOutboxReconciliationCursor,
    RoomOutboxReconciliationPage, RoomOutboxRecord, RoomOutboxRepository, RoomOutboxState,
    RoomOutboxStoreError,
};
pub use room_peer_sync_state::{
    MAX_ROOM_PEER_SYNC_STATE_BYTES_TOTAL, MAX_ROOM_PEER_SYNC_STATES_PER_DOCUMENT,
    MAX_ROOM_PEER_SYNC_STATES_TOTAL, RoomPeerSyncCommitError, RoomPeerSyncKey,
    RoomPeerSyncRepository, RoomPeerSyncStableBatchDisposition, RoomPeerSyncStableBatchResult,
    RoomPeerSyncStateSnapshot, RoomPeerSyncStateUpdate, RoomPeerSyncStoreError,
};
pub use room_provider_store::{
    MAX_ROOM_PROVIDER_BOOK_BYTES_TOTAL, MAX_ROOM_PROVIDER_BOOK_RECORD_BYTES,
    MAX_ROOM_PROVIDER_BOOK_RECORDS, PersistedRoomProviderBook, RoomProviderHintApplyOutcome,
    RoomProviderRepository, RoomProviderRouteRejection, RoomProviderStoreError,
};
pub use room_retention_compaction::{
    RoomRetentionCompactionError, RoomRetentionCompactionInput, RoomRetentionCompactionResult,
    RoomRetentionDurabilityPolicy,
};
pub use room_retention_quarantine::{
    MAX_ROOM_RETENTION_CHECKPOINT_OBSERVATIONS, MAX_ROOM_RETENTION_QUARANTINE_BYTES_TOTAL,
    RoomRetentionCheckpointObservationSnapshot, RoomRetentionCheckpointStep,
    RoomRetentionObservationOutcome, RoomRetentionQuarantineError,
};
pub use room_retention_store::{
    MAX_ROOM_RETENTION_BYTES_TOTAL, MAX_ROOM_RETENTION_RECORD_BYTES, MAX_ROOM_RETENTION_RECORDS,
    PersistedRoomRetentionSnapshot, RoomRetentionRepository, RoomRetentionStoreError,
};
pub use room_segment::{
    MAX_ROOM_SEGMENT_RECORDS, MAX_ROOM_SEGMENT_STORED_BYTES_TOTAL, PersistedRoomSegmentSnapshot,
    RoomOperationPresence, RoomOperationPresenceSnapshot, RoomSegmentOutboxCommit,
    RoomSegmentPeerCommitInput, RoomSegmentPeerCommitWithFreezesInput,
    RoomSegmentPreparedPeerCommitInput, RoomSegmentPreparedPeerCommitWithGenesisFreezesInput,
    RoomSegmentRepository, RoomSegmentStableState, RoomSegmentStoreError,
};
pub use room_sibling_completion::{
    MAX_ROOM_SIBLING_COMPLETION_BYTES_TOTAL, RoomSiblingCompletionInsertOutcome,
    RoomSiblingCompletionRepository, RoomSiblingCompletionStoreError,
};
pub use room_sibling_provider_route::{
    RoomSiblingProviderRouteAdmission, RoomSiblingProviderRouteAdmitOutcome,
    RoomSiblingProviderRouteRecheck, RoomSiblingProviderRouteRepository,
    RoomSiblingProviderRouteSelection, RoomSiblingProviderRouteStale,
    RoomSiblingProviderRouteStoreError,
};
pub use room_terminal_governance::{
    DueRoomTerminalGovernanceAcceptanceRetryCursor, DueRoomTerminalGovernanceAcceptanceRetryPage,
    DueRoomTerminalGovernanceAcceptanceWork, IncomingRoomTerminalGovernanceAcceptanceInput,
    IncomingRoomTerminalGovernanceNotice, MAX_ROOM_TERMINAL_GOVERNANCE_BYTES_TOTAL,
    MAX_ROOM_TERMINAL_GOVERNANCE_PAGE, MAX_ROOM_TERMINAL_GOVERNANCE_RECORDS,
    OutgoingRoomTerminalGovernanceObligation, PendingRoomTerminalGovernanceRetryCursor,
    PendingRoomTerminalGovernanceRetryPage, PendingRoomTerminalGovernanceRetryWork,
    PreparedIncomingRoomTerminalGovernanceAcceptance, PreparedRoomTerminalGovernanceObligations,
    RoomTerminalGovernanceAcceptanceAuthorization,
    RoomTerminalGovernanceAcceptanceAuthorizationQuery, RoomTerminalGovernanceAcceptanceOutbox,
    RoomTerminalGovernanceFrozenCoreDescriptor, RoomTerminalGovernanceObligationState,
    RoomTerminalGovernanceObligationsInput, RoomTerminalGovernanceOutgoingRetryToken,
    RoomTerminalGovernancePeerCapability, RoomTerminalGovernanceRepository,
    RoomTerminalGovernanceStoreError,
};
pub use schema_init::CURRENT_SCHEMA_VERSION;
pub use source_log::{
    LocalSourceRepository, MAX_SOURCE_BYTES_PER_ACCOUNT, MAX_SOURCE_OPERATIONS_PER_ACCOUNT,
    MAX_SOURCE_PAGE_BYTES, MAX_SOURCE_SELECTORS_PER_ACCOUNT, SourceAppendOutcome,
    SourceCatalogEntry, SourceCatalogPage, SourceDocumentAppend, SourceHead, SourcePage,
    SourceSelector, SourceStoreError, SourceUsageSnapshot,
};
pub use space_attachment::{
    AcceptedSpaceAttachmentInitialGrant, AcceptedSpaceAttachmentPublication,
    AcceptedSpaceAttachmentPublicationLookup, MAX_SPACE_ATTACHMENT_GRANT_BYTES_TOTAL,
    MAX_SPACE_ATTACHMENT_GRANT_CANDIDATES, MAX_SPACE_ATTACHMENT_GRANT_HIGH_WATERS,
    MAX_SPACE_ATTACHMENT_GRANT_PAGE, MAX_SPACE_ATTACHMENT_GRANT_PAGE_BYTES,
    MAX_SPACE_ATTACHMENT_GRANT_RECORDS, MAX_SPACE_ATTACHMENT_KEY_GRANT_BYTES_TOTAL,
    MAX_SPACE_ATTACHMENT_KEY_GRANT_RECORDS, MAX_SPACE_ATTACHMENT_METADATA_BYTES_TOTAL,
    MAX_SPACE_ATTACHMENT_PAGE, MAX_SPACE_ATTACHMENT_PUBLICATION_GROUP_BYTES_TOTAL,
    MAX_SPACE_ATTACHMENT_PUBLICATION_GROUP_RECORD_BYTES, MAX_SPACE_ATTACHMENT_PUBLICATION_GROUPS,
    MAX_SPACE_ATTACHMENT_RECORD_BYTES, MAX_SPACE_ATTACHMENT_RECORDS,
    MAX_SPACE_ATTACHMENT_RECOVERY_PAGE, PendingSpaceAttachmentPublication,
    PersistedSpaceAttachmentGrant, SpaceAttachmentCursor, SpaceAttachmentDownloadAuthority,
    SpaceAttachmentDownloadPromotion, SpaceAttachmentGrantApply, SpaceAttachmentGrantCursor,
    SpaceAttachmentGrantKey, SpaceAttachmentGrantPage, SpaceAttachmentGrantStoreError,
    SpaceAttachmentPage, SpaceAttachmentPreparation, SpaceAttachmentPreparationApply,
    SpaceAttachmentPreparationInput, SpaceAttachmentPreparationState,
    SpaceAttachmentPublicationAttemptClaim, SpaceAttachmentPublicationAttemptOutcome,
    SpaceAttachmentPublicationGroup, SpaceAttachmentPublicationGroupApply,
    SpaceAttachmentPublicationGroupInput, SpaceAttachmentPublicationGroupState,
    SpaceAttachmentPublicationTerminalReason, SpaceAttachmentRecord,
    SpaceAttachmentRecoveryCheckpoint, SpaceAttachmentRecoveryPage, SpaceAttachmentRecoveryRecord,
    SpaceAttachmentReleaseOutcome, SpaceAttachmentRepository, SpaceAttachmentServeAuthority,
    SpaceAttachmentState, SpaceAttachmentStoreError, SpaceAttachmentTagRelease,
};
pub use space_read_marker::{
    MAX_SPACE_READ_MARKERS, SpaceReadAdvanceProof, SpaceReadMarkerRepository,
    SpaceReadMarkerStoreError, SpaceReadMarkerWriteOutcome, SpaceReadScope,
};
pub use stream_resume::{
    MAX_STREAM_RESUME_BYTES_TOTAL, MAX_STREAM_RESUME_LEASE_MS, MAX_STREAM_RESUME_PAGE,
    MAX_STREAM_RESUME_RECORD_BYTES, MAX_STREAM_RESUME_RECORDS, StreamResumeAttemptLease,
    StreamResumeBinding, StreamResumeCapabilityState, StreamResumeCursor, StreamResumeLeaseId,
    StreamResumeLeaseToken, StreamResumePage, StreamResumeRecord, StreamResumeRepository,
    StreamResumeStoreError, StreamResumeWriteOutcome,
};
pub use stream_resume_ticket::{
    MAX_STREAM_RESUME_TICKET_BYTES_TOTAL, MAX_STREAM_RESUME_TICKET_RECORD_BYTES,
    MAX_STREAM_RESUME_TICKET_RECORDS, StreamResumeTicketRecord, StreamResumeTicketRepository,
    StreamResumeTicketStoreError, StreamResumeTicketWriteOutcome,
};
pub use stream_session::{
    MAX_STREAM_RESUME_TRANSPORT_LEASE_MS, MAX_STREAM_SESSION_PAGE, MAX_STREAM_SESSION_RECORDS,
    MAX_STREAM_START_LEASE_MS, StreamControl, StreamResumeTransportAttemptLease,
    StreamResumeTransportLeaseId, StreamResumeTransportLeaseRequest,
    StreamResumeTransportLeaseToken, StreamSessionAcceptance, StreamSessionPage,
    StreamSessionRecord, StreamSessionRejection, StreamSessionRepository, StreamSessionRole,
    StreamSessionState, StreamSessionStop, StreamSessionStoreError, StreamStartAttemptLease,
    StreamStartLeaseId, StreamStartLeaseToken,
};
pub use vault::{VaultAccessError, VaultKey, VaultRepository, VaultSnapshot};

pub const CRATE_ROLE: &str = "durable logs, documents, inbox, and outbox boundary";
pub use account_view::{
    AccountViewCheckpointStoreError, AccountViewDocumentEvidence, AccountViewEvidenceStoreError,
    AccountViewPeerGovernanceEvidence, AccountViewRelationshipReservation, AccountViewRepository,
    AccountViewSourceChainEvidence, CurrentAccountProjectionSource, CurrentSiblingRoomIntentInput,
    PreparedAcceptedArtifactIngress, PreparedAcceptedArtifactIngressError,
    PreparedActivityRetentionAdmission, PreparedCurrentSiblingRoomIntent,
    PreparedCurrentSiblingRoomIntentError, PreparedRevokeAccountEvidence,
    UntrustedAccountViewEvidence,
};
pub use activity_publication::{
    ActivityPublicationCursor, ActivityPublicationDirection, ActivityPublicationPage,
    ActivityPublicationPayload, ActivityPublicationRecord, ActivityPublicationRepository,
    ActivityPublicationSelector, ActivityPublicationStoreError,
    MAX_ACTIVITY_PUBLICATION_BYTES_PER_SELECTOR, MAX_ACTIVITY_PUBLICATION_RECORD_BYTES,
    MAX_ACTIVITY_PUBLICATIONS_PER_SELECTOR,
};
pub use activity_retention::{
    ActivityRetentionReady, ActivityRetentionRepository, ActivityRetentionStoreError,
};
pub use audio_session::{
    AudioControl, AudioSessionAcceptance, AudioSessionRecord, AudioSessionRejection,
    AudioSessionRepository, AudioSessionRole, AudioSessionState, AudioSessionStop,
    AudioSessionStoreError, MAX_AUDIO_SESSION_RECORDS,
};
pub use local_diagnostics::{
    LocalDiagnosticDirection, LocalDiagnosticFriendPacketFailure, LocalDiagnosticObservation,
    LocalDiagnosticOutcome, LocalDiagnosticProtocol, LocalDiagnosticProviderDetail,
    LocalDiagnosticRecord, LocalDiagnosticRepository, LocalDiagnosticRoomSyncFailure,
    LocalDiagnosticStoreError, LocalDiagnosticStreamDetail, LocalDiagnosticStreamTransportPath,
    MAX_LOCAL_DIAGNOSTIC_RECORDS_PER_ACCOUNT, MAX_RECENT_LOCAL_DIAGNOSTICS,
};
