//! Product use-case and application-state orchestration boundary.

#[cfg(any(test, feature = "scale-lab"))]
extern crate self as hub_app;

mod account_attachment_fetcher;
mod account_backup;
mod account_state_export;
mod bot_add;
mod bot_command_files;
pub mod bot_owner;
#[cfg(any(test, feature = "scale-lab"))]
#[doc(hidden)]
pub mod friend_test_support;
#[cfg(test)]
mod hunt_sync_tests;
#[cfg(test)]
mod service_test_support;
pub use account_state_export::{
    AccountStateExportError, AccountStateExportSaveOutcome, PendingAccountStateExport,
    StagedAccountStateExport,
};
mod account_backup_buddies;
pub use account_backup_buddies::{BackupBuddiesStatus, BackupBuddy, BackupBuddyError};
#[cfg(feature = "swarm-hooks")]
pub use account_backup_buddies::{backup_trust_refusals, reset_backup_trust_refusals};
mod account_state_import;
pub use account_state_import::{
    AccountBackupAdoption, AccountBackupFile, AccountBackupImportError, AccountBackupMergePreview,
    AccountBackupVersionRelation, AccountHistoryImport, BackupMergeFriend,
    read_account_backup_file,
};
mod account_checkpoint;
mod account_core_recovery;
mod salvage;
pub use hub_store::salvage::dm::{SalvageDmError, SalvageDmReport};
pub use salvage::{SalvageAccountBody, SalvageAccountError, build_account_body};
mod account_friendship;
mod action_limits;
pub use chat_lock::{
    CHAT_LOCK_CODE_MAX_CHARS, CHAT_LOCK_CODE_MIN_CHARS, ChatLockError, normalise_chat_lock_code,
};
mod account_initialization;
mod recovery_words;
pub use recovery_words::{HostConfirmation, RecoveryWords, RecoveryWordsError};
mod account_join_preview;
mod account_network_runtime;
mod account_network_supervisor;
mod account_packet;
mod account_pairing_approval;
mod account_pending_cleanup_runtime;
mod account_projection;
mod account_protocol_server;
mod account_recovery;
mod account_recovery_discovery;
mod account_restore;
#[cfg(test)]
mod account_restore_tests;
mod account_scoped_sessions;
mod account_short_codes;
mod account_sync;
mod account_sync_runtime;
mod account_view_publication;
mod activity;
mod app_password;
mod archive_scan;
mod attachment_downloads;
mod attachment_fetch_deadline;
mod attachment_fetch_intent;
mod attachment_metadata;
mod attachment_safety;
mod attachment_swarm;
mod attachment_thumbnail;
mod attachment_upload_progress;
mod personal_sounds;
mod read_receipts;
pub use attachment_upload_progress::AttachmentUploadProgress;
mod audio_control_authoring;
mod audio_runtime;
mod background_transfer;
mod backoff;
mod biometric_unlock;
mod chat_lock;
mod clean_image;
mod link_preview;
#[cfg(feature = "swarm-hooks")]
pub use link_preview::probe_link_preview_hosts;
pub use link_preview::{
    OutgoingLinkPreview, PREVIEW_HOST_TRIES, PreviewHost, fetch_outgoing_link_preview,
    outgoing_preview, readable_link_preview,
};
mod content_blocking;
mod content_contact;
mod content_gc;
mod content_lifecycle;
mod content_reconcile;
mod content_resource_policy;
mod content_serve;
#[cfg(test)]
mod custody_hook;
mod deadhand;
mod delivery;
mod delivery_retry;
mod delivery_retry_runtime;
mod device_catalog;
mod device_connection_observations;
mod device_management;
mod direct_contacts;
/// A Discord server template, read and mapped to a Space layout.
pub mod discord_template;
mod dm_attachment_audience;
mod dm_attachment_maintenance_runtime;
mod dm_attachment_retries;
mod dm_attachments;
mod dm_call;
mod dm_history;
/// #182: the friend-side and requester-side DM-history share policy.
pub mod dm_history_share;
mod dm_poke;
mod dm_typing;
pub mod downloads;
#[cfg(test)]
mod limits_test_support;
mod live_dm_rate;
mod lock_settings;
mod own_devices;
#[cfg(test)]
mod privacy_test_endpoint;
mod runtime_actor;
pub mod sibling_wake;
mod undelivered;
pub use sibling_wake::ReadElsewhere;
mod space_waker;
mod sticker_animation;
mod sticker_image;
mod sticker_pack;
mod sticker_pack_net;
mod sticker_reuse;
mod sticker_store;
pub mod storage;
#[cfg(feature = "swarm-hooks")]
pub use dm_poke::DmPokeStats;
pub use dm_poke::{DmPokeError, DmPokeEvent, DmPokeSendOutcome, DmPokeSender, DmPokeState};
pub use dm_typing::{DmTypingError, DmTypingEvent, DmTypingSendOutcome, DmTypingSender};
pub use webxdc_realtime::{
    WEBXDC_REALTIME_INBOX_FRAMES, WebxdcRealtimeChannel, WebxdcRealtimeError,
    WebxdcRealtimeSendOutcome,
};
mod dm_pin_reconciliation;
mod friend_code_resolution;
mod friend_ingress;
mod friend_packet_authoring;
mod friend_packet_ingress;
mod friend_packet_outbound;
mod friend_private_decision;
mod friend_request_outbound;
mod friend_request_policy;
mod friend_resync;
mod friend_safety;
pub use friend_safety::FriendSafetyStatus;
#[cfg(test)]
mod friend_test_hooks;
mod friends;
mod governance_checkpoint_writer;
mod hub_card_bootstrap_import;
#[cfg(feature = "scale-lab")]
pub mod lab_support;
mod latency_trace;
mod local_device;
mod local_hub_card;
mod mailbox_inbox;
mod mailbox_poll_runtime;
mod manifest_authority;
mod manifest_refresh;
mod manifest_refresh_runtime;
mod message_clock;
pub use message_clock::{ClockNotice, MessageClock};
/// Current mailbox client reducers, prepared without product runtime wiring.
pub mod mailbox;
mod message_history;
mod network_route_changes;
mod pairing_activation;
mod pairing_address;
mod pairing_admission;
mod pairing_approval;
mod pairing_approver;
mod pairing_authorization;
mod pairing_bootstrap_source;
mod pairing_catch_up;
mod pairing_comparison;
mod pairing_confirmation;
mod pairing_invitation;
mod pairing_joiner;
mod pairing_recovery_ingress;
mod pairing_runtime;
mod pairing_service;
mod pairing_session;
mod pairing_short_code;
mod parked_replay;
mod peer_governance;
mod photo_metadata;
mod process_state;
mod profile_authoring;
mod profile_avatar;
mod profile_card_asks;
mod profile_photo;
pub use process_state::{ProcessStateBusy, ProcessStateUsers, forget_process_state};
mod profile_publication;
pub mod push_registration;
mod queued_friend_control;
mod rebuild;
mod relationship_authoring;
mod relationship_delivery;
mod relationship_freeze_evidence;
#[allow(dead_code)] // Called by the direct friend handler after durable receipt commit.
mod relationship_publication;
mod relationship_publication_runtime;
mod relationship_publication_settlement;
mod responder_work;
mod retrieve;
mod route_publication_runtime;
mod scoped_attachment_fetch;
#[cfg(all(test, windows))]
mod scoped_attachment_fetch_tests;
mod scoped_invite_link;
mod scoped_join_link;
mod scoped_link_display_hint;
mod scoped_room;
mod seeder_budget;
mod seeder_runtime;
pub use scoped_room::reporting::{
    REPORT_PAGE_SIZE, ReportCursor, ReportError, ScopedReport, ScopedReportsPage,
    is_report_moderator,
};
mod scoped_session_priorities;
mod search;
mod shared_content;
mod short_codes;
mod state_invalidation;
mod store_audits;
mod store_work;
mod supported_friend_content;
#[cfg(feature = "swarm-hooks")]
pub mod swarm_hooks;
pub mod webxdc;
mod webxdc_realtime;
#[cfg(feature = "swarm-hooks")]
pub use scoped_room::set_swarm_hooks_historical_signer;
pub mod sync;

pub use archive_scan::{
    ARCHIVE_SCAN_TAIL_BYTES, archive_bytes_have_risky_entries, archive_tail_has_risky_entries,
    is_zip_family,
};
pub use attachment_downloads::{
    AttachmentDownloadFile, AttachmentTransferStats, AttachmentTransferTransport,
    RunningAttachmentDownload,
};
pub use attachment_fetch_deadline::AttachmentFetchPhase;
pub use attachment_fetch_intent::{
    AUTO_ATTACHMENT_FETCH_BYTES, AttachmentFetchIntent, AttachmentFetchIntentError,
    AttachmentFetchMetadata, AttachmentFetchPurpose,
};
pub use attachment_metadata::{
    AttachmentStrip, may_carry_metadata, strip_named_attachment_metadata,
};
pub use attachment_safety::{
    ATTACHMENT_IMAGE_PREVIEW_MAX_PIXELS, ATTACHMENT_SAFETY_PREFIX_BYTES,
    AttachmentExportProtection, AttachmentSafety, DANGEROUS_ATTACHMENT_EXTENSIONS,
    attachment_inline_image_is_bounded, attachment_preview_image_is_bounded, attachment_safety,
    newcomer_risky_file,
};
pub use attachment_thumbnail::{
    ATTACHMENT_THUMBNAIL_INPUT_MAX_BYTES, AttachmentThumbnail, attachment_thumbnail,
};
pub use clean_image::{
    CLEAN_GIF_OUTPUT_MAX_BYTES, CLEAN_IMAGE_INLINE_EDGE, CLEAN_IMAGE_MAX_PIXELS,
    CLEAN_IMAGE_VIEWER_EDGE, CleanImage, CleanImageCache, CleanImageError, CleanImageResult,
    clean_image, clean_image_cache, clean_image_cache_key, image_dimensions, is_gif,
};
pub use personal_sounds::{
    HEARD_SOUND_DIRECTORY, HEARD_SOUNDS_KEPT, PERSONAL_SOUND_DIRECTORY, PersonalSoundError,
    PersonalSoundFiles, PersonalSoundIndex, PersonalSoundUpload, latest_personal_library,
};
pub use photo_metadata::{PhotoStrip, is_photo, strip_photo_metadata, undecodable_photo};
pub use sticker_image::{
    ImportedSticker, STICKER_SOURCE_MAX_BYTES, StickerImportError, import_sticker,
    validate_sticker_bytes,
};
pub use sticker_pack::{
    CopiedStickerPack, PublishedSticker, StickerPackError, StickerPackPeers, copy_sticker_pack,
    sign_sticker_pack_manifest, sticker_pack_ref, verify_sticker_pack_manifest,
};
pub use sticker_pack_net::{
    COPIED_PACK_DIRECTORY, EndpointDialer, LocalThenNetwork, NetworkStickerPackPeers,
    PACK_MANIFEST_DIRECTORY, PACK_MANIFEST_FILE_PURPOSE, STICKER_DIRECTORY, STICKER_FILE_PURPOSE,
    StickerPackFolders, StickerPackPeerDialer,
};
pub use sticker_store::{local_sticker_bytes, store_local_sticker};
pub use storage::{
    MAX_STORAGE_FILES, StorageFile, StorageKind, StorageKindUsage, StoragePrune, StorageScanError,
    StorageScope, StorageSnapshot, StorageTarget, StorageUsageRow, StorageYapp, StorageYappContext,
    YappQuotaDecision, evict_to_limit, eviction_order, prune_candidates, storage_snapshot,
    yapp_storage_quota,
};
/// The token that stops a sticker pack copy, the request in flight included.
pub use tokio_util::sync::CancellationToken as StickerPackCancel;

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::{Arc, Mutex, Weak},
};

pub use account_attachment_fetcher::AccountAttachmentFetcher;
pub use account_backup::{
    AccountBackupError, BACKUP_VERIFICATION_POSITIONS, BACKUP_VERIFICATION_WORDS,
};
pub use account_checkpoint::{
    AccountCheckpointError, AccountCheckpointReport, AccountCheckpointUseCases,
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
    AccountContentRuntimeConfig, AccountNetworkChildRuntime, AccountNetworkDegradation,
    AccountNetworkReconcileReport, AccountNetworkRouteReport, AccountNetworkRuntime,
    AccountNetworkRuntimeConfig, AccountNetworkRuntimeError,
};
pub use account_network_supervisor::{
    AccountNetworkFailureClass, AccountNetworkRefresh, AccountNetworkSupervisor,
    AccountNetworkSupervisorError, AccountNetworkTransportReadinessError, CleanupDisposition,
};
pub use account_packet::AccountPacketError;
pub use account_pairing_approval::{
    AccountPairingApprovalError, AccountPairingApprovalReport, BegunAccountPairingApproval,
    ConfirmedAccountPairingApproval, PairingBlockingStage,
};
pub use account_projection::{
    AccountContact, AccountContactState, AccountPeerProfile, AccountProfile, AccountProjection,
    AccountProjectionError, ReadyAccountProjection,
};
pub use account_protocol_server::{AccountProtocolServer, AccountProtocolServerError};
pub use account_recovery::AccountRecoveryError;
pub use account_restore::{
    AccountRestoreError, AccountRestoreLocalHandoff, AccountRestoreOutcome, AccountRestorePhase,
    AccountRestoreReason, AccountRestoreRuntime, AccountRestoreStatus, BackupMergeReview,
    RestoreAnsweredFriend, RestoreAskPhase, RestoreBackupAction, RestoreBackupAskOutcome,
    RestoreBackupPreview, RestoreBackupSearchStatus,
};
pub use account_scoped_sessions::AccountScopedSessions;
pub use account_short_codes::{AccountShortCodeClient, AccountShortCodeError, MemberFriendInvite};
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
    with_stored_account_view,
};
pub use activity::{
    ActivityQueryCursor, ActivityQueryError, ActivityQueryPage, LocalDeliveryDetails,
    LocalDiagnosticDirection, LocalDiagnosticFriendPacketFailure, LocalDiagnosticObservation,
    LocalDiagnosticOutcome, LocalDiagnosticProtocol, LocalDiagnosticProviderDetail,
    LocalDiagnosticQueryError, LocalDiagnosticRecord, LocalDiagnosticRuntime,
    MAX_MESSAGE_DELIVERY_QUERY, MAX_RECENT_LOCAL_DIAGNOSTICS, MessageDelivery,
    NetworkActivityError, NetworkActivityItem, NetworkActivityReason, NetworkActivityState,
    NetworkActivityUseCases,
};
pub use app_password::{AppPasswordEntry, AppPasswordError, AppPasswordStatus};
pub use audio_control_authoring::{AudioControlAuthoring, AudioControlAuthoringError};
pub use audio_runtime::PersonalClipOutcome;
#[cfg(feature = "swarm-hooks")]
pub use audio_runtime::remote_control_swarm_probe;
pub use audio_runtime::{
    AudioAuthorityError, AudioCaptureFrame, AudioCaptureFrameError, AudioMediaCipherError,
    AudioPlayoutFrame, AudioRuntimeError, AudioSessionInitiatorAuthService,
    AudioSessionResponderAuthService, HubAudioAuthority, HubAudioHandshakeAttempt,
    HubLiveAudioResponder, IncomingAudioSession, IncomingAudioSessions, LiveAudioMediaHandle,
    LiveAudioMediaIo, LiveAudioSessionEnd, LiveAudioSessionReport, LiveAudioTransportError,
    MAX_GATE_SENSITIVITY, MAX_PEER_GAIN_PERCENT, MAX_VOICE_GATEWAY_LINKS, MAX_VOICE_PEER_LINKS,
    MediaQueuePush, MediaSpeaking, MeterReading, PeerVolume, PreparedAudioSession, VoiceLinkId,
    VoiceLinkKind, VoiceMediaSettings, VoiceReceiveTotals, VoiceSession, VoiceSessionLinks,
    VoiceSessionReport, VoiceTuning, incoming_audio_responder, live_audio_media_channel,
    prepare_audio_session, run_live_audio_session,
};
pub use audio_runtime::{
    CameraEncoding, ControlAvailability, ControlBlocked, ControlEnd, ControlPlatform,
    ControlStatus, Controls, DrawPoint, DrawStatus, Drawers, DrawnStroke, EncodedVideoFrame,
    EncoderTargets, IdleSource, InjectError, InjectEvent, InputInjector, LiveShare, LiveViewer,
    LockStopped, MonitorRect, PushOutcome, RelaySettings, RemoteControl, ScreenShareError,
    ScreenShareState, ScreenShareUseCases, ShareBestFor, ShareEnd, ShareFrameRate, ShareQuality,
    ShareResolution, ShareSession, ShareSettings, SharerEvent, SharerNotice, StreamAudioFrame,
    StreamInfo, StreamPeer, StreamSettings, StrokeInput, TrackKind, VideoDecoders, VideoSummary,
    ViewerEvent, ViewerFrame, ViewerNotice, WatchAsk, WatchEnd, WatchParent, WatchSession,
    WatchStatus, WatchTotals, WindowJudge, camera_encodings,
};
pub use audio_runtime::{
    DEFAULT_SOUND_IDS, SoundboardCounters, SoundboardPlayError, SoundboardPlayed,
};
#[cfg(any(test, feature = "swarm-hooks"))]
pub use audio_runtime::{FakeIdle, FakeInjector, FakeWindows};
pub use biometric_unlock::{
    BiometricMaterial, BiometricOffer, BiometricWrap, MAX_BIOMETRIC_FAILURES,
};
pub use bot_add::{
    BotAddCall, LocalBotCard, precheck_bot_add_request, precheck_bot_add_request_explained,
};
pub use content_contact::{ACCOUNT_VIEW_WAIT, ContentContactError};
pub use content_gc::{
    ContentGcError, ContentGcPassReport, ContentGcRecoveryFailure, ContentGcRecoveryReport,
    ContentGcReport, collect_content_gc_pass, collect_next_content_gc, recover_content_gc_claims,
};
pub use content_lifecycle::{ContentAdmissionError, ContentOperationLease};
pub use content_reconcile::{
    ContentPinReconciliationError, ContentPinReconciliationReport, ContentPinReconciliationRuntime,
    reconcile_content_pins,
};
pub use content_resource_policy::{
    ContentCustodyPreview, ContentCustodyReport, ContentResourceCondition, ContentResourceDecision,
    ContentResourceEvaluation, ContentResourcePolicyError, ContentResourceSignals,
    ContentResourceUsage, enforce_content_custody, evaluate_content_resource_policy,
    preview_content_custody, replace_content_resource_policy,
};
pub use content_serve::ContentServePolicyRuntime;
pub use deadhand::{
    DEADHAND_INACTIVITY_DAYS, DeadhandError, DeadhandRecoveryProof, DeadhandSettings,
    DeadhandStart, MAX_PANIC_SHORTCUT_BYTES, STAGED_WEBVIEW_PROFILE, WEBVIEW_PROFILE_PENDING_FILE,
    deadhand_start, deadhand_wipe_pending, is_moved_aside_name, remove_old_mobile_store,
    retry_pending_webview_profile, stage_webview_profile, wipe_closed_data_dir, wipe_pending,
};
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub use deadhand::{WIPE_GRACE_MS, set_deadhand_test_monotonic_ms};
// The test hooks move the deadhand's clock: the shipping build never enables them
// (`scripts/check-no-test-hooks.sh`, run by the release workflow).
pub use delivery::{ApplyReceiptError, DeliveryUseCases};
pub(crate) use delivery_retry::ExactDeliveryRetryOutcome;
pub use delivery_retry::{
    DeliveryCancelReport, DeliveryMailboxTarget, DeliveryRetry, DeliveryRetryError,
    DeliveryRetryReport, DeliveryRetryTarget, ExactDeliveryBackoff, ExactDeliveryDeadlineBucket,
    ExactDeliveryFailure, ExactDeliveryFailureStage, ExactDeliveryLane, RetryPolicy,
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
pub use dm_attachment_retries::DmAutomaticDownload;
pub use dm_attachments::{
    DirectMessageAttachmentError, DirectMessageAttachmentExportOutcome,
    DirectMessageAttachmentFetchError, DirectMessageAttachmentFetchOutcome,
    DirectMessageAttachmentInspection, DirectMessageOutgoingAttachment,
    DirectMessageStickerAttachment, StagedDirectMessageSticker, direct_message_attachment,
    direct_message_sticker_attachment, direct_message_sticker_bytes,
    direct_message_sticker_local_bytes, export_direct_message_attachment,
    export_direct_message_attachment_with_protection, finish_direct_message_sticker_send,
    inspect_direct_message_attachment_prefix, preflight_direct_message_attachment_fetch,
    preview_direct_message_attachment, release_direct_message_attachments,
    stage_direct_message_attachments, stage_direct_message_link_thumbnail,
    stage_direct_message_sticker,
};
pub use dm_call::{
    DM_CALL_RING_TIMEOUT, DmCallAddresses, DmCallDirection, DmCallEndReason, DmCallError, DmCallId,
    DmCallNetwork, DmCallOutcome, DmCallOwner, DmCallPhase, DmCallRecord, DmCallUseCases,
    DmCallView, RingTurnedAway,
};
pub use dm_history::{
    DmHistoryError, DmHistoryHandler, DmHistoryPeerStatus, DmHistoryRuntimeSnapshot,
    DmHistorySessionConfig, DmHistorySyncReport, sync_dm_history_peer,
};
pub use friend_code_resolution::{
    FriendCodeResolutionError, ResolvedFriendCode, import_friend_invite_on_endpoint,
    resolve_friend_code,
};
pub use friend_ingress::{FriendIngressError, FriendRequestIngress};
pub use friend_packet_authoring::{FriendPacketAuthoring, FriendPacketAuthoringError};
pub use friend_packet_ingress::{FriendPacketIngress, FriendPacketIngressError};
pub use friend_packet_outbound::{
    FriendPacketDelivery, FriendPacketOutboundError, enqueue_friend_packet_completing_send,
    enqueue_friend_packet_for_retry, enqueue_friend_packet_owing_poll, enqueue_owed_app_update,
    retry_friend_deliveries, send_friend_packet,
};
pub use friend_private_decision::{
    FriendBlockOutcome, FriendPrivateDecisionAuthoring, FriendPrivateDecisionError,
    FriendPrivateDecisionKind, FriendPrivateDecisionOutcome, FriendPrivateDecisionWrite,
    FriendUnblockOutcome,
};
pub use friend_request_outbound::{
    FriendControlDelivery, FriendControlOutboundError, FriendDeliveryPath, FriendRequestWork,
    send_friend_accept, send_friend_request, solve_friend_request_work,
};
pub use friend_request_policy::{
    FriendRequestSources, FriendRequestSourcesError,
    RAISE_GRACE_MS as FRIEND_REQUEST_WORK_RAISE_GRACE_MS,
};
pub use friends::{ImportHubCardError, ImportedHubCard};
pub use hub_card_bootstrap_import::{
    AcceptedContactHubCardAdoptionError, HubCardBootstrapImportError,
};
pub use hub_room::ScopedRejectReason;
use hub_store::{GovernanceStoreError, ManifestPutOutcome, ManifestStoreError, Store, StoreResult};
pub use local_device::{
    LocalDeviceBindError, LocalDeviceNode, LocalDeviceRouteEnvelopeError, LocalDeviceUnlockError,
    LocalRootImportError, LocalRootUnlockError, UnlockedLocalDevice,
};
pub use local_hub_card::{LocalHubCardError, PreparedLocalHubCard, PublishedLocalHubCard};
pub use mailbox_inbox::{MailboxInbox, MailboxInboxError, MailboxPollReport};
pub use mailbox_poll_runtime::{
    DeliveryHealth, MAILBOX_DESKTOP_BACKSTOP, MAILBOX_FETCH_SHUTDOWN, MailboxFetchSchedule,
    MailboxPollRuntime, MailboxPollRuntimeConfig, MailboxPollRuntimeError,
    MailboxPollRuntimeOutcome, MailboxPollRuntimeSnapshot, MailboxPollTrigger,
};
pub use manifest_authority::{
    CurrentManifestAuthority, LocalManifestAuthority, ManifestAuthorityError,
    ManifestAuthorityExchange, PacketRetryAuthority, PacketRetryAuthorityError,
    PacketRetryAuthorship, PacketRetryCurrentAdmission, PreparedPacketAuthority,
    PreparedReceiptAuthority, PreparedReceiptAuthorityError,
};
pub use manifest_refresh::{
    AcceptedContactManifestRefreshError, AcceptedContactManifestRefreshReport,
    CurrentAccountAuthorityError, CurrentAccountAuthorityReport, ManifestRefreshConnection,
    ManifestRefreshIngress, ManifestRefreshNetworkError, ManifestRefreshRoute,
    ManifestRefreshUseCases, SameAccountManifestRefreshError, SameAccountManifestRefreshReport,
};
pub use manifest_refresh_runtime::{
    MAX_MANIFEST_REFRESH_RETRY_ROUTES, ManifestRefreshRetryReport, ManifestRefreshRetryRoute,
    ManifestRefreshRetryRuntime, ManifestRefreshRetryRuntimeConfig,
    ManifestRefreshRetryRuntimeError, ManifestRefreshRetrySnapshot, ManifestRefreshRetryTrigger,
};
pub use message_history::{
    ConversationAroundPage, ConversationAttachment, ConversationExpression, ConversationGif,
    ConversationHistoryPage, ConversationMessage, ConversationPlaceholder, ConversationPoll,
    ConversationReaction, ConversationReply, ConversationReplyState, ConversationSticker,
    DirectMessageDraft, DirectMessageSharedContentPage, DirectMessageSharedEntry,
    DirectMessageSharedItem, MessageHistoryError, MessageHistoryUseCases, PollMessageDraft,
};
pub use own_devices::{INACTIVE_AFTER_MS, OwnDeviceReview, UNUSED_AFTER_MS};
pub use pairing_admission::{PairingApproverAdmissionError, VerifiedPairingApproverProof};
pub use pairing_approval::{
    AuthorizedPairingDevice, PairingApprovalError, PairingApprovalUseCases, PairingBootstrapReport,
    PreparedPairingAuthorization, PreparedPairingBootstrapDelivery, ReceivedPairingAuthorization,
    request_pairing_authorization,
};
pub use pairing_approver::{PairingApproverError, PairingApproverServer};
pub use pairing_authorization::PairingRootAuthorizationError;
pub use pairing_bootstrap_source::PairingBootstrapSourceError;
pub use pairing_catch_up::{
    PairingCatchUpError, PairingCatchUpReport, PairingCatchUpUseCases, PairingDocumentSyncReport,
};
pub use pairing_comparison::{
    ConfirmedPairingComparison, PairingComparisonDecision, PairingComparisonError,
    PairingComparisonFuture, PairingComparisonGate, PairingComparisonPrompt,
};
pub use pairing_confirmation::{
    AuthenticatedPairingClaim, PairingConfirmationError, PreparedPairingClaim,
    abort_pairing_confirmation,
};
pub(crate) use pairing_invitation::PairingInvitationIngress;
pub use pairing_invitation::{
    ClaimedPairingInvitation, OpenPairingInvitation, PairingInvitationEnd, PairingInvitationError,
    PairingInvitationHandle, PairingInvitationRegistry, PairingOrigin,
};
pub use pairing_joiner::{
    DevicePairingError, DevicePairingProgress, DevicePairingReport, PAIRING_RELAY_ONLY_WAIT,
    PairingComparisonHandle, PairingRecoveryError, PairingRecoveryKind, PairingRecoveryStatus,
    PendingDevicePairing, PendingPairingRecovery,
};
pub use pairing_recovery_ingress::{PairingRecoveryIngress, PendingRecoveryIngress};
pub use pairing_runtime::{PairingRuntimeError, PreparedPairingTranscript};
pub use pairing_service::{
    PairingBootstrapInstalled, PairingClock, PairingComparisonEndReason, PairingComparisonEvent,
    PairingConfirmationService, PairingConfirmationServiceError, PairingNow, PendingPairingClaim,
    SystemPairingClock,
};
pub use pairing_session::{
    MAX_ACTIVE_PAIRING_SESSIONS, MAX_PAIRING_ATTEMPTS, MAX_PAIRING_SESSION_RECORDS,
    PAIRING_PROVISIONAL_CLAIM_TTL_MS, PairingAttemptOutcome, PairingClaimReservation,
    PairingClaimToken, PairingSessionRegistry, PairingSessionRegistryError,
};
pub use pairing_short_code::{
    PAIRING_SHORT_CODE_LOOKUP_BUDGET, PAIRING_SHORT_CODE_PUBLISH_WAIT, PairingShortCodeError,
    PairingShortCodeLookups, PublishedPairingShortCode, is_pairing_short_code_text,
    publish_pairing_short_code, resolve_pairing_short_code,
    resolve_pairing_short_code_for_new_device,
};
pub use peer_governance::{
    PeerGovernanceError, PeerGovernanceIngress, PeerGovernanceRefreshResult, PeerGovernanceUseCases,
};
pub use profile_authoring::{
    ProfileAuthoring, ProfileAuthoringError, ProfileAvatarUpdate, ProfileBannerUpdate,
    ProfileUpdate, ProfileWrite, ProfileWriteOutcome,
};
pub use profile_avatar::ProfileAvatarError;
pub use profile_photo::{ProfilePhotoError, fetch_profile_photo};
pub use profile_publication::{
    ProfilePublication, ProfilePublicationError, ProfilePublicationReport,
};
pub use rebuild::{
    AccountRebuildError, DeferredPersistedSource, DeferredPersistedSourceReason,
    PersistedAccountRebuild, RejectedPersistedManifest, rebuild_account_from_store,
    rebuild_account_from_store_with_evidence,
};
pub use relationship_authoring::{
    AcceptFriendRequestError, AcceptedFriendRequest, AuthoredFriendRequest, EndedFriendship,
    FriendRequestAuthoring,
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
pub(crate) use relationship_publication_settlement::SettleWait;
pub use retrieve::{ContactRetrieveError, ContactRetrieveReport, ContactRetrieveUseCases};
pub use route_publication_runtime::{
    MAX_ROUTE_PUBLICATION_ATTEMPTS, ROUTE_PUBLICATION_DEBOUNCE,
    ROUTE_PUBLICATION_REFRESH_HORIZON_MS, ROUTE_PUBLICATION_SHUTDOWN_DEADLINE,
    RoutePublicationReport, RoutePublicationRuntimeError, RoutePublicationSnapshot,
    RoutePublicationTrigger,
};
pub use scoped_attachment_fetch::{
    ScopedAttachmentFetchError, ScopedAttachmentFetchOutcome, ScopedAttachmentTransferError,
    ScopedSpaceAvatarFetchError, ScopedSpaceAvatarFetchOutcome, preflight_scoped_attachment_fetch,
};
pub use scoped_invite_link::ScopedInviteLink;
pub use scoped_join_link::ScopedJoinLink;
pub use scoped_link_display_hint::ScopedLinkDisplayHint;
pub use scoped_room::app_bundle_hash;
pub use scoped_room::{APP_LIVE_INBOX_FRAMES, ScopedAppLiveChannel, ScopedAppLiveError};
pub use scoped_room::{
    APP_REALTIME_INBOX_FRAMES, ScopedAppRealtimeChannel, ScopedAppRealtimeError,
};
pub use scoped_room::{
    AUTOMOD_DOMAIN_MAX, AUTOMOD_EXEMPT_ROLES_MAX, AUTOMOD_MENTION_MAX, AUTOMOD_RATE_MAX,
    AUTOMOD_REPEAT_MAX, AUTOMOD_REPEAT_WINDOW_MAX_SECONDS, MAX_SCOPED_HELD_MESSAGES,
    SCOPED_WORD_FILTER_DEFAULT_HOLD_DAYS, ScopedAutoMod, ScopedAutoModReason, ScopedAutoModRule,
    ScopedHeldMessage, ScopedMessageReview, ScopedOutgoingTextCheck, ScopedWordFilter,
    ScopedWordFilterRule, normalize_domain_input,
};
pub use scoped_room::{
    AppCarryRequest, BOT_INTERACTION_TIMEOUT_MS, BotCallWaiter, BotHostDeclarations, BotHostStatus,
    BotInteractionEvent, BotInteractionEventKind, BotInteractionOutcome, BotMethodCounts,
    BotReplyAnswer, ChannelAppCarry, ChannelAppCarryFiles, ChannelAppPin, ChannelAppPinRequest,
    ChannelAppSync, EstablishedScopedSession, HostValueKind, JoinWorkError,
    MAX_SCOPED_CHANNEL_UNREAD_COUNT, MAX_SCOPED_MESSAGE_PAGE_MESSAGES, MAX_SCOPED_MESSAGE_REACTORS,
    MAX_SCOPED_MESSAGE_SEARCH_PAGE_RESULTS, MAX_SCOPED_PINNED_PAGE_MESSAGES,
    MAX_SCOPED_POLL_VOTERS, MAX_SCOPED_REACTION_CHIPS, MY_YAPPS_PAGE, MY_YAPPS_SCAN_BUDGET,
    MyYappPlace, MyYappSession, MyYappsPage, SCOPED_ATTACHMENT_MAX_FILE_BYTES,
    SCOPED_JOIN_FRAME_READ_TIMEOUT, SCOPED_JOIN_FRAME_WRITE_TIMEOUT,
    SCOPED_SESSION_AUTHORITY_PAGE_TIMEOUT, SCOPED_SESSION_HANDSHAKE_READ_TIMEOUT,
    SCOPED_SESSION_HANDSHAKE_WRITE_TIMEOUT, SCOPED_SYNC_ANTI_ENTROPY_INTERVAL,
    SCOPED_SYNC_BUSY_RETRY_AFTER_MS, SCOPED_SYNC_MAX_UNKNOWN_REFERENCE_ROUNDS,
    ScopedAttachmentExportOutcome, ScopedAttachmentInspection, ScopedAttachmentPermitGrant,
    ScopedAttachmentPermitRequestError, ScopedAttachmentPinRepair, ScopedAttachmentState,
    ScopedAttachmentWait, ScopedBotCommands, ScopedBotRich, ScopedCategorySummary,
    ScopedChannelNeighbors, ScopedChannelSummary, ScopedConnectedPeerIdentities,
    ScopedConnectedPeerIdentity, ScopedCoverSummary, ScopedDashboardChannel,
    ScopedDashboardParticipant, ScopedEndpointHint, ScopedGroupApprovalRequest, ScopedGroupCall,
    ScopedGroupCreated, ScopedGroupInfo, ScopedGroupPreviewMember, ScopedInviteRedemptionError,
    ScopedInviteTicket, ScopedJoinError, ScopedJoinGuard, ScopedJoinGuardStatus,
    ScopedJoinLinkCreateError, ScopedJoinLinkOptions, ScopedJoinLinkRedemption,
    ScopedJoinLinkRedemptionError, ScopedJoinLinkSummary, ScopedJoinRequestError,
    ScopedJoinRequestRecorded, ScopedJoinRequestSummary, ScopedLeaveOutcome, ScopedMassDenial,
    ScopedMassDenialReport, ScopedMassSkip, ScopedMemberPhoto, ScopedMemberPresence,
    ScopedMessageAfterCursor, ScopedMessageAroundPage, ScopedMessageAttachmentReference,
    ScopedMessageContent, ScopedMessageCursor, ScopedMessageDelivery, ScopedMessageExpression,
    ScopedMessagePage, ScopedMessagePageRequest, ScopedMessageReply, ScopedMessageSearchCursor,
    ScopedMessageSearchError, ScopedMessageSearchPage, ScopedMessageSent, ScopedMessageView,
    ScopedModerationLogCursor, ScopedModerationLogPage, ScopedModerationLogRow,
    ScopedNewcomerRestriction, ScopedOnboarding, ScopedOnboardingDraft, ScopedOnboardingOption,
    ScopedOnboardingQuestion, ScopedOnboardingStatus, ScopedOutgoingAttachment,
    ScopedOwnershipOfferSummary, ScopedPeerLink, ScopedPendingJoin, ScopedPinnedPage,
    ScopedPollOption, ScopedPollView, ScopedPollVotersPage, ScopedProjectionError,
    ScopedPrunePreview, ScopedPurgePreview, ScopedPurgeWindow, ScopedReactionSummary,
    ScopedReadMarkerError, ScopedReplyState, ScopedRequestSent, ScopedRoleLook, ScopedRoleSummary,
    ScopedRoomError, ScopedRoomUseCases, ScopedSendPace, ScopedSendPacing, ScopedSendWait,
    ScopedSessionError, ScopedSessionVisibility, ScopedSpaceAvatarImage, ScopedSpaceAvatarSummary,
    ScopedSpaceBan, ScopedSpaceCreated, ScopedSpaceDashboard, ScopedSpaceMember,
    ScopedSpaceMemberPage, ScopedSpaceMemberSearchPage, ScopedSpaceModeration, ScopedSpaceSummary,
    ScopedStagedAttachments, ScopedStickerPackItem, ScopedSyncError, ScopedSyncHandle,
    ScopedSyncingSpace, ScopedSyncingState, ScopedTextReference, ScopedTextReferenceTarget,
    ScopedTypingChange, ScopedVoiceLinkRetry, ScopedVoiceLinkState, ScopedVoiceLinkStatus,
    ScopedVoiceMediaError, ScopedVoiceParticipant, YAPP_CLEANUP_PAGE, YappCleanupPage,
    YappCleanupStatus, YappMethodRule, YappParamSpec, establish_and_join_scoped_session,
    scoped_attachment_caption, scoped_session_accept, scoped_session_initiate, spawn_scoped_sync,
    yapp_cleanup_status,
};
pub use scoped_room::{
    BlueprintBuilt, BlueprintCategory, BlueprintChannel, BlueprintChannelKind,
    BlueprintChannelPermissions, BlueprintMissing, BlueprintOverride, BlueprintPart, BlueprintRole,
    BlueprintTarget, SpaceBlueprint,
};
pub use scoped_room::{
    MAX_SCOPED_THREAD_UNREAD, MAX_SIDEBAR_THREADS, ScopedForumTag, ScopedForumTags,
    ScopedSidebarThreads, ScopedThreadLastMessage, ScopedThreadStarted, ScopedThreadSummary,
    ScopedThreadUpdate,
};
pub use scoped_room::{MirrorFileMode, ScopedMirrorStatus};
pub use scoped_room::{
    ScopedAdmissionPending, ScopedAdmissionPendingReason, ScopedAdmissionRejectReason,
    ScopedAdmissionRejection, ScopedAdmissionReport, ScopedLaneGap, ScopedNewlyAdmitted,
};
pub use scoped_room::{ScopedAttachmentRetryStats, ScopedAttachmentServeStats};
pub use scoped_room::{
    ScopedCategoryPermissions, ScopedChannelPermissionOverride, ScopedChannelPermissions,
    ScopedPermissionSource,
};
pub use scoped_room::{ScopedDeviceMessage, ScopedTargetedInvitePage, ScopedTargetedInviteRow};
pub use scoped_room::{
    ScopedJoinLinkKind, ScopedJoinPreview, ScopedJoinPreviewDetails, ScopedJoinPreviewLink,
    ScopedJoinPreviewStatus, ScopedJoinPreviewer, ScopedPreviewDial,
};
pub use scoped_room::{ScopedSpaceSoundAdded, ScopedSpaceSoundSummary};
pub use scoped_room::{ScopedVoiceCallFull, ScopedVoiceCallNotice, ScopedVoiceCallStatus};
pub use scoped_room::{SpaceRelayTrust, canonical_space_relays};
pub use scoped_session_priorities::{
    ScopedSessionNotificationLevel, ScopedSessionPriorityChannel, ScopedSessionPriorityChannelMute,
    ScopedSessionPriorityChoice, ScopedSessionPriorityChoiceDelta, ScopedSessionPriorityError,
    ScopedSessionPrioritySpaceMute, ScopedSessionPriorityUpdate,
};
pub use search::{AuthoredProfileCard, KnownProfile, ProfileSearchError, ProfileSearchUseCases};
pub use seeder_budget::{
    SEEDER_DOWNLOAD_BYTES_PER_SECOND, SEEDER_SESSIONS, SEEDER_START_QUIET,
    SEEDER_UPLOAD_BYTES_PER_SECOND, SeederBudget, SeederPause, SharedRate,
};
pub use seeder_runtime::{SeederRuntime, SeederRuntimeConfig, SeederRuntimeError};
pub use shared_content::{
    MAX_SHARED_CONTENT_PAGE, MAX_SHARED_CONTENT_SCAN, ScopedSharedContentPage, ScopedSharedEntry,
    ScopedSharedItem, SharedContentError, SharedContentKind, scoped_channel_shared_content,
};
pub use short_codes::{
    BOT_ADD_CODE_LIFETIME_MS, BotAddCode, FRIEND_CODE_LIFETIME_MS, FRIEND_CODE_RENEW_BEFORE_MS,
    MAX_SPACE_CODES, ResolvedShortCode, SHORT_CODE_REPUBLISH_EVERY, SharedSpaceShort,
    ShortCodeRepublishReport, ShortCodeUseError, ShortCodes, SpaceShortCode,
    SpaceShortCodeLifetime, spawn_short_code_republisher,
};
pub use state_invalidation::{
    BoundedInvalidationScopes, MAX_STATE_INVALIDATION_SCOPES, StateInvalidation,
    StateInvalidationPublishError, StateInvalidationScope,
};
pub use store_work::run_store_work;

pub(crate) fn canonical_governance_set_matches(
    expected: &[hub_core::governance::GovernanceEnvelope],
    actual: &[hub_core::governance::GovernanceEnvelope],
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

type FriendRequestLockKey = (
    hub_core::ids::AccountId,
    hub_core::ids::AccountId,
    hub_core::ids::DeviceId,
    u32,
);
type FriendRequestLocks = Mutex<BTreeMap<FriendRequestLockKey, Weak<Mutex<()>>>>;

/// The least time between two forced account-authority re-reads, whichever callers ask: the
/// account-sync sibling wake spacing, so a repeating sibling cannot make this device publish
/// back to back.
pub(crate) const AUTHORITY_REFRESH_WAKE_SPACING: std::time::Duration =
    std::time::Duration::from_secs(5);

/// Whether `spacing` elapsed since `last`, or nothing has woken yet.
pub(crate) fn wake_spacing_elapsed(
    last: Option<tokio::time::Instant>,
    now: tokio::time::Instant,
    spacing: std::time::Duration,
) -> bool {
    last.is_none_or(|last| now.saturating_duration_since(last) >= spacing)
}

pub struct HubApp {
    store: Arc<Store>,
    /// PRIV-5: this account's endpoint keeps unchanged address-record timestamps.
    coarse_address_timestamps: Arc<std::sync::atomic::AtomicBool>,
    /// Explicit installed/user-approved service trust, replaced by the settings owner.
    mailbox_catalog: Mutex<mailbox::configuration::MailboxConfiguration>,
    mailbox_resources: mailbox::resources::AccountResourceRegistry,
    mailbox_signup: Arc<mailbox::progress::MailboxSignupStatus>,
    mailbox_acquisition: mailbox::acquisition::AcquisitionCoordinator,
    mailbox_control: mailbox::requests::ControlCoordinator,
    mailbox_foreground: std::sync::atomic::AtomicBool,
    /// A phone app is suspended: the Space session runtime keeps the reduced background
    /// profile until it resumes.
    mobile_background: std::sync::atomic::AtomicBool,
    /// FT-08: the background window holding the phone's running file transfers.
    background_transfers: Arc<background_transfer::BackgroundTransfers>,
    #[cfg(test)]
    request_admission_preparations: std::sync::atomic::AtomicUsize,
    mailbox_request_sender: mailbox::requests::RequestSendCoordinator,
    account_authority: Arc<Mutex<BTreeMap<hub_core::ids::AccountId, AccountAuthorityState>>>,
    document_recovery_validations: Mutex<BTreeMap<hub_store::DocumentRecoveryCursor, u64>>,
    local_device_route_operations: Mutex<()>,
    document_owners: Arc<sync::DocumentOwners>,
    document_cache: Arc<sync::VerifiedDocumentCache>,
    document_cpu_lane: Arc<sync::cpu_lane::DocumentCpuLane>,
    /// DM typing authority work: one running, one waiting, apart from account sync.
    typing_cpu_lane: Arc<sync::cpu_lane::DocumentCpuLane>,
    room_owners: sync::RoomOwners,
    delivery_locks: Mutex<BTreeMap<hub_core::ids::DeliveryId, Weak<tokio::sync::Mutex<()>>>>,
    friend_request_locks: FriendRequestLocks,
    friend_request_admission_locks: friend_ingress::FriendRequestAdmissionLocks,
    /// AP-1: one ending of standing friendships at a time, so the explicit block or unfriend and
    /// the owed removal after an applied view never both author a removal of one friendship.
    /// For a blocked peer whose evidence load found no standing friendship, the sorted head ids
    /// it saw: the next pass skips its evidence load until a lane gains an event. Memory only.
    friendship_endings:
        Mutex<BTreeMap<hub_core::ids::AccountId, Vec<hub_core::ids::RelationshipEventId>>>,
    /// Backlog item 7h: who may send this account a friend request, and the work asked of
    /// strangers.
    friend_request_policy: friend_request_policy::FriendRequestPolicyState,
    relationship_delivery: RelationshipDeliveryCoordinator,
    relationship_publication_owners:
        relationship_publication_runtime::RelationshipPublicationOwnerRegistry,
    relationship_publication_wakes:
        Arc<relationship_publication_runtime::RelationshipPublicationWakeRegistry>,
    relationship_publication_settlement:
        relationship_publication_settlement::RelationshipPublicationSettlement,
    /// F8: markers the publication runtime left waiting for peer governance, per account. In
    /// memory only; the runtime clears a marker's entry when it completes or ends.
    network_waiting_publications:
        Mutex<BTreeMap<hub_core::ids::AccountId, BTreeSet<hub_core::ids::PacketId>>>,
    /// Test round #32/#43: the relationship documents account sync skips, and when it retries.
    relationship_sync_failures: account_sync::RelationshipSyncFailures,
    /// Each sibling route's last clean catalog adoption: its catalog and the local evidence
    /// revision then (code review app-sync-dm #6).
    /// When an unverifiable mailbox copy last woke account sync (code review app-sync-dm #13).
    unverified_copy_wake: Mutex<Option<tokio::time::Instant>>,
    /// When this device last re-read the account authority because a sibling named one it did
    /// not hold ([`Self::wake_authority_refresh`]).
    authority_refresh_wake: Mutex<Option<tokio::time::Instant>>,
    /// When an unverified ingress request last forced an authority re-read
    /// ([`Self::wake_authority_refresh_for_unverified_copy`]).
    unverified_authority_wake: Mutex<Option<tokio::time::Instant>>,
    #[expect(
        clippy::type_complexity,
        reason = "Each account/device generation owns an exact adopted catalog and local revision."
    )]
    catalog_adoptions: Mutex<
        BTreeMap<
            (hub_core::ids::AccountId, hub_core::ids::DeviceId, u32),
            (hub_core::ids::CatalogId, u64),
        >,
    >,
    /// Per sibling route: (the catalog id last verified from that sibling, this device's own
    /// catalog id at the end of that pass). P-1.
    #[expect(
        clippy::type_complexity,
        reason = "Each account/device generation owns its last verified remote and local catalog id."
    )]
    catalog_memos: Mutex<
        BTreeMap<
            (hub_core::ids::AccountId, hub_core::ids::DeviceId, u32),
            (hub_core::ids::CatalogId, hub_core::ids::CatalogId),
        >,
    >,
    /// Test round #32: answering an accepted friend's new request ([`friend_resync`]).
    friend_resync: friend_resync::FriendResyncState,
    /// LOW-5 (TH-32): each inbound protocol's work permits.
    responder_work: responder_work::ResponderWork,
    /// M20: what this account's served sticker pack manifests name, kept between requests.
    sticker_pack_index: Arc<sticker_pack_net::StickerPackIndex>,
    /// "My sounds": the library clips this device serves, set whenever it reads the library.
    personal_sound_index: Arc<personal_sounds::PersonalSoundIndex>,
    /// Each DM conversation's reusable sticker attachments by sticker id.
    pub(crate) dm_sticker_reuse: Arc<sticker_reuse::DmStickerReuseIndex>,
    /// Each Space channel and key epoch's reusable sticker attachments.
    pub(crate) scoped_sticker_reuse: sticker_reuse::ScopedStickerReuseIndex,
    delivery_retry_wakes: delivery_retry_runtime::DeliveryRetryWakeRegistry,
    /// Report A: the peer devices a dial just failed to reach, which wait for their mailbox copy.
    unreachable_devices: delivery_retry::unreachable_devices::UnreachableDevices,
    network_route_changes: network_route_changes::NetworkRouteChanges,
    action_slots: Arc<action_limits::ActionSlots>,
    account_restore: account_restore::AccountRestoreState,
    friend_recovery_hints: account_restore::friends::FriendRecoveryHints,
    /// #34: this account's devices' declared labels and last-run times ([`own_devices`]).
    own_devices: own_devices::OwnDevicesState,
    /// Pending declaration-cache refreshes shared with document-sync workers.
    own_devices_refresh: Arc<own_devices::OwnDevicesRefreshState>,
    sibling_wake: sibling_wake::WakeState,
    /// A-12: the friend packet connections every delivery attempt reuses, one
    /// per peer device while a conversation is active; the network that stops
    /// their endpoint closes them (`AccountProtocolServer::shutdown`).
    friend_packet_connections: hub_net::ConnectionPool,
    /// P7 5.4: the blob connections an account's fetches reuse, one per holder
    /// endpoint, idle-closed; Space and DM fetches share it.
    blob_connections: hub_net::BlobConnectionPool,
    dm_typing: Arc<dm_typing::DmTypingRegistry>,
    dm_poke: Arc<dm_poke::DmPokeRegistry>,
    dm_poke_mutes: dm_poke::DmPokeMutes,
    /// Per-endpoint and per-account live-notice budgets shared across authority swaps.
    live_notices: friend_packet_ingress::LiveNoticeIngress,
    #[cfg(test)]
    live_sender_checks: std::sync::atomic::AtomicUsize,
    /// Test round 0.0.1 #3: each friend's last direct answer ([`direct_contacts`]).
    direct_contacts: direct_contacts::DirectContacts,
    /// Test round 0.0.1 #58: the queue of the worker that asks friends for missing profile
    /// cards ([`profile_card_asks`]).
    profile_card_asks: profile_card_asks::ProfileCardAsks,
    /// #181: friends' devices this device does not hold yet, for the manifest refresh runtime
    /// to pull their accounts' authority from ([`manifest_refresh_runtime::ContactDeviceHints`]).
    contact_device_hints: Arc<manifest_refresh_runtime::ContactDeviceHints>,
    content_lifecycle: Arc<content_lifecycle::ContentLifecycle>,
    account_backup_operations: Mutex<()>,
    /// Wakes the backup-buddy meetings when trust or this account's own backup changes.
    backup_buddy_wake: tokio::sync::Notify,
    friend_backup_policy: std::sync::Mutex<account_backup_buddies::FriendBackupPolicy>,
    friend_backup_idle: std::sync::Condvar,
    /// The trust sequence a holder reported ours was below, until a local statement passes it.
    backup_trust_floors: Mutex<
        std::collections::BTreeMap<(hub_core::ids::AccountId, hub_core::ids::AccountId), u64>,
    >,
    /// The last automatic trust renewal per peer, so a remote reply cannot drive root work.
    backup_trust_renewals: Mutex<
        std::collections::BTreeMap<(hub_core::ids::AccountId, hub_core::ids::AccountId), u64>,
    >,
    physical_blob_operations: tokio::sync::Mutex<()>,
    content_reconciliation_owner: tokio::sync::Mutex<()>,
    content_reconciliation_wake: tokio::sync::Notify,
    physical_gc_recovery_cursor: Mutex<Option<hub_store::PhysicalBlobKey>>,
    /// Decision 2026-10-24: the cache limits held as copies arrive.
    content_custody_arrivals: content_resource_policy::CustodyArrivals,
    /// R6-I-06: the channels whose cards showed each file available.
    content_custody_shown: content_resource_policy::ShownCopies,
    dm_attachment_audience_owner: Mutex<std::sync::Weak<dm_attachment_audience::DmServeContext>>,
    dm_pin_cleanup_requested: std::sync::atomic::AtomicBool,
    /// Wakes DM attachment maintenance for a [`Self::request_dm_pin_cleanup`].
    dm_pin_cleanup_wake: tokio::sync::Notify,
    /// Where each DM file's next fetch resumes among the devices that may hold it.
    dm_fetch_rotations: dm_attachments::FetchRotations,
    /// The host's rule for automatic downloads in direct messages.
    dm_automatic_downloads: dm_attachment_retries::DmAutomaticDownloads,
    /// Test 0.0.1 #10: the attachment downloads running now, for their progress.
    attachment_downloads: attachment_downloads::AttachmentDownloads,
    /// Numbers the attachment downloads a person asked for; an automatic fetch
    /// waiting for a neighbour stands aside when one arrives.
    manual_attachment_fetches: Arc<scoped_attachment_fetch::ManualAttachmentFetches>,
    /// Audit BE-03: an own attachment upload may lack its pin, so the next
    /// content maintenance pass runs `repair_scoped_attachment_pins`. Set at
    /// start and by a pin failure after an attachment send committed.
    scoped_pin_repair_requested: std::sync::atomic::AtomicBool,
    state_invalidations: Arc<state_invalidation::StateInvalidationPublisher>,
    scoped_room_runtime: scoped_room::registry::ScopedRoomRuntime,
    device_connection_observations:
        Arc<device_connection_observations::DeviceConnectionObservations>,
    voice_devices: audio_runtime::VoiceDeviceClaims,
    /// Soundboard: the default pack the host registers and the decoded Space
    /// clips every call plays from.
    soundboard_clips: Arc<audio_runtime::SoundboardClips>,
    /// Plan slice V5b: this device's voice links and the media attached to
    /// its voice channel.
    scoped_voice_links: scoped_room::ScopedVoiceLinks,
    /// Note 33, S7r2: this device's app room live session.
    scoped_app_realtime: scoped_room::ScopedAppRealtime,
    /// DM voice calls and the one-call slot (`docs/design/dm-calls.md`).
    dm_calls: dm_call::DmCallRuntime,
    /// US-03: per-contact pacing of live DM ingress.
    live_dm_rate: live_dm_rate::LiveDmRate,
    /// #182: a per-contact flood guard in front of friend history requests.
    dm_history_share_rate: dm_history_share::DmHistoryShareRate,
    /// #182: the share grants this device serves right now, one session each.
    dm_history_share_sessions: Mutex<
        std::collections::BTreeSet<(hub_core::ids::AccountId, hub_core::ids::AccountId, [u8; 16])>,
    >,
    dm_history_sessions: dm_history::SessionAdmission,
    /// P-SIBLING-MAILBOX-CARRIER: per sibling, how far it holds this device's DM history log, as
    /// live sessions prove; the carrier slots a mailbox copy only to the siblings that lack a row.
    dm_sibling_confirmations: dm_history::SiblingConfirmations,
    /// Bumped when a sibling of the local account showed it holds account state this device
    /// can only take by pulling (`HubApp::wake_account_sync_from_sibling`); the account sync
    /// runtime pulls from every sibling at once. A counter on a watch channel, so a burst
    /// coalesces.
    account_sync_wakes: tokio::sync::watch::Sender<u64>,
    /// Bumped when a sibling named account authority this device does not hold
    /// (`HubApp::wake_authority_refresh`); route publication re-reads the account authority
    /// record instead of waiting for its refresh horizon.
    authority_refresh_wakes: tokio::sync::watch::Sender<u64>,
    /// T13: screen sharing in the call this device is in
    /// (`docs/design/screen-share.md`).
    screen_share_runtime: audio_runtime::ScreenShareRuntime,
    /// Plan slice S47: per account, the gate its stale account view is
    /// rebuilt behind, so concurrent readers share one rebuild
    /// ([`Self::current_account_view`]).
    account_view_refreshes: Mutex<
        BTreeMap<hub_core::ids::AccountId, Arc<account_view_publication::AccountViewRefresh>>,
    >,
    /// P-ACCOUNT-LOG AL6: per account, the evidence revision at which the last checkpoint
    /// maintenance pass found nothing to do; a pass at the same revision returns at once.
    account_maintenance_idle: Mutex<BTreeMap<hub_core::ids::AccountId, u64>>,
    /// P-ACCOUNT-LOG AL6: per account, the account-core generation this device writes to and
    /// the evidence revision it was found at ([`Self::account_core_target_generation`]).
    account_core_targets: Mutex<BTreeMap<hub_core::ids::AccountId, (u64, u32)>>,
    /// Per account, its last published view's profile operation and that profile's facts beside
    /// the stored view: its banner, automated flag, command list and poke opt-in.
    profile_facts: Mutex<account_view_publication::ProfileFactsByAccount>,
    /// 0.0.1 test #117: per account, the last source its projection read, which serves while its
    /// view can be neither rebuilt nor folded (`HubApp::project_account`).
    last_projection_sources: Mutex<account_projection::LastProjectionSources>,
    profile_avatar_refs: Mutex<
        BTreeMap<
            hub_core::ids::AccountId,
            (
                hub_core::ids::OperationId,
                Option<hub_core::profile_avatar::ProfileAvatarBlobRef>,
            ),
        >,
    >,
    /// R-SYNC-3: the targets peer-governance summaries name, by closure.
    summary_targets: device_catalog::SummaryTargetCache,
    /// Plan slice FF1: the short codes this device shares, read from disk
    /// once.
    short_codes: short_codes::ShortCodeState,
    /// "Add a bot": the running bot host's inbox, when one is open.
    bot_add_sender: Mutex<Option<tokio::sync::mpsc::UnboundedSender<bot_add::BotAddCall>>>,
    /// Test round 1, T30: the device vault the app password opened.
    app_password: app_password::AppPasswordState,
    /// A password unlock holds the root open for its restore grants and the
    /// mailbox resume, until the desktop releases it.
    unlock_root_held: std::sync::atomic::AtomicBool,
    /// R-STORE-3: the store checks that run after the open, on their own
    /// thread; stopped and joined when the app is dropped.
    store_audits: store_audits::DeferredStoreAudits,
    /// #37: this device's clock against our servers', for message stamps.
    message_clock: message_clock::MessageClock,
    /// Note 33, S3: an accepted mini app update reached the store or a sibling
    /// copy applied, so an open app view reads what is new.
    webxdc_updates: tokio::sync::broadcast::Sender<crate::webxdc::WebxdcUpdateNotice>,
    /// Bot owners: the received bot-owner packets (`bot_owner`).
    bot_owner_packets: tokio::sync::broadcast::Sender<crate::bot_owner::BotOwnerPacket>,
    /// Bot owners: this account's owner side.
    bot_owner: crate::bot_owner::OwnerBook,
    /// Note 33, S7: the mini app realtime channels this device joined.
    webxdc_realtime: webxdc_realtime::WebxdcRealtimeRegistry,
    /// Multi-account Seeder: set once, before any runtime starts, for an inactive account's
    /// app. It then authors no signed record ([`Self::serving_only`]).
    serving_only: std::sync::atomic::AtomicBool,
    /// Test-only: how many rebuilds [`Self::current_account_view`] ran.
    #[cfg(test)]
    account_view_refresh_count: std::sync::atomic::AtomicU64,
    /// Test-only: how many times a reader that found another's account-view rebuild in flight
    /// read the stored view again ([`Self::current_account_view_within`]).
    #[cfg(test)]
    account_view_wait_reads: std::sync::atomic::AtomicU64,
}

struct AccountAuthorityState {
    owner: sync::AccountAuthorityOwner,
    authority: Arc<CurrentManifestAuthority>,
}

/// The same live authority map is used by async callers and owned CPU jobs.
/// Schema/cache reuse never replaces before/owner/peer/after-frontier fences.
pub(crate) fn validated_sync_frontier_shared(
    store: &Store,
    owners: &Mutex<BTreeMap<hub_core::ids::AccountId, AccountAuthorityState>>,
    context: &sync::AuthorizedPeerContext,
) -> Result<hub_store::PeerCommitAuthority, SyncAuthorityStateError> {
    let account_id = context.account_id();
    let before = store.governance().persisted_frontier_token(account_id)?;
    let active = {
        let mut owners = owners
            .lock()
            .map_err(|_| SyncAuthorityStateError::Unavailable)?;
        let state = owners
            .get_mut(&account_id)
            .ok_or(SyncAuthorityStateError::AccountNotInstalled)?;
        state.owner.ensure_durable_frontier(&before)?;
        state.owner.revalidate(context)?;
        state.owner.active_devices()
    };
    if store.governance().persisted_frontier_token(account_id)? != before {
        return Err(sync::AuthorizedPeerError::DurableGovernanceChanged.into());
    }
    // The commit retires peer states of device generations outside this frontier's manifest.
    Ok(hub_store::PeerCommitAuthority::new(before)?.with_active_devices(active)?)
}

impl HubApp {
    /// PRIV-5: whether this account's endpoint keeps an unchanged address
    /// record's signed timestamp instead of republishing it as new.
    pub fn set_coarse_address_timestamps(&self, coarse: bool) {
        self.coarse_address_timestamps
            .store(coarse, std::sync::atomic::Ordering::Relaxed);
    }

    /// Whether this account's endpoint keeps unchanged address-record timestamps.
    #[must_use]
    pub fn coarse_address_timestamps(&self) -> bool {
        self.coarse_address_timestamps
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    pub(crate) fn coarse_address_timestamps_handle(&self) -> Arc<std::sync::atomic::AtomicBool> {
        Arc::clone(&self.coarse_address_timestamps)
    }

    /// A person asked for an attachment download: an automatic fetch waiting
    /// for a neighbour stops waiting, so the person's slot is not held.
    pub fn note_manual_attachment_fetch(&self) {
        self.manual_attachment_fetches.note();
    }

    /// How many manual attachment fetches have been asked for so far.
    pub(crate) fn manual_attachment_fetch_epoch(&self) -> u64 {
        self.manual_attachment_fetches.epoch()
    }

    /// P7 5.4: the blob connections this app's fetches reuse.
    pub(crate) fn blob_connection_pool(&self) -> &hub_net::BlobConnectionPool {
        &self.blob_connections
    }

    pub fn open(data_dir: Option<&Path>) -> StoreResult<Self> {
        Self::open_with_compaction(data_dir, None)
    }

    /// Opens with optional exclusive startup optimization, before any app service starts.
    pub fn open_with_compaction(
        data_dir: Option<&Path>,
        progress: Option<&dyn Fn(bool)>,
    ) -> StoreResult<Self> {
        let store = Store::open_with_compaction(data_dir, progress)?;
        // CLK-A20: the time our servers last agreed had passed, kept from an earlier run, is a
        // floor no clock reading goes below.
        message_clock::load_time_floor(
            hub_core::time::time_floor(),
            store.data_dir(),
            hub_core::time::system_clock_ms(),
        );
        // A crash between the two files of an app-password re-seal is finished
        // here, before any vault status is read (SEC-2).
        if let Err(error) = app_password::finish_pending_vault_reseal(&store) {
            tracing::warn!(?error, "a pending vault re-seal was not finished");
        }
        // No peer-governance refresh is in flight before the app starts; a marker left by a
        // crash would otherwise keep that contact fail-closed with no expiry.
        match store.peer_governance_refresh().abort_leftover() {
            Ok(cleanup) => {
                if cleanup.aborted != 0 {
                    tracing::info!(
                        aborted = cleanup.aborted,
                        "startup: aborted leftover authority refreshes"
                    );
                }
                if cleanup.skipped != 0 {
                    tracing::warn!(
                        skipped = cleanup.skipped,
                        "startup: leftover authority refreshes that could not be read or aborted                          stay fail-closed"
                    );
                }
            }
            Err(error) => {
                tracing::warn!(?error, "startup: leftover authority refresh cleanup failed");
            }
        }
        // A crash between an off-lock rotation's bundle staging and its listing, or between a
        // listing and the deletion of what it pushed out, leaves parts no line lists; no
        // rotation is staging before the app starts.
        match store.reclaim_unlisted_room_scoped_key_bundle_parts() {
            Ok(0) => {}
            Ok(reclaimed) => {
                tracing::info!(reclaimed, "startup: reclaimed unlisted key bundle parts")
            }
            Err(error) => tracing::warn!(
                ?error,
                "startup: unlisted key bundle parts were not reclaimed"
            ),
        }
        let app = Self::from_shared_store(Arc::new(store));
        // A crash mid photo write leaves a staging copy; publish or remove it (ADR 0067).
        profile_photo::clean_profile_photo_staging(&app);
        // The checks whose cost grows with history run after the open; startup never waits.
        app.store_audits.start(&app.store);
        Ok(app)
    }

    fn from_shared_store(store: Arc<Store>) -> Self {
        let mailbox_acquisition = mailbox::acquisition::AcquisitionCoordinator::new();
        let mailbox_resources = mailbox::resources::AccountResourceRegistry::new(&store);
        Self {
            store,
            coarse_address_timestamps: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            account_authority: Arc::new(Mutex::new(BTreeMap::new())),
            document_recovery_validations: Mutex::new(BTreeMap::new()),
            local_device_route_operations: Mutex::new(()),
            document_owners: Arc::new(sync::DocumentOwners::default()),
            document_cache: Arc::new(sync::VerifiedDocumentCache::default()),
            document_cpu_lane: Arc::new(sync::cpu_lane::DocumentCpuLane::default()),
            typing_cpu_lane: Arc::new(sync::cpu_lane::DocumentCpuLane::with_capacity(1, 1)),
            room_owners: sync::RoomOwners::default(),
            delivery_locks: Mutex::new(BTreeMap::new()),
            friend_request_locks: Mutex::new(BTreeMap::new()),
            friend_request_admission_locks: friend_ingress::FriendRequestAdmissionLocks::default(),
            friendship_endings: Mutex::new(BTreeMap::new()),
            friend_request_policy: friend_request_policy::FriendRequestPolicyState::default(),
            relationship_delivery: RelationshipDeliveryCoordinator::default(),
            relationship_publication_owners:
                relationship_publication_runtime::RelationshipPublicationOwnerRegistry::default(),
            relationship_publication_wakes: Arc::new(
                relationship_publication_runtime::RelationshipPublicationWakeRegistry::default(),
            ),
            relationship_publication_settlement: Default::default(),
            network_waiting_publications: Mutex::new(BTreeMap::new()),
            relationship_sync_failures: Default::default(),
            catalog_adoptions: Mutex::new(BTreeMap::new()),
            catalog_memos: Mutex::new(BTreeMap::new()),
            unverified_copy_wake: Mutex::new(None),
            authority_refresh_wake: Mutex::new(None),
            unverified_authority_wake: Mutex::new(None),
            friend_resync: Default::default(),
            responder_work: Default::default(),
            sticker_pack_index: Arc::default(),
            personal_sound_index: Arc::default(),
            dm_sticker_reuse: Arc::default(),
            scoped_sticker_reuse: sticker_reuse::ScopedStickerReuseIndex::default(),
            delivery_retry_wakes: delivery_retry_runtime::DeliveryRetryWakeRegistry::new(),
            unreachable_devices: Default::default(),
            network_route_changes: network_route_changes::NetworkRouteChanges::default(),
            action_slots: Arc::new(action_limits::ActionSlots::default()),
            account_restore: account_restore::AccountRestoreState::default(),
            friend_recovery_hints: account_restore::friends::FriendRecoveryHints::default(),
            own_devices: own_devices::OwnDevicesState::default(),
            own_devices_refresh: Arc::new(own_devices::OwnDevicesRefreshState::default()),
            sibling_wake: Default::default(),
            friend_packet_connections: hub_net::ConnectionPool::default(),
            blob_connections: hub_net::BlobConnectionPool::default(),
            dm_typing: Arc::new(dm_typing::DmTypingRegistry::default()),
            dm_poke: Arc::new(dm_poke::DmPokeRegistry::default()),
            dm_poke_mutes: Default::default(),
            live_notices: Default::default(),
            #[cfg(test)]
            live_sender_checks: Default::default(),
            direct_contacts: Default::default(),
            profile_card_asks: Default::default(),
            contact_device_hints: Default::default(),
            content_lifecycle: content_lifecycle::ContentLifecycle::new(),
            account_backup_operations: Mutex::new(()),
            backup_buddy_wake: tokio::sync::Notify::new(),
            friend_backup_policy: std::sync::Mutex::default(),
            friend_backup_idle: std::sync::Condvar::new(),
            backup_trust_floors: Mutex::new(std::collections::BTreeMap::new()),
            backup_trust_renewals: Mutex::new(std::collections::BTreeMap::new()),
            physical_blob_operations: tokio::sync::Mutex::new(()),
            content_reconciliation_owner: tokio::sync::Mutex::new(()),
            content_reconciliation_wake: tokio::sync::Notify::new(),
            physical_gc_recovery_cursor: Mutex::new(None),
            content_custody_arrivals: Default::default(),
            content_custody_shown: Default::default(),
            dm_attachment_audience_owner: Mutex::new(std::sync::Weak::new()),
            dm_pin_cleanup_requested: std::sync::atomic::AtomicBool::new(true),
            dm_pin_cleanup_wake: tokio::sync::Notify::new(),
            dm_fetch_rotations: dm_attachments::FetchRotations::default(),
            dm_automatic_downloads: dm_attachment_retries::DmAutomaticDownloads::default(),
            attachment_downloads: attachment_downloads::AttachmentDownloads::default(),
            manual_attachment_fetches: Arc::new(
                scoped_attachment_fetch::ManualAttachmentFetches::default(),
            ),
            scoped_pin_repair_requested: std::sync::atomic::AtomicBool::new(true),
            state_invalidations: Arc::new(state_invalidation::StateInvalidationPublisher::new()),
            scoped_room_runtime: scoped_room::registry::ScopedRoomRuntime::default(),
            device_connection_observations: Arc::new(
                device_connection_observations::DeviceConnectionObservations::default(),
            ),
            voice_devices: audio_runtime::VoiceDeviceClaims::default(),
            soundboard_clips: Arc::default(),
            scoped_voice_links: scoped_room::ScopedVoiceLinks::default(),
            scoped_app_realtime: scoped_room::ScopedAppRealtime::default(),
            dm_calls: dm_call::DmCallRuntime::default(),
            live_dm_rate: live_dm_rate::LiveDmRate::default(),
            dm_history_share_rate: dm_history_share::DmHistoryShareRate::default(),
            dm_history_share_sessions: Mutex::default(),
            dm_history_sessions: dm_history::SessionAdmission::default(),
            dm_sibling_confirmations: dm_history::SiblingConfirmations::default(),
            account_sync_wakes: tokio::sync::watch::Sender::new(0),
            authority_refresh_wakes: tokio::sync::watch::Sender::new(0),
            screen_share_runtime: audio_runtime::ScreenShareRuntime::default(),
            account_view_refreshes: Mutex::new(BTreeMap::new()),
            account_maintenance_idle: Mutex::new(BTreeMap::new()),
            account_core_targets: Mutex::new(BTreeMap::new()),
            profile_facts: Mutex::new(BTreeMap::new()),
            last_projection_sources: Mutex::new(BTreeMap::new()),
            profile_avatar_refs: Mutex::new(BTreeMap::new()),
            summary_targets: device_catalog::SummaryTargetCache::default(),
            mailbox_catalog: Mutex::new(Default::default()),
            mailbox_resources,
            mailbox_signup: Arc::new(mailbox::progress::MailboxSignupStatus::default()),
            mailbox_foreground: std::sync::atomic::AtomicBool::new(true),
            mobile_background: std::sync::atomic::AtomicBool::new(false),
            background_transfers: Arc::new(background_transfer::BackgroundTransfers::default()),
            #[cfg(test)]
            request_admission_preparations: std::sync::atomic::AtomicUsize::new(0),
            mailbox_control: mailbox::requests::ControlCoordinator::new(
                mailbox_acquisition.clone(),
            ),
            mailbox_acquisition,
            mailbox_request_sender: mailbox::requests::RequestSendCoordinator::default(),
            short_codes: short_codes::ShortCodeState::default(),
            bot_add_sender: Mutex::new(None),
            app_password: app_password::AppPasswordState::default(),
            unlock_root_held: std::sync::atomic::AtomicBool::new(false),
            store_audits: store_audits::DeferredStoreAudits::default(),
            message_clock: message_clock::MessageClock::default(),
            webxdc_updates: tokio::sync::broadcast::channel(crate::webxdc::WEBXDC_UPDATE_NOTICES).0,
            bot_owner_packets: tokio::sync::broadcast::channel(
                crate::bot_owner::BOT_OWNER_PACKET_BACKLOG,
            )
            .0,
            bot_owner: crate::bot_owner::OwnerBook::default(),
            webxdc_realtime: webxdc_realtime::WebxdcRealtimeRegistry::default(),
            serving_only: std::sync::atomic::AtomicBool::new(false),
            #[cfg(test)]
            account_view_refresh_count: std::sync::atomic::AtomicU64::new(0),
            #[cfg(test)]
            account_view_wait_reads: std::sync::atomic::AtomicU64::new(0),
        }
    }

    pub fn wake_content_reconciliation(&self) {
        self.content_reconciliation_wake.notify_one();
    }

    pub(crate) async fn acquire_physical_blob_operation(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.physical_blob_operations.lock().await
    }

    /// Admits one operation that may retain content storage or plaintext staging ownership.
    pub fn begin_content_operation(&self) -> Result<ContentOperationLease, ContentAdmissionError> {
        self.content_lifecycle.begin()
    }

    /// Permanently closes managed content admission for this application instance.
    pub fn close_content_operations(&self) {
        self.content_lifecycle.close();
    }

    /// Waits until every pre-close content lease, including worker-owned clones, is released.
    pub async fn wait_for_content_operations(&self, deadline: tokio::time::Instant) -> bool {
        self.content_lifecycle.wait_for_drain(deadline).await
    }

    #[must_use]
    pub fn reconcile_direct_message_attachment_pins(
        &self,
        device: &hub_crypto::DeviceKeyBundle,
        account_id: hub_core::ids::AccountId,
        now_ms: u64,
    ) -> usize {
        let _ = self
            .store()
            .content_pins()
            .request_dm_pin_repair(account_id);
        let _ = crate::dm_pin_reconciliation::repair_page(self, account_id);
        // The maintenance runtime runs what this one page leaves to its end.
        self.dm_pin_cleanup_wake.notify_one();
        crate::dm_pin_reconciliation::maybe_reconcile(self, device, account_id, now_ms, true, false)
            .map_or(0, |reconciled| reconciled.removed)
    }

    /// B3/B10: the window went to the tray with nothing live: the clean images and the parsed
    /// account documents go, to be rebuilt on the next view or read.
    pub fn release_idle_caches(&self) {
        clean_image::clean_image_cache().clear();
        self.document_cache.clear();
    }

    /// A DM went away: its files may have lost their last reference. DM attachment maintenance
    /// reconciles the pins on this wake (code review app-sync-dm #11).
    pub(crate) fn request_dm_pin_cleanup(&self) {
        // A text-only deletion enqueues no hashes and wakes no file maintenance.
        if !self
            .store()
            .content_pins()
            .dm_cleanup_pending()
            .unwrap_or(true)
        {
            return;
        }
        self.dm_pin_cleanup_requested
            .store(true, std::sync::atomic::Ordering::Release);
        self.dm_pin_cleanup_wake.notify_one();
    }

    pub(crate) async fn dm_pin_cleanup_requested(&self) {
        self.dm_pin_cleanup_wake.notified().await;
    }

    /// A pending delivery became terminal (receipt or cancel). A settled file delivery may have
    /// written a dirty DM-cleanup row, so ask maintenance to check it; the read finds nothing
    /// for a text-only delivery.
    pub(crate) fn dm_delivery_settled(&self, _delivery_id: hub_core::ids::DeliveryId) {
        // P5: a settled file delivery writes its dirty row in a store path that cannot wake the
        // runtime. The pending check is one read and wakes nothing when there is no work.
        self.request_dm_pin_cleanup();
    }

    pub fn subscribe_state_invalidations(
        &self,
    ) -> tokio::sync::broadcast::Receiver<StateInvalidation> {
        self.state_invalidations.subscribe()
    }

    /// Publishes `scopes` for `account_id`. An `AccountProjection` scope
    /// first marks the Space blocks stale (plan slice S40, `scoped_room`'s
    /// `blocks`), so whoever it wakes reads them anew.
    pub(crate) fn publish_state_invalidation(
        &self,
        account_id: hub_core::ids::AccountId,
        scopes: impl IntoIterator<Item = StateInvalidationScope>,
    ) -> Result<StateInvalidation, StateInvalidationPublishError> {
        let mut scopes: Vec<StateInvalidationScope> = scopes.into_iter().collect();
        if scopes.contains(&StateInvalidationScope::SpaceList)
            && !scopes.iter().any(|scope| {
                matches!(
                    scope,
                    StateInvalidationScope::Space { .. }
                        | StateInvalidationScope::SpaceMember { .. }
                        | StateInvalidationScope::SpaceRoles { .. }
                        | StateInvalidationScope::SpaceChannels { .. }
                        | StateInvalidationScope::SpaceModeration { .. }
                        | StateInvalidationScope::SpaceChannel { .. }
                        | StateInvalidationScope::SpaceDashboard { .. }
                )
            })
        {
            scopes.push(StateInvalidationScope::SpacesDashboard);
        }
        let generic_routes = scopes.contains(&StateInvalidationScope::NetworkRoutes);
        let removal_peers = scopes
            .iter()
            .filter_map(|scope| match scope {
                StateInvalidationScope::Delivery {
                    peer_account_id, ..
                } if self
                    .network_route_changes
                    .owns_removal(account_id, *peer_account_id) =>
                {
                    Some(*peer_account_id)
                }
                _ => None,
            })
            .collect::<BTreeSet<_>>();
        for peer in &removal_peers {
            self.network_route_changes.peer(account_id, *peer);
        }
        if !removal_peers.is_empty() && !generic_routes {
            scopes.push(StateInvalidationScope::NetworkRoutes);
        }
        if scopes.contains(&StateInvalidationScope::AccountProjection) {
            self.scoped_room_runtime.blocks().invalidate();
            dm_attachment_retries::contacts_changed(self, account_id);
            // A sibling's interests may have changed; the wake runtime refolds only then.
            self.sibling_wake.changed.notify_one();
        }
        // A room's role holders or member list changed: its cached waker index
        // still names the old roles, so drop it and rebuild from the store.
        for room_id in scopes.iter().filter_map(|scope| match scope {
            StateInvalidationScope::SpaceRoles { room_id }
            | StateInvalidationScope::SpaceMember { room_id, .. } => Some(*room_id),
            _ => None,
        }) {
            self.sibling_wake.space_wake_registration_rebuild(room_id);
        }
        if generic_routes {
            self.network_route_changes.unknown(account_id);
        }
        self.scoped_room_runtime.invalidate_dashboard(&scopes);
        self.state_invalidations.publish(account_id, scopes)
    }

    pub(crate) fn consume_outbox_receipt_apply_outcome(
        &self,
        outcome: &hub_store::OutboxReceiptApplyOutcome,
    ) {
        let hub_store::OutboxReceiptApplyOutcome::Applied { delivery, status } = outcome else {
            return;
        };
        if status.state != hub_store::OutboxState::Pending {
            self.dm_delivery_settled(delivery.delivery_id);
        }
        let _ = self.publish_state_invalidation(
            delivery.local_account_id,
            [StateInvalidationScope::Delivery {
                peer_account_id: delivery.peer_account_id,
                delivery_id: delivery.delivery_id,
            }],
        );
    }

    /// Wakes existing account projection and route-publication owners after a local change.
    pub fn notify_account_state_changed(&self, account_id: hub_core::ids::AccountId) {
        let _ = self.publish_state_invalidation(
            account_id,
            [
                StateInvalidationScope::AccountProjection,
                StateInvalidationScope::NetworkRoutes,
            ],
        );
    }

    pub(crate) fn notify_account_projection_changed(&self, account_id: hub_core::ids::AccountId) {
        let _ = self
            .publish_state_invalidation(account_id, [StateInvalidationScope::AccountProjection]);
    }

    /// A contact's profile card changed; desktop sees it as an account change, siblings do not
    /// wake for it (ACC-3).
    pub(crate) fn notify_contact_profiles_changed(&self, account_id: hub_core::ids::AccountId) {
        let _ =
            self.publish_state_invalidation(account_id, [StateInvalidationScope::ContactProfiles]);
    }

    pub(crate) fn notify_profile_photo_ready(&self, owner: hub_core::ids::AccountId) {
        if let Ok(Some(identity)) = self.store.local_identity() {
            let _ = self.publish_state_invalidation(
                identity.account_id(),
                [StateInvalidationScope::ProfilePhoto { account_id: owner }],
            );
        }
    }

    pub(crate) fn notify_dm_history_changed(&self, account_id: hub_core::ids::AccountId) {
        let _ = self.publish_state_invalidation(account_id, [StateInvalidationScope::DmHistory]);
    }

    /// A device claiming the local account showed it holds account state this device can
    /// only take by pulling: it asked under a manifest this device does not hold yet, or
    /// pushed a relationship lane this device holds no evidence for (P-SIBLING-SYNC). Account
    /// sync pulls from every sibling now instead of waiting out an idle or failure delay.
    /// A claim for another account wakes nothing; the runtime spaces the pulls a sibling
    /// wakes per route, so a peer repeating such requests cannot make it pull more often.
    pub(crate) fn wake_account_sync_from_sibling(&self, claimed_account: hub_core::ids::AccountId) {
        if matches!(
            self.store.local_identity(),
            Ok(Some(identity)) if identity.account_id() == claimed_account
        ) {
            self.account_sync_wakes
                .send_modify(|generation| *generation = generation.wrapping_add(1));
        }
    }

    /// [`Self::wake_account_sync_from_sibling`] for a mailbox copy naming an own manifest this
    /// device does not hold, so nothing about it is verified: at most once a minute. Its callers
    /// ask for a sync pull, not a publication, so it never forces the account authority re-read.
    pub(crate) fn wake_account_sync_for_unverified_copy(
        &self,
        claimed_account: hub_core::ids::AccountId,
    ) {
        const SPACING: std::time::Duration = std::time::Duration::from_secs(60);
        let now = tokio::time::Instant::now();
        {
            let mut last = self
                .unverified_copy_wake
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !wake_spacing_elapsed(*last, now, SPACING) {
                return;
            }
            *last = Some(now);
        }
        self.wake_account_sync_from_sibling(claimed_account);
    }

    /// [`Self::wake_authority_refresh`] for a request naming an own manifest this device does
    /// not hold, so nothing about it is verified: at most once a minute process-wide. Only the
    /// two authority ingress sites call it; the other unverified copies pull sync only.
    pub(crate) fn wake_authority_refresh_for_unverified_copy(
        &self,
        claimed_account: hub_core::ids::AccountId,
    ) {
        if !matches!(
            self.store.local_identity(),
            Ok(Some(identity)) if identity.account_id() == claimed_account
        ) {
            return;
        }
        const SPACING: std::time::Duration = std::time::Duration::from_secs(60);
        let now = tokio::time::Instant::now();
        {
            let mut last = self
                .unverified_authority_wake
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !wake_spacing_elapsed(*last, now, SPACING) {
                return;
            }
            *last = Some(now);
        }
        self.wake_authority_refresh(claimed_account);
    }

    /// A sibling named account authority this device does not hold. Its account authority record
    /// in the mailbox carries the device that published it, so route publication reads that
    /// record instead of waiting for its refresh horizon. A claim for another account wakes
    /// nothing.
    ///
    /// One spacing for every caller: a sibling that repeats the request, a route whose pass just
    /// failed, or an unverified copy can make this device re-read and publish at most once every
    /// [`AUTHORITY_REFRESH_WAKE_SPACING`] (twelve times a minute), whatever the request rate.
    pub(crate) fn wake_authority_refresh(&self, claimed_account: hub_core::ids::AccountId) {
        if !matches!(
            self.store.local_identity(),
            Ok(Some(identity)) if identity.account_id() == claimed_account
        ) {
            return;
        }
        let now = tokio::time::Instant::now();
        {
            let mut last = self
                .authority_refresh_wake
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !wake_spacing_elapsed(*last, now, AUTHORITY_REFRESH_WAKE_SPACING) {
                return;
            }
            *last = Some(now);
        }
        self.authority_refresh_wakes
            .send_modify(|generation| *generation = generation.wrapping_add(1));
    }

    pub(crate) fn subscribe_account_sync_wakes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.account_sync_wakes.subscribe()
    }

    pub(crate) fn subscribe_authority_refresh_wakes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.authority_refresh_wakes.subscribe()
    }

    /// A sibling route was just admitted from the account authority record. The running route
    /// plan predates it, so the next refresh rebuilds the whole plan instead of running the
    /// incremental pass that never learns a new sibling route. Kept in the pending-route store
    /// so the full plan clears it only after it succeeded.
    pub(crate) fn request_full_route_reconcile(&self, account: hub_core::ids::AccountId) {
        self.network_route_changes.request_full_reconcile(account);
        let _ = self.publish_state_invalidation(account, [StateInvalidationScope::NetworkRoutes]);
    }

    pub(crate) fn notify_dm_history_peer_ready(
        &self,
        account_id: hub_core::ids::AccountId,
        device_id: hub_core::ids::DeviceId,
        device_generation: u32,
    ) {
        let _ = self.publish_state_invalidation(
            account_id,
            [StateInvalidationScope::DmHistoryPeerReady {
                device_id,
                device_generation,
            }],
        );
    }

    /// Records `error` as this account's unowned relationship-publication failure, which the
    /// next publication runtime reports as its own degraded state; the host reads it back with
    /// [`Self::pending_relationship_publication_error`].
    /// F8: replaces the account's set of markers the publication runtime reported waiting for
    /// the network. In memory only.
    pub(crate) fn set_network_waiting_publications(
        &self,
        account_id: hub_core::ids::AccountId,
        packet_ids: BTreeSet<hub_core::ids::PacketId>,
    ) {
        let mut waiting = self
            .network_waiting_publications
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if packet_ids.is_empty() {
            waiting.remove(&account_id);
        } else {
            waiting.insert(account_id, packet_ids);
        }
    }

    /// F8: adds or removes one marker from the account's waiting set under one lock.
    pub(crate) fn note_network_waiting_publication(
        &self,
        account_id: hub_core::ids::AccountId,
        packet_id: hub_core::ids::PacketId,
        waiting: bool,
    ) {
        let mut waiting_map = self
            .network_waiting_publications
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let set = waiting_map.entry(account_id).or_default();
        if waiting {
            set.insert(packet_id);
        } else {
            set.remove(&packet_id);
        }
        if set.is_empty() {
            waiting_map.remove(&account_id);
        }
    }

    /// F8: the account's markers currently waiting for the network.
    pub(crate) fn network_waiting_publications(
        &self,
        account_id: hub_core::ids::AccountId,
    ) -> BTreeSet<hub_core::ids::PacketId> {
        self.network_waiting_publications
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&account_id)
            .cloned()
            .unwrap_or_default()
    }

    /// F9: one online governance refresh attempt for `peer_account` finished, successfully or
    /// not. A counted attempt bumps the durable completed-attempt count of every waiting marker
    /// for that peer, once per UTC day; on success the publication runtime is woken so a marker
    /// that can now proceed completes normally. The store work runs on the blocking pool.
    pub(crate) async fn note_peer_governance_refresh_attempt_finished(
        &self,
        account_id: hub_core::ids::AccountId,
        peer_account: hub_core::ids::AccountId,
        completed: bool,
        counted: bool,
    ) {
        if counted {
            let utc_day = hub_core::time::utc_day_number(hub_core::time::unix_now_ms_saturating());
            let store = self.shared_store();
            let recorded = tokio::task::spawn_blocking(move || {
                Self::record_peer_refresh_attempt(&store, account_id, peer_account, utc_day);
            })
            .await;
            if let Err(error) = recorded {
                tracing::warn!(
                    ?error,
                    "relationship publication: the blocking refresh-attempt task failed"
                );
            }
        }
        if completed {
            let _ = self.relationship_publication_wakes.signal_wake(account_id);
        }
    }

    /// F9: [`Self::note_peer_governance_refresh_attempt_finished`]'s store work, the fallback
    /// when a cancelled attempt is dropped rather than awaited.
    pub(crate) fn note_peer_governance_refresh_attempt_finished_now(
        &self,
        account_id: hub_core::ids::AccountId,
        peer_account: hub_core::ids::AccountId,
        completed: bool,
        counted: bool,
    ) {
        if counted {
            let utc_day = hub_core::time::utc_day_number(hub_core::time::unix_now_ms_saturating());
            Self::record_peer_refresh_attempt(self.store(), account_id, peer_account, utc_day);
        }
        if completed {
            let _ = self.relationship_publication_wakes.signal_wake(account_id);
        }
    }

    fn record_peer_refresh_attempt(
        store: &Store,
        account_id: hub_core::ids::AccountId,
        peer_account: hub_core::ids::AccountId,
        utc_day: u32,
    ) {
        if let Err(error) =
            store
                .relationships()
                .record_peer_refresh_completed(account_id, peer_account, utc_day)
        {
            tracing::warn!(
                ?peer_account,
                ?error,
                "relationship publication: a finished refresh could not bump a waiting marker"
            );
        }
    }

    pub fn signal_relationship_publication_failure(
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

    /// Plan slice S47a: sends the local profile card to accepted contacts.
    #[must_use]
    pub const fn profile_publication(&self) -> ProfilePublication<'_> {
        ProfilePublication::new(self)
    }

    #[must_use]
    pub fn account_sync(self: &Arc<Self>) -> AccountSyncUseCases {
        AccountSyncUseCases::new(Arc::clone(self))
    }

    /// Soundboard: replaces the default pack's decoded clips, which the host
    /// reads from its own resources; ids outside [`DEFAULT_SOUND_IDS`] are
    /// left out. Empty until the host registers it: a default sound then
    /// plays nowhere here.
    pub fn set_default_sound_clips(&self, clips: BTreeMap<u16, Arc<hub_audio::SoundClip>>) {
        self.soundboard_clips.set_defaults(clips);
    }

    /// Soundboard: the default pack's clip `id`, when the host registered it.
    #[must_use]
    pub fn default_sound_clip(&self, id: u16) -> Option<Arc<hub_audio::SoundClip>> {
        self.soundboard_clips.default_clip(id)
    }

    /// The clips every call of this app plays its sounds from.
    pub(crate) fn soundboard_clips(&self) -> Arc<audio_runtime::SoundboardClips> {
        Arc::clone(&self.soundboard_clips)
    }

    /// Scoped-room authoring and in-process admission use cases (ADR 0055
    /// plan slice S6): create a Space and channel, invite and accept a
    /// target, open a writer lane, send text, and move already-signed
    /// scoped operations between stores without a network session.
    #[must_use]
    pub fn scoped_rooms(self: &Arc<Self>) -> scoped_room::ScopedRoomUseCases {
        scoped_room::ScopedRoomUseCases::new(Arc::clone(self))
    }

    /// DM voice calls and this device's one-call slot, shared with Space
    /// voice (`docs/design/dm-calls.md`).
    #[must_use]
    pub fn dm_calls(self: &Arc<Self>) -> DmCallUseCases {
        DmCallUseCases::new(Arc::clone(self))
    }

    /// T13: screen sharing in the call this device is in, a Space voice
    /// channel or a DM call (`docs/design/screen-share.md`).
    #[must_use]
    pub fn screen_share(self: &Arc<Self>) -> ScreenShareUseCases {
        ScreenShareUseCases::new(Arc::clone(self))
    }

    pub fn open_document_sync_session(
        &self,
        context: sync::AuthorizedPeerContext,
        open: &hub_core::device_sync::SyncOpen,
        descriptor: sync::AccountDocumentDescriptor,
        actor: sync::DocumentActor,
        limits: sync::DocumentLimits,
        local_budget: hub_core::device_sync::SyncBudget,
    ) -> Result<sync::DocumentSyncSession, sync::DocumentSyncSessionError> {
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

    pub fn open_relationship_sync_session(
        &self,
        context: sync::AuthorizedPeerContext,
        open: &hub_core::device_sync::SyncOpen,
        descriptor: hub_store::RelationshipDocumentDescriptor,
        local_budget: hub_core::device_sync::SyncBudget,
    ) -> Result<sync::RelationshipSyncSession, sync::RelationshipSyncSessionError> {
        sync::RelationshipSyncSession::open(self, context, open, descriptor, local_budget)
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
        self.install_cached_authority_snapshot(transport, authority, durable_frontier, false)
    }

    fn install_authority_snapshot(
        &self,
        transport: hub_viewbase::GovernanceAuthoritySnapshot,
        durable_frontier: &[hub_core::ids::GovernanceOpId],
    ) -> Result<(), SyncAuthorityStateError> {
        let account_id = transport.account_id();
        let loaded =
            rebuild::load_governance(self.store(), account_id).map_err(governance_load_error)?;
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
        // Built from the governance read just compared: it needs no second read.
        self.install_cached_authority_snapshot(transport, authority, durable_frontier, true)
    }

    /// Installs `authority` as the account's sync authority. The governance log is read at
    /// most once, before the lock (`verified` says the caller just built `authority` from such
    /// a read); under the std lock only the persisted frontier token is compared, so sync
    /// callers never wait out a governance read (code review app-core #1).
    fn install_cached_authority_snapshot(
        &self,
        transport: hub_viewbase::GovernanceAuthoritySnapshot,
        authority: Arc<CurrentManifestAuthority>,
        durable_frontier: &[hub_core::ids::GovernanceOpId],
        verified: bool,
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
        if !verified {
            self.verify_cached_authority(&authority, durable_frontier)?;
        }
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
            false,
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
        let loaded =
            rebuild::load_governance(self.store(), account_id).map_err(governance_load_error)?;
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
        validated_sync_frontier_shared(&self.store, &self.account_authority, context)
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

    // Serializes only synchronous authoring on one owned device lane. The map
    // keeps weak owners, and never holds its registry mutex during authoring.
    fn friend_request_lock(
        &self,
        account: hub_core::ids::AccountId,
        peer: hub_core::ids::AccountId,
        device: hub_core::ids::DeviceId,
        generation: u32,
    ) -> Option<Arc<Mutex<()>>> {
        let mut locks = self.friend_request_locks.lock().ok()?;
        locks.retain(|_, owner| owner.strong_count() != 0);
        let key = (account, peer, device, generation);
        if let Some(owner) = locks.get(&key).and_then(Weak::upgrade) {
            return Some(owner);
        }
        // Every live relationship row may hold one: pending strangers never take a friend's.
        if locks.len() >= hub_core::limits::MAX_RELATIONSHIP_ROWS {
            return None;
        }
        let owner = Arc::new(Mutex::new(()));
        locks.insert(key, Arc::downgrade(&owner));
        Some(owner)
    }

    fn delivery_lock(
        &self,
        delivery_id: hub_core::ids::DeliveryId,
    ) -> Option<Arc<tokio::sync::Mutex<()>>> {
        let mut locks = self.delivery_locks.lock().ok()?;
        locks.retain(|_, owner| owner.strong_count() != 0);
        if let Some(lock) = locks.get(&delivery_id).and_then(Weak::upgrade) {
            return Some(lock);
        }
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        locks.insert(delivery_id, Arc::downgrade(&lock));
        Some(lock)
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
    pub const fn profile_authoring(&self) -> ProfileAuthoring<'_> {
        ProfileAuthoring::new(self)
    }

    /// P-ACCOUNT-LOG AL5: the account checkpoint and the pruning it allows.
    #[must_use]
    pub const fn account_checkpoints(&self) -> AccountCheckpointUseCases<'_> {
        AccountCheckpointUseCases::new(self)
    }

    pub fn rebuild_account(
        &self,
        account_id: hub_core::ids::AccountId,
        document_descriptors: &[hub_core::governance::DocumentIdBody],
    ) -> Result<PersistedAccountRebuild, HubAccountRebuildError> {
        let rebuilt = rebuild_account_from_store(&self.store, account_id, document_descriptors)?;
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

    /// Multi-account Seeder: makes this app serving-only for the rest of its life. The host calls
    /// it right after opening an inactive account's store, before any runtime starts; there is
    /// no way back, a full open opens a new app.
    pub fn set_serving_only(&self) {
        self.serving_only
            .store(true, std::sync::atomic::Ordering::Release);
    }

    /// Test-only: the same store opened in full again (a slot's next full open).
    #[cfg(test)]
    pub fn clear_serving_only_for_test(&self) {
        self.serving_only
            .store(false, std::sync::atomic::Ordering::Release);
    }

    /// Whether this app serves only: it answers, relays and stores what peers send, and authors
    /// no signed record of its own (no Space or channel operation, key seal, rotation,
    /// checkpoint or account-log record).
    #[must_use]
    pub fn serving_only(&self) -> bool {
        self.serving_only.load(std::sync::atomic::Ordering::Acquire)
    }

    #[must_use]
    pub fn store(&self) -> &Store {
        &self.store
    }

    /// A phone app's window went away or came back. While it is away the Space session
    /// runtime keeps the reduced profile (NM-12/P-12): no Space on screen, a small session
    /// budget, no visits and the slowest round interval. Calls and transfers keep their
    /// sessions.
    pub fn set_mobile_background(&self, background: bool) {
        if self
            .mobile_background
            .swap(background, std::sync::atomic::Ordering::AcqRel)
            != background
        {
            self.scoped_room_runtime.mobile_background_changed();
        }
    }

    /// Whether a phone app is suspended (see [`Self::set_mobile_background`]).
    #[must_use]
    pub fn mobile_background(&self) -> bool {
        self.mobile_background
            .load(std::sync::atomic::Ordering::Acquire)
    }

    /// FT-08: counts one file transfer running until the returned guard drops, holding the
    /// platform's background window while it does.
    #[must_use]
    pub fn begin_attachment_transfer(&self) -> background_transfer::BackgroundTransfer<'_> {
        self.background_transfers.begin()
    }

    /// Installs the platform's background assertion: iOS's background task and Android's
    /// `dataSync` foreground service both use it. `true` begins the window for the counted
    /// transfers, `false` ends it.
    pub fn set_attachment_transfer_assertion(
        &self,
        assertion: impl Fn(bool, usize) + Send + Sync + 'static,
    ) {
        self.background_transfers.set_assertion(Arc::new(assertion));
    }

    /// The system took the background window back: running transfers stop and keep their
    /// verified bytes; their retries wait until [`Self::resume_attachment_transfers`].
    pub fn pause_attachment_transfers(&self) {
        self.background_transfers.pause();
    }

    /// The app is back: when the system had paused the transfers, every retry they left is
    /// due at once. A return with nothing paused keeps every backoff as it is (M5).
    pub fn resume_attachment_transfers(&self) {
        if self.background_transfers.resume() {
            self.scoped_room_runtime
                .attachment_retries()
                .wake_where(tokio::time::Instant::now(), |_| true);
        }
    }

    pub(crate) fn background_transfers(&self) -> &Arc<background_transfer::BackgroundTransfers> {
        &self.background_transfers
    }

    /// What a suspended app must not lose: writes the diagnostics held and puts every
    /// commit on disk. Blocking; call it off the async workers.
    pub fn prepare_for_background(&self) {
        if let Err(error) = self.store.flush_local_diagnostics() {
            tracing::warn!(%error, "background: held diagnostics could not be written");
        }
        if let Err(error) = self.store.flush_all_to_disk() {
            tracing::warn!(%error, "background: committed writes could not be put on disk");
        }
    }

    /// #37: this device's clock against our servers' (`message_clock`).
    #[must_use]
    pub fn message_clock(&self) -> &MessageClock {
        &self.message_clock
    }

    /// #37: how far off this device's clock is, when that is worth telling its user; a
    /// [`StateInvalidationScope::MessageClock`] tells when it changed.
    #[must_use]
    pub fn message_clock_notice(&self) -> Option<message_clock::ClockNotice> {
        self.message_clock
            .notice(hub_core::time::unix_now_ms_saturating())
    }
}

#[cfg(test)]
mod delivery_lock_retention_tests {
    use super::*;

    #[test]
    fn imported_delete_locks_release_dead_entries_and_preserve_live_serialization() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let held_id = hub_core::ids::DeliveryId::from_bytes([255; 16]);
        let held = app.delivery_lock(held_id).unwrap();
        for number in 0_u128..2048 {
            let id = hub_core::ids::DeliveryId::from_bytes(number.to_le_bytes());
            drop(app.delivery_lock(id).unwrap());
        }
        assert!(Arc::ptr_eq(&held, &app.delivery_lock(held_id).unwrap()));
        assert_eq!(app.delivery_locks.lock().unwrap().len(), 1);
        drop(held);
        drop(
            app.delivery_lock(hub_core::ids::DeliveryId::from_bytes([254; 16]))
                .unwrap(),
        );
        assert_eq!(app.delivery_locks.lock().unwrap().len(), 1);
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SyncAuthorityStateError {
    #[error("account sync authority owner is not installed")]
    AccountNotInstalled,
    #[error("account sync authority owner lock is unavailable")]
    Unavailable,
    #[error(transparent)]
    Governance(#[from] GovernanceStoreError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    Document(#[from] hub_store::DocumentStoreError),
    #[error(transparent)]
    Authorization(#[from] sync::AuthorizedPeerError),
    /// The governance log could not be read: a store or corruption error, not a race.
    #[error("account governance could not be read: {0}")]
    GovernanceLoad(#[source] Box<AccountRebuildError>),
}

/// A governance read that met a concurrent append is the benign race
/// (`DurableGovernanceChanged`); any other failure keeps its cause.
fn governance_load_error(error: AccountRebuildError) -> SyncAuthorityStateError {
    match error {
        AccountRebuildError::ConcurrentMutation(_) => {
            sync::AuthorizedPeerError::DurableGovernanceChanged.into()
        }
        error => SyncAuthorityStateError::GovernanceLoad(Box::new(error)),
    }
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

pub(crate) use dm_attachment_maintenance_runtime::{
    DmAttachmentMaintenanceRuntime, DmAttachmentMaintenanceRuntimeConfig,
};

pub use hub_core::presence_state::PresenceActivity;
pub use hub_core::scoped_link::{
    SCOPED_INVITE_LINK_PREFIX, SCOPED_JOIN_LINK_PREFIX, ScopedEndpointHintError,
    ScopedInviteLinkError, ScopedJoinLinkError,
};
pub use scoped_room::{ScopedActivityAudience, ScopedContactPresence};

impl HubApp {
    /// Read-only device-local observation history; never a signed-in/online authority claim.
    pub fn last_successful_device_contact_at(
        &self,
        account: hub_core::ids::AccountId,
        local_device: hub_core::ids::DeviceId,
        local_generation: u32,
        peer_device: hub_core::ids::DeviceId,
        peer_generation: u32,
    ) -> Option<u64> {
        self.device_connection_observations.last_seen(
            device_connection_observations::ObservationOwner {
                account_id: account,
                local_device_id: local_device,
                local_device_generation: local_generation,
            },
            peer_device,
            peer_generation,
        )
    }

    /// SW-17: another device of this account just proved to this one that it holds its
    /// credentials -- it acknowledged the bootstrap or recovery of its pairing, or this device
    /// served it a catalog its device key signed for. A RAM fact, as every contact here; the
    /// first one of a device in this run refreshes the account projection, whose device list
    /// then shows it seen.
    pub(crate) fn note_sibling_contact(
        &self,
        account: hub_core::ids::AccountId,
        local_device: (hub_core::ids::DeviceId, u32),
        peer_device: (hub_core::ids::DeviceId, u32),
    ) {
        let Ok(now_ms) = hub_core::time::unix_now_ms() else {
            return;
        };
        let owner = device_connection_observations::ObservationOwner {
            account_id: account,
            local_device_id: local_device.0,
            local_device_generation: local_device.1,
        };
        let first = self
            .device_connection_observations
            .last_seen(owner, peer_device.0, peer_device.1)
            .is_none();
        let warned = self.own_device_warned(peer_device, now_ms);
        if self.device_connection_observations.note_live(
            owner,
            peer_device.0,
            peer_device.1,
            now_ms,
        ) && (first || (warned && !self.own_device_warned(peer_device, now_ms)))
        {
            self.notify_account_projection_changed(account);
        }
    }

    /// The native observer calls this only after current reader/authority and physical connection checks.
    /// The input is local observation metadata and grants no networking, presence, or content right.
    pub fn observe_current_sibling_connections(
        &self,
        account: hub_core::ids::AccountId,
        local_device: hub_core::ids::DeviceId,
        local_generation: u32,
        peers: &[(hub_core::ids::DeviceId, u32)],
        captured_at_ms: u64,
    ) {
        let owner = device_connection_observations::ObservationOwner {
            account_id: account,
            local_device_id: local_device,
            local_device_generation: local_generation,
        };
        let mut cleared_warning = false;
        for (peer, generation) in peers.iter().take(64) {
            let subject = (*peer, *generation);
            let warned = self.own_device_warned(subject, captured_at_ms);
            let recorded = self.device_connection_observations.note_live(
                owner,
                *peer,
                *generation,
                captured_at_ms,
            );
            if recorded && warned && !self.own_device_warned(subject, captured_at_ms) {
                cleared_warning = true;
            }
        }
        if cleared_warning {
            self.notify_account_projection_changed(account);
        }
    }
}

#[cfg(test)]
mod authority_install_tests {
    use super::*;

    /// Code review app-core #1: only a governance read that met a concurrent append reads as
    /// the benign race; a store or limit failure keeps its cause.
    #[test]
    fn a_governance_read_failure_keeps_its_cause() {
        assert!(matches!(
            governance_load_error(AccountRebuildError::ConcurrentMutation("frontier moved")),
            SyncAuthorityStateError::Authorization(
                sync::AuthorizedPeerError::DurableGovernanceChanged
            )
        ));
        let error = governance_load_error(AccountRebuildError::GovernanceByteLimit { limit: 1 });
        assert!(matches!(
            &error,
            SyncAuthorityStateError::GovernanceLoad(source)
                if matches!(**source, AccountRebuildError::GovernanceByteLimit { limit: 1 })
        ));
        assert!(std::error::Error::source(&error).is_some());
    }
}

#[cfg(test)]
#[path = "../tests/support/paired_account.rs"]
mod paired_account_test_support;
