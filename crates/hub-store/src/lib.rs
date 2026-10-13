//! Durable source-chain, document, inbox, and outbox storage.

#[cfg(test)]
extern crate self as hub_store;

mod accepted_contact_manifest_adoption;
mod accepted_contact_route;
mod account_backup;
mod account_backup_adoption;
pub use account_backup_adoption::{
    AccountBackupAdoptionError, AccountBackupAdoptionRepository, AccountBackupOffer,
    PendingAccountBackupAdoption,
};
mod account_backup_buddies;
pub use account_backup_buddies::{
    BackupBuddyRepository, BackupBuddyStoreError, BackupHolderCheck, BackupTrustRecordOutcome,
    BackupTrustStanding, HeldBackupMeta, HoldOutcome,
};
#[cfg(test)]
mod account_backup_test_vectors;
mod account_blocks;
mod account_evidence;
mod account_export_destination;
pub use account_export_destination::{
    AccountExportDestinationError, AdmittedAccountExportDestination,
    admit_account_export_destination,
};
mod account_restore;
mod account_verified_signatures;
mod account_view;
mod audio_session;
mod authority_commit;
mod content_gc;
mod content_provider_store;
mod content_resource_policy;
mod content_staging;
mod data_dir;
mod database_handle;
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
mod local_packet_activity;
mod mailbox_receipt_obligation;
mod mailbox_terminal;
mod manifest;
mod manifest_adoption;
mod message_archive;
mod mirror_bookkeeping;
mod mirror_source_changes;
mod outbox;
mod own_account_backup_versions;
mod own_room_link_keys;
mod packet_persistence;
mod pending_sends;
#[cfg(any(test, feature = "test-support"))]
mod persisted_rows_fingerprint;
mod restore_rendezvous_grants;
#[cfg(any(test, feature = "test-support"))]
pub use persisted_rows_fingerprint::PersistedRowsFingerprint;
mod pairing_bootstrap;
mod pairing_catch_up;
mod peer_destination;
mod peer_governance;
mod peer_governance_refresh;
mod room_scoped_admission;
pub use room_scoped_admission::{
    MAX_ROOM_SCOPED_ADMISSION_OBJECTS, MAX_ROOM_SCOPED_ADMISSION_OPERATIONS,
    ROOM_SCOPED_RELAYED_FLUSH_MAX_COMMITS, RelayedFlushWaker, RoomScopedAdmissionBatch,
    RoomScopedAdmissionError, RoomScopedAdmissionItem, RoomScopedAdmissionObject,
    RoomScopedAdmissionOutcome, RoomScopedAdmissionScopeHeads, RoomScopedAuthorChain,
    RoomScopedAuthorChainTip,
};
mod room_scoped_delivery;
pub use room_scoped_delivery::{
    MAX_ROOM_SCOPED_DELIVERY_CHAINS_PER_CALL, MAX_ROOM_SCOPED_DELIVERY_WATERMARKS,
    RoomScopedDeliveryChain, RoomScopedDeliveryError,
};
mod room_scoped_durable;
pub use room_scoped_durable::{RoomScopedDurableDocument, RoomScopedDurableStoreError};
mod room_scoped_held_from;
mod room_scoped_index;
mod scoped_attachment_reference_page;
pub use room_scoped_index::{
    ATTACHMENT_REFS_KEY_BYTES, CHAIN_POSITIONS_KEY_BYTES, CHAIN_TOUCHES_KEY_BYTES,
    CHAINS_KEY_BYTES, CONTENT_KEY_BYTES, DECRYPT_QUEUE_KEY_BYTES, EMOJI_HASH_BYTES,
    EPOCH_CONTENT_KEY_BYTES, FALLOUT_KEY_BYTES, FINGERPRINTS_KEY_BYTES, GOV_ATTESTATIONS_KEY_BYTES,
    GOV_CHAINS_KEY_BYTES, GOV_CHECKPOINTS_KEY_BYTES, GOV_DEPENDENTS_KEY_BYTES,
    GOV_FRONTIERS_KEY_BYTES, GOV_MEMBER_COUNT_CACHE_BYTES, GOV_MEMBER_COUNT_CACHE_MAX_ROWS,
    GOV_MEMBER_COUNT_CACHE_PAGE_ROWS, GOV_MEMBER_COUNTS_KEY_BYTES, GOV_POSITIONS_KEY_BYTES,
    GOV_RECORDS_KEY_BYTES, GOV_STUBS_KEY_BYTES, GOV_SUBJECTS_KEY_BYTES, HELD_CHAINS_KEY_BYTES,
    INDEX_META_KEY_BYTES, KEY_GRANTS_KEY_BYTES, LANE_CHAIN_KEY_BYTES, LANES_KEY_BYTES,
    LATE_UNREAD_KEY_BYTES, LOSS_SNAPSHOTS_KEY_BYTES, MENTIONS_KEY_BYTES, MESSAGE_IDS_KEY_BYTES,
    MESSAGE_PAYLOAD_REFS_KEY_BYTES, MESSAGES_KEY_BYTES, OBJECTLESS_KEY_BYTES,
    REACTION_CACHE_KEY_BYTES, REACTION_CHIPS_KEY_BYTES, REACTION_WINNERS_KEY_BYTES,
    REFUSALS_KEY_BYTES, RoomScopedIndexDelta, RoomScopedIndexTable, SCOPE_REVISION_KEY_BYTES,
    SEAL_RECIPIENTS_KEY_BYTES, TIMELINE_KEY_BYTES, TOUCHES_KEY_BYTES, UNREAD_COUNTERS_KEY_BYTES,
    attachment_refs_key, chain_positions_key, chain_touches_key, chains_key, content_key,
    decrypt_queue_key, epoch_content_key, fallout_key, fingerprints_key, gov_attestations_key,
    gov_chains_key, gov_checkpoints_key, gov_dependents_key, gov_frontiers_key,
    gov_member_counts_key, gov_positions_key, gov_records_key, gov_stubs_key, gov_subjects_key,
    held_chains_key, index_meta_key, key_grants_key, lane_chain_key, lanes_key, late_unread_key,
    late_unread_range, loss_snapshots_key, mentions_key, message_ids_key, message_payload_refs_key,
    messages_key, objectless_key, reaction_cache_key, reaction_chips_key, reaction_winners_key,
    refusals_key, scope_revision_key, seal_recipients_key, timeline_key, touches_key,
    unread_counters_key,
};
mod room_scoped_join_request;
pub use room_scoped_join_request::{
    MAX_ROOM_SCOPED_JOIN_REQUESTS, MAX_ROOM_SCOPED_JOIN_REQUESTS_PER_ROOM, RoomScopedJoinDenial,
    RoomScopedJoinRequest, RoomScopedJoinRequestError, RoomScopedJoinRequestPut,
};
mod room_scoped_key_bundle;
pub use room_scoped_key_bundle::{
    HELD_BUNDLES_PER_LINE, RoomScopedKeyBundleError, RoomScopedKeyPart,
};
mod room_scoped_last_seen;
pub use room_scoped_last_seen::{
    MAX_ROOM_SCOPED_LAST_SEEN_PER_PUT, ROOM_SCOPED_LAST_SEEN_CACHE_ROWS, RoomScopedLastSeen,
    RoomScopedLastSeenError,
};
mod room_scoped_member_profile;
pub use room_scoped_member_profile::{
    ROOM_SCOPED_MEMBER_PROFILE_CACHE_ROWS, RoomScopedMemberName, RoomScopedMemberProfileError,
    RoomScopedMemberProfilePut,
};
mod room_scoped_read_marker;
pub use room_scoped_read_marker::{
    MAX_ROOM_SCOPED_READ_MARKERS, RoomScopedReadHintEvidence, RoomScopedReadMarkerError,
    RoomScopedReadMarkerPosition,
};
mod parked_history;
mod parked_unknown;
pub use parked_history::{ParkedHistoryCursor, ParkedHistoryPage, PreparedParkedHistory};
pub use parked_unknown::{
    MAX_PARKED_UNKNOWN_PER_PEER, ParkedUnknown, ParkedUnknownCategory, ParkedUnknownKey,
};
mod room_scoped_history_admission;
pub use room_scoped_history_admission::RoomScopedHistoryAdmissionContext;
mod room_scoped_history_window;
pub use room_scoped_history_window::{
    RoomScopedBackfillCursor, RoomScopedHistoryChoice, RoomScopedHistoryWindow,
};
mod room_scoped_lane_floor;
pub use room_scoped_lane_floor::RoomScopedLaneFloor;
mod room_scoped_room_origin;
pub use room_scoped_room_origin::{
    MAX_ROOM_SCOPED_ROOM_ORIGINS, RoomScopedRoomOrigin, RoomScopedRoomOriginError,
    RoomScopedRoomOriginRecord,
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
mod profile_card_publication;
mod relationship;
mod repository_usage;
mod room_account_authority_stamp;
mod room_authority_guard;
mod schema;
mod schema_init;
mod source_log;
mod store_health;
mod stream_resume;
mod stream_resume_ticket;
mod stream_session;
#[cfg(feature = "swarm-hooks")]
pub mod swarm_hooks;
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
    GovernanceManifestCommitError, RelationshipFreezePublication,
};
pub use content_gc::{ContentGcRepository, PhysicalBlobGcCompletion};
pub use content_provider_store::{
    ContentProviderApply, ContentProviderBook, ContentProviderBookKey, ContentProviderBookPage,
    ContentProviderBookSnapshot, ContentProviderKey, ContentProviderRecord,
    ContentProviderRepository, ContentProviderStoreError, MAX_CONTENT_PROVIDER_BOOK_BYTES_TOTAL,
    MAX_CONTENT_PROVIDER_BOOK_PAGE, MAX_CONTENT_PROVIDER_BOOK_RECORD_BYTES,
    MAX_CONTENT_PROVIDER_CANDIDATES, MAX_CONTENT_PROVIDER_HIGH_WATER, PersistedContentProviderBook,
};
pub use content_resource_policy::{
    ContentResourceConditionPolicy, ContentResourcePolicy, ContentResourcePolicyRecord,
    ContentResourcePolicyRepository, ContentResourcePolicyStoreError,
    MAX_CONTENT_RESOURCE_COPY_COUNT, MAX_CONTENT_RESOURCE_DISK_BYTES,
};
pub use content_staging::{ContentSourceFile, ContentStagingError};
pub use data_dir::{DataDir, DataDirNotice, DataDirResolution, HUB_DATA_DIR_ENV};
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
    CheckpointKind, CheckpointSnapshot, DocumentCatalogEntry, DocumentCatalogPage,
    DocumentDescriptor, DocumentHead, DocumentPage, DocumentPeerAppend, DocumentPeerCommit,
    DocumentPeerLoad, DocumentRepository, DocumentSnapshot, DocumentStoreError, DocumentSummary,
    MAX_CHECKPOINT_BYTES, MAX_DOCUMENT_BYTES, MAX_DOCUMENT_HEADS, MAX_DOCUMENT_PAGE_RECORDS,
    MAX_DOCUMENTS_PER_ACCOUNT, MAX_DOCUMENTS_TOTAL, MAX_PEER_SYNC_STATE_BYTES,
    MAX_PEER_SYNC_STATES_PER_DOCUMENT, PeerCommitAuthority, PeerSyncKey, PeerSyncStateSnapshot,
    PeerSyncStateUpdate, RelationshipDocumentDescriptor, RelationshipDocumentPeerCommit,
    RelationshipDocumentPeerLoad, RelationshipDocumentSnapshot,
};
pub use error::{StoreError, StoreFailureKind, StoreResult};
pub use governance::{
    GovernanceDeltaApplyError, GovernanceDeltaApplyOutcome, GovernanceDeltaPrepareError,
    GovernancePage, GovernanceRepository, GovernanceStoreError, MAX_GOVERNANCE_BYTES_PER_ACCOUNT,
    MAX_GOVERNANCE_FRONTIER, MAX_GOVERNANCE_OPERATIONS, MAX_GOVERNANCE_PAGE_BYTES,
    PreparedGovernanceDelta, PreparedGovernanceOperation,
};
#[cfg(any(test, feature = "test-support"))]
pub use hub_card::local_route_install_hooks;
pub use hub_card::{
    HubCardPutOutcome, HubCardRepository, HubCardSnapshot, HubCardStoreError,
    LOCAL_ROUTE_INSTALL_ATTEMPTS, LocalRouteInstallOutcome, LocalTransportRouteInstallReport,
    MAILBOX_ROUTE_GRACE_MS, MAX_HUB_CARD_BYTES_PER_ACCOUNT, MAX_HUB_CARD_BYTES_TOTAL,
    MAX_HUB_CARDS_PER_ACCOUNT, MAX_HUB_CARDS_TOTAL, MailboxGraceRouteSnapshot,
    MailboxPollRoutesSnapshot, PreparedHubCardContact,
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
    ArchivedAttachmentAudience, ArchivedAttachmentRef, ArchivedEdit, ArchivedMessage,
    ArchivedMessageBody, ArchivedReaction, AttachmentIndexBackfill, CopiedArchiveMessage,
    DM_SIBLING_CARRIER_MAX_INTENTS, DmSiblingCarrierIntent, DmSiblingCarrierSubject,
    MAX_MESSAGE_ARCHIVE_PAGE, MESSAGE_ARCHIVE_CONTENT_TYPE, MessageArchiveCursor,
    MessageArchiveHistoryEntry, MessageArchiveHistoryPage, MessageArchiveInsertOutcome,
    MessageArchivePage, MessageArchiveRepository, MessageArchiveStoreError, MessageArchiveUsage,
    PendingArchiveCleanupProgress,
};
pub use mirror_bookkeeping::{
    MirrorBookkeepingError, MirrorContentBinding, MirrorCustodySourceSnapshot,
    MirrorGovernanceCommit, MirrorGovernanceStamp, MirrorInterestObservation, MirrorInterestPage,
    MirrorInterestReproofInput, MirrorKeyGrantCursor, MirrorKeyGrantPage, MirrorKeyGrantRow,
    MirrorProgressCursor, MirrorProgressPage, MirrorRoomProgress, MirrorSourceTarget,
};
pub use outbox::{
    AppliedOutboxDelivery, OutboxAllocation, OutboxAttempt, OutboxDelivery, OutboxMailboxCopyState,
    OutboxReceiptApplyOutcome, OutboxReceivedReceiptIdentity, OutboxRepository, OutboxState,
    OutboxStatus, OutboxStoreError, PendingRouteCursor, PendingRoutePeerPage, SenderSelector,
};
pub use own_account_backup_versions::{
    OwnAccountBackupExportBinding, OwnAccountBackupObserveOutcome,
    OwnAccountBackupPreparedPromotion, OwnAccountBackupSignedFloor, OwnAccountBackupVersionError,
    OwnAccountBackupVersionRepository, OwnAccountBackupVersionState,
    durable_account_export_replace,
};
pub use own_room_link_keys::{
    MAX_OWN_ROOM_LINK_KEYS, MAX_OWN_ROOM_LINK_KEYS_PER_ROOM, OwnRoomLinkKey, OwnRoomLinkKeyError,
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
    PreparedPeerDestinationAuthority, PreparedPeerRefreshAuthority,
};
pub use peer_governance::{
    ArtifactAuthorityIngressPrepareError, PeerGovernanceDeltaApplyError,
    PeerGovernanceDeltaApplyOutcome, PeerGovernanceDeltaPrepareError, PeerGovernanceFrontierGuard,
    PeerGovernanceRepository, PeerGovernanceSnapshot, PeerGovernanceStoreError,
    PreparedArtifactAuthorityIngress, PreparedPeerGovernanceDelta, PreparedPeerGovernanceExpected,
    PreparedPeerGovernanceOperation,
};
pub use peer_governance_refresh::{
    PeerGovernanceLeftoverCleanup, PeerGovernanceRefresh, PeerGovernanceRefreshRepository,
    PeerGovernanceRefreshState, PeerGovernanceRefreshStoreError,
};
pub use pending_sends::{
    MAX_PENDING_SEND_ERROR_CODE_BYTES, MAX_PENDING_SEND_SEALED_BYTES, MAX_PENDING_SENDS_PER_OWNER,
    MAX_SEND_RECEIPTS_PER_OWNER, PendingSendError, PendingSendOwner, PendingSendPut,
    PendingSendRequest, PendingSendRow, PendingSendState, SendReceipt, SendRequestId,
};
pub use physical_blobs::{
    MAX_PHYSICAL_BLOB_CLAIMS_PAGE, MAX_PHYSICAL_BLOB_GC_CANDIDATES, MAX_PHYSICAL_BLOB_LEASE_TTL_MS,
    MAX_PHYSICAL_BLOB_LEASES, MAX_PHYSICAL_BLOB_OWNERS, MAX_PHYSICAL_BLOB_TAGS_PER_CLAIM,
    MAX_PHYSICAL_BLOB_TAGS_TOTAL, PHYSICAL_BLOB_GC_GRACE_MS, PhysicalBlobApply,
    PhysicalBlobClaimInput, PhysicalBlobCustody, PhysicalBlobGcClaim, PhysicalBlobGcClaimToken,
    PhysicalBlobKey, PhysicalBlobLease, PhysicalBlobLeaseInput, PhysicalBlobLeaseKind,
    PhysicalBlobLeaseScope, PhysicalBlobLeaseToken, PhysicalBlobOwner, PhysicalBlobOwnerKind,
    PhysicalBlobRecord, PhysicalBlobRepository, PhysicalBlobServeClass, PhysicalBlobStoreError,
    PhysicalBlobTag,
};
pub use physical_blobs::{OwnerLocatorIndexPhase, OwnerLocatorIndexProgress};
pub use pins::{
    CONTENT_GC_GRACE_MS, CONTENT_QUARANTINE_RECORD_RESERVE, ContentLease, ContentLeaseKind,
    ContentLeaseToken, ContentPinOwnerId, ContentPinReason, ContentPinRecord, ContentPinReference,
    ContentPinRepository, ContentPinStoreError, MAX_CONTENT_LEASE_RECORDS,
    MAX_CONTENT_LEASE_TTL_MS, MAX_CONTENT_LEASES_PER_CONTENT, MAX_CONTENT_PIN_REFERENCES,
};
pub use profile_cache::{
    MAX_PROFILE_CACHE_ENTRIES_PER_ACCOUNT, MAX_PROFILE_CACHE_ENTRIES_TOTAL,
    MAX_PROFILE_SEARCH_RESULTS, ProfileCachePutOutcome, ProfileCacheRepository,
    ProfileCacheSnapshot, ProfileCacheStoreError,
};
pub use profile_card_publication::{
    MAX_PROFILE_CARD_PUBLICATIONS, ProfileCardPublication, ProfileCardPublicationError,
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
    PreparedRelationshipCatalogGrowthAdmission, PreparedRelationshipGrowthAdmission,
    PreparedRelationshipRetirement, PublishedRelationshipPublication,
    PublishedRelationshipRecovery, RelationshipAppendOutcome, RelationshipHubCardReceiveError,
    RelationshipHubCardReceiveOutcome, RelationshipInboundOrderEntry, RelationshipInboundOrderPage,
    RelationshipLaneQuarantineSnapshot, RelationshipLaneSnapshot,
    RelationshipLegacyInboundOrderPage, RelationshipPublicationPage,
    RelationshipPublicationPageRecord, RelationshipQuarantineOutcome, RelationshipRepository,
    RelationshipRetirementOutcome, RelationshipSelectorQuarantineSnapshot,
    RelationshipStagingDisposition, RelationshipStoreError, RelationshipUsageSnapshot,
    StagedRelationshipPublication, SyncedRelationshipCommit,
};
pub use restore_rendezvous_grants::MAX_RESTORE_RENDEZVOUS_GRANTS;
pub use room_account_authority_stamp::RoomAccountAuthorityStamp;
pub use room_authority_guard::{RoomAccountAuthorityGuard, RoomAuthorityGuardError};
pub use schema_init::CURRENT_SCHEMA_VERSION;
pub use scoped_attachment_reference_page::{
    MAX_SCOPED_ATTACHMENT_REFERENCE_PAGE, ScopedAttachmentReferenceCandidate,
    ScopedAttachmentReferenceCursor, ScopedAttachmentReferencePage,
    ScopedAttachmentReferencePageError,
};
pub use source_log::{
    LocalSourceRepository, MAX_SOURCE_BYTES_PER_ACCOUNT, MAX_SOURCE_OPERATIONS_PER_ACCOUNT,
    MAX_SOURCE_PAGE_BYTES, MAX_SOURCE_SELECTORS_PER_ACCOUNT, SourceAppendOutcome,
    SourceCatalogEntry, SourceCatalogPage, SourceDocumentAppend, SourceHead, SourcePage,
    SourcePruneProgress, SourceSelector, SourceStoreError, SourceUsageSnapshot,
};
pub use store_health::{
    CONTENT_STORAGE_FREE_RESERVE_BYTES, DEFAULT_CONTENT_STORAGE_BUDGET_BYTES, StorageBudgetStatus,
    StoreHealthReport, StoreTableHealth, StoreTableState,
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
    MAX_STREAM_SESSION_RECORDS_PER_PEER, MAX_STREAM_START_LEASE_MS, StreamControl,
    StreamResumeTransportAttemptLease, StreamResumeTransportLeaseId,
    StreamResumeTransportLeaseRequest, StreamResumeTransportLeaseToken, StreamSessionAcceptance,
    StreamSessionPage, StreamSessionRecord, StreamSessionRejection, StreamSessionRepository,
    StreamSessionRole, StreamSessionState, StreamSessionStop, StreamSessionStoreError,
    StreamStartAttemptLease, StreamStartLeaseId, StreamStartLeaseToken,
};
pub use vault::{
    VaultAccessError, VaultKey, VaultRepository, VaultSnapshot, read_vault_records,
    remove_vault_directory,
};

pub const CRATE_ROLE: &str = "durable logs, documents, inbox, and outbox boundary";
pub use account_restore::{
    AccountRestoreActivationWitness, AccountRestoreJournalPhase, AccountRestoreJournalReason,
    AccountRestoreJournalStatus, FinalizedAccountRestore, PendingAccountRestore,
    VerifiedAccountRestoreHistory,
};
pub use account_view::{
    AccountViewCheckpointStoreError, AccountViewDocumentEvidence, AccountViewEvidenceStoreError,
    AccountViewPeerGovernanceEvidence, AccountViewRelationshipReservation, AccountViewRepository,
    AccountViewSourceChainEvidence, CurrentAccountProjectionSource,
    PreparedAcceptedArtifactIngress, PreparedAcceptedArtifactIngressError,
    PreparedRevokeAccountEvidence, PublishedAccountViewReceipt, UntrustedAccountViewEvidence,
};

pub use audio_session::{
    AudioControl, AudioSessionAcceptance, AudioSessionRecord, AudioSessionRejection,
    AudioSessionRepository, AudioSessionRole, AudioSessionState, AudioSessionStop,
    AudioSessionStoreError, MAX_AUDIO_SESSION_RECORDS, MAX_AUDIO_SESSION_RECORDS_PER_PEER,
};
pub use local_diagnostics::{
    LocalDiagnosticDirection, LocalDiagnosticFriendPacketFailure, LocalDiagnosticObservation,
    LocalDiagnosticOutcome, LocalDiagnosticProtocol, LocalDiagnosticProviderDetail,
    LocalDiagnosticRecord, LocalDiagnosticRepository, LocalDiagnosticRoomSyncFailure,
    LocalDiagnosticStoreError, LocalDiagnosticStreamDetail, LocalDiagnosticStreamTransportPath,
    MAX_LOCAL_DIAGNOSTIC_RECORDS_PER_ACCOUNT, MAX_RECENT_LOCAL_DIAGNOSTICS,
};
pub use local_packet_activity::{
    MAX_PACKET_ACTIVITY_PAGE, MAX_PACKET_ACTIVITY_ROWS, PacketActivityCursor, PacketActivityPage,
    PacketActivityRecord, PacketActivityRepository, PacketActivityStoreError,
};
