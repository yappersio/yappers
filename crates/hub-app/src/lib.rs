//! Product use-case and application-state orchestration boundary.

mod account_backup;
mod account_core_recovery;
mod account_friendship;
mod account_initialization;
mod account_network_runtime;
mod account_network_supervisor;
mod account_packet;
mod account_pairing_approval;
mod account_projection;
mod account_protocol_server;
mod account_recovery;
mod account_recovery_discovery;
mod account_room_branding;
mod account_room_join;
#[cfg(test)]
mod account_room_join_tests;
mod account_room_share_link;
mod account_space_attachment;
mod account_sync;
mod account_sync_runtime;
mod account_view_publication;
mod activity;
mod audio_control_authoring;
mod audio_runtime;
mod content_cancel;
mod content_download;
mod content_finalize;
mod content_gc;
mod content_lifecycle;
mod content_prepare;
mod content_provider;
mod content_provider_lifecycle;
mod content_provider_lifecycle_runtime;
mod content_provider_live_runtime;
mod content_reconcile;
mod content_resource_policy;
mod content_serve;
mod content_transfer;
mod delivery;
mod delivery_retry;
mod delivery_retry_runtime;
mod device_catalog;
mod device_management;
#[cfg(debug_assertions)]
mod first_message_correlation;
mod friend_code_resolution;
mod friend_ingress;
mod friend_packet_authoring;
mod friend_packet_ingress;
mod friend_packet_outbound;
mod friend_private_decision;
mod friend_request_outbound;
mod friends;
mod hub_card_bootstrap_import;
mod inbox_processing_runtime;
mod joined_space_lifecycle_runtime;
mod local_device;
mod local_hub_card;
mod mailbox_inbox;
mod mailbox_poll_runtime;
mod manifest_authority;
mod manifest_refresh;
mod manifest_refresh_runtime;
mod message_history;
mod metadata_session_correlation;
mod pairing_admission;
mod pairing_approval;
mod pairing_approver;
mod pairing_authorization;
mod pairing_bootstrap_source;
mod pairing_catch_up;
mod pairing_confirmation;
mod pairing_joiner;
mod pairing_recovery_ingress;
mod pairing_runtime;
mod pairing_service;
mod pairing_session;
mod peer_governance;
mod profile_authoring;
mod rebuild;
mod relationship_authoring;
mod relationship_delivery;
#[allow(dead_code)] // Called by the direct friend handler after durable receipt commit.
mod relationship_publication;
mod relationship_publication_runtime;
mod retrieve;
mod room_avatar_asset;
mod room_branding_fetch;
#[cfg(test)]
mod room_branding_fetch_acceptance_tests;
#[cfg(test)]
mod room_branding_fetch_tests;
mod room_branding_provider_lifecycle;
mod room_branding_provider_lifecycle_runtime;
mod room_branding_provider_live_runtime;
mod room_branding_recovery_runtime;
mod room_durability_repair_runtime;
mod room_join_bootstrap_runtime;
mod room_join_link;
mod room_lifecycle_health_runtime;
mod room_live_delivery_runtime;
mod room_live_prewarm_runtime;
mod room_live_session_runtime;
mod room_membership_authoring;
mod room_runtime;
mod room_sibling_recovery;
mod room_terminal_governance_retry_runtime;
mod rooms;
#[cfg(test)]
mod rooms_tests;
mod route_publication_runtime;
mod scoped_attachment_fetch;
#[cfg(all(test, windows))]
mod scoped_attachment_fetch_tests;
mod scoped_invite_link;
mod scoped_join_link;
mod scoped_room;
mod search;
#[cfg(test)]
mod space_attachment_acceptance_tests;
mod space_attachment_fetch;
#[cfg(test)]
mod space_attachment_fetch_tests;
mod space_attachment_open;
#[cfg(test)]
mod space_attachment_open_tests;
mod space_attachment_reconcile;
#[cfg(test)]
mod space_attachment_reconcile_tests;
mod space_attachment_reconciliation_runtime;
mod space_attachment_state;
#[cfg(test)]
mod space_attachment_state_tests;
mod state_invalidation;
mod stream_control_authoring;
mod stream_progress;
mod stream_runtime;
mod supported_friend_content;
pub mod sync;

use std::{
    collections::BTreeMap,
    path::Path,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
};

pub use account_backup::{
    AccountBackupError, BACKUP_VERIFICATION_POSITIONS, BACKUP_VERIFICATION_WORDS,
};
pub use account_core_recovery::AccountCoreRecoveryError;
pub use account_friendship::{
    AccountFriendCodeReport, AccountFriendControlError, AccountFriendControlReport,
    AccountFriendInviteReport, AccountNetworkRefreshOutcome,
};
pub use account_initialization::{
    AccountInitializationError, AccountInitializationOutcome, InitialVaultProtector,
    InitializedAccount, LocalAccountActivationError,
};
pub use account_network_runtime::{
    AccountContentRuntimeConfig, AccountNetworkChildRuntime, AccountNetworkReconcileReport,
    AccountNetworkRouteReport, AccountNetworkRuntime, AccountNetworkRuntimeConfig,
    AccountNetworkRuntimeError,
};
pub use account_network_supervisor::{
    AccountNetworkFailureClass, AccountNetworkRefresh, AccountNetworkSupervisor,
    AccountNetworkSupervisorError, AccountNetworkTransportReadinessError, CleanupDisposition,
};
pub use account_packet::AccountPacketError;
pub use account_pairing_approval::{
    AccountPairingApprovalError, AccountPairingApprovalReport, PairingBlockingStage,
};
pub use account_projection::{
    AccountContact, AccountContactState, AccountPeerProfile, AccountProfile, AccountProjection,
    AccountProjectionError, ReadyAccountProjection,
};
pub use account_protocol_server::{AccountProtocolServer, AccountProtocolServerError};
pub use account_recovery::AccountRecoveryError;
pub use account_room_branding::AccountRoomBrandingError;
pub use account_room_join::{
    RoomApprovalJoinClosure, RoomApprovalJoinProgress, RoomJoinClient, RoomJoinError,
    RoomJoinOutcome, RoomOpenJoinProgress,
};
pub use account_room_share_link::{
    RoomShareLinkClient, RoomShareLinkError, RoomShareLinkRevokeOutcome, RoomShareLinkWriteOutcome,
};
pub use account_space_attachment::AccountSpaceAttachmentError;
pub use account_sync::{
    AccountDocumentSyncReport, AccountSyncDisposition, AccountSyncError, AccountSyncReport,
    AccountSyncStatus, AccountSyncUseCases, PeerAccountSyncStatus,
};
pub use account_sync_runtime::{
    AccountDeviceSyncFailure, AccountSyncRoute, AccountSyncRuntime, AccountSyncRuntimeConfig,
    AccountSyncRuntimeError, AccountSyncRuntimeReport, AccountSyncRuntimeSnapshot,
    AccountSyncTrigger, MAX_ACCOUNT_SYNC_ROUTES,
};
pub use account_view_publication::{
    AccountViewPublicationError, PrepareAcceptedArtifactIngressError, RebuildAccountViewError,
};
pub use activity::{
    ActivityAuthoringError, ActivityPublishKind, ActivityPublishOutcome, ActivityQueryCursor,
    ActivityQueryError, ActivityQueryPage, ActivityRecoveryCursor, ActivityRecoveryError,
    ActivityRecoveryPage, ActivityRetentionError, ActivityRetentionKind, ActivityRetentionOutcome,
    DEFAULT_ACTIVITY_RETENTION_DAYS, LocalDeliveryDetails, LocalDiagnosticDirection,
    LocalDiagnosticFriendPacketFailure, LocalDiagnosticObservation, LocalDiagnosticOutcome,
    LocalDiagnosticProtocol, LocalDiagnosticProviderDetail, LocalDiagnosticQueryError,
    LocalDiagnosticRecord, LocalDiagnosticRoomSyncFailure, LocalDiagnosticRuntime,
    MAX_RECENT_LOCAL_DIAGNOSTICS, NetworkActivityError, NetworkActivityItem, NetworkActivityState,
    NetworkActivityUseCases, StreamActivityError, StreamActivityItem, StreamActivityObservation,
    StreamActivityState, StreamActivityTransportPath,
};
pub use audio_control_authoring::{AudioControlAuthoring, AudioControlAuthoringError};
pub use audio_runtime::{
    AudioAuthorityError, AudioCaptureFrame, AudioCaptureFrameError, AudioMediaCipherError,
    AudioPlayoutFrame, AudioRuntimeError, AudioSessionInitiatorAuthService,
    AudioSessionResponderAuthService, HubAudioAuthority, HubAudioHandshakeAttempt,
    HubLiveAudioResponder, IncomingAudioSession, IncomingAudioSessions, LiveAudioMediaHandle,
    LiveAudioMediaIo, LiveAudioSessionEnd, LiveAudioSessionReport, LiveAudioTransportError,
    MediaQueuePush, PreparedAudioSession, incoming_audio_responder, live_audio_media_channel,
    prepare_audio_session, run_live_audio_session,
};
pub use content_cancel::{
    ContentCancellationError, ContentCancellationReport, cancel_content_transfer,
};
pub use content_download::{
    ContentCiphertextDownload, ContentDownloadError, ContentDownloadPlan, ContentStoragePolicy,
    DEFAULT_CONTENT_CIPHERTEXT_QUOTA_BYTES, download_content_ciphertext,
    download_content_ciphertext_with_policy, prepare_content_download,
};
pub use content_finalize::{
    ContentFinalizationError, ContentFinalizationReport, finalize_downloaded_content,
    recover_content_finalization,
};
pub use content_gc::{
    ContentGcError, ContentGcRecoveryFailure, ContentGcRecoveryReport, ContentGcReport,
    collect_next_content_gc, recover_content_gc_claims,
};
pub use content_lifecycle::{
    ContentAdmissionError, ContentCleanupCapacityError, ContentOperationLease,
    MAX_PENDING_CONTENT_CLEANUPS,
};
pub use content_prepare::{
    ContentPreparationError, ContentPreparationRequest, PreparedOutgoingContent,
    prepare_outgoing_content,
};
pub use content_provider::{
    ContentProviderLifecycleError, PublishedContactProviderClaim, publish_contact_provider_claim,
};
pub use content_provider_lifecycle::{
    ContentProviderLifecycleAction, ContentProviderLifecycleActionReason,
    ContentProviderLifecycleFailure, ContentProviderLifecycleFailureKind,
    ContentProviderLifecycleReconcileError, ContentProviderLifecycleReport,
    reconcile_content_provider_lifecycle,
};
pub use content_provider_lifecycle_runtime::{
    ContentProviderLifecycleRuntime, ContentProviderLifecycleRuntimeConfig,
    ContentProviderLifecycleRuntimeError, ContentProviderLifecycleRuntimeFailure,
    ContentProviderLifecycleRuntimeOutcome, ContentProviderLifecycleRuntimeSnapshot,
    ContentProviderLifecycleRuntimeTrigger,
};
pub use content_reconcile::{
    ContentPinReconciliationError, ContentPinReconciliationReport, reconcile_content_pins,
};
pub use content_resource_policy::{
    ContentResourceCondition, ContentResourceDecision, ContentResourceEvaluation,
    ContentResourcePolicyError, ContentResourceSignals, ContentResourceUsage,
    authorize_content_reseeding, evaluate_content_resource_policy, replace_content_resource_policy,
};
pub use content_serve::ContentServePolicyRuntime;
pub use content_transfer::{ContentOfferOutboundError, send_content_offer};
pub use delivery::{ApplyReceiptError, DeliveryUseCases};
pub(crate) use delivery_retry::ExactDeliveryRetryOutcome;
pub use delivery_retry::{
    DeliveryCancelReport, DeliveryMailboxDeleteTarget, DeliveryMailboxTarget, DeliveryRetry,
    DeliveryRetryError, DeliveryRetryReport, DeliveryRetryTarget, ExactDeliveryBackoff,
    ExactDeliveryDeadlineBucket, ExactDeliveryFailure, ExactDeliveryFailureStage,
    ExactDeliveryLane, MailboxDeleteResult, RetryPolicy,
};
pub use delivery_retry_runtime::{
    DeliveryRetryRoute, DeliveryRetryRuntime, DeliveryRetryRuntimeConfig,
    DeliveryRetryRuntimeError, DeliveryRetryRuntimeReport, DeliveryRetryRuntimeSnapshot,
    DeliveryRetryTrigger, ExactDeliveryRetryDiagnostics,
};
pub use device_catalog::{
    DeviceCatalogError, DeviceCatalogIngress, DeviceCatalogUseCases, FetchedDeviceCatalog,
    PeerGovernanceRefreshRequirement,
};
pub use device_management::{
    AccountDevice, AccountDeviceList, DeviceAuthorityStatus, DeviceManagementError,
    DeviceManagementUseCases, DeviceRevokeReport, PreparedDeviceRevoke,
};
#[cfg(debug_assertions)]
pub(crate) use first_message_correlation::FirstMessageCorrelationObservation;
#[cfg(debug_assertions)]
pub use first_message_correlation::{
    FIRST_MESSAGE_OPERATION_CAPACITY, FIRST_MESSAGE_PARTICIPANT_CAPACITY,
    FIRST_MESSAGE_REQUIRED_HEAD_CAPACITY, FIRST_MESSAGE_TOPOLOGY_DOCUMENT_CAPACITY,
    FirstMessageCorrelationEventSnapshot, FirstMessageCorrelationFailure,
    FirstMessageCorrelationScope, FirstMessageCorrelationSnapshot, FirstMessageCorrelationStage,
    FirstMessageCorrelationStatus, FirstMessageCorrelationTerminal, FirstMessageDocumentSnapshot,
    FirstMessageDurableCaptureError, FirstMessageDurableOperationSnapshot,
    FirstMessageDurableOutboxState, FirstMessageDurableSnapshot, FirstMessageOperationSnapshot,
    FirstMessageOperationToken, FirstMessageParticipant, FirstMessageProviderRole,
};
pub use friend_code_resolution::{
    FriendCodeResolutionError, ResolvedFriendCode, resolve_friend_code,
};
pub use friend_ingress::{FriendIngressError, FriendRequestIngress};
pub use friend_packet_authoring::{FriendPacketAuthoring, FriendPacketAuthoringError};
pub use friend_packet_ingress::{FriendPacketIngress, FriendPacketIngressError};
pub use friend_packet_outbound::{
    FriendPacketDelivery, FriendPacketOutboundError, enqueue_friend_packet_for_retry,
    retry_friend_deliveries, send_friend_packet,
};
pub use friend_private_decision::{
    FriendPrivateDecisionAuthoring, FriendPrivateDecisionError, FriendPrivateDecisionKind,
    FriendPrivateDecisionOutcome, FriendPrivateDecisionWrite,
};
pub use friend_request_outbound::{
    FriendControlDelivery, FriendControlOutboundError, FriendDeliveryPath, send_friend_accept,
    send_friend_request,
};
pub use friends::{ImportHubCardError, ImportedHubCard, LocalMailboxRouteError};
pub use hub_card_bootstrap_import::{
    AcceptedContactHubCardAdoptionError, HubCardBootstrapImportError,
};
pub use hub_net::{RoomAvatarValidationError, ValidatedRoomAvatar, validate_room_avatar};
use hub_store::{GovernanceStoreError, ManifestPutOutcome, ManifestStoreError, Store, StoreResult};
pub use inbox_processing_runtime::{
    InboxProcessingFailure, InboxProcessingRuntimeConfig, InboxProcessingRuntimeError,
    InboxProcessingRuntimeSnapshot,
};
pub use joined_space_lifecycle_runtime::{
    JoinedSpaceLifecycleRuntimeError, RoomLifecycleCommandHandle,
    RoomLifecycleIncompleteSyncCompletion, RoomLifecycleRecoveryAvailability,
    RoomLifecycleRecoveryCommandError, RoomLifecycleRecoveryDiagnostic,
    RoomLifecycleRecoveryLifecycle, RoomLifecycleRecoveryOutcome, RoomLifecycleSyncDiagnostic,
    RoomLifecycleSyncDiagnosticOutcome, RoomLifecycleSyncDiagnosticSnapshot,
    RoomLifecycleSyncFailureCode,
};
pub use local_device::{
    LocalDeviceBindError, LocalDeviceNode, LocalDeviceRouteEnvelopeError, LocalDeviceUnlockError,
    LocalRootImportError, LocalRootUnlockError, UnlockedLocalDevice,
};
pub use local_hub_card::{
    DefaultMailboxRoute, LocalHubCardError, PreparedLocalHubCard, PublishedLocalHubCard,
};
pub use mailbox_inbox::{
    MailboxInbox, MailboxInboxError, MailboxPollReport, MailboxPollRequestIds,
};
pub use mailbox_poll_runtime::{
    MAX_MAILBOX_POLL_DESTINATIONS, MAX_MAILBOX_POLL_ITEMS_PER_ROUND,
    MAX_MAILBOX_POLL_ITEMS_PER_TRIGGER, MailboxPollBatchError, MailboxPollDestinations,
    MailboxPollRuntime, MailboxPollRuntimeConfig, MailboxPollRuntimeError,
    MailboxPollRuntimeOutcome, MailboxPollRuntimeSnapshot, MailboxPollTrigger,
};
pub use manifest_authority::{
    CurrentManifestAuthority, LocalManifestAuthority, ManifestAuthorityError,
    ManifestAuthorityExchange, PacketRetryAuthority, PacketRetryAuthorityError,
    PacketRetryAuthorship, PacketRetryCurrentAdmission, PreparedMailboxMutationAuthority,
    PreparedPacketAuthority, PreparedReceiptAuthority, PreparedReceiptAuthorityError,
};
pub use manifest_refresh::{
    AcceptedContactDeliveryRefreshReport, AcceptedContactManifestRefreshError,
    AcceptedContactManifestRefreshReport, CurrentAccountAuthorityError,
    CurrentAccountAuthorityReport, ManifestRefreshConnection, ManifestRefreshIngress,
    ManifestRefreshNetworkError, ManifestRefreshRoute, ManifestRefreshUseCases,
    SameAccountManifestRefreshError, SameAccountManifestRefreshReport,
};
pub use manifest_refresh_runtime::{
    MAX_MANIFEST_REFRESH_RETRY_ROUTES, ManifestRefreshRetryReport, ManifestRefreshRetryRoute,
    ManifestRefreshRetryRuntime, ManifestRefreshRetryRuntimeConfig,
    ManifestRefreshRetryRuntimeError, ManifestRefreshRetrySnapshot, ManifestRefreshRetryTrigger,
};
pub use message_history::{
    ConversationHistoryPage, ConversationMessage, MessageHistoryError, MessageHistoryUseCases,
};
pub use metadata_session_correlation::{
    METADATA_SESSION_CORRELATION_CAPACITY, MetadataCorrelationPseudonym,
    MetadataSessionCorrelationEvent, MetadataSessionCorrelationObservation,
    MetadataSessionCorrelationSnapshot, canonical_route_digest_prefix,
};
pub use pairing_admission::{
    PairingApproverAdmissionError, VerifiedPairingApproverProof, validate_pairing_approver,
};
pub use pairing_approval::{
    AuthorizedPairingDevice, PairingApprovalError, PairingApprovalUseCases, PairingBootstrapReport,
    PreparedPairingAuthorization, PreparedPairingBootstrapDelivery, ReceivedPairingAuthorization,
};
pub use pairing_approver::{PairingApproverError, PairingApproverServer};
pub use pairing_authorization::PairingRootAuthorizationError;
pub use pairing_bootstrap_source::PairingBootstrapSourceError;
pub use pairing_catch_up::{
    PairingCatchUpError, PairingCatchUpReport, PairingCatchUpUseCases, PairingDocumentSyncReport,
};
pub use pairing_confirmation::{
    AuthenticatedPairingClaim, PairingConfirmationError, PreparedPairingClaim,
    abort_pairing_confirmation, prepare_pairing_confirmation,
};
pub use pairing_joiner::{
    DevicePairingError, DevicePairingProgress, DevicePairingReport, PairingRecoveryError,
    PairingRecoveryKind, PairingRecoveryStatus, PendingDevicePairing, PendingPairingRecovery,
};
pub use pairing_recovery_ingress::{PairingRecoveryIngress, PendingRecoveryIngress};
pub use pairing_runtime::{PairingRuntimeError, PreparedPairingTranscript};
pub use pairing_service::{
    PairingBootstrapInstalled, PairingClock, PairingConfirmationService,
    PairingConfirmationServiceError, PairingNow, PendingPairingClaim, SystemPairingClock,
};
pub use pairing_session::{
    MAX_ACTIVE_PAIRING_SESSIONS, MAX_PAIRING_ATTEMPTS, MAX_PAIRING_SESSION_RECORDS,
    PAIRING_PROVISIONAL_CLAIM_TTL_MS, PairingAttemptOutcome, PairingClaimReservation,
    PairingClaimToken, PairingSessionRegistry, PairingSessionRegistryError,
};
pub use peer_governance::{
    PeerGovernanceError, PeerGovernanceIngress, PeerGovernanceRefreshResult, PeerGovernanceUseCases,
};
pub use profile_authoring::{
    ProfileAuthoring, ProfileAuthoringError, ProfileTextUpdate, ProfileWrite, ProfileWriteOutcome,
};
pub use rebuild::{
    AccountRebuildError, DeferredPersistedSource, DeferredPersistedSourceReason,
    PersistedAccountRebuild, RejectedPersistedManifest, rebuild_account_from_store,
    rebuild_account_from_store_with_evidence,
};
pub use relationship_authoring::{
    AcceptFriendRequestError, AcceptedFriendRequest, AuthoredFriendRequest, FriendRequestAuthoring,
};
pub use relationship_delivery::{
    RelationshipAccountCloseIntent, RelationshipCloseIntent, RelationshipDeliveryClosed,
    RelationshipDeliveryCoordinator, RelationshipDeliveryKey, RelationshipDeliveryPermit,
};
pub use relationship_publication::{
    ACTIVATION_RECOVERY_PAGE_LIMIT, MAX_ACTIVATION_RECOVERY_MARKERS, MAX_ACTIVATION_RECOVERY_PAGES,
    RelationshipPublicationActivationRecoveryError,
    RelationshipPublicationActivationRecoveryReport,
};
pub use relationship_publication_runtime::{
    RelationshipPublicationRuntime, RelationshipPublicationRuntimeConfig,
    RelationshipPublicationRuntimeDisposition, RelationshipPublicationRuntimeError,
    RelationshipPublicationRuntimeReport, RelationshipPublicationRuntimeSnapshot,
    RelationshipPublicationRuntimeTrigger,
};
pub use retrieve::{ContactRetrieveError, ContactRetrieveReport, ContactRetrieveUseCases};
pub use room_avatar_asset::{
    ResolvedRoomAvatarAsset, RoomAvatarAssetMediaType, RoomAvatarAssetToken,
    RoomAvatarAssetUnavailable,
};
pub use room_branding_fetch::{
    RoomBrandingFetchError, RoomBrandingFetchOutcome, fetch_room_branding,
};
pub use room_branding_provider_lifecycle::{
    MAX_ROOM_BRANDING_PROVIDER_LIFECYCLE_ROOMS, RoomBrandingProviderLifecycleFailure,
    RoomBrandingProviderLifecycleFailureKind, RoomBrandingProviderLifecycleFailureStage,
    RoomBrandingProviderLifecycleReconcileError, RoomBrandingProviderLifecycleReport,
    reconcile_room_branding_provider_lifecycle,
};
pub use room_branding_provider_lifecycle_runtime::{
    RoomBrandingProviderLifecycleRuntime, RoomBrandingProviderLifecycleRuntimeConfig,
    RoomBrandingProviderLifecycleRuntimeError, RoomBrandingProviderLifecycleRuntimeFailure,
    RoomBrandingProviderLifecycleRuntimeOutcome, RoomBrandingProviderLifecycleRuntimeSnapshot,
    RoomBrandingProviderLifecycleRuntimeTrigger,
};
pub use room_branding_recovery_runtime::{
    RoomBrandingContentReconciliation, RoomBrandingRecoveryFailure,
    RoomBrandingRecoveryFailureKind, RoomBrandingRecoveryReport, RoomBrandingRecoveryRuntime,
    RoomBrandingRecoveryRuntimeConfig, RoomBrandingRecoveryRuntimeError,
    RoomBrandingRecoveryRuntimeSnapshot, RoomBrandingRecoveryRuntimeTrigger,
};
pub use room_durability_repair_runtime::{
    RoomDurabilityRepairRuntimeError, RoomDurabilityRepairRuntimeFailure,
    RoomDurabilityRepairRuntimeOutcome, RoomDurabilityRepairRuntimeReport,
    RoomDurabilityRepairRuntimeSnapshot, RoomDurabilityRepairRuntimeTrigger,
};
pub use room_join_bootstrap_runtime::{
    RoomJoinBootstrapRuntimeConfig, RoomJoinBootstrapRuntimeError,
};
pub use room_join_link::{RoomJoinLink, RoomJoinLinkError};
pub use room_live_session_runtime::RoomLiveDiagnosticSnapshot;
pub use room_membership_authoring::{
    CreatedRoomWriteOutcome, RoomMembershipAuthoring, RoomMembershipAuthoringError,
    RoomMembershipWrite, RoomMembershipWriteOutcome,
};
pub use room_runtime::{
    JoinedSpaceLifecycleState, RoomAccessState, RoomDeliveryRuntimeEntry, RoomFreshnessDiagnostic,
    RoomFreshnessDiagnosticLane, RoomFreshnessFailure, RoomFreshnessState,
    RoomLifecycleRuntimeEntry, RoomLifecycleRuntimeProjection, RoomRuntimeEntry, RoomRuntimeError,
    RoomRuntimeProjection, RoomRuntimeState, RoomUsabilityProjection, current_room_usability,
};
pub use room_sibling_recovery::{
    RoomSiblingRecoveryCandidate, RoomSiblingRecoveryPlanError, RoomSiblingRecoverySource,
    RoomSiblingRecoverySourcePlan,
};
pub use room_terminal_governance_retry_runtime::{
    RoomTerminalGovernanceRetainedFailure, RoomTerminalGovernanceRetryBackoff,
    RoomTerminalGovernanceRetryDeadlineBucket, RoomTerminalGovernanceRetryFailure,
    RoomTerminalGovernanceRetryFailureStage, RoomTerminalGovernanceRetryLane,
    RoomTerminalGovernanceRetryRuntime, RoomTerminalGovernanceRetryRuntimeConfig,
    RoomTerminalGovernanceRetryRuntimeError, RoomTerminalGovernanceRetryRuntimeReport,
    RoomTerminalGovernanceRetryRuntimeSnapshot, RoomTerminalGovernanceRetryTrigger,
};
#[cfg(feature = "internal-test-hooks")]
#[doc(hidden)]
pub use rooms::RoomAvatarImportTestGate;
pub use rooms::{
    AttachmentFinalizeOwner, AttachmentImportOwner, AttachmentMessageAuthoringError,
    AttachmentMessageAuthoringFailure, AttachmentMessageAuthoringOutcome,
    AttachmentMessageRecovery, AttachmentMessageWrite, AuthoredRoomMemberProfileCard,
    IncomingRoomInviteAction, IncomingRoomInviteQueryCursor, IncomingRoomInviteQueryPage,
    IncomingRoomInviteQueryRecord, MAX_ROOM_HISTORY_PAGE_MESSAGES,
    MAX_ROOM_INVITE_QUERY_PAGE_RECORDS, MAX_ROOM_LIST_PAGE_RECORDS, MAX_ROOM_MEMBER_PAGE_RECORDS,
    MAX_ROOM_MESSAGE_SEARCH_PAGE_RECORDS, OutgoingRoomInviteAction, OutgoingRoomInvitePlan,
    OutgoingRoomInvitePlanPage, OutgoingRoomInvitePlanStatus, OutgoingRoomInviteQueryCursor,
    OutgoingRoomInviteQueryPage, OutgoingRoomInviteQueryRecord, OutgoingRoomInviteTargetPlanPage,
    OutgoingRoomJoinGrantPlan, OutgoingRoomJoinGrantPlanStatus,
    OutgoingRoomJoinGrantTargetPlanPage, PreparedAttachmentMessage, PreparedRoomAvatarUpdate,
    RoomActivationRecoveryError, RoomApprovalJoinDecisionError, RoomApprovalJoinDecisionOutcome,
    RoomApprovalJoinDecisionWrite, RoomApprovalJoinDenialOutcome, RoomApprovalJoinDenialWrite,
    RoomApprovalJoinLinkAuthoringError, RoomApprovalJoinLinkRevokeOutcome,
    RoomApprovalJoinLinkWriteOutcome, RoomApprovalJoinRequestAction, RoomApprovalJoinRequestError,
    RoomApprovalJoinRequestQueryCursor, RoomApprovalJoinRequestQueryPage,
    RoomApprovalJoinRequestQueryRecord, RoomAttachmentCreate, RoomAttachmentGrantError,
    RoomAttachmentGrantOutcome, RoomAttachmentGrantTarget, RoomAvatarAuthoringFailure,
    RoomAvatarFinalizeOwner, RoomAvatarImportOwner, RoomAvatarRecovery, RoomAvatarStage,
    RoomBanRecord, RoomCapability, RoomCategoryAction, RoomCategoryCreate, RoomCategorySummary,
    RoomCategoryUpdate, RoomCategoryWrite, RoomCategoryWriteOutcome, RoomChannelAction,
    RoomChannelAuthoringError, RoomChannelCategoryAssignment, RoomChannelCreate,
    RoomChannelCreateWithActiveSegmentError, RoomChannelCreateWithActiveSegmentOutcome,
    RoomChannelHistory, RoomChannelSummary, RoomChannelTopicChange, RoomChannelUnread,
    RoomChannelUpdate, RoomChannelWrite, RoomChannelWriteOutcome, RoomControlDeliveryState,
    RoomCreate, RoomCreateOutcome, RoomCreateWrite, RoomCreationError, RoomDeliveryError,
    RoomDeliveryRetryReport, RoomDeliveryUseCases, RoomDetail, RoomDetailCategory,
    RoomDetailChannel, RoomDisplayNameUpdate, RoomGovernanceAuthoringError, RoomGovernanceChange,
    RoomGovernanceUpdate, RoomGovernanceWrite, RoomGovernanceWriteOutcome, RoomHistoryCursor,
    RoomInviteAuthorityState, RoomInvitePlanningError, RoomJoinAcceptanceDeliveryState,
    RoomJoinAcceptanceError, RoomJoinAcceptanceOutcome, RoomJoinAcceptanceWrite,
    RoomJoinApprovalError, RoomJoinApprovalOutcome, RoomJoinApprovalWrite,
    RoomJoinGrantPlanningError, RoomJoinRequestAction, RoomJoinRequestQueryCursor,
    RoomJoinRequestQueryPage, RoomJoinRequestQueryRecord, RoomJoinRequestQueryState,
    RoomLifecycleQueryError, RoomList, RoomListCursor, RoomListEntry, RoomListPage, RoomLocalRole,
    RoomMemberAction, RoomMemberCursor, RoomMemberPage, RoomMemberProfile, RoomMemberProfileError,
    RoomMemberRecord, RoomMemberRole, RoomMembershipState, RoomMessageActionOutcome,
    RoomMessageActionRequest, RoomMessageActionUpdate, RoomMessageActionWrite,
    RoomMessageAllowedAction, RoomMessageAuthoringError, RoomMessageCreate, RoomMessageQueryRecord,
    RoomMessageSearchCursor, RoomMessageSearchError, RoomMessageSearchPage, RoomMessageWrite,
    RoomMessageWriteOutcome, RoomMetadataAuthoringError, RoomMetadataAvatarUpdate,
    RoomMetadataNameUpdate, RoomMetadataUpdate, RoomMetadataWrite, RoomMetadataWriteOutcome,
    RoomQueryError, RoomReadMarkOutcome, RoomReadStateError, RoomRetentionOutcome,
    RoomRetentionWrite, RoomRetryPolicy, RoomSegmentOpenOutcome, RoomSegmentOpenWrite,
    RoomSegmentRotateOutcome, RoomSegmentRotateWrite, RoomSummary, RoomUnreadReason,
    RoomUnreadState, RoomUnreadSummary, RoomUseCases, RoomWriteOperation, RoomWriteOperationWait,
    StagedAttachmentMessage, StagedRoomAvatarUpdate,
};
pub use route_publication_runtime::{
    MAX_ROUTE_PUBLICATION_ATTEMPTS, MAX_ROUTE_PUBLICATION_CONCURRENCY,
    MAX_ROUTE_PUBLICATION_CONCURRENCY_PER_ACCOUNT, MAX_ROUTE_PUBLICATION_CONCURRENCY_PER_ROOM,
    MAX_ROUTE_PUBLICATION_TARGETS_PER_SWEEP, ROUTE_PUBLICATION_DEBOUNCE,
    ROUTE_PUBLICATION_INTERVAL, ROUTE_PUBLICATION_REFRESH_HORIZON_MS,
    ROUTE_PUBLICATION_SHUTDOWN_DEADLINE, RoutePublicationReport, RoutePublicationRuntimeConfig,
    RoutePublicationRuntimeError, RoutePublicationSnapshot, RoutePublicationTrigger,
};
pub use scoped_attachment_fetch::{
    ScopedAttachmentFetchError, ScopedAttachmentFetchOutcome, ScopedAttachmentTransferError,
    ScopedSpaceAvatarFetchError, ScopedSpaceAvatarFetchOutcome,
};
pub use scoped_invite_link::{SCOPED_INVITE_LINK_PREFIX, ScopedInviteLink, ScopedInviteLinkError};
pub use scoped_join_link::{SCOPED_JOIN_LINK_PREFIX, ScopedJoinLink, ScopedJoinLinkError};
pub use scoped_room::{
    EstablishedScopedSession, MAX_SCOPED_CHANNEL_UNREAD_COUNT, MAX_SCOPED_MESSAGE_PAGE_MESSAGES,
    MAX_SCOPED_MESSAGE_SEARCH_PAGE_RESULTS, SCOPED_ATTACHMENT_MAX_FILE_BYTES,
    SCOPED_JOIN_FRAME_READ_TIMEOUT, SCOPED_JOIN_FRAME_WRITE_TIMEOUT,
    SCOPED_SESSION_AUTHORITY_PAGE_TIMEOUT, SCOPED_SESSION_HANDSHAKE_READ_TIMEOUT,
    SCOPED_SESSION_HANDSHAKE_WRITE_TIMEOUT, SCOPED_SYNC_ANTI_ENTROPY_INTERVAL,
    SCOPED_SYNC_BUSY_RETRY_AFTER_MS, SCOPED_SYNC_MAX_UNKNOWN_REFERENCE_ROUNDS,
    ScopedAttachmentExportOutcome, ScopedAttachmentPermitGrant, ScopedAttachmentPermitRequestError,
    ScopedAttachmentState, ScopedCategorySummary, ScopedChannelNeighbors, ScopedChannelSummary,
    ScopedEndpointHint, ScopedEndpointHintError, ScopedImportRejection, ScopedImportReport,
    ScopedInviteRedemptionError, ScopedInviteTicket, ScopedJoinError, ScopedJoinLinkCreateError,
    ScopedJoinLinkRedemption, ScopedJoinLinkRedemptionError, ScopedJoinRequestError,
    ScopedJoinRequestRecorded, ScopedJoinRequestSummary, ScopedMessageAttachmentReference,
    ScopedMessageContent, ScopedMessageCursor, ScopedMessagePage, ScopedMessagePageRequest,
    ScopedMessageSearchCursor, ScopedMessageSearchError, ScopedMessageSearchPage,
    ScopedMessageSent, ScopedMessageView, ScopedOutgoingAttachment, ScopedProjectionError,
    ScopedReadMarkerError, ScopedRoleSummary, ScopedRoomError, ScopedRoomUseCases,
    ScopedSessionError, ScopedSessionVisibility, ScopedSpaceAvatarImage, ScopedSpaceAvatarSummary,
    ScopedSpaceBan, ScopedSpaceCreated, ScopedSpaceMember, ScopedSpaceModeration,
    ScopedSpaceSummary, ScopedStagedAttachments, ScopedSyncError, ScopedSyncHandle,
    establish_and_join_scoped_session, scoped_session_accept, scoped_session_initiate,
    spawn_scoped_sync,
};
pub use search::{AuthoredProfileCard, KnownProfile, ProfileSearchError, ProfileSearchUseCases};
pub use space_attachment_fetch::{
    SpaceAttachmentFetchError, SpaceAttachmentFetchOutcome, fetch_space_attachment_ciphertext,
};
#[cfg(test)]
pub(crate) use space_attachment_open::open_space_attachment;
pub use space_attachment_open::{
    AuthorizedSpaceAttachmentOpen, SpaceAttachmentOpenError, SpaceAttachmentOpenOutcome,
    authorize_space_attachment_open, export_authorized_space_attachment,
};
#[cfg(feature = "internal-test-hooks")]
#[doc(hidden)]
pub use space_attachment_open::{
    SpaceAttachmentExportTestGate, export_authorized_space_attachment_with_test_gates,
};
pub use space_attachment_reconcile::{
    SpaceAttachmentReconciliationError, SpaceAttachmentReconciliationReport,
    reconcile_space_attachment_storage,
};
pub use space_attachment_state::{
    SpaceAttachmentProviderClaimView, SpaceAttachmentStateError, SpaceAttachmentStateProjection,
    SpaceAttachmentStatus, space_attachment_state,
};
pub use state_invalidation::{
    BoundedInvalidationScopes, MAX_STATE_INVALIDATION_SCOPES, StateInvalidation,
    StateInvalidationPublishError, StateInvalidationScope,
};
pub use stream_control_authoring::{StreamControlAuthoring, StreamControlAuthoringError};
pub use stream_progress::{
    STREAM_PROGRESS_MAX_INTERVAL_MS, STREAM_PROGRESS_MIN_BYTES, StreamProgressError,
    StreamProgressPolicy,
};
pub use stream_runtime::{
    HubStreamAuthority, HubStreamHandshakeAttempt, PreparedStreamSession, StreamControlEvent,
    StreamControlLifecycle, StreamControlLifecycleError, StreamResumeAdmissionAttempt,
    StreamResumeAdmissionError, StreamResumeControlError, StreamResumeCoordinator,
    StreamResumeOffsetError, StreamResumeOffsetProvider, StreamRuntimeError,
    StreamSessionInitiatorAuthService, StreamSessionResponderAuthService,
    prepare_stream_session_resume, prepare_stream_session_start,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackendStatus {
    pub durable_storage: bool,
    pub network_transport: bool,
    pub ui_bridge: bool,
}

#[must_use]
pub const fn backend_status() -> BackendStatus {
    BackendStatus {
        durable_storage: true,
        network_transport: false,
        ui_bridge: false,
    }
}

pub const BASELINE_PHASE: u8 = 0;

pub(crate) fn canonical_governance_set_matches(
    expected: &[hub_core::governance::RootGovernanceEnvelope],
    actual: &[hub_core::governance::RootGovernanceEnvelope],
) -> bool {
    if expected.len() != actual.len() {
        return false;
    }
    let mut expected_by_id = BTreeMap::new();
    for envelope in expected {
        if expected_by_id
            .insert(envelope.unsigned.governance_op_id, envelope)
            .is_some()
        {
            return false;
        }
    }
    let mut actual_by_id = BTreeMap::new();
    for envelope in actual {
        if actual_by_id
            .insert(envelope.unsigned.governance_op_id, envelope)
            .is_some()
        {
            return false;
        }
    }
    expected_by_id == actual_by_id
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BaselineStatus {
    pub baseline_phase: u8,
    pub planned_mvp_alpns: usize,
    pub backend_implemented: bool,
}

#[must_use]
pub fn baseline_status() -> BaselineStatus {
    BaselineStatus {
        baseline_phase: BASELINE_PHASE,
        planned_mvp_alpns: hub_net::hub_alpns().len(),
        backend_implemented: false,
    }
}

pub struct HubApp {
    store: Arc<Store>,
    account_authority: Mutex<BTreeMap<hub_core::ids::AccountId, AccountAuthorityState>>,
    document_recovery_validations: Mutex<BTreeMap<hub_store::DocumentRecoveryCursor, u64>>,
    local_device_route_operations: Mutex<()>,
    document_owners: sync::DocumentOwners,
    room_owners: sync::RoomOwners,
    room_authority: sync::RoomAuthorityRegistry,
    room_runtime: room_runtime::RoomRuntimeRegistry,
    room_lifecycle_health: room_lifecycle_health_runtime::RoomLifecycleHealthRuntime,
    delivery_locks: Mutex<BTreeMap<hub_core::ids::DeliveryId, Weak<tokio::sync::Mutex<()>>>>,
    relationship_delivery: RelationshipDeliveryCoordinator,
    relationship_publication_owners:
        relationship_publication_runtime::RelationshipPublicationOwnerRegistry,
    relationship_publication_wakes:
        Arc<relationship_publication_runtime::RelationshipPublicationWakeRegistry>,
    room_join_bootstrap_owners: room_join_bootstrap_runtime::RoomJoinBootstrapOwnerRegistry,
    room_join_bootstrap_wakes: room_join_bootstrap_runtime::RoomJoinBootstrapWakeRegistry,
    delivery_retry_wakes: delivery_retry_runtime::DeliveryRetryWakeRegistry,
    room_terminal_governance_retry_wakes:
        room_terminal_governance_retry_runtime::RoomTerminalGovernanceRetryWakeRegistry,
    content_transfer_coordination:
        Mutex<BTreeMap<hub_core::ids::ContentId, Weak<ContentTransferCoordination>>>,
    content_lifecycle: Arc<content_lifecycle::ContentLifecycle>,
    account_backup_operations: Mutex<()>,
    physical_blob_operations: Arc<PhysicalBlobOperationCoordinator>,
    physical_gc_recovery_cursor: Mutex<Option<hub_store::PhysicalBlobKey>>,
    content_provider_health: Mutex<hub_net::ProviderHealth>,
    state_invalidations: state_invalidation::StateInvalidationPublisher,
    account_changes: tokio::sync::broadcast::Sender<AccountStateChange>,
    room_avatar_assets: room_avatar_asset::RoomAvatarAssetRegistry,
    metadata_session_correlation: metadata_session_correlation::MetadataSessionCorrelationTrace,
    #[cfg(debug_assertions)]
    first_message_correlation: first_message_correlation::FirstMessageCorrelationTrace,
    scoped_room_runtime: scoped_room::registry::ScopedRoomRuntime,
}

pub(crate) struct PhysicalBlobOperationPermit<'a> {
    coordinator: Arc<PhysicalBlobOperationCoordinator>,
    guard: Option<tokio::sync::OwnedMutexGuard<()>>,
    _lifetime: std::marker::PhantomData<&'a ()>,
}

struct PhysicalBlobOperationCoordinator {
    operation: Arc<tokio::sync::Mutex<()>>,
    release_epoch: AtomicU64,
    releases: tokio::sync::watch::Sender<u64>,
}

pub(crate) struct PhysicalBlobOperationReleaseWait {
    observed_epoch: u64,
    releases: tokio::sync::watch::Receiver<u64>,
}

impl PhysicalBlobOperationCoordinator {
    fn new() -> Self {
        let (releases, _) = tokio::sync::watch::channel(0);
        Self {
            operation: Arc::new(tokio::sync::Mutex::new(())),
            release_epoch: AtomicU64::new(0),
            releases,
        }
    }

    #[cfg(test)]
    fn from_operation(operation: Arc<tokio::sync::Mutex<()>>) -> Self {
        let (releases, _) = tokio::sync::watch::channel(0);
        Self {
            operation,
            release_epoch: AtomicU64::new(0),
            releases,
        }
    }

    fn operation(&self) -> Arc<tokio::sync::Mutex<()>> {
        Arc::clone(&self.operation)
    }

    fn publish_release(&self) {
        let epoch = self
            .release_epoch
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1);
        self.releases.send_replace(epoch);
    }
}

impl PhysicalBlobOperationReleaseWait {
    pub(crate) async fn released(mut self) {
        if *self.releases.borrow_and_update() != self.observed_epoch {
            return;
        }
        while self.releases.changed().await.is_ok() {
            if *self.releases.borrow_and_update() != self.observed_epoch {
                return;
            }
        }
    }
}

#[cfg(test)]
impl PhysicalBlobOperationPermit<'static> {
    fn unguarded_for_registry_test(operation: Arc<tokio::sync::Mutex<()>>) -> Self {
        Self {
            coordinator: Arc::new(PhysicalBlobOperationCoordinator::from_operation(operation)),
            guard: None,
            _lifetime: std::marker::PhantomData,
        }
    }
}

impl PhysicalBlobOperationPermit<'_> {
    fn belongs_to(&self, operation: &Arc<tokio::sync::Mutex<()>>) -> bool {
        Arc::ptr_eq(&self.coordinator.operation, operation)
    }
}

impl Drop for PhysicalBlobOperationPermit<'_> {
    fn drop(&mut self) {
        let guard = self.guard.take();
        let released = guard.is_some();
        drop(guard);
        if released {
            self.coordinator.publish_release();
        }
    }
}

const ACCOUNT_STATE_CHANGE_CAPACITY: usize = 64;

struct ContentTransferCoordination {
    operation: Arc<tokio::sync::Mutex<()>>,
    cancel_generation: AtomicU64,
    cancel_waiters: AtomicUsize,
    cancel_notify: tokio::sync::Notify,
}

impl ContentTransferCoordination {
    fn new() -> Self {
        Self {
            operation: Arc::new(tokio::sync::Mutex::new(())),
            cancel_generation: AtomicU64::new(0),
            cancel_waiters: AtomicUsize::new(0),
            cancel_notify: tokio::sync::Notify::new(),
        }
    }

    fn operation_token(self: &Arc<Self>) -> ContentOperationToken {
        ContentOperationToken {
            coordination: Arc::clone(self),
            generation: self.cancel_generation.load(Ordering::Acquire),
        }
    }

    fn begin_cancel(self: &Arc<Self>) -> ContentCancelIntent {
        self.cancel_waiters.fetch_add(1, Ordering::AcqRel);
        self.cancel_generation.fetch_add(1, Ordering::AcqRel);
        self.cancel_notify.notify_waiters();
        ContentCancelIntent {
            coordination: Arc::clone(self),
        }
    }
}

pub(crate) struct ContentOperationToken {
    coordination: Arc<ContentTransferCoordination>,
    generation: u64,
}

impl ContentOperationToken {
    pub(crate) fn is_cancelled(&self) -> bool {
        self.coordination.cancel_waiters.load(Ordering::Acquire) != 0
            || self.coordination.cancel_generation.load(Ordering::Acquire) != self.generation
    }

    pub(crate) async fn cancelled(&self) {
        loop {
            let notified = self.coordination.cancel_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.is_cancelled() {
                return;
            }
            notified.await;
        }
    }
}

struct ContentCancelIntent {
    coordination: Arc<ContentTransferCoordination>,
}

impl Drop for ContentCancelIntent {
    fn drop(&mut self) {
        self.coordination
            .cancel_waiters
            .fetch_sub(1, Ordering::AcqRel);
        self.coordination.cancel_notify.notify_waiters();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccountStateChange {
    account_id: hub_core::ids::AccountId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RoomInvalidation {
    Room {
        room_id: hub_core::ids::RoomId,
    },
    AntiEntropy {
        room_id: hub_core::ids::RoomId,
    },
    Core {
        room_id: hub_core::ids::RoomId,
        lifecycle: bool,
    },
    Authority {
        room_id: hub_core::ids::RoomId,
    },
    JoinRequests {
        room_id: hub_core::ids::RoomId,
    },
    Channel {
        room_id: hub_core::ids::RoomId,
        channel_id: hub_core::ids::RoomChannelId,
    },
    ContentDocument {
        room_id: hub_core::ids::RoomId,
        channel_id: hub_core::ids::RoomChannelId,
        document_id: hub_core::ids::RoomDocumentId,
    },
    AuthorityChannel {
        room_id: hub_core::ids::RoomId,
        channel_id: hub_core::ids::RoomChannelId,
    },
    LiveOutbox {
        room_id: hub_core::ids::RoomId,
        channel_id: hub_core::ids::RoomChannelId,
    },
    LiveChannel {
        room_id: hub_core::ids::RoomId,
        channel_id: hub_core::ids::RoomChannelId,
    },
    Lifecycle {
        room_id: hub_core::ids::RoomId,
    },
    LifecycleDelivery {
        room_id: hub_core::ids::RoomId,
    },
}

impl AccountStateChange {
    #[must_use]
    pub const fn account_id(self) -> hub_core::ids::AccountId {
        self.account_id
    }
}

struct AccountAuthorityState {
    owner: sync::AccountAuthorityOwner,
    authority: Arc<CurrentManifestAuthority>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ReceiptApplySideEffectPlan {
    lifecycle_delivery: Option<(hub_core::ids::RoomId, hub_core::ids::RoomOperationId)>,
}

fn receipt_apply_side_effect_plan(
    owner: hub_store::AppliedOutboxDeliveryOwner,
) -> ReceiptApplySideEffectPlan {
    let lifecycle_delivery = match owner {
        hub_store::AppliedOutboxDeliveryOwner::RoomInvite {
            room_id,
            operation_id,
        }
        | hub_store::AppliedOutboxDeliveryOwner::RoomJoinRequest {
            room_id,
            operation_id,
        }
        | hub_store::AppliedOutboxDeliveryOwner::RoomJoinGrant {
            room_id,
            operation_id,
        } => Some((room_id, operation_id)),
        hub_store::AppliedOutboxDeliveryOwner::Generic => None,
    };
    ReceiptApplySideEffectPlan { lifecycle_delivery }
}

#[cfg(test)]
mod receipt_apply_side_effect_plan_tests {
    use super::receipt_apply_side_effect_plan;
    use hub_core::ids::{RoomId, RoomOperationId};
    use hub_store::AppliedOutboxDeliveryOwner;

    #[test]
    fn typed_room_receipt_owners_plan_lifecycle_delivery() {
        let room_id = RoomId::from_bytes([3; 32]);
        let operation_id = RoomOperationId::from_bytes([4; 32]);
        for owner in [
            AppliedOutboxDeliveryOwner::RoomInvite {
                room_id,
                operation_id,
            },
            AppliedOutboxDeliveryOwner::RoomJoinRequest {
                room_id,
                operation_id,
            },
            AppliedOutboxDeliveryOwner::RoomJoinGrant {
                room_id,
                operation_id,
            },
        ] {
            assert_eq!(
                receipt_apply_side_effect_plan(owner).lifecycle_delivery,
                Some((room_id, operation_id))
            );
        }
        assert_eq!(
            receipt_apply_side_effect_plan(AppliedOutboxDeliveryOwner::Generic).lifecycle_delivery,
            None
        );
    }
}

impl HubApp {
    pub fn open(data_dir: Option<&Path>) -> StoreResult<Self> {
        Store::open(data_dir).map(|store| Self::from_shared_store(Arc::new(store)))
    }

    fn from_shared_store(store: Arc<Store>) -> Self {
        let (account_changes, _) = tokio::sync::broadcast::channel(ACCOUNT_STATE_CHANGE_CAPACITY);
        let physical_blob_operations = Arc::new(PhysicalBlobOperationCoordinator::new());
        Self {
            store,
            account_authority: Mutex::new(BTreeMap::new()),
            document_recovery_validations: Mutex::new(BTreeMap::new()),
            local_device_route_operations: Mutex::new(()),
            document_owners: sync::DocumentOwners::default(),
            room_owners: sync::RoomOwners::default(),
            room_authority: sync::RoomAuthorityRegistry::new(physical_blob_operations.operation()),
            room_runtime: room_runtime::RoomRuntimeRegistry::default(),
            room_lifecycle_health: room_lifecycle_health_runtime::RoomLifecycleHealthRuntime::new(),
            delivery_locks: Mutex::new(BTreeMap::new()),
            relationship_delivery: RelationshipDeliveryCoordinator::default(),
            relationship_publication_owners:
                relationship_publication_runtime::RelationshipPublicationOwnerRegistry::default(),
            relationship_publication_wakes: Arc::new(
                relationship_publication_runtime::RelationshipPublicationWakeRegistry::default(),
            ),
            room_join_bootstrap_owners:
                room_join_bootstrap_runtime::RoomJoinBootstrapOwnerRegistry::default(),
            room_join_bootstrap_wakes:
                room_join_bootstrap_runtime::RoomJoinBootstrapWakeRegistry::new(),
            delivery_retry_wakes: delivery_retry_runtime::DeliveryRetryWakeRegistry::new(),
            room_terminal_governance_retry_wakes:
                room_terminal_governance_retry_runtime::RoomTerminalGovernanceRetryWakeRegistry::new(
                ),
            content_transfer_coordination: Mutex::new(BTreeMap::new()),
            content_lifecycle: content_lifecycle::ContentLifecycle::new(),
            account_backup_operations: Mutex::new(()),
            physical_blob_operations,
            physical_gc_recovery_cursor: Mutex::new(None),
            content_provider_health: Mutex::new(hub_net::ProviderHealth::new()),
            state_invalidations: state_invalidation::StateInvalidationPublisher::new(),
            account_changes,
            room_avatar_assets: room_avatar_asset::RoomAvatarAssetRegistry::default(),
            metadata_session_correlation:
                metadata_session_correlation::MetadataSessionCorrelationTrace::new(),
            #[cfg(debug_assertions)]
            first_message_correlation: first_message_correlation::FirstMessageCorrelationTrace::new(
            ),
            scoped_room_runtime: scoped_room::registry::ScopedRoomRuntime::default(),
        }
    }

    pub(crate) fn metadata_session_correlation(
        &self,
    ) -> &metadata_session_correlation::MetadataSessionCorrelationTrace {
        &self.metadata_session_correlation
    }

    #[must_use]
    pub fn metadata_session_correlation_snapshot(&self) -> MetadataSessionCorrelationSnapshot {
        self.metadata_session_correlation.snapshot()
    }

    #[cfg(debug_assertions)]
    pub(crate) fn first_message_correlation(
        &self,
    ) -> &first_message_correlation::FirstMessageCorrelationTrace {
        &self.first_message_correlation
    }

    #[cfg(debug_assertions)]
    pub fn begin_first_message_correlation(
        &self,
        room_id: hub_core::ids::RoomId,
        participant: FirstMessageParticipant,
    ) -> Result<u64, FirstMessageCorrelationTerminal> {
        self.first_message_correlation.begin(room_id, participant)
    }

    #[cfg(debug_assertions)]
    pub fn bind_first_message_operations(
        &self,
        room_id: hub_core::ids::RoomId,
        operation_ids: &[hub_core::ids::RoomOperationId],
    ) -> Result<(), FirstMessageCorrelationTerminal> {
        self.first_message_correlation
            .bind_expected_operations(room_id, operation_ids)
    }

    #[cfg(debug_assertions)]
    #[must_use]
    pub fn first_message_correlation_snapshot(&self) -> FirstMessageCorrelationSnapshot {
        self.first_message_correlation.snapshot()
    }

    #[cfg(debug_assertions)]
    #[must_use]
    pub fn seal_first_message_correlation(&self) -> FirstMessageCorrelationSnapshot {
        self.first_message_correlation.seal()
    }

    #[cfg(debug_assertions)]
    pub fn capture_first_message_durable(
        &self,
        room_id: hub_core::ids::RoomId,
        channel_id: hub_core::ids::RoomChannelId,
        operation_ids: &[hub_core::ids::RoomOperationId],
    ) -> Result<FirstMessageDurableSnapshot, FirstMessageDurableCaptureError> {
        self.first_message_correlation.capture_durable(
            self.store(),
            room_id,
            channel_id,
            operation_ids,
        )
    }

    pub(crate) async fn acquire_physical_blob_operation(&self) -> PhysicalBlobOperationPermit<'_> {
        let coordinator = Arc::clone(&self.physical_blob_operations);
        PhysicalBlobOperationPermit {
            guard: Some(coordinator.operation().lock_owned().await),
            coordinator,
            _lifetime: std::marker::PhantomData,
        }
    }

    /// Admits one operation that may retain content storage or plaintext staging ownership.
    pub fn begin_content_operation(&self) -> Result<ContentOperationLease, ContentAdmissionError> {
        self.content_lifecycle.begin()
    }

    pub(crate) fn owns_content_operation(&self, lease: &ContentOperationLease) -> bool {
        lease.belongs_to(&self.content_lifecycle)
    }

    /// Permanently closes managed content admission for this application instance.
    pub fn close_content_operations(&self) {
        self.content_lifecycle.close();
    }

    /// Waits until every pre-close content lease, including worker-owned clones, is released.
    pub async fn wait_for_content_operations(&self, deadline: tokio::time::Instant) -> bool {
        self.content_lifecycle.wait_for_drain(deadline).await
    }

    pub(crate) fn reserve_content_cleanup(
        &self,
    ) -> Result<content_lifecycle::ContentCleanupReservation, ContentCleanupCapacityError> {
        self.content_lifecycle.reserve_cleanup()
    }

    /// Retries a bounded batch of due hidden-stage cleanup owners.
    pub async fn retry_pending_content_cleanups(&self) {
        self.content_lifecycle
            .retry_cleanup_batch(MAX_PENDING_CONTENT_CLEANUPS, false)
            .await;
    }

    /// Forces final cleanup attempts until no owner remains or the deadline expires.
    pub async fn drain_pending_content_cleanups(&self, deadline: tokio::time::Instant) -> bool {
        self.content_lifecycle.drain_cleanup(deadline).await
    }

    #[must_use]
    pub fn pending_content_cleanup_count(&self) -> usize {
        self.content_lifecycle.pending_cleanup_count()
    }

    pub fn subscribe_content_cleanup_wakes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.content_lifecycle.subscribe_cleanup()
    }

    pub(crate) fn acquire_owned_physical_blob_operation_blocking(
        self: &Arc<Self>,
    ) -> PhysicalBlobOperationPermit<'static> {
        let coordinator = Arc::clone(&self.physical_blob_operations);
        PhysicalBlobOperationPermit {
            guard: Some(coordinator.operation().blocking_lock_owned()),
            coordinator,
            _lifetime: std::marker::PhantomData,
        }
    }

    pub(crate) fn try_acquire_physical_blob_operation_or_wait(
        &self,
    ) -> Result<PhysicalBlobOperationPermit<'_>, PhysicalBlobOperationReleaseWait> {
        let coordinator = Arc::clone(&self.physical_blob_operations);
        let mut releases = coordinator.releases.subscribe();
        let observed_epoch = *releases.borrow_and_update();
        match coordinator.operation().try_lock_owned() {
            Ok(guard) => Ok(PhysicalBlobOperationPermit {
                coordinator,
                guard: Some(guard),
                _lifetime: std::marker::PhantomData,
            }),
            Err(_) => Err(PhysicalBlobOperationReleaseWait {
                observed_epoch,
                releases,
            }),
        }
    }

    #[cfg(test)]
    fn try_acquire_physical_blob_operation(&self) -> PhysicalBlobOperationPermit<'_> {
        let coordinator = Arc::clone(&self.physical_blob_operations);
        PhysicalBlobOperationPermit {
            guard: Some(
                coordinator
                    .operation()
                    .try_lock_owned()
                    .expect("test physical blob operation must be uncontended"),
            ),
            coordinator,
            _lifetime: std::marker::PhantomData,
        }
    }

    #[must_use]
    pub fn subscribe_state_invalidations(
        &self,
    ) -> tokio::sync::broadcast::Receiver<StateInvalidation> {
        self.state_invalidations.subscribe()
    }

    pub(crate) fn publish_state_invalidation(
        &self,
        account_id: hub_core::ids::AccountId,
        scopes: impl IntoIterator<Item = StateInvalidationScope>,
    ) -> Result<StateInvalidation, StateInvalidationPublishError> {
        self.state_invalidations.publish(account_id, scopes)
    }

    pub(crate) fn consume_outbox_receipt_apply_outcome(
        &self,
        outcome: &hub_store::OutboxReceiptApplyOutcome,
    ) {
        let hub_store::OutboxReceiptApplyOutcome::Applied { delivery, .. } = outcome else {
            return;
        };
        let plan = receipt_apply_side_effect_plan(delivery.owner);
        let _ = self.publish_state_invalidation(
            delivery.local_account_id,
            [StateInvalidationScope::Delivery {
                peer_account_id: delivery.peer_account_id,
                delivery_id: delivery.delivery_id,
            }],
        );
        if let Some((room_id, operation_id)) = plan.lifecycle_delivery {
            self.publish_room_invalidation(
                delivery.local_account_id,
                RoomInvalidation::LifecycleDelivery { room_id },
            );
            let _ =
                self.clear_room_delivery_runtime(delivery.local_account_id, room_id, operation_id);
        }
    }

    pub(crate) fn current_room_authority_generation(
        &self,
        room_id: hub_core::ids::RoomId,
    ) -> Result<u64, StateInvalidationPublishError> {
        self.state_invalidations
            .current_room_authority_generation(room_id)
    }

    #[must_use]
    pub fn subscribe_account_state_changes(
        &self,
    ) -> tokio::sync::broadcast::Receiver<AccountStateChange> {
        self.account_changes.subscribe()
    }

    pub(crate) fn notify_account_state_changed(&self, account_id: hub_core::ids::AccountId) {
        let _ = self.publish_state_invalidation(
            account_id,
            [
                StateInvalidationScope::AccountProjection,
                StateInvalidationScope::NetworkRoutes,
            ],
        );
        self.notify_legacy_account_state_changed(account_id);
    }

    pub(crate) fn notify_account_projection_changed(&self, account_id: hub_core::ids::AccountId) {
        let _ = self
            .publish_state_invalidation(account_id, [StateInvalidationScope::AccountProjection]);
        self.notify_legacy_account_state_changed(account_id);
    }

    pub(crate) fn notify_legacy_account_state_changed(&self, account_id: hub_core::ids::AccountId) {
        self.room_avatar_assets.clear_account(account_id);
        let _ = self.account_changes.send(AccountStateChange { account_id });
    }

    pub(crate) fn publish_room_invalidation(
        &self,
        account_id: hub_core::ids::AccountId,
        effect: RoomInvalidation,
    ) {
        let invalidated_room_id = match effect {
            RoomInvalidation::Room { room_id }
            | RoomInvalidation::AntiEntropy { room_id }
            | RoomInvalidation::Core { room_id, .. }
            | RoomInvalidation::Authority { room_id }
            | RoomInvalidation::JoinRequests { room_id }
            | RoomInvalidation::Channel { room_id, .. }
            | RoomInvalidation::ContentDocument { room_id, .. }
            | RoomInvalidation::AuthorityChannel { room_id, .. }
            | RoomInvalidation::LiveOutbox { room_id, .. }
            | RoomInvalidation::LiveChannel { room_id, .. }
            | RoomInvalidation::Lifecycle { room_id }
            | RoomInvalidation::LifecycleDelivery { room_id } => room_id,
        };
        if !matches!(effect, RoomInvalidation::JoinRequests { .. }) {
            self.room_avatar_assets.clear_room(invalidated_room_id);
        }
        let scopes = match effect {
            RoomInvalidation::Room { room_id } => {
                vec![StateInvalidationScope::Space { room_id }]
            }
            RoomInvalidation::AntiEntropy { room_id } => vec![
                StateInvalidationScope::Space { room_id },
                StateInvalidationScope::SpaceAntiEntropy { room_id },
            ],
            RoomInvalidation::Core { room_id, lifecycle } => {
                let mut scopes = vec![
                    StateInvalidationScope::SpaceList,
                    StateInvalidationScope::Space { room_id },
                    StateInvalidationScope::SpaceAuthority { room_id },
                ];
                if lifecycle {
                    scopes.push(StateInvalidationScope::SpaceLifecycle { room_id });
                }
                scopes
            }
            RoomInvalidation::Authority { room_id } => vec![
                StateInvalidationScope::Space { room_id },
                StateInvalidationScope::SpaceAuthority { room_id },
            ],
            RoomInvalidation::JoinRequests { room_id } => {
                vec![StateInvalidationScope::SpaceJoinRequests { room_id }]
            }
            RoomInvalidation::Channel {
                room_id,
                channel_id,
            } => vec![
                StateInvalidationScope::Space { room_id },
                StateInvalidationScope::SpaceChannel {
                    room_id,
                    channel_id,
                },
            ],
            RoomInvalidation::ContentDocument {
                room_id,
                channel_id,
                document_id,
            } => vec![
                StateInvalidationScope::Space { room_id },
                StateInvalidationScope::SpaceChannel {
                    room_id,
                    channel_id,
                },
                StateInvalidationScope::SpaceDocumentContent {
                    room_id,
                    document_id,
                },
            ],
            RoomInvalidation::AuthorityChannel {
                room_id,
                channel_id,
            } => vec![
                StateInvalidationScope::Space { room_id },
                StateInvalidationScope::SpaceChannel {
                    room_id,
                    channel_id,
                },
                StateInvalidationScope::SpaceAuthority { room_id },
            ],
            RoomInvalidation::LiveOutbox {
                room_id,
                channel_id,
            } => vec![
                StateInvalidationScope::Space { room_id },
                StateInvalidationScope::SpaceChannel {
                    room_id,
                    channel_id,
                },
                StateInvalidationScope::SpaceLiveOutbox { room_id },
            ],
            RoomInvalidation::LiveChannel {
                room_id,
                channel_id,
            } => vec![
                StateInvalidationScope::Space { room_id },
                StateInvalidationScope::SpaceChannel {
                    room_id,
                    channel_id,
                },
                StateInvalidationScope::SpaceAuthority { room_id },
                StateInvalidationScope::SpaceLiveOutbox { room_id },
            ],
            RoomInvalidation::Lifecycle { room_id } => vec![
                StateInvalidationScope::Space { room_id },
                StateInvalidationScope::SpaceLifecycle { room_id },
            ],
            RoomInvalidation::LifecycleDelivery { room_id } => vec![
                StateInvalidationScope::Activity,
                StateInvalidationScope::Space { room_id },
                StateInvalidationScope::SpaceLifecycle { room_id },
            ],
        };
        let _ = self.publish_state_invalidation(account_id, scopes);
    }

    pub(crate) fn publish_room_recovery_invalidations(
        &self,
        account_id: hub_core::ids::AccountId,
        room_id: hub_core::ids::RoomId,
        core_changed: bool,
        lifecycle_changed: bool,
        channel_ids: impl IntoIterator<Item = hub_core::ids::RoomChannelId>,
    ) {
        self.room_avatar_assets.clear_room(room_id);
        let mut channel_ids = channel_ids.into_iter().collect::<Vec<_>>();
        channel_ids.sort_unstable();
        channel_ids.dedup();
        if channel_ids.is_empty() {
            if core_changed {
                self.publish_room_invalidation(
                    account_id,
                    RoomInvalidation::Core {
                        room_id,
                        lifecycle: lifecycle_changed,
                    },
                );
            }
            return;
        }
        for (index, chunk) in channel_ids.chunks(12).enumerate() {
            let mut scopes = vec![
                StateInvalidationScope::Space { room_id },
                StateInvalidationScope::SpaceAuthority { room_id },
            ];
            if core_changed && index == 0 {
                scopes.push(StateInvalidationScope::SpaceList);
            }
            if lifecycle_changed && index == 0 {
                scopes.push(StateInvalidationScope::SpaceLifecycle { room_id });
            }
            scopes.extend(chunk.iter().copied().map(|channel_id| {
                StateInvalidationScope::SpaceChannel {
                    room_id,
                    channel_id,
                }
            }));
            let _ = self.publish_state_invalidation(account_id, scopes);
        }
    }

    pub fn room_runtime_projection(&self) -> Result<RoomRuntimeProjection, RoomRuntimeError> {
        self.room_runtime.snapshot()
    }

    pub fn room_lifecycle_runtime_projection(
        &self,
        local_account_id: hub_core::ids::AccountId,
    ) -> Result<RoomLifecycleRuntimeProjection, RoomRuntimeError> {
        let current = self
            .store()
            .local_identity()
            .map_err(|_| RoomRuntimeError::Unavailable)?
            .ok_or(RoomRuntimeError::AccountScopeMismatch)?;
        if current.account_id() != local_account_id {
            return Err(RoomRuntimeError::AccountScopeMismatch);
        }
        self.room_runtime.lifecycle_snapshot(local_account_id)
    }

    #[cfg(test)]
    pub(crate) fn transition_room_runtime(
        &self,
        account_id: hub_core::ids::AccountId,
        room_id: hub_core::ids::RoomId,
        state: RoomRuntimeState,
    ) -> Result<bool, RoomRuntimeError> {
        self.transition_room_runtime_source(
            account_id,
            room_id,
            room_runtime::RoomRuntimeSource::Sync,
            Some(state),
        )
    }

    pub(crate) fn transition_room_bootstrap_runtime(
        &self,
        account_id: hub_core::ids::AccountId,
        room_id: hub_core::ids::RoomId,
        state: RoomRuntimeState,
    ) -> Result<bool, RoomRuntimeError> {
        self.transition_room_runtime_source(
            account_id,
            room_id,
            room_runtime::RoomRuntimeSource::Bootstrap,
            Some(state),
        )
    }

    pub(crate) fn clear_room_bootstrap_runtime(
        &self,
        account_id: hub_core::ids::AccountId,
        room_id: hub_core::ids::RoomId,
    ) -> Result<bool, RoomRuntimeError> {
        self.transition_room_runtime_source(
            account_id,
            room_id,
            room_runtime::RoomRuntimeSource::Bootstrap,
            None,
        )
    }

    pub(crate) fn transition_joined_space_lifecycle(
        &self,
        account_id: hub_core::ids::AccountId,
        room_id: hub_core::ids::RoomId,
        state: JoinedSpaceLifecycleState,
    ) -> Result<bool, RoomRuntimeError> {
        self.set_joined_space_lifecycle(account_id, room_id, Some(state))
    }

    pub(crate) fn clear_joined_space_lifecycle(
        &self,
        account_id: hub_core::ids::AccountId,
        room_id: hub_core::ids::RoomId,
    ) -> Result<bool, RoomRuntimeError> {
        self.set_joined_space_lifecycle(account_id, room_id, None)
    }

    fn set_joined_space_lifecycle(
        &self,
        account_id: hub_core::ids::AccountId,
        room_id: hub_core::ids::RoomId,
        state: Option<JoinedSpaceLifecycleState>,
    ) -> Result<bool, RoomRuntimeError> {
        let current = self
            .store()
            .local_identity()
            .map_err(|_| RoomRuntimeError::Unavailable)?
            .ok_or(RoomRuntimeError::AccountScopeMismatch)?;
        if current.account_id() != account_id {
            return Err(RoomRuntimeError::AccountScopeMismatch);
        }
        let changed = self.room_runtime.transition_joined_space(room_id, state)?;
        if changed {
            let _ = self.publish_state_invalidation(
                account_id,
                [
                    StateInvalidationScope::SpaceLifecycle { room_id },
                    StateInvalidationScope::SpaceRuntime { room_id },
                ],
            );
        }
        Ok(changed)
    }

    pub(crate) fn transition_room_delivery_runtime(
        &self,
        account_id: hub_core::ids::AccountId,
        room_id: hub_core::ids::RoomId,
        invite_operation_id: hub_core::ids::RoomOperationId,
        state: RoomRuntimeState,
    ) -> Result<bool, RoomRuntimeError> {
        self.transition_room_runtime_source(
            account_id,
            room_id,
            room_runtime::RoomRuntimeSource::Delivery {
                invite_operation_id,
            },
            Some(state),
        )
    }

    pub(crate) fn clear_room_delivery_runtime(
        &self,
        account_id: hub_core::ids::AccountId,
        room_id: hub_core::ids::RoomId,
        invite_operation_id: hub_core::ids::RoomOperationId,
    ) -> Result<bool, RoomRuntimeError> {
        self.transition_room_runtime_source(
            account_id,
            room_id,
            room_runtime::RoomRuntimeSource::Delivery {
                invite_operation_id,
            },
            None,
        )
    }

    pub(crate) fn transition_room_runtime_source(
        &self,
        account_id: hub_core::ids::AccountId,
        room_id: hub_core::ids::RoomId,
        source: room_runtime::RoomRuntimeSource,
        state: Option<RoomRuntimeState>,
    ) -> Result<bool, RoomRuntimeError> {
        let current = self
            .store()
            .local_identity()
            .map_err(|_| RoomRuntimeError::Unavailable)?
            .ok_or(RoomRuntimeError::AccountScopeMismatch)?;
        if current.account_id() != account_id {
            return Err(RoomRuntimeError::AccountScopeMismatch);
        }
        let changed = self.room_runtime.transition(room_id, source, state)?;
        if changed {
            let _ = self.publish_state_invalidation(
                account_id,
                [StateInvalidationScope::SpaceRuntime { room_id }],
            );
        }
        Ok(changed)
    }

    pub(crate) fn signal_relationship_publication_failure(
        &self,
        account_id: hub_core::ids::AccountId,
        error: String,
    ) -> bool {
        self.relationship_publication_wakes
            .signal_failure(account_id, error)
    }

    #[must_use]
    pub fn pending_relationship_publication_error(
        &self,
        account_id: hub_core::ids::AccountId,
    ) -> Option<String> {
        self.relationship_publication_wakes
            .unowned_error(account_id)
    }

    pub fn clear_pending_relationship_publication_error(
        &self,
        account_id: hub_core::ids::AccountId,
    ) -> Result<bool, RelationshipPublicationRuntimeError> {
        self.relationship_publication_wakes
            .clear_unowned_error(account_id)
    }

    pub(crate) fn relationship_delivery(&self) -> &RelationshipDeliveryCoordinator {
        &self.relationship_delivery
    }

    #[must_use]
    pub(crate) fn shared_store(&self) -> Arc<Store> {
        Arc::clone(&self.store)
    }

    #[must_use]
    pub fn pairing_approval(&self) -> PairingApprovalUseCases<'_> {
        PairingApprovalUseCases::new(self)
    }

    #[must_use]
    pub fn pairing_catch_up(&self) -> PairingCatchUpUseCases<'_> {
        PairingCatchUpUseCases::new(self)
    }

    #[must_use]
    pub const fn profile_search(&self) -> ProfileSearchUseCases<'_> {
        ProfileSearchUseCases::new(self)
    }

    #[must_use]
    pub fn account_sync(self: &Arc<Self>) -> AccountSyncUseCases {
        AccountSyncUseCases::new(Arc::clone(self))
    }

    /// Scoped-room authoring and in-process admission use cases (ADR 0055
    /// plan slice S6): create a Space and channel, invite and accept a
    /// target, open a writer lane, send text, and move already-signed
    /// scoped operations between stores without a network session.
    #[must_use]
    pub fn scoped_rooms(self: &Arc<Self>) -> scoped_room::ScopedRoomUseCases {
        scoped_room::ScopedRoomUseCases::new(Arc::clone(self))
    }

    pub fn open_document_sync_session(
        &self,
        context: sync::AuthorizedPeerContext,
        open: &hub_core::device_sync::SyncOpen,
        descriptor: sync::AccountDocumentDescriptor,
        actor: sync::DocumentActor,
        limits: sync::DocumentLimits,
        local_budget: hub_core::device_sync::SyncBudget,
    ) -> Result<sync::DocumentSyncSession<'_>, sync::DocumentSyncSessionError> {
        sync::DocumentSyncSession::open(
            self,
            context,
            open,
            descriptor,
            actor,
            limits,
            local_budget,
        )
    }

    pub(crate) fn open_managed_document_sync_session(
        &self,
        context: sync::AuthorizedPeerContext,
        open: &hub_core::device_sync::SyncOpen,
        descriptor: sync::AccountDocumentDescriptor,
        actor: sync::DocumentActor,
        limits: sync::DocumentLimits,
        local_budget: hub_core::device_sync::SyncBudget,
        activity_admission: Option<hub_store::PreparedActivityRetentionAdmission>,
    ) -> Result<sync::DocumentSyncSession<'_>, sync::DocumentSyncSessionError> {
        sync::DocumentSyncSession::open_with_activity_admission(
            self,
            context,
            open,
            descriptor,
            actor,
            limits,
            local_budget,
            activity_admission,
        )
    }

    pub fn open_relationship_sync_session(
        &self,
        context: sync::AuthorizedPeerContext,
        open: &hub_core::device_sync::SyncOpen,
        descriptor: hub_store::RelationshipDocumentDescriptor,
        local_budget: hub_core::device_sync::SyncBudget,
    ) -> Result<sync::RelationshipSyncSession<'_>, sync::RelationshipSyncSessionError> {
        sync::RelationshipSyncSession::open(self, context, open, descriptor, local_budget)
    }

    pub fn open_room_document_sync_session(
        &self,
        device: std::sync::Arc<hub_crypto::DeviceKeyBundle>,
        peer: &sync::AuthorizedRoomSyncPeer,
        authenticated_endpoint_id: hub_core::ids::IrohEndpointId,
        selector: hub_core::room_document::RoomDocumentIdBody,
        budget: hub_core::device_sync::SyncBudget,
    ) -> Result<sync::RoomDocumentSyncSession<'_>, sync::RoomDocumentSyncSessionError> {
        sync::RoomDocumentSyncSession::open(
            self,
            device,
            peer,
            authenticated_endpoint_id,
            selector,
            budget,
        )
    }

    #[cfg(test)]
    pub(crate) fn commit_room_document_for_test(
        &self,
        local_account_id: hub_core::ids::AccountId,
        room_id: hub_core::ids::RoomId,
        expected_revision: Option<u64>,
        candidate: sync::AcceptedRoomDocument,
    ) -> Result<u64, sync::RoomDocumentAdmissionError> {
        if candidate.selector().room_id != room_id {
            return Err(sync::RoomDocumentAdmissionError::SnapshotScopeMismatch);
        }
        let physical_blob_operation = matches!(&candidate, sync::AcceptedRoomDocument::Core(_))
            .then(|| self.try_acquire_physical_blob_operation());
        let authority_guards = match &candidate {
            sync::AcceptedRoomDocument::Core(candidate) => candidate.authority_bindings(),
            sync::AcceptedRoomDocument::ChannelIndex(candidate) => candidate.authority_bindings(),
            sync::AcceptedRoomDocument::Segment(candidate) => candidate.authority_bindings(),
        }
        .iter()
        .map(|binding| {
            self.load_room_account_governance_guard(local_account_id, room_id, binding.account_id())
                .map(|(_, _, guard)| guard)
        })
        .collect::<Result<Vec<_>, _>>()?;
        let metadata_authority_guard = match &candidate {
            sync::AcceptedRoomDocument::Core(candidate)
                if candidate.metadata_acceptance_receipt().is_some() =>
            {
                Some(
                    self.load_room_account_governance_guard(
                        local_account_id,
                        room_id,
                        local_account_id,
                    )?
                    .2,
                )
            }
            _ => None,
        };
        let owner = self
            .room_owners
            .owner(room_id)
            .map_err(|_| sync::RoomAuthorityRegistryError::Unavailable)?;
        let _guard = owner
            .lock()
            .map_err(|_| sync::RoomAuthorityRegistryError::Unavailable)?;
        self.room_authority
            .commit_local(
                self.store(),
                local_account_id,
                room_id,
                expected_revision,
                candidate,
                physical_blob_operation.as_ref(),
                &authority_guards,
                metadata_authority_guard.as_ref(),
            )
            .map_err(Into::into)
    }

    #[cfg(test)]
    pub(crate) fn install_joined_room(
        &self,
        admitted: sync::AdmittedJoinedRoomClosure,
    ) -> Result<u64, sync::RoomAuthorityRegistryError> {
        let (
            local_account_id,
            closure,
            prepared_authorities,
            authority_guards,
            metadata_authority_guard,
            provider_account_id,
            _provider_governance,
            provider_authority_guard,
            freezes,
            genesis_freezes,
        ) = admitted.into_parts();
        let room_id = closure.recovery().room_core().room_id();
        let owner = self
            .room_owners
            .owner(room_id)
            .map_err(|_| sync::RoomAuthorityRegistryError::Unavailable)?;
        let _guard = owner
            .lock()
            .map_err(|_| sync::RoomAuthorityRegistryError::Unavailable)?;
        let prepared = self.room_authority.prepare_joined_room_install(closure)?;
        let revision = self.room_authority.install_prepared_joined_room(
            self.store(),
            prepared,
            local_account_id,
            &prepared_authorities,
            &authority_guards,
            metadata_authority_guard.as_ref(),
            provider_account_id,
            &provider_authority_guard,
            &freezes,
            &genesis_freezes,
        )?;
        drop(_guard);
        self.publish_room_invalidation(
            local_account_id,
            RoomInvalidation::Core {
                room_id,
                lifecycle: true,
            },
        );
        Ok(revision)
    }

    pub(crate) fn install_joined_room_with_provider_hint(
        &self,
        admitted: sync::AdmittedJoinedRoomClosure,
        provider_hint: hub_core::room_live::SignedRoomProviderHint,
        now_ms: u64,
    ) -> Result<u64, sync::RoomAuthorityRegistryError> {
        let (
            local_account_id,
            closure,
            prepared_authorities,
            authority_guards,
            metadata_authority_guard,
            provider_account_id,
            provider_governance,
            provider_authority_guard,
            freezes,
            genesis_freezes,
        ) = admitted.into_parts();
        let room_id = closure.recovery().room_core().room_id();
        let owner = self
            .room_owners
            .owner(room_id)
            .map_err(|_| sync::RoomAuthorityRegistryError::Unavailable)?;
        let _guard = owner
            .lock()
            .map_err(|_| sync::RoomAuthorityRegistryError::Unavailable)?;
        let prepared = self.room_authority.prepare_joined_room_install(closure)?;
        let revision = self
            .room_authority
            .install_prepared_joined_room_with_provider_hint(
                self.store(),
                prepared,
                local_account_id,
                &prepared_authorities,
                &authority_guards,
                metadata_authority_guard.as_ref(),
                provider_account_id,
                &provider_governance,
                &provider_authority_guard,
                &provider_hint,
                now_ms,
                &freezes,
                &genesis_freezes,
            )?;
        drop(_guard);
        self.publish_room_invalidation(
            local_account_id,
            RoomInvalidation::Core {
                room_id,
                lifecycle: true,
            },
        );
        Ok(revision)
    }

    pub(crate) fn install_sibling_room(
        &self,
        admitted: sync::AdmittedSiblingRoomClosure,
        installed_at_ms: u64,
    ) -> Result<
        hub_core::room_sibling_completion::RoomSiblingBootstrapCompletion,
        sync::RoomAuthorityRegistryError,
    > {
        let (
            local_account_id,
            authority_reference,
            prepared_intent,
            closure,
            prepared_authorities,
            authority_guards,
            metadata_authority_guard,
            session_authority_guard,
            freezes,
            genesis_freezes,
        ) = admitted.into_parts();
        let room_id = closure.closure().recovery().room_core().room_id();
        let owner = self
            .room_owners
            .owner(room_id)
            .map_err(|_| sync::RoomAuthorityRegistryError::Unavailable)?;
        let guard = owner
            .lock()
            .map_err(|_| sync::RoomAuthorityRegistryError::Unavailable)?;
        let completion = self.room_authority.install_sibling_room(
            self.store(),
            closure,
            local_account_id,
            &authority_reference,
            &prepared_intent,
            &session_authority_guard,
            &prepared_authorities,
            &authority_guards,
            metadata_authority_guard.as_ref(),
            &freezes,
            &genesis_freezes,
            installed_at_ms,
        )?;
        drop(guard);
        self.publish_room_invalidation(
            local_account_id,
            RoomInvalidation::Core {
                room_id,
                lifecycle: true,
            },
        );
        Ok(completion)
    }

    pub fn rebind_local_room_authority(
        &self,
        room_id: hub_core::ids::RoomId,
    ) -> Result<u64, sync::RoomDocumentAdmissionError> {
        let identity = self
            .store()
            .local_identity()?
            .ok_or(sync::RoomDocumentAdmissionError::RoomCoreProofUnavailable)?;
        let owner = self
            .room_owners
            .owner(room_id)
            .map_err(|_| sync::RoomAuthorityRegistryError::Unavailable)?;
        let guard = owner
            .lock()
            .map_err(|_| sync::RoomAuthorityRegistryError::Unavailable)?;
        let revision = sync::rebind_local_room_authority(self, identity.account_id(), room_id)?;
        drop(guard);
        self.publish_room_invalidation(
            identity.account_id(),
            RoomInvalidation::Authority { room_id },
        );
        Ok(revision)
    }

    pub fn current_room_authority(
        &self,
        room_id: hub_core::ids::RoomId,
    ) -> Result<sync::CurrentRoomAuthority, sync::RoomAuthorityRegistryError> {
        let local_account_id = self
            .store()
            .local_identity()?
            .ok_or(sync::RoomAuthorityRegistryError::StaleAccountAuthority)?
            .account_id();
        self.room_authority.assert_current_account_authority(
            self.store(),
            local_account_id,
            room_id,
        )?;
        let current = self.room_authority.current(room_id)?;
        self.room_authority.assert_current_account_authority(
            self.store(),
            local_account_id,
            room_id,
        )?;
        let stable = self.room_authority.current(room_id)?;
        if stable.revision() != current.revision() {
            return Err(sync::RoomAuthorityRegistryError::RevisionChanged {
                expected: Some(current.revision()),
                actual: Some(stable.revision()),
            });
        }
        Ok(stable)
    }

    pub fn current_room_document(
        &self,
        selector: hub_core::room_document::RoomDocumentIdBody,
    ) -> Result<sync::CurrentAcceptedRoomDocument, sync::RoomAuthorityRegistryError> {
        let before = self.current_room_authority(selector.room_id)?.revision();
        let document = self.room_authority.current_document(selector)?;
        let after = self.current_room_authority(selector.room_id)?.revision();
        if before != after {
            return Err(sync::RoomAuthorityRegistryError::RevisionChanged {
                expected: Some(before),
                actual: Some(after),
            });
        }
        Ok(document)
    }

    pub(crate) fn current_room_sync_target(
        &self,
        room_id: hub_core::ids::RoomId,
        document_id: hub_core::ids::RoomDocumentId,
        expected_revision: u64,
    ) -> Result<Option<sync::CurrentRoomSyncTarget>, sync::RoomAuthorityRegistryError> {
        self.room_authority
            .current_sync_target(room_id, document_id, expected_revision)
    }

    #[must_use]
    pub const fn rooms(&self) -> RoomUseCases<'_> {
        RoomUseCases::new(self)
    }

    #[must_use]
    pub const fn room_delivery(&self) -> RoomDeliveryUseCases<'_> {
        RoomDeliveryUseCases::new(self)
    }

    #[must_use]
    pub const fn local_documents(&self) -> sync::LocalDocumentUseCases<'_> {
        sync::LocalDocumentUseCases::new(self)
    }

    fn install_rebuilt_account(
        &self,
        rebuilt: &PersistedAccountRebuild,
        durable_frontier: &[hub_core::ids::GovernanceOpId],
    ) -> Result<(), SyncAuthorityStateError> {
        if durable_frontier != rebuilt.durable_governance_frontier {
            return Err(sync::AuthorizedPeerError::DurableGovernanceChanged.into());
        }
        let transport = rebuilt
            .governance
            .authority_snapshot()
            .map_err(|_| sync::AuthorizedPeerError::CurrentViewInvalid)?;
        if transport.manifest().manifest_id
            != rebuilt.account.snapshot().id_body.manifest.manifest_id
        {
            return Err(sync::AuthorizedPeerError::CurrentViewInvalid.into());
        }
        let authority = Arc::new(
            CurrentManifestAuthority::from_validated_shared(
                rebuilt.account.snapshot().id_body.manifest.clone(),
                Arc::clone(&rebuilt.governance_operations),
                Arc::clone(&rebuilt.governance),
            )
            .map_err(|_| sync::AuthorizedPeerError::CurrentViewInvalid)?,
        );
        self.install_cached_authority_snapshot(transport, authority, durable_frontier)
    }

    fn install_authority_snapshot(
        &self,
        transport: hub_viewbase::GovernanceAuthoritySnapshot,
        durable_frontier: &[hub_core::ids::GovernanceOpId],
    ) -> Result<(), SyncAuthorityStateError> {
        let account_id = transport.account_id();
        let loaded = rebuild::load_governance(self.store(), account_id)
            .map_err(|_| sync::AuthorizedPeerError::DurableGovernanceChanged)?;
        if loaded.frontier != durable_frontier {
            return Err(sync::AuthorizedPeerError::DurableGovernanceChanged.into());
        }
        let governance = hub_viewbase::validate_complete_governance(account_id, &loaded.operations)
            .map_err(|_| sync::AuthorizedPeerError::CurrentViewInvalid)?;
        let authority = Arc::new(
            CurrentManifestAuthority::from_validated(
                transport.manifest().clone(),
                loaded.operations,
                governance,
            )
            .map_err(|_| sync::AuthorizedPeerError::CurrentViewInvalid)?,
        );
        self.install_cached_authority_snapshot(transport, authority, durable_frontier)
    }

    fn install_cached_authority_snapshot(
        &self,
        transport: hub_viewbase::GovernanceAuthoritySnapshot,
        authority: Arc<CurrentManifestAuthority>,
        durable_frontier: &[hub_core::ids::GovernanceOpId],
    ) -> Result<(), SyncAuthorityStateError> {
        let account_id = transport.account_id();
        if transport.governance_heads() != durable_frontier
            || self
                .store
                .governance()
                .persisted_frontier_token(account_id)?
                != durable_frontier
        {
            return Err(sync::AuthorizedPeerError::DurableGovernanceChanged.into());
        }
        if authority.manifest() != transport.manifest() {
            return Err(sync::AuthorizedPeerError::CurrentViewInvalid.into());
        }
        self.verify_cached_authority(&authority, durable_frontier)?;
        let owner = sync::AccountAuthorityOwner::from_governance_authority(
            &transport,
            durable_frontier.to_vec(),
        )?;
        {
            let mut owners = self
                .account_authority
                .lock()
                .map_err(|_| SyncAuthorityStateError::Unavailable)?;
            if self
                .store
                .governance()
                .persisted_frontier_token(account_id)?
                != durable_frontier
            {
                return Err(sync::AuthorizedPeerError::DurableGovernanceChanged.into());
            }
            self.verify_cached_authority(&authority, durable_frontier)?;
            owners.insert(account_id, AccountAuthorityState { owner, authority });
        }
        self.ensure_governance_stable(account_id, durable_frontier)
    }

    pub(crate) fn install_current_authority(
        &self,
        authority: &CurrentManifestAuthority,
    ) -> Result<(), SyncAuthorityStateError> {
        let account_id = authority.manifest().id_body.account_id;
        let durable_frontier = self
            .store
            .governance()
            .persisted_frontier_token(account_id)?;
        if durable_frontier != authority.governance().reduction().governance_heads {
            return Err(sync::AuthorizedPeerError::DurableGovernanceChanged.into());
        }
        let transport = authority
            .governance()
            .authority_snapshot()
            .map_err(|_| sync::AuthorizedPeerError::CurrentViewInvalid)?;
        self.install_cached_authority_snapshot(
            transport,
            Arc::new(authority.clone()),
            &durable_frontier,
        )
    }

    fn verify_cached_authority(
        &self,
        authority: &CurrentManifestAuthority,
        durable_frontier: &[hub_core::ids::GovernanceOpId],
    ) -> Result<(), SyncAuthorityStateError> {
        let account_id = authority.manifest().id_body.account_id;
        if authority.governance().reduction().governance_heads != durable_frontier {
            return Err(sync::AuthorizedPeerError::DurableGovernanceChanged.into());
        }
        let loaded = rebuild::load_governance(self.store(), account_id)
            .map_err(|_| sync::AuthorizedPeerError::DurableGovernanceChanged)?;
        if loaded.frontier != durable_frontier
            || !canonical_governance_set_matches(authority.operations(), &loaded.operations)
        {
            return Err(sync::AuthorizedPeerError::DurableGovernanceChanged.into());
        }
        Ok(())
    }

    pub(crate) fn cached_current_authority(
        &self,
        account_id: hub_core::ids::AccountId,
    ) -> Result<Option<Arc<CurrentManifestAuthority>>, SyncAuthorityStateError> {
        let durable_frontier = self
            .store
            .governance()
            .persisted_frontier_token(account_id)?;
        let owners = self
            .account_authority
            .lock()
            .map_err(|_| SyncAuthorityStateError::Unavailable)?;
        Ok(owners.get(&account_id).and_then(|state| {
            (state.authority.governance().reduction().governance_heads == durable_frontier)
                .then(|| Arc::clone(&state.authority))
        }))
    }

    pub fn apply_room_durability_claim(
        &self,
        claim: hub_core::room_durability::SignedRoomDurabilityClaim,
        now_ms: u64,
    ) -> Result<hub_room::RoomDurabilityApply, sync::RoomDurabilityAdmissionError> {
        let room_id = claim.unsigned.room_id;
        let channel_id = claim.unsigned.channel_id;
        let apply = sync::apply_room_durability_claim(self, claim, now_ms)?;
        self.rooms()
            .retry_pending_message_retention(room_id, channel_id)
            .map_err(|_| {
                sync::RoomDurabilityAdmissionError::Authority(
                    sync::RoomAuthorityRegistryError::DurableMismatch,
                )
            })?;
        Ok(apply)
    }

    pub fn author_room_durability_claim(
        &self,
        device: &hub_crypto::DeviceKeyBundle,
        checkpoint: hub_core::room_durability::RoomCheckpointIdBody,
        issued_at_ms: u64,
        retain_until_ms: Option<u64>,
    ) -> Result<
        hub_core::room_durability::SignedRoomDurabilityClaim,
        sync::RoomDurabilityAdmissionError,
    > {
        sync::author_room_durability_claim(self, device, checkpoint, issued_at_ms, retain_until_ms)
    }

    pub fn apply_room_content_provider_claim(
        &self,
        claim: hub_core::content_provider::ContentProviderClaim,
        now_ms: u64,
    ) -> Result<hub_store::ContentProviderApply, sync::RoomContentProviderError> {
        sync::apply_room_content_provider_claim(self, claim, now_ms)
    }

    pub fn apply_room_branding_provider_claim(
        &self,
        claim: hub_core::room_branding_provider::RoomBrandingProviderClaim,
        now_ms: u64,
    ) -> Result<hub_room::RoomBrandingProviderApply, sync::RoomBrandingProviderError> {
        sync::apply_room_branding_provider_claim(self, claim, now_ms)
    }

    pub async fn author_room_branding_provider_claim(
        &self,
        blobs: &hub_net::FilesystemBlobStore,
        device: &hub_crypto::DeviceKeyBundle,
        room_id: hub_core::ids::RoomId,
        available: bool,
        issued_at_ms: u64,
    ) -> Result<
        hub_core::room_branding_provider::RoomBrandingProviderClaim,
        sync::RoomBrandingProviderError,
    > {
        sync::author_room_branding_provider_claim(
            self,
            blobs,
            device,
            room_id,
            available,
            issued_at_ms,
        )
        .await
    }

    pub async fn author_room_content_provider_claim(
        &self,
        blobs: &hub_net::FilesystemBlobStore,
        device: &hub_crypto::DeviceKeyBundle,
        room_id: hub_core::ids::RoomId,
        attachment_id: hub_core::ids::RoomAttachmentId,
        content_id: hub_core::ids::ContentId,
        available: bool,
        resource_signals: ContentResourceSignals,
        issued_at_ms: u64,
    ) -> Result<hub_core::content_provider::ContentProviderClaim, sync::RoomContentProviderError>
    {
        sync::author_room_content_provider_claim(
            self,
            blobs,
            device,
            room_id,
            attachment_id,
            content_id,
            available,
            resource_signals,
            issued_at_ms,
        )
        .await
    }

    pub fn apply_room_provider_hint(
        &self,
        hint: hub_core::room_live::SignedRoomProviderHint,
        now_ms: u64,
    ) -> Result<hub_room::RoomProviderApply, sync::RoomProviderLifecycleError> {
        sync::apply_room_provider_hint(self, hint, now_ms)
    }

    pub fn author_room_provider_hint(
        &self,
        device: &hub_crypto::DeviceKeyBundle,
        room_id: hub_core::ids::RoomId,
        available: bool,
        issued_at_ms: u64,
    ) -> Result<hub_core::room_live::SignedRoomProviderHint, sync::RoomProviderLifecycleError> {
        sync::author_room_provider_hint(self, device, room_id, available, issued_at_ms)
    }

    pub fn room_provider_routes(
        &self,
        room_id: hub_core::ids::RoomId,
        now_ms: u64,
    ) -> Result<Vec<sync::RoomProviderRoute>, sync::RoomProviderLifecycleError> {
        sync::room_provider_routes(self, room_id, now_ms)
    }

    pub fn authorize_sync_peer(
        &self,
        account_id: hub_core::ids::AccountId,
        peer_device_id: hub_core::ids::DeviceId,
        peer_device_generation: u32,
        authenticated_endpoint_id: hub_core::ids::IrohEndpointId,
    ) -> Result<sync::AuthorizedPeerContext, SyncAuthorityStateError> {
        let before = self
            .store
            .governance()
            .persisted_frontier_token(account_id)
            .map_err(SyncAuthorityStateError::from)?;
        let context = {
            let mut owners = self
                .account_authority
                .lock()
                .map_err(|_| SyncAuthorityStateError::Unavailable)?;
            let state = owners
                .get_mut(&account_id)
                .ok_or(SyncAuthorityStateError::AccountNotInstalled)?;
            state.owner.ensure_durable_frontier(&before)?;
            state.owner.authorize_peer(
                peer_device_id,
                peer_device_generation,
                authenticated_endpoint_id,
            )
        }?;
        self.ensure_governance_stable(account_id, &before)?;
        Ok(context)
    }

    pub fn validate_sync_open(
        &self,
        context: &sync::AuthorizedPeerContext,
        open: &hub_core::device_sync::SyncOpen,
        descriptor: &sync::AccountDocumentDescriptor,
        local_budget: hub_core::device_sync::SyncBudget,
    ) -> Result<sync::NegotiatedSyncBudget, SyncAuthorityStateError> {
        self.validate_managed_sync_open(context, open, descriptor, local_budget, None)
    }

    pub(crate) fn validate_managed_sync_open(
        &self,
        context: &sync::AuthorizedPeerContext,
        open: &hub_core::device_sync::SyncOpen,
        descriptor: &sync::AccountDocumentDescriptor,
        local_budget: hub_core::device_sync::SyncBudget,
        admission: Option<&hub_store::PreparedActivityRetentionAdmission>,
    ) -> Result<sync::NegotiatedSyncBudget, SyncAuthorityStateError> {
        self.ensure_managed_activity_document_retained(descriptor, admission)?;
        let account_id = context.account_id();
        let before = self
            .store
            .governance()
            .persisted_frontier_token(account_id)?;
        let budget = {
            let owners = self
                .account_authority
                .lock()
                .map_err(|_| SyncAuthorityStateError::Unavailable)?;
            let state = owners
                .get(&account_id)
                .ok_or(SyncAuthorityStateError::AccountNotInstalled)?;
            state.owner.ensure_durable_frontier(&before)?;
            state
                .owner
                .validate_open(context, open, descriptor, local_budget)
        }?;
        self.ensure_governance_stable(account_id, &before)?;
        Ok(budget)
    }

    pub(crate) fn ensure_activity_document_retained(
        &self,
        descriptor: &sync::AccountDocumentDescriptor,
    ) -> Result<(), SyncAuthorityStateError> {
        self.ensure_managed_activity_document_retained(descriptor, None)
    }

    pub(crate) fn ensure_managed_activity_document_retained(
        &self,
        descriptor: &sync::AccountDocumentDescriptor,
        admission: Option<&hub_store::PreparedActivityRetentionAdmission>,
    ) -> Result<(), SyncAuthorityStateError> {
        if descriptor.body.document_kind != hub_core::wire::DocumentKind::ACTIVITY {
            return Ok(());
        }
        let ready = self
            .store
            .activity_retention()
            .ready(descriptor.account_id)?;
        let floor = match ready.as_ref() {
            Some(ready) => ready.selected.as_ref(),
            None => {
                let admission =
                    admission.ok_or(SyncAuthorityStateError::ActivityRetentionUnavailable)?;
                if admission.account_id() != descriptor.account_id
                    || self
                        .store
                        .account_views()
                        .check_activity_retention_admission(admission)
                        .is_err()
                {
                    return Err(SyncAuthorityStateError::ActivityRetentionUnavailable);
                }
                admission.selected()
            }
        };
        if floor.is_some_and(|floor| {
            (descriptor.body.partition, descriptor.body.generation)
                < (floor.minimum_partition, floor.minimum_generation)
        }) {
            return Err(SyncAuthorityStateError::ActivityDocumentRetired);
        }
        Ok(())
    }

    pub fn revalidate_sync_peer(
        &self,
        context: &sync::AuthorizedPeerContext,
    ) -> Result<(), SyncAuthorityStateError> {
        self.validated_sync_frontier(context).map(drop)
    }

    pub(crate) fn validated_sync_frontier(
        &self,
        context: &sync::AuthorizedPeerContext,
    ) -> Result<hub_store::PeerCommitAuthority, SyncAuthorityStateError> {
        let account_id = context.account_id();
        let before = self
            .store
            .governance()
            .persisted_frontier_token(account_id)?;
        {
            let mut owners = self
                .account_authority
                .lock()
                .map_err(|_| SyncAuthorityStateError::Unavailable)?;
            let state = owners
                .get_mut(&account_id)
                .ok_or(SyncAuthorityStateError::AccountNotInstalled)?;
            state.owner.ensure_durable_frontier(&before)?;
            state.owner.revalidate(context)?;
        }
        self.ensure_governance_stable(account_id, &before)?;
        Ok(hub_store::PeerCommitAuthority::new(before)?)
    }

    #[must_use]
    pub fn data_dir(&self) -> &Path {
        self.store.data_dir()
    }

    #[must_use]
    pub fn deliveries(&self) -> DeliveryUseCases<'_> {
        DeliveryUseCases::new(self)
    }

    #[must_use]
    pub const fn activity(&self) -> NetworkActivityUseCases<'_> {
        NetworkActivityUseCases::new(self)
    }

    #[must_use]
    pub const fn message_history(&self) -> MessageHistoryUseCases<'_> {
        MessageHistoryUseCases::new(self)
    }

    #[must_use]
    pub fn delivery_retry(&self) -> DeliveryRetry<'_> {
        DeliveryRetry::new(self)
    }

    fn delivery_lock(
        &self,
        delivery_id: hub_core::ids::DeliveryId,
    ) -> Option<Arc<tokio::sync::Mutex<()>>> {
        let mut locks = self.delivery_locks.lock().ok()?;
        if let Some(lock) = locks.get(&delivery_id).and_then(Weak::upgrade) {
            return Some(lock);
        }
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        locks.insert(delivery_id, Arc::downgrade(&lock));
        Some(lock)
    }

    fn content_transfer_coordination(
        &self,
        content_id: hub_core::ids::ContentId,
    ) -> Option<Arc<ContentTransferCoordination>> {
        let mut entries = self.content_transfer_coordination.lock().ok()?;
        if let Some(coordination) = entries.get(&content_id).and_then(Weak::upgrade) {
            return Some(coordination);
        }
        let coordination = Arc::new(ContentTransferCoordination::new());
        entries.insert(content_id, Arc::downgrade(&coordination));
        Some(coordination)
    }

    #[must_use]
    pub fn device_catalog(&self) -> DeviceCatalogUseCases<'_> {
        DeviceCatalogUseCases::new(self)
    }

    #[must_use]
    pub const fn devices(&self) -> DeviceManagementUseCases<'_> {
        DeviceManagementUseCases::new(self)
    }

    #[must_use]
    pub fn peer_governance(&self) -> PeerGovernanceUseCases<'_> {
        PeerGovernanceUseCases::new(self)
    }

    #[must_use]
    pub fn manifest_refresh(self: &Arc<Self>) -> ManifestRefreshUseCases {
        ManifestRefreshUseCases::new(Arc::clone(self))
    }

    #[must_use]
    pub fn contact_retrieve(self: &Arc<Self>) -> ContactRetrieveUseCases {
        ContactRetrieveUseCases::new(Arc::clone(self))
    }

    #[must_use]
    pub const fn friend_authoring(&self) -> FriendRequestAuthoring<'_> {
        FriendRequestAuthoring::new(self)
    }

    #[must_use]
    pub const fn friend_private_decisions(&self) -> FriendPrivateDecisionAuthoring<'_> {
        FriendPrivateDecisionAuthoring::new(self)
    }

    #[must_use]
    pub const fn friend_packet_authoring(&self) -> FriendPacketAuthoring<'_> {
        FriendPacketAuthoring::new(self)
    }

    #[must_use]
    pub const fn audio_control_authoring(&self) -> AudioControlAuthoring<'_> {
        AudioControlAuthoring::new(self)
    }

    #[must_use]
    pub const fn stream_control_authoring(&self) -> StreamControlAuthoring<'_> {
        StreamControlAuthoring::new(self)
    }

    #[must_use]
    pub const fn profile_authoring(&self) -> ProfileAuthoring<'_> {
        ProfileAuthoring::new(self)
    }

    #[must_use]
    pub const fn room_membership_authoring(&self) -> RoomMembershipAuthoring<'_> {
        RoomMembershipAuthoring::new(self)
    }

    pub fn rebuild_account(
        &self,
        account_id: hub_core::ids::AccountId,
        document_descriptors: &[hub_core::governance::DocumentIdBody],
        external_contacts: &hub_viewbase::ExternalContactEvidenceCatalog,
    ) -> Result<PersistedAccountRebuild, HubAccountRebuildError> {
        let rebuilt = rebuild_account_from_store(
            &self.store,
            account_id,
            document_descriptors,
            external_contacts,
        )?;
        let before = self
            .store
            .governance()
            .persisted_frontier_token(account_id)
            .map_err(SyncAuthorityStateError::from)?;
        self.install_rebuilt_account(&rebuilt, &before)?;
        self.ensure_governance_stable(account_id, &before)?;
        Ok(rebuilt)
    }

    fn ensure_governance_stable(
        &self,
        account_id: hub_core::ids::AccountId,
        before: &[hub_core::ids::GovernanceOpId],
    ) -> Result<(), SyncAuthorityStateError> {
        if self
            .store
            .governance()
            .persisted_frontier_token(account_id)?
            != before
        {
            return Err(sync::AuthorizedPeerError::DurableGovernanceChanged.into());
        }
        Ok(())
    }

    pub fn persist_validated_manifest(
        &self,
        catalog: &hub_viewbase::ManifestCatalog,
        manifest_id: hub_core::ids::ManifestId,
    ) -> Result<ManifestPutOutcome, PersistValidatedManifestError> {
        let manifest = catalog
            .validated_manifest(manifest_id)
            .ok_or(PersistValidatedManifestError::NotValidated)?;
        self.store
            .manifests()
            .promote_candidate(&manifest)
            .map_err(PersistValidatedManifestError::Store)
    }

    #[must_use]
    pub fn store(&self) -> &Store {
        &self.store
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SyncAuthorityStateError {
    #[error("account sync authority owner is not installed")]
    AccountNotInstalled,
    #[error("validated activity-retention state is unavailable")]
    ActivityRetentionUnavailable,
    #[error("activity document is below the validated retention floor")]
    ActivityDocumentRetired,
    #[error("account sync authority owner lock is unavailable")]
    Unavailable,
    #[error(transparent)]
    Governance(#[from] GovernanceStoreError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    Document(#[from] hub_store::DocumentStoreError),
    #[error(transparent)]
    ActivityRetention(#[from] hub_store::ActivityRetentionStoreError),
    #[error(transparent)]
    Authorization(#[from] sync::AuthorizedPeerError),
}

#[derive(Debug, thiserror::Error)]
pub enum HubAccountRebuildError {
    #[error(transparent)]
    Rebuild(#[from] AccountRebuildError),
    #[error(transparent)]
    Authority(#[from] SyncAuthorityStateError),
}

#[derive(Debug, thiserror::Error)]
pub enum PersistValidatedManifestError {
    #[error("manifest is not present in the validated manifest catalog")]
    NotValidated,
    #[error(transparent)]
    Store(#[from] ManifestStoreError),
}
