//! Durable source-chain, document, inbox, and outbox storage.

#[cfg(test)]
#[path = "build_guard.rs"]
mod build_guard_tests;

#[cfg(hub_store_harness_release)]
compile_error!(
    "hub-store's test-support feature requires HUB_STORE_TEST_SUPPORT=1 in a release build"
);

#[cfg(test)]
extern crate self as hub_store;

/// `?` on a redb error in a function returning a module error converts through
/// [`StoreError`], as `?` on the [`StoreError`] itself does.
macro_rules! store_error_from_redb {
    ($error:ty) => {
        impl From<redb::TransactionError> for $error {
            fn from(error: redb::TransactionError) -> Self {
                crate::StoreError::from(error).into()
            }
        }
        impl From<redb::SetDurabilityError> for $error {
            fn from(error: redb::SetDurabilityError) -> Self {
                crate::StoreError::from(error).into()
            }
        }
        impl From<redb::TableError> for $error {
            fn from(error: redb::TableError) -> Self {
                crate::StoreError::from(error).into()
            }
        }
        impl From<redb::StorageError> for $error {
            fn from(error: redb::StorageError) -> Self {
                crate::StoreError::from(error).into()
            }
        }
        impl From<redb::CommitError> for $error {
            fn from(error: redb::CommitError) -> Self {
                crate::StoreError::from(error).into()
            }
        }
    };
}

/// Makes a just-renamed or removed entry in `path` durable. A no-op on
/// Windows, whose file replacement already writes through.
pub fn sync_directory(path: &std::path::Path) -> std::io::Result<()> {
    durable_fs::sync_parent(path)
}

mod accepted_contact_manifest_adoption;
mod accepted_contact_route;
mod account_backup;
mod account_backup_adoption;
mod account_backup_friends;
mod contact_last_known_names;
mod parked_backup_relationships;
mod restore_backup_search;
mod restored_ignores;

/// Export must see every recovery row, including rows beyond the projection's live limit.
/// A damaged row makes coverage unknowable, even if the UI can still show the other rows.
impl Store {
    pub fn backup_recovery_rows(
        &self,
        owner: hub_core::ids::AccountId,
    ) -> Result<BackupRecoveryRows, StoreError> {
        use redb::ReadableDatabase;
        let read = self.database().begin_read()?;
        let mut rows = BackupRecoveryRows::default();
        let prefix = owner.as_bytes().as_slice();
        for row in read.open_table(schema::RESTORED_IGNORES)?.range(prefix..)? {
            let (key, value) = row?;
            if !key.value().starts_with(prefix) {
                break;
            }
            rows.ignores.push(
                restored_ignores::decode(key.value(), value.value())
                    .ok_or(StoreError::Corrupt("restored ignore"))?,
            );
        }
        for row in read
            .open_table(schema::PARKED_BACKUP_RELATIONSHIPS)?
            .range(prefix..)?
        {
            let (key, value) = row?;
            let Some(peer) = key.value().strip_prefix(prefix) else {
                break;
            };
            let body = value
                .value()
                .strip_prefix(&[1])
                .ok_or(StoreError::Corrupt("parked relationship format"))?;
            let (pair, tail) = postcard::take_from_bytes::<
                hub_core::account_state_export::ExportRelationship,
            >(body)
            .map_err(|_| StoreError::Corrupt("parked relationship"))?;
            if !tail.is_empty()
                || pair.descriptor.owner_account != owner
                || pair.descriptor.peer_account.as_bytes() != peer
            {
                return Err(StoreError::Corrupt("parked relationship binding"));
            }
            rows.parked.push(pair);
        }
        Ok(rows)
    }
}

#[derive(Default)]
pub struct BackupRecoveryRows {
    pub ignores: Vec<(hub_core::ids::AccountId, u64)>,
    pub parked: Vec<hub_core::account_state_export::ExportRelationship>,
}
pub use account_backup_friends::PendingBackupFriend;
pub use restore_backup_search::{
    RestoreAttempt, RestoreAttemptSource, RestoreBackupSearchWindow, RestoreHistoryAsks,
};
mod canonical_value;
pub mod dm_history_share;
pub mod reporting;
pub use account_backup_adoption::{
    AccountBackupAdoptionError, AccountBackupAdoptionRepository, AccountBackupOffer,
    BackupDecisionIntent, BackupDecisionMode, BackupSettingsDisposition, InstalledRestoreBackup,
    PendingAccountBackupAdoption, RestoreBranchState, RestoreCopyKey, RestoreDecisionIdentity,
    ResumableBackupDecision, ReviewedBackupDecision,
};
pub use dm_history_share::{
    DmHistoryShareApproval, DmHistoryShareCommit, FirstSeenDevice, IncomingShare,
    IncomingShareState, OutgoingShare, OutgoingShareState, SHARE_ASK_LIFETIME_MS,
    incoming_share_blocks, outgoing_share_blocks,
};
mod account_backup_buddies;
pub use account_backup_buddies::{
    BackupBuddyRepository, BackupBuddyStoreError, BackupHolderCheck, BackupTrustRecordOutcome,
    BackupTrustStanding, HeldBackupFiles, HeldBackupMeta, HeldSlot, HoldOutcome,
};
#[cfg(test)]
mod account_backup_test_vectors;
mod account_blocks;
mod account_evidence;
mod account_export_destination;
#[cfg(any(test, feature = "test-support"))]
pub mod dm_id_fixtures;
pub use account_export_destination::{
    AccountExportDestinationError, AdmittedAccountExportDestination,
    admit_account_export_destination,
};
mod account_restore;
mod account_view;
mod audio_session;
mod authority_commit;
mod chat_locks;
mod content_gc;
mod friend_safety;
pub use friend_safety::FriendSafetyRepository;
mod content_resource_policy;
mod content_staging;
mod data_dir;
pub mod data_key;
mod database_handle;
pub use database_handle::open_database_file;
#[cfg(any(test, feature = "test-support"))]
pub use database_handle::patch_database_bytes_for_test;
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
/// Current mailbox client repositories, prepared without product runtime wiring.
pub mod mailbox;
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
#[cfg(any(test, feature = "test-support", feature = "store-fingerprint"))]
mod persisted_rows_fingerprint;
mod restore_rendezvous_grants;
#[cfg(any(test, feature = "test-support", feature = "store-fingerprint"))]
pub use persisted_rows_fingerprint::{
    PersistedRowsFingerprint, ReadOnlyFingerprints, read_only_fingerprints,
};
mod pairing_bootstrap;
mod pairing_catch_up;
mod peer_destination;
mod peer_governance;
mod peer_governance_refresh;
mod room_scoped_admission;
pub use room_scoped_admission::{
    MAX_ROOM_SCOPED_ADMISSION_OBJECTS, MAX_ROOM_SCOPED_ADMISSION_OPERATIONS,
    ROOM_SCOPED_RELAYED_FLUSH_MAX_COMMITS, RelayedCommitCounts, RelayedFlushWaker,
    RoomScopedAdmissionBatch, RoomScopedAdmissionError, RoomScopedAdmissionItem,
    RoomScopedAdmissionObject, RoomScopedAdmissionOutcome, RoomScopedAdmissionScopeHeads,
    RoomScopedAuthorChain, RoomScopedAuthorChainTip,
};
mod room_scoped_delivery;
/// Read-only salvage of a damaged or moved-aside data folder ("Recover data").
pub mod salvage;
pub use room_scoped_delivery::{
    MAX_ROOM_SCOPED_DELIVERY_CHAINS_PER_CALL, MAX_ROOM_SCOPED_DELIVERY_WATERMARKS,
    RoomScopedDeliveryChain, RoomScopedDeliveryError,
};
mod room_scoped_durable;
pub use room_scoped_durable::{RoomScopedDurableScopeReader, RoomScopedDurableStoreError};
mod room_scoped_held_from;
mod room_scoped_index;
mod thread_local_state;
pub use thread_local_state::{ThreadFollow, ThreadLocalState, ThreadLocalStateRepository};
mod scoped_attachment_reference_page;
pub use room_scoped_index::{
    ANCHOR_TIMES_KEY_BYTES, ANCHOR_TIMES_VALUE_BYTES, ATTACHMENT_REFS_KEY_BYTES,
    AUTOMOD_FINGERPRINT_BYTES, CHAIN_TIMES_KEY_BYTES, DECRYPT_QUEUE_KEY_BYTES, EMOJI_HASH_BYTES,
    LANE_CHAIN_KEY_BYTES, OBJECTLESS_KEY_BYTES, POLL_DEFINITIONS_KEY_BYTES, POLL_ENDS_KEY_BYTES,
    POLL_TALLIES_KEY_BYTES, POLL_VOTES_KEY_BYTES, REACTION_CHIPS_KEY_BYTES,
    REACTION_STATES_KEY_BYTES, RoomScopedIndexDelta, RoomScopedIndexTable, THREAD_COUNTS_KEY_BYTES,
    THREAD_MESSAGES_KEY_BYTES, anchor_times_key, anchor_times_value, app_pace_key,
    app_update_queue_key, attachment_refs_key, automod_fingerprints_key, chain_positions_key,
    chain_times_key, chain_touches_key, content_key, decrypt_queue_key, epoch_content_key,
    fallout_key, fingerprints_key, gov_attestations_key, gov_checkpoints_key, gov_frontiers_key,
    gov_positions_key, gov_records_key, gov_stubs_key, index_meta_key, key_grants_key,
    lane_chain_key, lanes_key, late_unread_key, late_unread_range, mentions_key, message_ids_key,
    message_payload_refs_key, messages_key, object_budgets_key, object_reclaims_key,
    object_references_key, objectless_key, poll_definitions_key, poll_ends_key, poll_tallies_key,
    poll_voters_key, poll_votes_key, reaction_chips_key, reaction_reactors_key,
    reaction_states_key, refusals_key, seal_holders_key, seal_recipients_key, thread_counts_key,
    thread_messages_key, thread_of_key, timeline_key, touches_key, unread_counters_key,
};
mod room_scoped_join_request;
pub use room_scoped_join_request::{
    MAX_ROOM_SCOPED_JOIN_REQUESTS, MAX_ROOM_SCOPED_JOIN_REQUESTS_PER_ROOM, RoomScopedJoinDenial,
    RoomScopedJoinRefusals, RoomScopedJoinRequest, RoomScopedJoinRequestError,
    RoomScopedJoinRequestPut,
};
mod room_scoped_key_bundle;
pub use room_scoped_key_bundle::{
    HELD_BUNDLES_PER_LINE, HeldBundleBudget, KeyBundleListing, RoomScopedKeyBundleError,
    RoomScopedKeyPart,
};
mod room_scoped_deletion_rooms;
mod space_image_releases;
pub use space_image_releases::{SpaceImageRelease, SpaceImageSlot};
mod room_scoped_last_seen;
pub use room_scoped_last_seen::{
    MAX_ROOM_SCOPED_LAST_SEEN_PER_PUT, ROOM_SCOPED_LAST_SEEN_CACHE_ROWS, RoomScopedLastSeen,
    RoomScopedLastSeenError,
};
mod room_scoped_member_profile;
mod room_scoped_outgoing_join;
mod room_scoped_owed_join_seals;
pub mod room_scoped_owed_rotation;
pub use room_scoped_member_profile::{
    ROOM_SCOPED_MEMBER_PROFILE_CACHE_ROWS, RoomScopedMemberName, RoomScopedMemberProfileError,
    RoomScopedMemberProfilePut, RoomScopedMemberProfilePuts,
};
pub use room_scoped_outgoing_join::{
    MAX_OUTGOING_JOINS, OUTGOING_JOIN_LIFETIME_MS, RoomScopedOutgoingJoin,
    RoomScopedOutgoingJoinError,
};
pub use room_scoped_owed_join_seals::MAX_OWED_JOIN_SEAL_FAILURES;
mod room_scoped_read_marker;
pub use room_scoped_read_marker::{
    RoomScopedChannelRead, RoomScopedReadHintEvidence, RoomScopedReadMarkerError,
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
    RoomScopedBackfillCursor, RoomScopedBackfillPhase, RoomScopedHistoryChoice,
    RoomScopedHistoryWindow,
};
mod room_scoped_lane_floor;
pub use room_scoped_lane_floor::{RoomScopedLaneFloor, RoomScopedLowerSegment};
mod room_scoped_pending_leave;
pub use room_scoped_pending_leave::{MAX_PENDING_LEAVES, RoomScopedPendingLeaveError};
mod room_scoped_room_origin;
pub use room_scoped_room_origin::{
    RoomScopedRoomOrigin, RoomScopedRoomOriginError, RoomScopedRoomOriginRecord,
};
mod space_wake;
pub use space_wake::{
    MAX_SPACE_WAKE_MEMBERS, MAX_SPACE_WAKE_REGISTRATION_BYTES,
    MAX_SPACE_WAKE_REGISTRATIONS_PER_ROOM, SpaceWakeChannelChoice, SpaceWakeMemberRecord,
    SpaceWakeRegistrationRecord, SpaceWakeStoreError, SpaceWakeWakerRecord,
    SpaceWakeWakerRegistration,
};
mod physical_blobs;
mod pins;
mod profile_cache;
#[cfg(any(test, feature = "test-support"))]
pub use profile_cache::profile_cache_retains_for_test;
#[cfg(any(test, feature = "test-support"))]
pub use profile_cache::take_profile_cache_visibility_reads_for_test;
mod profile_card_publication;
mod relationship;
mod repository_usage;
mod room_account_authority_stamp;
mod schema;
mod schema_init;
mod source_log;
mod startup_compaction;
mod storage_unshare;
mod store_health;
#[cfg(feature = "swarm-hooks")]
pub mod swarm_hooks;
mod vault;
mod webxdc_state;
mod webxdc_storage;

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
pub use chat_locks::{
    ChatLockAttempts, ChatLockCode, ChatLockKind, ChatLockRepository, ChatLockSettings,
    ChatLockTarget,
};
pub use content_gc::{ContentGcRepository, PhysicalBlobGcCompletion};
pub use content_resource_policy::{
    ContentResourceConditionPolicy, ContentResourcePolicy, ContentResourcePolicyRecord,
    ContentResourcePolicyRepository, ContentResourcePolicyStoreError,
    MAX_CONTENT_RESOURCE_COPY_COUNT, MAX_CONTENT_RESOURCE_DISK_BYTES,
    MAX_CONTENT_RESOURCE_UPLOAD_BYTES_PER_SECOND,
};
pub use content_staging::{ContentSourceFile, ContentStagingError};
pub use data_dir::{DataDir, HUB_DATA_DIR_ENV, InstanceLock, lock_instance};
pub use db::Store;
pub(crate) use db::durable_write;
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
    MAX_ACCOUNT_DOCUMENTS_TOTAL, MAX_CHECKPOINT_BYTES, MAX_DOCUMENT_BYTES, MAX_DOCUMENT_HEADS,
    MAX_DOCUMENT_PAGE_RECORDS, MAX_DOCUMENTS_PER_ACCOUNT, MAX_DOCUMENTS_TOTAL,
    MAX_PEER_SYNC_STATE_BYTES, MAX_PEER_SYNC_STATES_PER_DOCUMENT, PeerCommitAuthority, PeerSyncKey,
    PeerSyncStateSnapshot, PeerSyncStateUpdate, RelationshipDocumentDescriptor,
    RelationshipDocumentPeerCommit, RelationshipDocumentPeerLoad, RelationshipDocumentSnapshot,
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
    MAX_HUB_CARD_BYTES_PER_ACCOUNT, MAX_HUB_CARD_BYTES_TOTAL, MAX_HUB_CARDS_PER_ACCOUNT,
    MAX_HUB_CARDS_TOTAL, PreparedHubCardContact,
};
pub use identity_init::{
    InitialIdentity, LocalIdentity, LocalIdentityKind, PairedIdentity,
    PairingAttemptRecoverySnapshot, PairingAttemptSnapshot, PairingPublicationPermit,
};
#[cfg(any(test, feature = "test-support"))]
pub use identity_init::{read_identity_file_for_test, write_identity_file_for_test};
pub use inbox::{
    InboxReceiveContext, InboxReceiveKind, InboxReceiveOutcome, InboxRepository, InboxStoreError,
    ReplaySnapshot,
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
    AUTOMATIC_DM_DOWNLOAD_WINDOW_MS, ArchivedAppUpdate, ArchivedAttachmentAudience,
    ArchivedAttachmentRef, ArchivedEdit, ArchivedMessage, ArchivedMessageBody,
    ArchivedMessageOrigin, ArchivedPin, ArchivedPollDefinition, ArchivedPollEnd, ArchivedPollTally,
    ArchivedPollVote, ArchivedReaction, AttachmentIndexBackfill, CopiedArchiveMessage,
    DM_SIBLING_CARRIER_MAX_INTENTS, DmPinCursor, DmPinnedPage, DmSiblingCarrierIntent,
    DmSiblingCarrierSubject, MAX_AUTOMATIC_DM_DOWNLOAD_BYTES, MAX_DM_POLL_VOTES,
    MAX_MESSAGE_ARCHIVE_PAGE, MessageArchiveCursor, MessageArchiveHistoryEntry,
    MessageArchiveHistoryPage, MessageArchiveInsertOutcome, MessageArchivePage,
    MessageArchiveRepository, MessageArchiveStoreError, MessageArchiveUsage, OwedPollDefinition,
    PendingArchiveCleanupProgress, PinOutcome, direct_message_body_has_unknown,
};
pub use mirror_bookkeeping::{
    MirrorBookkeepingError, MirrorContentBinding, MirrorCustodySourceSnapshot,
    MirrorGovernanceCommit, MirrorGovernanceStamp, MirrorInterestObservation, MirrorInterestPage,
    MirrorInterestReproofInput, MirrorKeyGrantCursor, MirrorKeyGrantPage, MirrorKeyGrantRow,
    MirrorProgressCursor, MirrorProgressPage, MirrorRoomProgress, MirrorSourceTarget,
};
pub use outbox::{
    AppliedOutboxDelivery, GiveUpCutoffs, GiveUpPage, MAX_GIVE_UP_PAGE,
    OWNED_FRIEND_DECISION_LIFETIME_MS, OutboxAllocation, OutboxAttempt, OutboxDelivery,
    OutboxReceiptApplyOutcome, OutboxReceivedReceiptIdentity, OutboxRepository, OutboxState,
    OutboxStatus, OutboxStoreError, PendingRouteCursor, PendingRoutePeerPage, SenderSelector,
    UNDELIVERED_AFTER_MS, UNDELIVERED_CONTROL_AFTER_MS,
};
pub use own_account_backup_versions::{
    OwnAccountBackupExportBinding, OwnAccountBackupObserveOutcome,
    OwnAccountBackupPreparedPromotion, OwnAccountBackupSignedFloor, OwnAccountBackupVersionError,
    OwnAccountBackupVersionRepository, OwnAccountBackupVersionState,
    durable_account_export_publish_new, durable_account_export_replace,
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
    MAX_PHYSICAL_BLOB_CLAIMS_PAGE, MAX_PHYSICAL_BLOB_CUSTODY_PAGE, MAX_PHYSICAL_BLOB_GC_CANDIDATES,
    MAX_PHYSICAL_BLOB_LEASE_TTL_MS, MAX_PHYSICAL_BLOB_LEASES, MAX_PHYSICAL_BLOB_OWNERS,
    MAX_PHYSICAL_BLOB_TAGS_PER_CLAIM, MAX_PHYSICAL_BLOB_TAGS_TOTAL, PHYSICAL_BLOB_GC_GRACE_MS,
    PhysicalBlobApply, PhysicalBlobClaimInput, PhysicalBlobCustody, PhysicalBlobGcClaim,
    PhysicalBlobGcClaimToken, PhysicalBlobKey, PhysicalBlobLease, PhysicalBlobLeaseInput,
    PhysicalBlobLeaseKind, PhysicalBlobLeaseScope, PhysicalBlobLeaseToken, PhysicalBlobOwner,
    PhysicalBlobOwnerKind, PhysicalBlobOwnerRemoval, PhysicalBlobRecord, PhysicalBlobRepository,
    PhysicalBlobServeClass, PhysicalBlobStoreError, PhysicalBlobTag,
};
#[cfg(any(test, feature = "test-support"))]
pub use pins::dm_cleanup::take_dm_pin_checks_for_test;
#[cfg(any(test, feature = "test-support"))]
pub use pins::reconciliation::{
    seed_checked_pin_inventory_for_test, take_pin_inventory_rows_for_test,
};
pub use pins::{
    CONTENT_GC_GRACE_MS, CONTENT_QUARANTINE_RECORD_RESERVE, ContentLease, ContentLeaseKind,
    ContentLeaseToken, ContentPinAuditCursor, ContentPinOwnerId, ContentPinReason,
    ContentPinRecord, ContentPinReference, ContentPinRepository, ContentPinStoreError,
    ContentPinTransition, DmPinCleanupReport, MAX_CONTENT_LEASE_RECORDS, MAX_CONTENT_LEASE_TTL_MS,
    MAX_CONTENT_LEASES_PER_CONTENT, MAX_CONTENT_PIN_REFERENCES, dm_pin_owner,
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
    AuthoredRelationshipPublication, MAX_RELATIONSHIP_EVENT_BYTES_PER_ACCOUNT,
    MAX_RELATIONSHIP_EVENT_BYTES_PER_DIRECTORY, MAX_RELATIONSHIP_EVENT_BYTES_PER_DOCUMENT,
    MAX_RELATIONSHIP_EVENTS_PER_ACCOUNT, MAX_RELATIONSHIP_EVENTS_PER_DIRECTORY,
    MAX_RELATIONSHIP_EVENTS_PER_DOCUMENT, MAX_RELATIONSHIP_FREEZE_BYTES_PER_DOCUMENT,
    MAX_RELATIONSHIP_PEERS_PER_ACCOUNT, MAX_RELATIONSHIP_PEERS_PER_DIRECTORY,
    MAX_RELATIONSHIP_PUBLICATION_PAGE_RECORDS, MAX_RELATIONSHIP_SAVED_BYTES_PER_ACCOUNT,
    MAX_RELATIONSHIP_SAVED_BYTES_PER_DIRECTORY, MIN_RENEWAL_INTERVAL_MS,
    PreparedRelationshipCatalogGrowthAdmission, PreparedRelationshipGrowthAdmission,
    PreparedRelationshipRetirement, PublishedRelationshipPublication,
    PublishedRelationshipRecovery, RelationshipAppendOutcome, RelationshipHubCardReceiveError,
    RelationshipHubCardReceiveOutcome, RelationshipInboundOrderEntry, RelationshipInboundOrderPage,
    RelationshipLaneSnapshot, RelationshipPublicationPage, RelationshipPublicationPageRecord,
    RelationshipRepository, RelationshipRetirementOutcome, RelationshipStagingDisposition,
    RelationshipStoreError, RelationshipUsageSnapshot, RequestChainLink,
    RetiredIncarnationsOutcome, StagedRelationshipPublication, SyncedRelationshipCommit,
};
pub use restore_rendezvous_grants::MAX_RESTORE_RENDEZVOUS_GRANTS;
pub use room_account_authority_stamp::RoomAccountAuthorityStamp;
pub use schema_init::{
    CURRENT_SCHEMA_VERSION, FIRST_SCHEMA_VERSION, MIN_READER_SCHEMA_VERSION,
    SHIPPED_SCHEMA_VERSIONS,
};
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
pub use startup_compaction::{CompactionOutcome, CompactionStatus};
pub use storage_unshare::{
    StorageUnshareRepository, StorageUnshareStoreError, StorageUnshareTarget,
};
pub use store_health::{
    BlobDownloadReservation, CONTENT_STORAGE_FREE_RESERVE_BYTES,
    DEFAULT_CONTENT_STORAGE_BUDGET_BYTES, StorageBudgetStatus, StoreHealthReport, StoreTableHealth,
    StoreTableState, VolumeSpace,
};
pub use vault::{
    VaultAccessError, VaultKey, VaultRepository, VaultSnapshot, read_vault_records,
    remove_vault_directory,
};
pub use webxdc_state::{
    WEBXDC_ACCEPTED_UPDATES_PER_INSTANCE, WebxdcAcceptedUpdate, WebxdcOwedPacket,
    WebxdcOwedPacketCursor, WebxdcOwedSetup, WebxdcSetupPlace, WebxdcWaitingUpdate,
};
pub use webxdc_state::{
    WEBXDC_STALE_AFTER_MS, WebxdcActivityCursor, WebxdcAuthorOutcome, WebxdcBundleRef, WebxdcCarry,
    WebxdcCarrySource, WebxdcContext, WebxdcInstance, WebxdcInstancePage, WebxdcLaneUpdate,
    WebxdcLocalBytes, WebxdcLocalClear, WebxdcMode, WebxdcOwnShare, WebxdcPlace,
    WebxdcRecentInstance, WebxdcRecentPage, WebxdcShareState, WebxdcStaleSweep, WebxdcStateError,
    WebxdcStateRepository, WebxdcUpdate, WebxdcUpdateOutcome,
};
pub use webxdc_storage::{
    MAX_WEBXDC_INSTANCE_BYTES, MAX_WEBXDC_STORAGE_ROW_BYTES, WebxdcStorageRepository,
    WebxdcStorageStoreError,
};

pub use account_restore::{
    AccountRestoreActivationWitness, AccountRestoreJournalPhase, AccountRestoreJournalReason,
    AccountRestoreJournalStatus, AccountRestoreSnapshot, FinalizedAccountRestore,
    PendingAccountRestore, VerifiedAccountRestoreHistory,
};
pub use account_view::PeerContextCache;
pub use account_view::{
    AccountViewCheckpointStoreError, AccountViewDocumentEvidence, AccountViewEvidenceStoreError,
    AccountViewPeerGovernanceEvidence, AccountViewRefreshOutcome, AccountViewRefreshState,
    AccountViewRefreshWrite, AccountViewRelationshipReservation, AccountViewRepository,
    AccountViewSourceChainEvidence, CurrentAccountProjectionSource, CurrentAccountView,
    HeaderPatch, PeerAccountViewEvidence, PreparedAcceptedArtifactIngress,
    PreparedAcceptedArtifactIngressError, PreparedRevokeAccountEvidence,
    PublishedAccountViewReceipt, RefreshedPeerRow, RequestVerdicts, SpaceAdmissionDirectorySource,
    UntrustedAccountViewEvidence, ValidatedPeerContext,
};
#[cfg(any(test, feature = "test-support"))]
pub use account_view::{
    account_view_peers_shared_for_test, checkpoint_row_bytes,
    hold_relationship_publication_gate_for_test, install_account_checkpoint_for_test,
    reserve_relationship_peers_for_test, take_account_view_bytes_for_test,
    touch_account_evidence_for_test,
};
#[cfg(any(test, feature = "test-support"))]
pub use account_view::{
    record_peer_context_validation_for_test, take_peer_context_validations_for_test,
};
#[cfg(any(test, feature = "test-support"))]
pub use account_view::{
    take_account_checkpoint_decodes_for_test, take_full_evidence_loads_for_test,
};
#[cfg(any(test, feature = "test-support"))]
pub use db::take_durable_commits_for_test;
#[cfg(any(test, feature = "test-support"))]
pub use db::take_durable_writes_for_test;

pub use audio_session::{
    AudioControl, AudioSessionAcceptance, AudioSessionRecord, AudioSessionRejection,
    AudioSessionRepository, AudioSessionRole, AudioSessionState, AudioSessionStop,
    AudioSessionStoreError, MAX_AUDIO_SESSION_RECORDS, MAX_AUDIO_SESSION_RECORDS_PER_PEER,
};
pub use local_diagnostics::{
    LocalDiagnosticDirection, LocalDiagnosticFriendPacketFailure, LocalDiagnosticObservation,
    LocalDiagnosticOutcome, LocalDiagnosticProtocol, LocalDiagnosticProviderDetail,
    LocalDiagnosticRecord, LocalDiagnosticRepository, LocalDiagnosticStoreError,
    MAX_LOCAL_DIAGNOSTIC_RECORDS_PER_ACCOUNT, MAX_RECENT_LOCAL_DIAGNOSTICS,
};
pub use local_packet_activity::{
    MAX_PACKET_ACTIVITY_PAGE, MAX_PACKET_ACTIVITY_ROWS, PacketActivityCursor, PacketActivityPage,
    PacketActivityRecord, PacketActivityRepository, PacketActivityStoreError,
};

/// Owned key/value bytes detached from their database read transaction.
pub(crate) type OwnedRow = (Vec<u8>, Vec<u8>);
