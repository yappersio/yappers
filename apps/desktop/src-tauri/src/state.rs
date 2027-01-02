use hub_core::sync::LockExt;
use std::{
    collections::BTreeSet,
    fmt,
    path::Path,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use hub_app::{
    AccountBackupError, AccountContentRuntimeConfig, AccountInitializationError,
    AccountInitializationOutcome, AccountNetworkFailureClass, AccountNetworkSupervisor,
    AccountPairingApprovalError, AccountProjectionError, BACKUP_VERIFICATION_POSITIONS,
    BACKUP_VERIFICATION_WORDS, ContentPinReconciliationError, ContentPinReconciliationReport,
    ContentResourceSignals, FriendPrivateDecisionError, HubApp, LocalAccountActivationError,
    LocalDeviceUnlockError, PairingComparisonGate, ProfileAuthoringError,
    RelationshipPublicationRuntimeSnapshot, StateInvalidation, collect_content_gc_pass,
    recover_content_gc_claims,
};
use hub_core::ids::{AccountId, DeliveryId, FriendRequestId};
use hub_crypto::{CryptoError, VaultError};
use hub_net::{EndpointMode, FilesystemBlobStore, RelayStatusPublisher, RelayStatusUpdate};
use hub_store::{LocalIdentity, StoreError, StoreFailureKind, VaultAccessError};
use serde::{Serialize, Serializer};
use tokio::sync::Mutex as AsyncMutex;
use zeroize::Zeroizing;

use crate::network::{
    DesktopNetwork, DesktopNetworkConfig, DesktopNetworkConfigError,
    DesktopNetworkDiagnosticSnapshot, DesktopNetworkRestartError, DesktopNetworkShutdownError,
    DesktopPairingNetworkError,
};
use crate::projection::{ReadyAccountSnapshot, ready_account_snapshot};

const MAX_SEED_INPUT_BYTES: usize = 512;
const MAX_BACKUP_WORD_INPUT_BYTES: usize = 32;
pub(crate) const MAX_PAIRING_CODE_INPUT_BYTES: usize = 2 * 1024;
const CONTENT_BLOB_DIRECTORY: &str = "content-blobs";
/// D4: how long a content store's first corruption-class failure is remembered before its folder
/// is moved aside even within one app run.
const CONTENT_STORE_CORRUPTION_AGE_MS: u64 = 60 * 60 * 1_000;
/// D4: the durable record of corruption-class content-store failures, beside the data files. A
/// Start fresh moves it away with them, and a store that opens clears it.
const CONTENT_STORE_RETRY_FILE: &str = "content-store-retry";
/// D4: the corruption-class failures of the content store that one app run has seen, and when the
/// first arrived.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct ContentStoreRetry {
    first_failure_ms: u64,
    runs: BTreeSet<u64>,
}

/// D4: what a corruption-class content-store failure means now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ContentStoreCorruption {
    /// One app run has seen it and the first failure is recent: keep the folder and try again.
    Wait,
    /// A different app run saw it too, or it has stayed broken an hour: move the folder aside.
    MoveAside,
}

/// D4: this process run's identity, shared by every state a Retry opens in it. A different number
/// means a different app run.
fn content_store_run_id() -> u64 {
    static RUN: OnceLock<u64> = OnceLock::new();
    *RUN.get_or_init(|| {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos() as u64);
        nanos ^ (u64::from(std::process::id()) << 32)
    })
}

fn read_content_store_retry(data_dir: &Path) -> Option<ContentStoreRetry> {
    let text = std::fs::read_to_string(data_dir.join(CONTENT_STORE_RETRY_FILE)).ok()?;
    let mut lines = text.lines();
    let first_failure_ms = lines.next()?.trim().parse().ok()?;
    let runs = lines.filter_map(|line| line.trim().parse().ok()).collect();
    Some(ContentStoreRetry {
        first_failure_ms,
        runs,
    })
}

fn write_content_store_retry(data_dir: &Path, retry: &ContentStoreRetry) -> std::io::Result<()> {
    let mut text = format!("{}\n", retry.first_failure_ms);
    for run in &retry.runs {
        text.push_str(&run.to_string());
        text.push('\n');
    }
    std::fs::write(data_dir.join(CONTENT_STORE_RETRY_FILE), text)
}

/// D4: records one corruption-class failure of the content store and says whether the folder may
/// be moved aside. A failure that cannot be recorded never moves the folder: the durable record is
/// the evidence, and an unwritable data folder is not proof of damage.
fn record_content_store_corruption(
    data_dir: &Path,
    run_id: u64,
    now_ms: u64,
) -> ContentStoreCorruption {
    let mut retry = read_content_store_retry(data_dir).unwrap_or(ContentStoreRetry {
        first_failure_ms: now_ms,
        runs: BTreeSet::new(),
    });
    retry.runs.insert(run_id);
    let move_aside = retry.runs.len() >= 2
        || now_ms.saturating_sub(retry.first_failure_ms) >= CONTENT_STORE_CORRUPTION_AGE_MS;
    if let Err(error) = write_content_store_retry(data_dir, &retry) {
        tracing::warn!(%error, "the content store retry record could not be saved");
        return ContentStoreCorruption::Wait;
    }
    if move_aside {
        ContentStoreCorruption::MoveAside
    } else {
        ContentStoreCorruption::Wait
    }
}

fn clear_content_store_retry(data_dir: &Path) {
    match std::fs::remove_file(data_dir.join(CONTENT_STORE_RETRY_FILE)) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => tracing::warn!(%error, "the content store retry record could not be cleared"),
    }
}
/// SW-22: the first wait before opening content storage again after it did
/// not open.
const CONTENT_STORAGE_FIRST_RETRY: std::time::Duration = std::time::Duration::from_secs(5);
/// The longest wait between attempts that keep failing.
const CONTENT_STORAGE_LAST_RETRY: std::time::Duration = std::time::Duration::from_secs(300);
const CONTENT_OPERATION_DRAIN_TIMEOUT: Duration = Duration::from_secs(4);
/// T2: how long the start waits for the OS keystore to open a ready account's device vault
/// after the state is managed. A slower answer is "not known yet", never a failed start.
const DEVICE_VAULT_CHECK_DEADLINE: Duration = Duration::from_secs(5);
/// R-DESK-2: how many attachment downloads run at once.
const MAX_CONCURRENT_ATTACHMENT_FETCHES: usize = 4;
static NEXT_DESKTOP_SESSION_ID: AtomicU64 = AtomicU64::new(1);

mod groups;
mod network_start;
mod shutdown;
mod snapshot;
#[cfg(feature = "swarm-hooks")]
pub(crate) mod swarm_coverage;
#[cfg(feature = "swarm-hooks")]
pub(crate) mod swarm_mailbox;
pub use groups::{
    CreatedGroupDto, GroupActionDto, GroupApprovalDto, GroupApprovalResultDto, GroupCallDto,
    GroupInfoDto, GroupInvitationDto, GroupLinkCreatedDto, GroupListPageDto,
};
pub use snapshot::AppSnapshot;
pub(crate) use snapshot::account_restore_reason_code;
#[cfg(test)]
use snapshot::{
    AccountRestoreBindingSnapshot, AccountRestoreStatusSnapshot, AccountSnapshot, NetworkSnapshot,
};
mod friendship;
mod restore_runtime;
#[cfg(target_os = "android")]
impl DesktopState {
    pub(crate) async fn android_audio_action(&self, key: u64, action: u8, reset: u64) {
        if !self.android_space_audio_action(key, action, reset).await {
            self.android_direct_audio_action(key, action, reset).await;
        }
    }
}
#[cfg(test)]
use friendship::FriendInvitePublicationTestGates;
pub use friendship::{FriendControlResponse, FriendRequestSourcesDto};
mod join_preview;
pub use join_preview::ScopedJoinPreviewResponse;
mod joiner_pairing;
pub(crate) use joiner_pairing::{
    JoinerPairingAction, JoinerPairingAttemptError, StartedJoinerPairing,
};
use joiner_pairing::{JoinerPairingSnapshot, JoinerPairingState};
mod dm_history_share;
mod pairing_invitation;
pub use pairing_invitation::PairingInvitationSnapshot;
pub(crate) use pairing_invitation::PairingInvitationUpdate;
mod dm_history_status;
mod dm_typing;
pub use dm_history_share::{
    DmHistoryShareIncoming, DmHistoryShareOutgoing, DmHistoryShareStateResponse,
};
pub use dm_typing::DmTypingResponse;
#[cfg(feature = "gui")]
pub(crate) use dm_typing::spawn_typing_forwarder;
mod message;
pub use dm_history_status::DmHistorySyncStatusResponse;
#[cfg(feature = "gui")]
pub(crate) use dm_history_status::spawn_status_forwarder;
pub use message::{
    ClearConversationHistoryResponse, ConversationAroundResponse, ConversationPageResponse,
    ConversationPlaceholderSnapshot, DirectPinnedMessagesResponse, DirectPollResponse, GifInput,
    MarkConversationReadResponse,
};
mod packet;
#[cfg(all(test, windows))]
use friendship::FriendDeliveryPathSnapshot;
#[cfg(test)]
use friendship::{
    MAX_DISPLAY_NAME_INPUT_BYTES, MAX_FRIEND_INVITE_INPUT_BYTES, normalize_friend_invite_input,
};
pub use packet::{
    ActivityCursorSnapshot, ActivityPageResponse, DeliveryActionResponse, MessageDeliverySnapshot,
    PacketDeliveryResponse, RecentActivityResponse,
};
mod content;
mod storage;
mod yapp_outgoing;
mod yapp_storage;
pub use content::{
    ContentCacheClearedResponse, ContentCacheUsageResponse, ContentResourcePolicyInput,
    ContentResourcePreviewResponse, ContentResourceSettingsResponse,
};
pub use storage::{
    StorageDeleteInput, StorageDeleteResponse, StoragePruneInput, StoragePruneResponse,
    StorageSnapshotResponse, StorageUnshareInput, StorageYappDeleteInput,
    StorageYappDeleteResponse,
};
mod device_revocation;
pub use device_revocation::{CurrentDeviceRevocationResponse, LocalDeviceBinding};
mod app_health;
#[path = "scoped_session_priority.rs"]
pub(crate) mod scoped_session_priority;
pub use app_health::AppHealthResponse;
mod storage_compaction;
pub use storage_compaction::StorageCompactionResponse;
mod app_lock;
mod chat_lock;
mod lock_indicators;
mod recovery_words;
pub use app_lock::AppLockStatusResponse;
use app_lock::DesktopAppLock;
pub(crate) use app_lock::{AppLockErrorKind, AppUnlock};
#[cfg(test)]
pub(crate) use chat_lock::CHAT_LOCK_IDLE_MS;
pub(crate) use chat_lock::ChatLockGate;
use chat_lock::DesktopChatLock;
#[cfg(target_os = "android")]
pub(crate) use chat_lock::parse_chat_key;
pub use chat_lock::{ChatLockSession, ChatLockStatus};
mod deadhand;
pub(crate) use deadhand::DeadhandTick;
use deadhand::DesktopDeadhand;
pub use deadhand::{DeadhandProofInput, DeadhandStatusResponse};
pub(crate) mod attachment_image_previews;
pub(crate) mod attachment_safety;
mod attachment_selections;
pub(crate) mod attachment_thumbnails;
pub(crate) mod clean_images;
mod outgoing_photos;
use attachment_selections::AttachmentSelectionRegistry;
pub use attachment_selections::{
    DiscardSpaceAttachmentSelectionResponse, PickSpaceAttachmentsResponse,
};
mod composer_attachments;
pub(crate) use composer_attachments::PASTED_PIECE_MAX_BYTES;
#[cfg(all(windows, feature = "gui"))]
pub(crate) use composer_attachments::valid_drop_id;
pub use composer_attachments::{
    AttachmentSelectionBase, PASTED_HEADER, PasteProgress, PastedPiece, PastedTarget, pasted_header,
};
mod connected_peers;
mod device;
// ADR 0062: the removal's cleanup of a removed device's recent messages.
mod device_cleanup;
pub use connected_peers::ConnectedPeersResponse;
pub use device::{DeviceRevokeResponse, DevicesRemoveResponse};
mod device_book;
pub(crate) use device_book::{DeviceBook, DeviceDetails, DeviceRemoval};
mod local_device_label;
use dm_calls::DesktopDmCalls;
pub(crate) use dm_calls::incoming_ring;
pub use dm_calls::{
    DmCallLogResponse, DmCallOwnerDto, DmCallSpeakersResponse, DmCallStartResponse,
    DmCallStateResponse,
};
use local_device_label::LocalDeviceLabelOverrides;
pub(crate) mod account_backup_buddies;
pub(crate) mod account_state_export;
pub(crate) mod account_state_import;
mod backup_production;
pub(crate) mod restore_backup_selection;
mod restore_devices;
pub(crate) use backup_production::PRODUCTION_INTERVAL as BACKUP_PRODUCTION_INTERVAL;
pub use restore_devices::{
    BackupMergeResponse, OwnDeviceResponse, RestoreAnsweredFriendResponse,
    RestoreBackupAskResponse, RestoreBackupCommand, RestoreBackupSearchResponse,
};
mod device_unlock;
mod dm_attachments;
mod dm_automatic_downloads;
mod dm_fetch_cancellation;
use dm_attachments::DmAttachmentTransfers;
pub use dm_attachments::{
    AttachmentDownloadProgress, DmAttachmentSelectionRef, DmExportAttachmentResponse,
    DmFetchAttachmentResponse, DmSharedContentResponse, ScopedSharedContentResponse,
};
pub use dm_automatic_downloads::DmPhotoDownloads;
mod dm_calls;
#[cfg(feature = "gui")]
mod dm_poke;
pub(crate) mod mailbox_settings;
mod poke_settings;
use mailbox_settings::DesktopMailboxSettings;
pub use mailbox_settings::{MailboxSetting, MailboxSettingsResponse, MailboxTestResponse};
mod gif_provider;
pub(crate) mod mirror_spaces;
pub use gif_provider::{GifKeyTestResponse, GifPageRequest, GifPageResponse};
mod activity_status;
mod presence_settings;
mod receipt_settings;
pub use activity_status::{ActivityCatalogEntryView, ActivitySettings, ActivityStatusView};
mod space_relay_status;
mod space_relay_trust;
pub(crate) mod space_wake;
pub use space_relay_status::ScopedSpaceRelayStatusResponse;
mod sync_status;
mod syncing_spaces;
pub use sync_status::SyncStatusResponse;
#[cfg(feature = "gui")]
pub(crate) use sync_status::spawn_sync_status_forwarder;
mod sync_uploads;
use activity_status::DesktopActivityStatus;
#[cfg(feature = "gui")]
pub(crate) use dm_poke::spawn_poke_forwarder;
#[cfg(feature = "gui")]
pub use dm_poke::{DmPokeResponse, DmPokeStateResponse, DmPokeStatsResponse, PokeSettingsResponse};
use mirror_spaces::DesktopMirrorSpaces;
use poke_settings::DesktopPokeSettings;
use presence_settings::DesktopPresenceSettings;
pub use presence_settings::{
    ContactPresenceResponse, PresenceSettings, ScopedChannelTypers, ScopedSpacePresenceResponse,
};
pub use receipt_settings::ReceiptSettings;
use space_relay_trust::DesktopSpaceRelayTrust;
use space_wake::DesktopSpaceWakers;
use sync_uploads::SyncUploads;
use syncing_spaces::DesktopSyncingSpaces;
mod profile;
pub use profile::{ProfileAvatarInput, ProfileBannerInput};
mod connection_privacy;
use connection_privacy::DesktopConnectionPrivacy;
mod link_previews;
pub use connection_privacy::{ConnectionPrivacy, ConnectionPrivacyResponse};
use link_previews::DesktopLinkPreviews;
pub use link_previews::{LinkPreviewSnapshot, LinkPreviewsResponse};
pub use lock_indicators::LockIndicatorsResponse;
mod last_resort_rebind;
pub(crate) mod network_change;
mod private_lan_rebind;
mod relay_settings;
use relay_settings::DesktopRelaySettings;
pub(crate) use relay_settings::RelayStatusDto;
pub use relay_settings::{RelaySetting, RelaySettingsResponse, RelayTestResponse};
mod pending_sends;
#[cfg(feature = "swarm-hooks")]
mod relay_route;
pub use pending_sends::PendingSendSnapshot;
mod server_link;
pub use server_link::{ServerLink, ServerLinkAppliedResponse, ServerLinkError, ServerLinkResponse};
mod reporting;
mod scoped_attachments;
mod video_posters;
pub use video_posters::{VideoPosterInput, VideoPosterSnapshot};
mod scoped_fetch_cancellation;
use scoped_fetch_cancellation::ScopedFetchCancellations;
mod scoped_channel_access;
mod scoped_channel_permissions;
mod scoped_dashboard;
mod scoped_expressions;
mod scoped_moderation;
mod scoped_onboarding;
pub use reporting::{ReportFactsResponse, ReportInput, ReportReceiptResponse, ReportsResponse};
pub use scoped_onboarding::{ScopedOnboardingDraftInput, ScopedOnboardingStatusResponse};
mod scoped_moderation_log;
pub use scoped_moderation_log::ScopedModerationLogResponse;
mod scoped_presence_scale;
pub use scoped_presence_scale::{
    ScopedSharedSpacesResponse, ScopedSpaceMemberSearchResponse, ScopedSpaceMembersByIdResponse,
    ScopedSpaceMembersPageResponse,
};
mod discord_template_build;
mod scoped_bot_commands;
mod scoped_bot_interactions;
mod scoped_roles;
mod scoped_space_templates;
pub use scoped_space_templates::{SpaceTemplateCreated, SpaceTemplatePlan};
mod personal_sounds;
mod scoped_covers;
mod scoped_space_settings;
mod scoped_space_sounds;
mod scoped_threads;
pub use scoped_bot_commands::{ScopedBotCommandsResponse, ScopedBotOptionInput};
pub use scoped_bot_interactions::ScopedBotInteractionResponse;
pub use scoped_threads::{
    ScopedForumTagsDto, ScopedSidebarThreadsDto, ScopedThreadStartedResponse,
    ScopedThreadSummaryDto, ScopedThreadUpdateInput,
};
mod scoped_spaces;
pub use scoped_dashboard::ScopedSpacesDashboardResponse;
mod scoped_targeted_invites;
pub use scoped_targeted_invites::ScopedTargetedInvitesResponse;
mod community_catalog;
pub(crate) mod notice_settings;
mod push_settings;
pub(crate) mod salvage;
mod scoped_automod;
mod scoped_voice;
mod scoped_word_filter;
mod screen_share;
pub(crate) mod settings_file;
mod sticker_catalog;
use sticker_catalog::DesktopStickerCatalog;
pub(crate) use sticker_catalog::STICKER_CATALOG_FLOOR_FILE;
mod webxdc_catalog;
mod webxdc_realtime_live;
use webxdc_catalog::DesktopWebxdcCatalog;
pub(crate) mod webxdc;
pub(crate) mod webxdc_durability;
use push_settings::DesktopPushSettings;
pub use push_settings::PushSettingsResponse;
mod short_codes;
pub use personal_sounds::{PersonalClipEvent, PersonalSoundDto};
pub use scoped_attachments::{
    ScopedAttachmentSelectionRef, ScopedCancelAttachmentResponse, ScopedExportAttachmentResponse,
    ScopedFetchAttachmentResponse, ScopedRetryAttachmentResponse, ScopedSendAttachmentsResponse,
};
pub use scoped_automod::{ScopedAutoModInput, ScopedAutoModResponse};
pub use scoped_channel_access::{
    ScopedChannelAccessChoice, ScopedChannelAccessResponse, ScopedChannelGranteeInput,
};
pub use scoped_channel_permissions::{
    ScopedCategoryPermissionsResponse, ScopedChannelPermissionsResponse,
    ScopedPermissionTargetInput,
};
pub use scoped_expressions::{
    CopiedStickerPackDto, PublishStickerInput, ScopedExpressionsListResponse,
    ScopedGiphyRatingResponse, StickerPackCopyProgressDto, StickerPackPreviewDto,
    StickerPackPublishedDto, StickerPackSourceInput, StickerSendInput, StoredStickerDto,
};
pub use scoped_moderation::{
    ScopedMassDenialResponse, ScopedPrunePreviewResponse, ScopedPurgePreviewResponse,
    ScopedRecentJoinsResponse, ScopedSendPacingResponse, ScopedSpaceBansResponse,
    ScopedSpaceModerationResponse,
};
pub use scoped_roles::{
    ScopedDefineRoleResponse, ScopedOperationsResponse, ScopedSpaceRolesResponse,
};
pub use scoped_space_settings::{
    ScopedApproveJoinRequestResponse, ScopedCreateCategoryResponse, ScopedDenyJoinRequestResponse,
    ScopedFetchSpaceAvatarResponse, ScopedHistoryPolicyResponse, ScopedJoinGuardResponse,
    ScopedJoinLinkResponse, ScopedJoinLinksResponse, ScopedJoinPolicyResponse,
    ScopedJoinRequestCountsResponse, ScopedMessageSearchResponse, ScopedMoveAndSyncResponse,
    ScopedOperationResponse, ScopedPendingJoinRequestsResponse, ScopedPendingJoinsResponse,
    ScopedRedeemJoinLinkResponse, ScopedSpaceAvatarImageResponse, ScopedSpaceRelaysResponse,
};
pub use scoped_space_sounds::{SoundboardAddResultDto, SpaceSoundDto};
pub(crate) use scoped_spaces::ScopedErrorKind;
pub use scoped_spaces::{
    ScopedCancelInviteResponse, ScopedChannelType, ScopedCreateChannelResponse,
    ScopedCreateSpaceResponse, ScopedDeleteMessageResponse, ScopedInviteLinkResponse,
    ScopedMarkChannelReadResponse, ScopedMarkSpaceReadResponse, ScopedMessagePageResponse,
    ScopedMessageReactorsResponse, ScopedMessageSentResponse, ScopedMessagesAroundResponse,
    ScopedPinnedMessagesResponse, ScopedPollVotersResponse, ScopedRedeemInviteLinkResponse,
    ScopedSpaceChannelsResponse, ScopedSpaceListResponse, ScopedSyncingSpaceLeaveResponse,
    ScopedTextReferenceInput,
};
use scoped_voice::DesktopVoice;
pub use scoped_voice::{
    ScopedVoiceDevicesResponse, ScopedVoiceLevel, ScopedVoiceMicTestResponse,
    ScopedVoiceParticipantsResponse, ScopedVoicePeerVolumeResponse, ScopedVoicePeerVolumesResponse,
    ScopedVoiceSpeakersResponse, ScopedVoiceStateResponse, ScopedVoiceTransmitResponse,
    SoundRefDto, SoundboardPlayedEvent, SoundboardPreviewDto, SoundboardSettings,
};
pub use scoped_word_filter::{
    ScopedHeldMessagesResponse, ScopedOutgoingTextCheckResponse, ScopedWordFilterEntryInput,
    ScopedWordFilterPresetInput, ScopedWordFilterResponse,
};
#[cfg(target_os = "linux")]
pub(crate) use screen_share::CaptureGate;
use screen_share::DesktopScreenShare;
pub(crate) use screen_share::FRAME_BATCH_MAX_BYTES;
#[cfg(desktop)]
pub use screen_share::ScreenShareControlStateResponse;
pub(crate) use screen_share::ScreenShareErrorKind;
pub(crate) use screen_share::SharerSink;
pub use screen_share::{
    CodecDto, ControlEventInput, DecoderQueueInput, EncoderReportInput, MediaErrorInput,
    MediaStatsInput, PushOutcomeDto, ScreenShareSettingsResponse, ScreenShareStartedResponse,
    ScreenShareStateResponse, ScreenShareStreamersResponse, ScreenShareSubscribedResponse,
    ShareSettingsInput, SharerEventDto, StreamPeerDto, StrokeInputDto, SubscriptionStatusDto,
    TrackDto, WatchWantInput,
};
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub use screen_share::{NativeChangeInput, NativePreviewDto, NativeShareInput, NativeUpdateInput};
#[cfg(target_os = "windows")]
pub use screen_share::{NativeSourceDto, NativeSourcesInput};
pub use short_codes::{
    BotAddOutcomeDto, BotAddPreviewDto, CurrentFriendShortCodeResponse, FriendShortCodeResponse,
    PermanentFriendCodeResponse, ResolvedShortCodeResponse, RevokeSpaceShortCodeResponse,
    SpaceShortCodeDto, SpaceShortCodesResponse,
};

pub(crate) struct ApproverComparison {
    pub(crate) session_id: hub_core::ids::PairingSessionId,
    pub(crate) prompt: hub_app::PairingComparisonPrompt,
    pub(crate) expires_at_ms: u64,
    pub(crate) confirmed: bool,
    pub(crate) answer: Option<tokio::sync::oneshot::Sender<hub_app::PairingComparisonDecision>>,
    /// D2: the shuffled four words and three decoys the person picks from, for a code this
    /// device showed only.
    pub(crate) candidates: Option<[String; 7]>,
}

/// Fills the approver comparison snapshot and hands `answer_pairing_words` the decision.
pub(crate) struct DesktopComparisonGate {
    comparison: Arc<Mutex<Option<ApproverComparison>>>,
    revision: Arc<AtomicU64>,
    app: Arc<HubApp>,
    account_id: hub_core::ids::AccountId,
    /// D2: the picker's candidates when this approval started from this device's own code.
    candidates: Option<[String; 7]>,
}

impl hub_app::PairingComparisonGate for DesktopComparisonGate {
    fn decide(&self, prompt: hub_app::PairingComparisonPrompt) -> hub_app::PairingComparisonFuture {
        let (answer, decision) = tokio::sync::oneshot::channel();
        let expires_at_ms = now_ms().saturating_add(prompt.expires_in.as_millis() as u64);
        *self
            .comparison
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(ApproverComparison {
            session_id: prompt.session_id,
            prompt,
            expires_at_ms,
            confirmed: false,
            answer: Some(answer),
            candidates: self.candidates.clone(),
        });
        self.revision.fetch_add(1, Ordering::AcqRel);
        self.app.notify_account_state_changed(self.account_id);
        Box::pin(async move {
            decision
                .await
                .unwrap_or(hub_app::PairingComparisonDecision::Mismatch)
        })
    }
}

/// D2: the four words and three decoys in a fresh random order (Fisher-Yates over the OS
/// randomness source), so the picker's order says nothing about which four are right.
pub(crate) fn shuffled_word_candidates<E: hub_crypto::EntropySource>(
    words: &[&str; 4],
    decoys: [&str; 3],
    entropy: &mut E,
) -> Result<[String; 7], CryptoError> {
    let mut candidates: [String; 7] = std::array::from_fn(|index| {
        if index < 4 {
            words[index].to_owned()
        } else {
            decoys[index - 4].to_owned()
        }
    });
    for index in (1..candidates.len()).rev() {
        let mut bytes = [0_u8; 8];
        entropy.fill(&mut bytes)?;
        let bound = u64::try_from(index + 1).unwrap_or(u64::MAX);
        let swap = usize::try_from(u64::from_be_bytes(bytes) % bound).unwrap_or(0);
        candidates.swap(index, swap);
    }
    Ok(candidates)
}

/// HUNT-pairing-1/2: whether the person picked exactly the four words, counting a repeated
/// word as often as it appears. Order does not matter; the picker shows no order.
pub(crate) fn picked_words_match(words: &[&str; 4], picked: &[String]) -> bool {
    if picked.len() != words.len() {
        return false;
    }
    let mut expected: Vec<&str> = words.to_vec();
    let mut chosen: Vec<&str> = picked.iter().map(String::as_str).collect();
    expected.sort_unstable();
    chosen.sort_unstable();
    expected == chosen
}

/// Holds [`DesktopState::approval_running`] for one approval and clears it when dropped.
struct ApprovalRunning(Arc<AtomicBool>);

impl ApprovalRunning {
    fn claim(flag: &Arc<AtomicBool>) -> Option<Self> {
        flag.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| Self(Arc::clone(flag)))
    }
}

impl Drop for ApprovalRunning {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// UX-2: what a short code that did not redeem means to the person; `expired` is the
/// device's own wording of an expired code.
pub(crate) fn short_code_pairing_error(
    error: &hub_app::PairingShortCodeError,
    expired: DesktopStateError,
) -> DesktopStateError {
    match error {
        hub_app::PairingShortCodeError::NotFound => DesktopStateError::PairingShortCodeNotFound,
        hub_app::PairingShortCodeError::RateLimited => {
            DesktopStateError::PairingShortCodeRateLimited
        }
        hub_app::PairingShortCodeError::Expired => expired,
        hub_app::PairingShortCodeError::Unreachable => DesktopStateError::PairingNetworkNotReady,
        hub_app::PairingShortCodeError::Malformed | hub_app::PairingShortCodeError::Code(_) => {
            DesktopStateError::InvalidPairingCode
        }
    }
}

/// UX-3: the approver's distinct outcomes the person can act on; the rest stay one coarse
/// code, with the cause in the logs.
pub(crate) fn approval_failure_error(error: &AccountPairingApprovalError) -> DesktopStateError {
    use hub_app::PairingRuntimeError;
    use hub_net::PairingClientError;
    let unreachable = |error: &PairingClientError| {
        matches!(
            error,
            PairingClientError::Connect(_) | PairingClientError::Timeout
        )
    };
    match error {
        AccountPairingApprovalError::PairingRuntime(PairingRuntimeError::ExpiredOffer) => {
            DesktopStateError::PairingCodeExpired
        }
        AccountPairingApprovalError::PairingRuntime(PairingRuntimeError::ClockSkew)
        | AccountPairingApprovalError::Invitation(hub_app::PairingInvitationEnd::ClockSkew) => {
            DesktopStateError::PairingClockSkew
        }
        AccountPairingApprovalError::Invitation(hub_app::PairingInvitationEnd::Expired) => {
            DesktopStateError::PairingCodeExpired
        }
        AccountPairingApprovalError::PairingClient(error) if unreachable(error) => {
            DesktopStateError::PairingDeviceUnreachable
        }
        AccountPairingApprovalError::Approval(error)
            if matches!(
                **error,
                hub_app::PairingApprovalError::Network(ref client) if unreachable(client)
            ) =>
        {
            DesktopStateError::PairingDeviceUnreachable
        }
        _ => DesktopStateError::PairingApproval,
    }
}

pub(crate) fn parse_pairing_session_id(
    value: &str,
) -> Result<hub_core::ids::PairingSessionId, DesktopStateError> {
    if value.len() != 32 {
        return Err(DesktopStateError::PairingNotActive);
    }
    let bytes = data_encoding::HEXLOWER
        .decode(value.as_bytes())
        .map_err(|_| DesktopStateError::PairingNotActive)?;
    let bytes: [u8; 16] = bytes
        .try_into()
        .map_err(|_| DesktopStateError::PairingNotActive)?;
    if bytes == [0; 16] {
        return Err(DesktopStateError::PairingNotActive);
    }
    Ok(hub_core::ids::PairingSessionId::from_bytes(bytes))
}

pub struct DesktopState {
    #[cfg(target_os = "ios")]
    pub(crate) backup_exclusion_failed: bool,
    app: Arc<HubApp>,
    session_id: u64,
    revision: Arc<AtomicU64>,
    schema_version: u64,
    account: Mutex<StartupAccount>,
    restore_backup_selections: Mutex<restore_backup_selection::RestoreBackupSelections>,
    /// Serializes account and store commands. Readers share it; writers exclude everyone.
    /// Never wait on `network` while holding it: a network start or refresh holds `network`
    /// across network I/O, so every command would queue behind that refresh (code review
    /// P5 #3). Read `network` first, then take this.
    operations: tokio::sync::RwLock<()>,
    joiner_pairing: Mutex<JoinerPairingState>,
    joiner_pairing_task: Mutex<Option<joiner_pairing::JoinerPairingTaskSlot>>,
    /// T49 approver-side comparison while `approve_pairing` waits for its person and the
    /// joining person, with neither network lock held.
    approver_comparison: Arc<Mutex<Option<ApproverComparison>>>,
    /// UX-4: bumped by `cancel_pairing_approval`; a running approval watches it while it
    /// connects, before any authority is used.
    approval_cancel: tokio::sync::watch::Sender<u64>,
    /// Item 8 (two new devices at once): set while one approval runs on this device. A second
    /// one is refused as `PairingInProgress`; it would replace the first one's words.
    approval_running: Arc<AtomicBool>,
    /// #79: the `hubjoin:` code this device shows and the state of its X0 claim.
    pairing_invitation: Mutex<Option<pairing_invitation::ShownPairingInvitation>>,
    pairing_invitation_task: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    next_pairing_attempt: AtomicU64,
    account_lifecycle: Mutex<AccountLifecycleState>,
    network: AsyncMutex<DesktopNetwork>,
    network_owner_transition: AsyncMutex<()>,
    restore_execution: AsyncMutex<()>,
    restore_owner: Mutex<Option<restore_runtime::RestoreOwnerSnapshot>>,
    /// G1-01: serialize explicit delivery and retain its exact decision until acknowledgement.
    restore_preferences: AsyncMutex<Option<restore_devices::RestorePreferences>>,
    restore_progress: tokio::sync::watch::Sender<Option<u64>>,
    content_blobs: AsyncMutex<Option<FilesystemBlobStore>>,
    content_reconciliation: AsyncMutex<Option<hub_app::ContentPinReconciliationRuntime>>,
    /// SW-17: set once the content runtime the network starts with is installed; it is never
    /// taken out again ([`Self::open_network_content`]).
    network_content_installed: std::sync::atomic::AtomicBool,
    /// R-DESK-2: the attachment downloads (scoped files, Space avatars, DM
    /// files) that may run at once; the others wait for a slot, showing their
    /// own progress unchanged. Taken before the `network` lock, held for the
    /// whole download, which runs with that lock released.
    attachment_fetch_slots: tokio::sync::Semaphore,
    lifecycle_serialization: AsyncMutex<()>,
    terminal_shutdown_outcome: Mutex<Option<DesktopShutdownOutcome>>,
    shutdown_failure: Mutex<Option<DesktopNetworkFailure>>,
    #[cfg(test)]
    content_test_gates: AsyncMutex<attachment_selections::DesktopContentTestGates>,
    attachment_selections: Mutex<AttachmentSelectionRegistry>,
    /// The files the operating system dropped on the window, which a drop may add to a
    /// selection (test round 1, wave 4; see `state/composer_attachments.rs`).
    dropped_paths: Mutex<composer_attachments::DroppedPaths>,
    pending_pastes: Arc<Mutex<composer_attachments::PendingPastes>>,
    /// This session's running and failed DM file fetches (test round 1,
    /// T29h; see `state/dm_attachments.rs`).
    dm_attachment_transfers: Mutex<DmAttachmentTransfers>,
    /// What the webview last said of automatic photo downloads.
    dm_photo_choice: Arc<dm_automatic_downloads::DmPhotoChoice>,
    /// This session's running Space file fetches, which
    /// `scoped_cancel_attachment_fetch` ends (see
    /// `state/scoped_fetch_cancellation.rs`).
    scoped_fetch_cancellations: ScopedFetchCancellations,
    content_resource_signals: tokio::sync::watch::Sender<ContentResourceSignals>,
    device_revocation_notice: Mutex<Option<LocalDeviceBinding>>,
    device_revocation_events: tokio::sync::broadcast::Sender<CurrentDeviceRevocationResponse>,
    #[cfg(test)]
    content_custody_gate: Mutex<Option<NetworkOperationTestGate>>,
    last_foreground: Mutex<Option<std::time::Instant>>,
    network_condition: Mutex<NetworkCondition>,
    network_generation_value: AtomicU64,
    network_generation_exhausted: AtomicBool,
    network_generation: tokio::sync::broadcast::Sender<u64>,
    network_start_retry: tokio::sync::watch::Sender<Option<u64>>,
    friend_invite: Mutex<Option<String>>,
    /// Report B: the latest friend code preview, which a request by that
    /// code reuses (see `state/short_codes.rs`).
    friend_code_previews: Mutex<
        short_codes::FriendCodePreviews<(
            hub_core::friend_invite::FriendInvite,
            u8,
            Option<String>,
        )>,
    >,
    /// "Add a bot": the latest resolved card, which the confirmed add reuses.
    bot_add_preview: Mutex<Option<short_codes::BotAddPreview>>,
    #[cfg(test)]
    friend_invite_publication_gates: AsyncMutex<FriendInvitePublicationTestGates>,
    #[cfg(test)]
    friend_control_gates: AsyncMutex<NetworkOperationTestGates>,
    #[cfg(test)]
    delivery_action_gates: AsyncMutex<NetworkOperationTestGates>,
    #[cfg(test)]
    pairing_approval_gates: AsyncMutex<NetworkOperationTestGates>,
    #[cfg(test)]
    contact_mutation_gates: AsyncMutex<NetworkOperationTestGates>,
    #[cfg(test)]
    device_revoke_gates: AsyncMutex<NetworkOperationTestGates>,
    /// #180: the friendships a device removal re-syncs first, named by a test.
    #[cfg(test)]
    removal_resync_override: std::sync::Mutex<Option<Vec<AccountId>>>,
    #[cfg(test)]
    joiner_pairing_start_gates: AsyncMutex<NetworkOperationTestGates>,
    #[cfg(test)]
    device_unlock_gates: AsyncMutex<NetworkOperationTestGates>,
    /// Every device-vault unlock this state's commands ran, for tests that
    /// bound how often a list read unlocks.
    #[cfg(test)]
    device_unlocks: std::sync::atomic::AtomicUsize,
    /// Every "DM opened" profile-card ask, for tests that require the DM list
    /// never to fire one.
    #[cfg(test)]
    dm_open_profile_card_asks: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    account_export_gates: AsyncMutex<NetworkOperationTestGates>,
    #[cfg(test)]
    account_lifecycle_gates: AsyncMutex<NetworkOperationTestGates>,
    /// Parks `shutdown_network_with_content_deadline` immediately before
    /// `shutdown_content_storage`, after `self.operations` has already been
    /// released for the network/mailbox teardown - lets tests observe that
    /// operations-only queries and post-flag commands are not blocked behind
    /// the rest of teardown. See M09 lock-narrowing notes on
    /// `shutdown_network_with_content_deadline`.
    #[cfg(test)]
    shutdown_teardown_gate: AsyncMutex<Option<NetworkOperationTestGate>>,
    content_storage_degraded: AtomicBool,
    shutting_down: AtomicBool,
    /// Voice channels (plan slice V8; see `state/scoped_voice.rs`).
    voice: Arc<DesktopVoice>,
    /// DM voice calls and the call log (see `state/dm_calls.rs`).
    dm_calls: Arc<DesktopDmCalls>,
    /// The account's mailbox choice (plan slice M07i; see
    /// `state/mailbox_settings.rs`).
    mailbox_settings: DesktopMailboxSettings,
    /// The relay choice (plan slice N1; see `state/relay_settings.rs`).
    relay_settings: DesktopRelaySettings,
    connection_privacy: DesktopConnectionPrivacy,
    /// Whether link previews may fetch (see `state/link_previews.rs`).
    link_previews: DesktopLinkPreviews,
    /// What the account endpoint's relays do, for this whole process.
    relay_status: RelayStatusPublisher,
    /// Status sharing and typing indicators (plan slices S44f and S45c; see
    /// `state/presence_settings.rs`).
    presence_settings: DesktopPresenceSettings,
    /// This device's activity-status settings and latest local sample
    /// (owner-approved 2026-11-30; see `state/activity_status.rs`).
    activity_status: DesktopActivityStatus,
    /// This device's per-friend poke mutes (see `state/poke_settings.rs`).
    poke_settings: DesktopPokeSettings,
    push_settings: DesktopPushSettings,
    /// This account's answer to the mini-app catalog's GitHub IP notice (see
    /// `state/webxdc_catalog.rs`).
    webxdc_catalog: DesktopWebxdcCatalog,
    /// The effective storage quota agreed to for each Yapp bundle
    /// (`state/yapp_storage.rs`).
    yapp_storage: yapp_storage::DesktopYappStorage,
    /// What this account's Yapps still have to send (`state/yapp_outgoing.rs`).
    yapp_outgoing: yapp_outgoing::YappOutgoing,
    /// Yapp permissions and device-local reminders (`webxdc/notify.rs`).
    yapp_notify: Arc<crate::yapp_notify::YappNotifyStore>,
    /// This account's sticker catalog consent and generation (see
    /// `state/sticker_catalog.rs`).
    sticker_catalog: DesktopStickerCatalog,
    /// Backups to trusted friends (P-ACCOUNT-BACKUP; see `state/backup_production.rs`).
    backup_production: backup_production::BackupProduction,
    mirror_spaces: DesktopMirrorSpaces,
    /// #170: the Spaces this device chose to wake, beside the mirrors.
    space_wake_wakers: DesktopSpaceWakers,
    /// 0.0.1 test #75: the Spaces this device is still fetching (see
    /// `state/syncing_spaces.rs`).
    syncing_spaces: DesktopSyncingSpaces,
    /// The file uploads running now, for the sync status (see
    /// `state/sync_uploads.rs`).
    sync_uploads: Arc<SyncUploads>,
    /// R7-4: the Spaces whose relays this device trusts in privacy mode (see
    /// `state/space_relay_trust.rs`).
    space_relay_trust: DesktopSpaceRelayTrust,
    /// What this machine knows of the account's devices beyond the account's own records (see
    /// `state/device_book.rs`).
    device_book: DeviceBook,
    /// Explicit names the person chose for this machine, per device generation (see
    /// `state/local_device_label.rs`).
    local_device_labels: LocalDeviceLabelOverrides,
    /// The app password's lock (test round 1, T30; see `state/app_lock.rs`).
    app_lock: DesktopAppLock,
    /// #173: the locked chats and their open session (see `state/chat_lock.rs`).
    chat_lock: Arc<DesktopChatLock>,
    /// The deadhand's wipe and timer (test round 1, T44; see
    /// `state/deadhand.rs`).
    deadhand: DesktopDeadhand,
    /// Screen sharing and this device's "Help relay calls and streams" choice (T13; see
    /// `state/screen_share.rs`).
    screen_share: Arc<DesktopScreenShare>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DesktopShutdownOutcome {
    revision: Option<u64>,
    clean: bool,
    content_operations_drained: bool,
}

struct ShutdownCancellationGuard<'a> {
    state: &'a DesktopState,
    armed: bool,
}

impl Drop for ShutdownCancellationGuard<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let _ = self
            .state
            .record_shutdown_failure(DesktopNetworkFailure::ShutdownInterrupted, true);
    }
}

/// Releases an `account_lifecycle` reservation back to `Idle` when dropped -
/// on every return path of the command that installed it (success, a mapped
/// vault error, an early `?`, or a panic unwind), so a reservation can never
/// outlive its command. See `DesktopState::reserve_account_lifecycle`.
struct AccountLifecycleReservation<'a> {
    state: &'a DesktopState,
}

impl Drop for AccountLifecycleReservation<'_> {
    fn drop(&mut self) {
        *self.state.account_lifecycle.lock_unpoisoned() = AccountLifecycleState::Idle;
    }
}

impl DesktopShutdownOutcome {
    #[must_use]
    pub const fn is_clean(self) -> bool {
        self.clean
    }

    #[cfg(all(test, windows))]
    #[must_use]
    pub const fn revision(self) -> Option<u64> {
        self.revision
    }

    #[cfg(test)]
    #[must_use]
    pub const fn content_operations_drained(self) -> bool {
        self.content_operations_drained
    }

    #[cfg(test)]
    pub(crate) const fn for_test(clean: bool) -> Self {
        Self {
            revision: None,
            clean,
            content_operations_drained: clean,
        }
    }
}

const CONTENT_GC_BATCH_LIMIT: usize = 8;

/// What the GC loop does after one of its runs (BE-02).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentGcFollowUp {
    /// Nothing before the next regular maintenance.
    Idle,
    /// A collection gave way to content in use: the collection is retried soon, a bounded
    /// number of times.
    GaveWay,
    /// A collection filled its whole batch, so more blobs may be collectable now: the
    /// collection continues after a short pause, one bounded batch at a time (pass-3 D2-04).
    Backlog,
}

#[derive(Clone, Copy)]
enum StartupAccount {
    Uninitialized,
    /// Sealed pending credentials exist, but no local authority is installed.
    Restoring(AccountId),
    Ready(LocalIdentity),
    Recovering(LocalIdentity),
    RecoveryRequired(Option<LocalIdentity>),
}

/// Which account-lifecycle command installed the current `account_lifecycle`
/// reservation (see `DesktopState::reserve_account_lifecycle`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum AccountLifecycleKind {
    Create,
    Import,
    BackupResume,
    BackupConfirm,
}

/// Mutual-exclusion state for the four account-lifecycle commands
/// (`create_account`, `import_account`, `resume_account_backup`,
/// `confirm_account_backup`), each of which calls a platform vault function
/// that can block indefinitely on an OS prompt (Secret Service / Keychain).
/// A reservation is installed under a short `operations` acquisition,
/// `operations` is released for the vault call itself, and the reservation
/// is released (back to `Idle`) once the command finishes - see
/// `AccountLifecycleReservation`. `joiner_pairing`'s `Starting` reservation
/// checks this too (`require_account_lifecycle_idle`), and this checks
/// `require_joiner_pairing_inactive`/`require_uninitialized_account`-style
/// account state, so a pairing start and an account create/import can never
/// both be mid-flight at once.
enum AccountLifecycleState {
    Idle,
    Reserved(AccountLifecycleKind),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum NetworkStatus {
    Unconfigured,
    WaitingForAccount,
    Starting,
    Ready,
    Error,
    Stopped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct NetworkCondition {
    status: NetworkStatus,
    failure: Option<DesktopNetworkFailure>,
}

impl NetworkCondition {
    const fn healthy(status: NetworkStatus) -> Self {
        Self {
            status,
            failure: None,
        }
    }

    const fn failed(failure: DesktopNetworkFailure) -> Self {
        Self {
            status: NetworkStatus::Error,
            failure: Some(failure),
        }
    }

    /// Swarm spam run 3: a start that failed transiently and is tried again
    /// after a backoff still shows as starting, its failure kept for the
    /// diagnostics; only a permanent failure is an error.
    const fn retrying(failure: DesktopNetworkFailure) -> Self {
        Self {
            status: NetworkStatus::Starting,
            failure: Some(failure),
        }
    }

    /// What the network shows while it refreshes: starting only when the refresh
    /// really starts or recovers the runtime. Reconciling a running network keeps
    /// the status it has (`None`), so the top-right pill does not flicker on
    /// every route change.
    fn while_refreshing(network: &DesktopNetwork) -> Option<Self> {
        network
            .refresh_starts_runtime()
            .then_some(Self::healthy(NetworkStatus::Starting))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DesktopNetworkFailure {
    AccountStateUnavailable,
    RuntimeUnavailable,
    DeviceRevoked,
    NetworkGenerationExhausted,
    Supervisor(AccountNetworkFailureClass),
    NetworkShutdown,
    ShutdownInterrupted,
    ContentShutdown,
    /// A `Starting` joiner-pairing reservation did not resolve (discard or
    /// restore) within `JOINER_PAIRING_START_DRAIN_TIMEOUT` during shutdown.
    JoinerPairingShutdown,
}

impl DesktopNetworkFailure {
    const fn as_code(self) -> &'static str {
        match self {
            Self::AccountStateUnavailable => "account_state_unavailable",
            Self::RuntimeUnavailable => "runtime_unavailable",
            Self::DeviceRevoked => "device_revoked",
            Self::NetworkGenerationExhausted => "network_generation_exhausted",
            Self::Supervisor(failure) => failure.as_code(),
            Self::NetworkShutdown => "network_shutdown",
            Self::ShutdownInterrupted => "shutdown_interrupted",
            Self::ContentShutdown => "content_shutdown",
            Self::JoinerPairingShutdown => "joiner_pairing_shutdown",
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountBackupResponse {
    snapshot: AppSnapshot,
    verification_positions: [usize; BACKUP_VERIFICATION_WORDS],
    #[serde(serialize_with = "serialize_secret")]
    backup_words: Zeroizing<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovedPairingResponse {
    snapshot: AppSnapshot,
    paired_device_id: String,
    paired_device_generation: u32,
}

impl ApprovedPairingResponse {
    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.snapshot.revision()
    }
}

impl AccountBackupResponse {
    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.snapshot.revision()
    }
}

impl fmt::Debug for AccountBackupResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AccountBackupResponse")
            .field("snapshot", &self.snapshot)
            .field("backup_words", &"[REDACTED]")
            .finish()
    }
}

#[derive(Debug)]
pub enum DesktopStateError {
    StateUnavailable,
    GifProviderUnavailable,
    GifProviderInvalid,
    PushSettingsUnavailable,
    ConnectionPrivacyUnavailable,
    ConnectionPrivacyRestart,
    LinkPreviewsUnavailable,
    InvalidPushToken,
    AccountExists,
    InvalidSeedPhrase,
    SeedInputTooLong,
    BackupUnavailable,
    BackupNotPending,
    BackupInputInvalid,
    BackupVerificationFailed,
    BackupResumeFailed,
    BackupProjection,
    AccountInitialization,
    PlatformVaultUnavailable,
    PlatformVaultAccessFailed,
    AccountProjection(Box<AccountProjectionError>),
    DeviceProjection,
    InvalidAccountId,
    InvalidRequestId,
    /// #182: a DM-history share refusal, named by its command error code.
    DmHistoryShare(&'static str),
    InvalidDeliveryId,
    InvalidArchiveSequence,
    InvalidPairingCode,
    PairingCodeTooLong,
    PairingUnavailable,
    PairingApproval,
    /// UX-3: the new device's code ran out before this device used it.
    PairingCodeExpired,
    /// UX-3: the new device could not be reached at the address its code names.
    PairingDeviceUnreachable,
    /// UX-3: the two devices' clocks are more than the allowed skew apart.
    PairingClockSkew,
    /// UX-3: the `hubjoin:` code this new device was given had already run out.
    PairingInvitationExpired,
    /// UX-4: the person cancelled the approval while it was connecting.
    PairingCancelled,
    /// UX-2: no pairing code stands under the typed short code.
    PairingShortCodeNotFound,
    /// UX-2: too many short codes were tried in the last minute.
    PairingShortCodeRateLimited,
    /// T49: this device's person chose "They don't match".
    PairingWordsMismatch,
    /// T49: the other device ended the comparison, or a proof was invalid.
    PairingWordsRejected,
    /// T49: the words were not confirmed within their 120 second life.
    PairingWordsTimedOut,
    /// The pairing code was consumed by an earlier approval on this device. The joiner
    /// finishes through pairing recovery; the code is never accepted twice.
    PairingCodeUsed,
    /// The new device's keystore refused to keep its keys (none, or locked).
    PairingJoinerKeystore,
    /// #79: a `hubjoin:` code was given to the device that should show one.
    PairingCodeForNewDevice,
    /// #79: a `hubpair:` code was given to the device that should join with one.
    PairingCodeForExistingDevice,
    /// P-DEVICE-CAP: the account already has its most devices; the joiner
    /// was told so and stops.
    PairingDeviceLimit,
    PairingInProgress,
    PairingNotActive,
    PairingStart,
    /// The joining device's new endpoint had no route its pairing code
    /// could name yet (no home relay connected in time); starting again in
    /// a moment can succeed.
    PairingNetworkNotReady,
    PairingRecovery,
    FriendInviteTooLong,
    InvalidFriendInvite,
    DisplayNameTooLong,
    InvalidDisplayName,
    FriendNetworkUnavailable,
    FriendInviteServiceUnreachable,
    FriendInviteRegistrationRejected,
    FriendInvitePreparation,
    FriendControl,
    FriendRequestNotSynced,
    FriendLimitReached,
    /// Rule 2.1: the account is a friend already, so no new request is sent.
    FriendAlreadyFriends,
    /// Test 0.0.1 #84: the friend's current device route could not be used, so the action
    /// did not reach them; their restored or changed device may still be syncing.
    FriendRouteUnavailable,
    ContentTypeTooLong,
    InvalidContentType,
    PacketPayloadTooLarge,
    /// FE-02: a send request id or intent the app handed over is malformed.
    InvalidSendRequest,
    /// FE-02: this device keeps its most unsent messages already.
    PendingSendsFull,
    /// FE-02: this device's unsent messages could not be kept or read.
    PendingSendStorage,
    /// FE-02: the send request committed already as another message.
    SendRequestMismatch,
    PacketNetworkUnavailable,
    PacketDelivery,
    ActivityProjection,
    MessageHistory,
    /// Test round 1, T20: a DM reply named a DM of another conversation.
    DirectMessageReplyOutsideConversation,
    /// A GIF reference failed the GIPHY media grammar.
    GifInvalid,
    /// P-MULTI-DEVICE-DM, D4: an edit or delete named no own DM of the
    /// conversation that this device holds.
    DirectMessageChangeUnavailable,
    /// P-MULTI-DEVICE-DM, D4: an edit's text was blank.
    DirectMessageEditEmpty,
    DirectMessageReactionUnavailable,
    DirectMessageReactionAtCapacity,
    /// Polls: a marked poll message's fixed fallback text is not editable.
    PollMessageNotEditable,
    /// Polls: the target has no definition this device holds.
    PollNotFound,
    /// Polls: the vote or end arrived after the effective end.
    PollClosed,
    /// Polls: the author already ended this poll.
    PollAlreadyEnded,
    /// Polls: only the poll message's author may end it.
    PollNotAuthor,
    /// Polls: the choice set does not fit the poll.
    PollInvalidChoices,
    /// Polls: the fallback message went out but its definition did not.
    PollSetupFailed,
    /// #142: the DM to pin is not held in this conversation.
    DmPinTargetMissing,
    ContentResourcePolicy,
    ContentResourcePolicyStale,
    ContentResourcePolicyRefreshPending,
    DeliveryAction,
    DeliveryNotRetryable,
    InvalidDeviceId,
    CannotRevokeLocalDevice,
    DeviceGenerationUnknown,
    DeviceGenerationNotActive,
    DeviceAdminRequired,
    DeviceAdminUnavailable,
    /// A reset of this device was asked for while it is not revoked.
    DeviceNotRevoked,
    RootSeedMismatch,
    DeviceAdminImport,
    DeviceRevoke,
    DeviceUnlock,
    /// E3: a removed-device cleanup named a device the account list does not show as revoked or
    /// being removed.
    DeviceCleanupNotRemoved,
    FriendDecision,
    /// Plan slice S40b: an unblock of a contact that is not blocked.
    ContactNotBlocked,
    /// A friend removal for an account that is no friend here.
    ContactNotFriend,
    /// Plan slice FF1: neither a short code of 10 code characters nor a
    /// permanent code.
    CodeMalformed,
    /// A future permanent-code family stays unsupported without changing saved data.
    CodeUnsupported,
    /// Plan slice FF1: no record, or none that opens, stands under the code.
    CodeNotFound,
    /// Plan slice FF1: the code's ticket has expired.
    CodeExpired,
    /// Plan slice FF1: the short-code registry is unreachable.
    CodeUnreachable,
    /// Plan slice FF1: a friend code where a Space code was asked, or the
    /// reverse.
    CodeWrongKind,
    /// R-FRIEND-1: the code no longer stands for the account or Space its
    /// preview showed.
    CodeTargetChanged,
    /// "Add a bot": the bot's endpoint answered nothing usable.
    BotAddUnavailable,
    /// "Add a bot": the requested join mode is not standard or mirror.
    BotAddInvalidMode,
    /// "Add a bot": the group's invite for the bot waits for an admin's
    /// approval, so nothing was sent to the bot.
    BotAddPendingApproval,
    /// Plan slice FF1: this device shares as many Space codes as it may.
    SpaceCodesFull,
    /// Plan slice FF1: what the Space member's device handed out is no
    /// usable friend invite.
    MemberFriendCodeUnavailable,
    /// Report B: no session reached the Space member in time; it is most
    /// likely offline.
    MemberUnreachable,
    /// Report B: the Space member's device did not answer in time.
    MemberInviteTimedOut,
    /// Report B: the Space member takes no friend requests from Space
    /// members.
    MemberRefusesFriendRequests,
    /// Report B: an ask of the same member is still pending.
    MemberInviteBusy,
    /// Backlog item 7h: a newcomer on probation in the Space sends no friend
    /// request from it to a member who is no friend.
    FriendRequestOnProbation,
    /// Backlog item 7h: who may send friend requests could not be kept.
    FriendRequestSettingUnavailable,
    /// Plan slice FF1: any other short-code failure.
    ShortCodeFailed,
    ProfileTextTooLong,
    ProfileUpdate,
    ProfileRefreshPending,
    /// Test round 1, T9: the profile photo to set is no small avatar
    /// (`hub_core::profile_avatar`), or no base64.
    ProfileAvatarInvalid(hub_core::profile_avatar::SmallAvatarError),
    /// Test round 1, T9: the profile photo read failed.
    ProfileAvatarUnavailable,
    /// C25: the profile banner to set is no built-in backdrop key's shape.
    ProfileBannerInvalid,
    InvalidSpaceId,
    InvalidSpaceChannelId,
    SpaceAuthorityUnavailable,
    SpaceAttachmentSelectionInvalid,
    /// File safety: a file of the send keeps its metadata (it may carry an
    /// author, a location or dates) and the sender did not agree to send it
    /// as it is.
    AttachmentMetadataUnremovable,
    SpaceAttachmentSelectionExpired,
    SpaceAttachmentSelectionInUse,
    SpaceAttachmentSelectionCapacity,
    SpaceAttachmentSelectionEntropyUnavailable,
    SpaceAttachmentPickerUnavailable,
    SpaceAttachmentSourceUnavailable,
    /// The operating system refused to protect a received file before publication.
    AttachmentProtectionFailed,
    /// The selected received file no longer matches the reviewed save intent.
    AttachmentSaveIntentChanged,
    /// A received file no longer matches the descriptor chosen for its download.
    AttachmentFetchIntentChanged,
    /// A native automatic download exceeds its bounded content budget.
    AttachmentAutomaticDownloadLimit,
    /// Test round 1, wave 4: a message carries no more files than its selection holds, so a
    /// pasted or dropped file found the tray full.
    SpaceAttachmentSelectionFull,
    /// A pasted file, or the copies staged for pasted files together, are larger than a paste may
    /// be.
    SpaceAttachmentPasteTooLarge,
    /// A paste holds nothing, or bytes that are no base64.
    SpaceAttachmentPasteInvalid,
    /// The device could not write the copy of a pasted file.
    SpaceAttachmentStagingUnavailable,
    MailboxSettingsUnavailable,
    /// The requested configuration removes a root-bound service pin.
    MailboxSettingsInUse,
    /// A custom relay list breaks the relay URL rules (plan slice N1).
    RelayUrlsInvalid(hub_net::CustomRelaysError),
    RelaySettingsUnavailable,
    /// A pasted server link does not decode, or names unusable relays or
    /// mailbox (`state/server_link.rs`).
    ServerLinkInvalid(ServerLinkError),
    /// The relay at `index` of a server link did not answer its probe.
    ServerLinkRelayUnreachable {
        index: usize,
    },
    /// The custom relay at `index` of a relay choice being saved did not
    /// answer its probe; nothing was saved.
    RelayUnreachable {
        index: usize,
    },
    /// The presence settings could not be saved (plan slice S44f).
    PresenceSettingsUnavailable,
    /// This device's activity-status settings could not be saved.
    ActivitySettingsUnavailable,
    /// Activity detection or its presence update could not run.
    ActivityStatusUnavailable,
    /// The local per-friend poke mutes could not be saved.
    PokeSettingsUnavailable,
    /// This account's receipt choice could not be read or saved.
    ReceiptSettingsUnavailable,
    Scoped(ScopedErrorKind),
    /// Soundboard: this device's plays are spent; the next comes back in `retry_after_ms`.
    SoundboardRateLimited {
        retry_after_ms: u64,
    },
    /// A DM call command was refused (see `state/dm_calls.rs`).
    DmCall(dm_calls::DmCallErrorKind),
    /// A DM file command was refused (test round 1, T29h; see
    /// `state/dm_attachments.rs`).
    DmAttachment(dm_attachments::DmAttachmentErrorKind),
    /// An app password or lock command was refused, or a device command
    /// while the app password keeps the keys sealed (test round 1, T30; see
    /// `state/app_lock.rs`).
    AppLock(AppLockErrorKind),
    /// A screen share command was refused (T13; see `state/screen_share.rs`).
    ScreenShare(screen_share::ScreenShareErrorKind),
    /// Note 33, S3: a mini app command was refused, named by its command error code.
    #[cfg_attr(not(windows), allow(dead_code))]
    Webxdc(&'static str),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AccountProjectionDiagnostic {
    LocalIdentityUnavailable,
    AccountMismatch,
    StoreUnavailable,
    AccountViewUnavailable,
    ProfileCacheUnavailable,
    RelationshipUnavailable,
    FriendCodeUnavailable,
    DeviceProjectionUnavailable,
    ProjectionSourceMismatch,
    InvalidContactState,
    RequestPreviewUnavailable,
    RequestPreviewInvalid,
}

impl AccountProjectionDiagnostic {
    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::LocalIdentityUnavailable => "local_identity_unavailable",
            Self::AccountMismatch => "account_mismatch",
            Self::StoreUnavailable => "store_unavailable",
            Self::AccountViewUnavailable => "account_view_unavailable",
            Self::ProfileCacheUnavailable => "profile_cache_unavailable",
            Self::RelationshipUnavailable => "relationship_unavailable",
            Self::FriendCodeUnavailable => "friend_code_unavailable",
            Self::DeviceProjectionUnavailable => "device_projection_unavailable",
            Self::ProjectionSourceMismatch => "projection_source_mismatch",
            Self::InvalidContactState => "invalid_contact_state",
            Self::RequestPreviewUnavailable => "request_preview_unavailable",
            Self::RequestPreviewInvalid => "request_preview_invalid",
        }
    }
}

impl DesktopStateError {
    pub(crate) fn account_projection_diagnostic(&self) -> Option<AccountProjectionDiagnostic> {
        let Self::AccountProjection(error) = self else {
            return None;
        };
        Some(match error.as_ref() {
            AccountProjectionError::LocalIdentityUnavailable => {
                AccountProjectionDiagnostic::LocalIdentityUnavailable
            }
            AccountProjectionError::AccountMismatch => AccountProjectionDiagnostic::AccountMismatch,
            AccountProjectionError::Store(_) => AccountProjectionDiagnostic::StoreUnavailable,
            AccountProjectionError::AccountView(_) => {
                AccountProjectionDiagnostic::AccountViewUnavailable
            }
            AccountProjectionError::ProfileCache(_) => {
                AccountProjectionDiagnostic::ProfileCacheUnavailable
            }
            AccountProjectionError::Relationship(_) => {
                AccountProjectionDiagnostic::RelationshipUnavailable
            }
            AccountProjectionError::FriendCode(_) => {
                AccountProjectionDiagnostic::FriendCodeUnavailable
            }
            AccountProjectionError::Device(_) => {
                AccountProjectionDiagnostic::DeviceProjectionUnavailable
            }
            AccountProjectionError::ProjectionSourceMismatch => {
                AccountProjectionDiagnostic::ProjectionSourceMismatch
            }
            AccountProjectionError::InvalidContactState => {
                AccountProjectionDiagnostic::InvalidContactState
            }
            AccountProjectionError::RequestPreviewUnavailable => {
                AccountProjectionDiagnostic::RequestPreviewUnavailable
            }
            AccountProjectionError::RequestPreviewInvalid => {
                AccountProjectionDiagnostic::RequestPreviewInvalid
            }
        })
    }
}

fn map_profile_authoring_error(error: ProfileAuthoringError) -> DesktopStateError {
    // Bounded diagnostics: never log profile fields, vaults, or error prose.
    // In particular, a first photo write may fail at filesystem publication
    // while a retry reads its retained staging copy. Keep its errno visible.
    if let ProfileAuthoringError::Photo(hub_app::ProfilePhotoError::Io(io)) = &error {
        tracing::warn!(kind = ?io.kind(), errno = io.raw_os_error(), "profile photo filesystem operation failed");
    }
    let reason = match &error {
        ProfileAuthoringError::AccountNotInitialized => "account_not_initialized",
        ProfileAuthoringError::ProfileUnavailable => "profile_unavailable",
        ProfileAuthoringError::NoProfile => "no_profile",
        ProfileAuthoringError::NotAutomated => "not_automated",
        ProfileAuthoringError::CommandFile(_) => "bot_commands_unavailable",
        ProfileAuthoringError::InvalidAvatar(_) => "invalid_avatar",
        ProfileAuthoringError::LocalDeviceMismatch => "local_device_mismatch",
        ProfileAuthoringError::LocalDeviceInactive => "local_device_inactive",
        ProfileAuthoringError::RevisionExhausted => "revision_exhausted",
        ProfileAuthoringError::SourceSequenceExhausted => "source_sequence_exhausted",
        ProfileAuthoringError::OperationRejected => "operation_rejected",
        ProfileAuthoringError::ConcurrentSourceUpdates => "concurrent_source_updates",
        ProfileAuthoringError::CommittedProjectionPending { .. } => "projection_pending",
        ProfileAuthoringError::CommittedRecoveryPending { .. } => "recovery_pending",
        ProfileAuthoringError::Canonical(_) => "canonical",
        ProfileAuthoringError::Limit(_) => "limit",
        ProfileAuthoringError::Crypto(_) => "crypto",
        ProfileAuthoringError::Store(_) => "store",
        ProfileAuthoringError::Photo(_) => "photo",
        ProfileAuthoringError::Source(_) => "source",
        ProfileAuthoringError::Document(_) => "document",
        ProfileAuthoringError::Publication(_) => "publication",
        ProfileAuthoringError::Rebuild(_) => "rebuild",
        ProfileAuthoringError::Recovery(_) => "recovery",
        ProfileAuthoringError::CoreAuthoring(_) => "core_authoring",
    };
    tracing::warn!(reason, "profile authoring failed");
    #[cfg(target_os = "android")]
    {
        // Profile authoring prepares the view without publishing it, so no store error of a
        // view publication reaches here.
        let category = match &error {
            ProfileAuthoringError::Rebuild(hub_app::RebuildAccountViewError::Prepare(_)) => {
                "rebuild_prepare"
            }
            ProfileAuthoringError::Rebuild(hub_app::RebuildAccountViewError::Authority(_)) => {
                "rebuild_authority"
            }
            ProfileAuthoringError::Photo(hub_app::ProfilePhotoError::Io(_)) => "photo_io",
            ProfileAuthoringError::Photo(hub_app::ProfilePhotoError::Invalid) => "photo_invalid",
            ProfileAuthoringError::Photo(hub_app::ProfilePhotoError::Unauthorized) => {
                "photo_unauthorized"
            }
            ProfileAuthoringError::Photo(hub_app::ProfilePhotoError::Authority(_)) => {
                "photo_authority"
            }
            _ => reason,
        };
        let io = match &error {
            ProfileAuthoringError::Photo(hub_app::ProfilePhotoError::Io(io)) => Some(io),
            _ => None,
        };
        android_profile_diagnostic(category, io);
    }
    match error {
        ProfileAuthoringError::InvalidAvatar(error) => {
            DesktopStateError::ProfileAvatarInvalid(error)
        }
        ProfileAuthoringError::CommittedProjectionPending { .. }
        | ProfileAuthoringError::CommittedRecoveryPending { .. } => {
            DesktopStateError::ProfileRefreshPending
        }
        _ => DesktopStateError::ProfileUpdate,
    }
}

/// The mobile log ring has no export API. Forward only bounded, public error
/// categories to Android's system log, never an error's Display/Debug text.
#[cfg(target_os = "android")]
fn android_profile_diagnostic(category: &'static str, io: Option<&std::io::Error>) {
    use std::ffi::{CString, c_char, c_int};
    #[link(name = "log")]
    unsafe extern "C" {
        fn __android_log_write(priority: c_int, tag: *const c_char, text: *const c_char) -> c_int;
    }
    // android/log.h: UNKNOWN=0, DEFAULT=1, VERBOSE=2, DEBUG=3, INFO=4, WARN=5.
    const ANDROID_LOG_WARN: c_int = 5;
    let text = match io {
        Some(io) => format!(
            "category={category} io_kind={:?} errno={:?}",
            io.kind(),
            io.raw_os_error()
        ),
        None => format!("category={category}"),
    };
    let (Ok(tag), Ok(text)) = (CString::new("YappersProfile"), CString::new(text)) else {
        return;
    };
    // SAFETY: the documented NDK function consumes two NUL-terminated strings
    // synchronously. Both owned CStrings remain alive throughout this call.
    unsafe {
        let _ = __android_log_write(ANDROID_LOG_WARN, tag.as_ptr(), text.as_ptr());
    }
}

#[derive(Debug, thiserror::Error)]
pub enum DesktopOpenError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    NetworkConfig(#[from] DesktopNetworkConfigError),
    #[error(transparent)]
    PairingRecovery(#[from] hub_app::PairingRecoveryError),
    #[error(transparent)]
    ContentStorage(#[from] DesktopContentInitializationError),
    #[error(transparent)]
    Deadhand(#[from] hub_app::DeadhandError),
    #[error("the local account could not be activated: {0}")]
    AccountActivation(#[source] LocalAccountActivationError),
    /// S1: the OS keystore refused the data key on [`KEYSTORE_RETRY_LIMIT`] earlier starts too.
    #[error("the OS keystore refused the data key on several starts: {0}")]
    DataKeyRefused(#[source] StoreError),
}

/// Runs `work` for at most `deadline`; `None` means the answer did not come in time.
async fn within_deadline<T>(
    deadline: Duration,
    work: impl std::future::Future<Output = T>,
) -> Option<T> {
    tokio::time::timeout(deadline, work).await.ok()
}

/// M5/T1: what a ready account's device-vault unlock means for the start.
///
/// Only an error that proves the vault can never open again fails the start with Start fresh: an
/// identity mismatch, a payload the released key does not authenticate (including one sealed for
/// another protector), damaged record bytes, a version field this build does not read, or a
/// Windows DPAPI refusal. A keystore that refuses or is missing right now (a dismissed Linux
/// keyring, an Android keystore plugin that is not up yet) gets its own code and Retry first.
/// Anything else leaves the start alone: the network's own unlock retries it.
fn device_vault_failure(error: &hub_app::LocalDeviceUnlockError) -> Option<DesktopStartupFailure> {
    use hub_app::LocalDeviceUnlockError as Unlock;
    use hub_crypto::VaultError;
    use hub_store::VaultAccessError as Access;
    match error {
        Unlock::DeviceIdentityMismatch | Unlock::EndpointIdentityMismatch => {
            Some(DesktopStartupFailure::StoreCorrupt)
        }
        // The keystore released its key and the record still fails: damaged bytes, not a
        // keystore that may come back.
        #[cfg(windows)]
        Unlock::Vault(Access::Vault(VaultError::UnlockFailed)) => {
            Some(DesktopStartupFailure::StoreCorrupt)
        }
        Unlock::Vault(Access::Vault(VaultError::NeedsNewerApp(_))) => {
            Some(DesktopStartupFailure::NewerAppRequired)
        }
        Unlock::Vault(Access::Vault(
            VaultError::InvalidPayload
            | VaultError::InvalidRecord
            | VaultError::WrongRecordKind
            | VaultError::RecordTooLarge
            // The 0.0.1 pre-release layout is refused as that generation: Start fresh, never
            // an app update.
            | VaultError::OlderFormat(_)
            // S1: the record is sealed for a protector this device does not have; no retry can
            // bring that protector back.
            | VaultError::ProtectorMismatch,
        )) => Some(DesktopStartupFailure::StoreCorrupt),
        Unlock::Store(error) | Unlock::Vault(Access::Store(error))
            if error.failure_kind() == StoreFailureKind::NeedsNewerApp =>
        {
            Some(DesktopStartupFailure::NewerAppRequired)
        }
        Unlock::Store(error) | Unlock::Vault(Access::Store(error))
            if error.failure_kind() == StoreFailureKind::Corrupt =>
        {
            Some(DesktopStartupFailure::StoreCorrupt)
        }
        #[cfg(not(windows))]
        Unlock::Vault(Access::Vault(VaultError::UnlockFailed)) => {
            Some(DesktopStartupFailure::KeystoreUnavailable)
        }
        Unlock::Vault(Access::Vault(
            VaultError::ProtectorUnavailable
            | VaultError::ProtectionFailed
            | VaultError::UnlockThrottled { .. },
        )) => Some(DesktopStartupFailure::KeystoreUnavailable),
        _ => None,
    }
}

/// S1: consecutive keystore refusals remembered across starts before Start fresh is offered.
const KEYSTORE_RETRY_LIMIT: u32 = 3;

/// S1: a keystore credential whose refusals are counted. Each keeps its own count beside the data
/// files, so a Start fresh moves it away with them, a new empty folder counts from zero, and one
/// credential opening never clears the other's refusals.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KeystoreCredential {
    /// The account's device vault, checked once the store opened.
    DeviceVault,
    /// The data folder's data-at-rest key (ADR 0067), opened before the store.
    DataKey,
}

impl KeystoreCredential {
    const fn retry_file(self) -> &'static str {
        match self {
            Self::DeviceVault => "keystore-retry",
            Self::DataKey => "data-key-retry",
        }
    }
}

fn keystore_retry_count(data_dir: &Path, credential: KeystoreCredential) -> u32 {
    std::fs::read_to_string(data_dir.join(credential.retry_file()))
        .ok()
        .and_then(|text| text.trim().parse().ok())
        .unwrap_or(0)
}

/// Records one more failed keystore unlock and answers the new count. Best effort: a folder that
/// cannot be written leaves the count as it was, so this start stays retryable.
fn record_keystore_refusal(data_dir: &Path, credential: KeystoreCredential) -> u32 {
    let next = keystore_retry_count(data_dir, credential).saturating_add(1);
    if let Err(error) = std::fs::write(data_dir.join(credential.retry_file()), next.to_string()) {
        tracing::warn!(%error, "the keystore retry count could not be saved");
    }
    next
}

/// A keystore that released the credential again: the earlier refusals were not permanent.
fn clear_keystore_refusals(data_dir: &Path, credential: KeystoreCredential) {
    match std::fs::remove_file(data_dir.join(credential.retry_file())) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => tracing::warn!(%error, "the keystore retry count could not be cleared"),
    }
}

/// S1: one keystore refusal, counted durably. Past [`KEYSTORE_RETRY_LIMIT`] failed starts the
/// refusal is persistent, so the screen offers Start fresh with stronger copy instead of only
/// Retry.
fn classify_keystore_refusal(
    data_dir: &Path,
    credential: KeystoreCredential,
) -> DesktopStartupFailure {
    if record_keystore_refusal(data_dir, credential) > KEYSTORE_RETRY_LIMIT {
        DesktopStartupFailure::KeystoreUnavailablePersistent
    } else {
        DesktopStartupFailure::KeystoreUnavailable
    }
}

/// What the first store-level failure in an activation error's source chain means. The account
/// core's recovery wraps its store error with `#[error(transparent)]`, which hides it from
/// `source()`, so that wrapper is read here; every other node is read by
/// [`StoreFailureKind::of_node`].
fn activation_failure_kind(error: &LocalAccountActivationError) -> Option<StoreFailureKind> {
    let mut next: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(node) = next {
        if let Some(hub_app::AccountCoreRecoveryError::Store(store)) = node.downcast_ref() {
            return Some(store.failure_kind());
        }
        if let Some(kind) = StoreFailureKind::of_node(node) {
            return Some(kind);
        }
        next = node.source();
    }
    None
}

/// Why the desktop state did not open (R-DESK-3): every open error is one of these, so a failed
/// start always opens the window on the startup error screen with a stable code, and never
/// constructs a replacement account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DesktopStartupFailure {
    SchemaResetRequired,
    /// A newer app wrote the local data: it is good, and only updating the app opens it.
    NewerAppRequired,
    /// A deadhand wipe could not finish before the store opens (test round 1,
    /// T44): nothing opens, and the next start tries again.
    WipeUnfinished,
    /// The data folder could not be read or written: a permission or another unknown I/O error.
    StoreIo,
    /// Another program holds the store file or the data folder: Retry after it closes; the data
    /// is good, so Start fresh is not offered.
    StoreBusy,
    /// The disk has no space: free some and Retry; the data is good, so Start fresh is not
    /// offered.
    StoreDiskFull,
    /// The stored data failed a check at open.
    StoreCorrupt,
    /// The OS keystore refused the device vault or is unavailable right now: Retry first, with
    /// copy about the keystore; Start fresh is not offered (T1).
    KeystoreUnavailable,
    /// S1: the OS keystore refused the device vault on [`KEYSTORE_RETRY_LIMIT`] earlier starts
    /// too, so waiting for it to come back is no longer the only way forward: Start fresh is
    /// offered with stronger copy.
    KeystoreUnavailablePersistent,
    /// A device pairing left a journal this start cannot finish.
    PairingJournal,
    /// This slot opened with an account id another slot on the device already
    /// holds; the two copies may not run together.
    AccountDuplicateOnDevice,
    /// A swap could not drain the old account within its bound; Retry runs the
    /// drain again and then opens the slot.
    AccountSwitchDrainTimeout,
    /// Anything else that stopped the open.
    StoreOpen,
}

impl DesktopStartupFailure {
    pub(crate) fn from_open_error(error: &DesktopOpenError) -> Self {
        match error {
            DesktopOpenError::Store(error) => Self::from_store_error(error),
            // A disk that fails while the journal is read is the disk's failure, not the journal's.
            DesktopOpenError::PairingRecovery(hub_app::PairingRecoveryError::Store(error)) => {
                match error.failure_kind() {
                    StoreFailureKind::Io => Self::StoreIo,
                    StoreFailureKind::Busy => Self::StoreBusy,
                    StoreFailureKind::DiskFull => Self::StoreDiskFull,
                    _ => Self::PairingJournal,
                }
            }
            DesktopOpenError::PairingRecovery(_) => Self::PairingJournal,
            DesktopOpenError::Deadhand(hub_app::DeadhandError::NeedsNewerApp(_)) => {
                Self::NewerAppRequired
            }
            DesktopOpenError::Deadhand(_) => Self::WipeUnfinished,
            DesktopOpenError::AccountActivation(LocalAccountActivationError::Store(error)) => {
                Self::from_store_error(error)
            }
            // A disk that fails during activation (account-core recovery, the view rebuild, the
            // runtime rebuild) is the disk's failure: the first store-level error in the chain
            // decides, so a full disk or an I/O error is Retry and export, never Start fresh.
            DesktopOpenError::AccountActivation(error) => match activation_failure_kind(error) {
                Some(kind) => Self::from_failure_kind(kind),
                None => Self::StoreCorrupt,
            },
            DesktopOpenError::DataKeyRefused(_) => Self::KeystoreUnavailablePersistent,
            DesktopOpenError::NetworkConfig(_) | DesktopOpenError::ContentStorage(_) => {
                Self::StoreOpen
            }
        }
    }

    fn from_store_error(error: &StoreError) -> Self {
        Self::from_failure_kind(error.failure_kind())
    }

    fn from_failure_kind(kind: StoreFailureKind) -> Self {
        match kind {
            StoreFailureKind::Schema => Self::SchemaResetRequired,
            StoreFailureKind::NeedsNewerApp => Self::NewerAppRequired,
            StoreFailureKind::Io => Self::StoreIo,
            StoreFailureKind::Busy => Self::StoreBusy,
            StoreFailureKind::DiskFull => Self::StoreDiskFull,
            StoreFailureKind::Corrupt => Self::StoreCorrupt,
            StoreFailureKind::KeystoreUnavailable => Self::KeystoreUnavailable,
            StoreFailureKind::Other => Self::StoreOpen,
        }
    }

    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::SchemaResetRequired => "store_schema_reset_required",
            Self::NewerAppRequired => "store_needs_newer_app",
            Self::WipeUnfinished => "deadhand_wipe_unfinished",
            Self::StoreIo => "store_io_failed",
            Self::StoreBusy => "store_busy",
            Self::StoreDiskFull => "store_disk_full",
            Self::StoreCorrupt => "store_corrupt",
            Self::KeystoreUnavailable => "keystore_unavailable",
            Self::KeystoreUnavailablePersistent => "keystore_unavailable_persistent",
            Self::PairingJournal => "pairing_journal_failed",
            Self::AccountDuplicateOnDevice => "account_duplicate_on_device",
            Self::AccountSwitchDrainTimeout => "account_switch_drain_timeout",
            Self::StoreOpen => "store_open_failed",
        }
    }

    /// Whether startup may offer to keep the data folder aside and recreate the store files.
    /// A stuck pairing journal belongs to a device that is still joining an account and holds no
    /// account of its own yet, so moving its folder aside loses nothing and is its only way out.
    /// Data a newer app wrote is never moved aside: updating the app opens it, including every
    /// file version field. A keystore that refused is retried first (T1); one that refused on
    /// several earlier starts offers Start fresh too (S1). A store file another program holds
    /// and a full disk are Retry-only: their data is good.
    pub(crate) const fn allows_fresh_start(self) -> bool {
        matches!(
            self,
            Self::SchemaResetRequired
                | Self::StoreIo
                | Self::StoreCorrupt
                | Self::PairingJournal
                | Self::StoreOpen
                | Self::KeystoreUnavailablePersistent
        )
    }

    /// S3/S1: whether the fresh start may wait for the next process (a marker and a restart)
    /// rather than moving the folder now. Only a failure found after the store opened while the
    /// state is managed needs that wait: a damaged vault and a keystore that stayed away both
    /// hold store handles.
    pub(crate) const fn allows_managed_restart(self) -> bool {
        matches!(
            self,
            Self::StoreCorrupt | Self::KeystoreUnavailablePersistent
        )
    }
}

#[derive(Debug, thiserror::Error)]
pub enum DesktopContentInitializationError {
    #[error("desktop content runtime is shutting down")]
    ShuttingDown,
    #[error(transparent)]
    Reconciliation(#[from] ContentPinReconciliationError),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ContentStorageInitializationReport {
    content_pins: ContentPinReconciliationReport,
    gc_deferred: bool,
    /// Whether the GC loop runs the collection again soon (BE-02).
    follow_up: ContentGcFollowUp,
}

impl ContentStorageInitializationReport {
    fn degraded(&self) -> bool {
        self.gc_deferred || self.content_pins.unrepaired > 0
    }
}

/// The session/network-generation/identity binding a transport command (friend
/// invite publication, friend request/accept, packet retry/cancel, pairing
/// approval) captures before releasing `self.operations` to perform network
/// work, and revalidates against once that work completes.
#[derive(Clone, Copy)]
pub(super) struct NetworkOperationContext {
    session_id: u64,
    network_generation: u64,
    identity: LocalIdentity,
}

/// An invalidation request belongs to the session/device/network generation
/// that queued it, including recovery states without a Ready operation context.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NetworkRefreshBinding {
    account_id: AccountId,
    session_id: u64,
    network_generation: u64,
    identity: Option<LocalIdentity>,
}

impl NetworkRefreshBinding {
    pub(crate) fn account_id(self) -> AccountId {
        self.account_id
    }

    pub(crate) fn session_id(self) -> u64 {
        self.session_id
    }
}

#[cfg(test)]
#[derive(Clone, Default)]
pub(super) struct NetworkOperationTestGate {
    entered: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
}

#[cfg(test)]
impl NetworkOperationTestGate {
    pub(super) async fn wait_until_entered(&self) {
        self.entered.notified().await;
    }

    pub(super) fn release(&self) {
        self.release.notify_one();
    }

    pub(super) async fn enter(&self) {
        self.entered.notify_one();
        self.release.notified().await;
    }
}

#[cfg(test)]
#[derive(Clone, Default)]
pub(super) struct NetworkOperationTestGates {
    pub(super) before_network: Option<NetworkOperationTestGate>,
    pub(super) before_commit: Option<NetworkOperationTestGate>,
}

/// Clones the selected gate (if any) out of `gates` and parks on it, without
/// holding the gates mutex while parked.
#[cfg(test)]
async fn enter_network_operation_gate(
    gates: &AsyncMutex<NetworkOperationTestGates>,
    select: impl FnOnce(&NetworkOperationTestGates) -> Option<NetworkOperationTestGate>,
) {
    let gate = {
        let guard = gates.lock().await;
        select(&guard)
    };
    if let Some(gate) = gate {
        gate.enter().await;
    }
}

impl DesktopState {
    /// The shared application core, for host-only bridges that act on its state.
    /// Yapp permissions and device-local reminders (`webxdc/notify.rs`).
    pub(crate) fn yapp_notify(&self) -> &Arc<crate::yapp_notify::YappNotifyStore> {
        &self.yapp_notify
    }

    pub(crate) fn app(&self) -> &Arc<HubApp> {
        &self.app
    }

    /// The endpoint mode this slot's settings choose.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(crate) fn network_mode(&self) -> EndpointMode {
        self.connection_privacy.mode()
    }

    /// The relay choice this slot's settings choose.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(crate) fn relay_choice(&self) -> hub_net::RelayChoice {
        self.relay_settings.choice()
    }

    /// Known-root fresh accounts for backend fixtures, never user word restore.
    #[cfg(test)]
    async fn create_seeded_account_fixture(
        &self,
        words: String,
    ) -> Result<AppSnapshot, DesktopStateError> {
        use seeded_fresh_account::SeededFreshAccountFixture as _;
        let _reservation = self
            .reserve_account_lifecycle(AccountLifecycleKind::Create)
            .await?;
        let _operation = self.operations.write().await;
        require_uninitialized(
            *self
                .account
                .lock()
                .map_err(|_| DesktopStateError::StateUnavailable)?,
        )?;
        #[cfg(windows)]
        let protector = hub_app::InitialVaultProtector::WindowsUser;
        #[cfg(not(windows))]
        let password = hub_crypto::VaultPassword::new("seeded test fixture password");
        #[cfg(not(windows))]
        let protector = hub_app::InitialVaultProtector::Password(&password);
        let identity = self
            .app
            .create_seeded_account_fixture(&words, protector)
            .expect("known-root fresh fixture must initialize through creation primitives");
        #[cfg(not(windows))]
        self.app
            .unlock_app_password(password, 0)
            .await
            .expect("fixture password must unlock its vault");
        *self
            .account
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)? = StartupAccount::Ready(identity);
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        self.snapshot_for(StartupAccount::Ready(identity), revision)
    }
    pub async fn network_route_report(&self) -> Option<hub_app::AccountNetworkRouteReport> {
        self.network.lock().await.route_report()
    }

    /// Fixed route counters plus bounded child health; never walks contacts or Space members.
    async fn network_refresh_digest(
        &self,
    ) -> (
        NetworkCondition,
        Option<hub_app::AccountNetworkRouteReport>,
        Vec<hub_app::AccountNetworkDegradation>,
    ) {
        let network = self.network.lock().await;
        (
            self.network_condition(),
            network.route_report(),
            network.degraded_subsystems(),
        )
    }

    pub async fn account_sync_diagnostic(&self) -> Option<hub_app::AccountSyncRuntimeSnapshot> {
        self.network.lock().await.account_sync_snapshot()
    }

    pub async fn network_diagnostic_snapshot(&self) -> DesktopNetworkDiagnosticSnapshot {
        self.network.lock().await.diagnostic_snapshot()
    }

    pub async fn device_sync_diagnostics(
        &self,
    ) -> Result<Vec<hub_app::LocalDiagnosticRecord>, DesktopStateError> {
        let _operation = self.operations.write().await;
        let StartupAccount::Ready(identity) = self.ready_account()? else {
            unreachable!("ready_account returned a non-ready account")
        };
        self.app
            .activity()
            .recent_local_diagnostics_for_protocol(
                identity.account_id(),
                hub_app::LocalDiagnosticProtocol::DeviceSync,
                8,
            )
            .map_err(|error| {
                tracing::warn!(
                    operation = "device_sync_diagnostics",
                    cause = %error,
                    "activity query failed"
                );
                DesktopStateError::ActivityProjection
            })
    }

    pub async fn friend_packet_rejection_diagnostics(
        &self,
    ) -> Result<Vec<hub_app::LocalDiagnosticRecord>, DesktopStateError> {
        let _operation = self.operations.write().await;
        let StartupAccount::Ready(identity) = self.ready_account()? else {
            unreachable!("ready_account returned a non-ready account")
        };
        self.app
            .activity()
            .recent_friend_packet_rejections(identity.account_id(), 8)
            .map_err(|error| {
                tracing::warn!(
                    operation = "friend_packet_rejection_diagnostics",
                    cause = %error,
                    "activity query failed"
                );
                DesktopStateError::ActivityProjection
            })
    }
    #[cfg(test)]
    pub fn open(data_dir: Option<&Path>) -> Result<Self, DesktopOpenError> {
        Self::open_with_network(data_dir, None)
    }

    /// Opens current client configuration and the existing account network lifecycle.
    pub async fn open_runtime(
        data_dir: Option<&Path>,
        resource_dir: Option<&Path>,
    ) -> Result<Self, DesktopOpenError> {
        let disabled = std::env::var_os(crate::network::HUB_NETWORK_DISABLED_ENV)
            .is_some_and(|value| value == "1");
        let mut state = Self::open_runtime_base(data_dir).await?;
        let mode = if std::env::var_os(crate::network::HUB_NETWORK_LOCAL_ONLY_ENV)
            .is_some_and(|value| value == "1")
        {
            EndpointMode::LocalOnly
        } else {
            state.connection_privacy.mode()
        };
        if mode == EndpointMode::LocalOnly {
            state.connection_privacy.mode_override = Some(mode);
        }
        state
            .finish_open_runtime(
                disabled,
                mode,
                mailbox_settings::installed_catalog(resource_dir),
            )
            .await
    }

    /// Opens one inactive slot for its light mailbox runtime: the store and the account's
    /// settings, never the network, the log sink or the startup record. Its mailbox catalog is
    /// installed exactly as a full open installs it, so the same fetch path reads it.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(crate) async fn open_light_runtime(
        data_dir: &Path,
        resource_dir: Option<&Path>,
        mode_override: Option<EndpointMode>,
    ) -> Result<Self, DesktopOpenError> {
        let resolved = hub_store::DataDir::resolve(Some(data_dir))?;
        let mut state = Self::open_with_network_progress(Some(resolved.path()), None, None)?;
        state.connection_privacy.mode_override = mode_override;
        state.mailbox_settings = DesktopMailboxSettings::open(
            resolved.path(),
            mailbox_settings::installed_catalog(resource_dir),
        );
        state.mailbox_settings.install_at_start(&state.app);
        Ok(state)
    }

    #[cfg(any(test, feature = "swarm-hooks"))]
    pub(crate) async fn open_runtime_with_options(
        data_dir: Option<&Path>,
        disabled: bool,
        mode: EndpointMode,
        operator: mailbox_settings::CatalogSources,
    ) -> Result<Self, DesktopOpenError> {
        let mut state = Self::open_runtime_base(data_dir).await?;
        state.connection_privacy.mode_override = Some(mode);
        state.finish_open_runtime(disabled, mode, operator).await
    }
    async fn open_runtime_base(data_dir: Option<&Path>) -> Result<Self, DesktopOpenError> {
        // The same clock the context prepared its WebView staging with, so a wipe that
        // was pending there is the one this start runs.
        let start_now = crate::startup_recovery::startup_now_ms().unwrap_or_else(now_ms);
        let wiped = deadhand::prepare_deadhand_start(data_dir, start_now).await?;
        let resolved = hub_store::DataDir::resolve(data_dir)?;
        // A pending wipe wins; only surviving, explicitly confirmed data may be preserved.
        crate::startup_recovery::finish_pending_fresh_start(resolved.path())
            .map_err(hub_store::StoreError::DataDir)?;
        // Drop the mobile build's known entries at the root it used before H3 (T3).
        #[cfg(any(target_os = "android", target_os = "ios"))]
        if let Err(error) = hub_app::remove_old_mobile_store(resolved.path()) {
            tracing::warn!(%error, "the old mobile store location could not be cleaned");
        }
        #[cfg(target_os = "ios")]
        let backup_exclusion_failed = !crate::ios_backup::prepare_data_dir(
            resolved.path(),
            crate::ios_backup::exclude_from_backup,
        )
        .map_err(hub_store::StoreError::DataDir)?;
        #[cfg(target_os = "ios")]
        if backup_exclusion_failed {
            tracing::warn!(
                code = "ios_backup_exclusion_failed",
                "iOS backup protection failed; continuing startup with a visible warning"
            );
        }
        // ADR 0067: the folder's data-at-rest key opens (or is made) before anything in the
        // folder is read. A keystore that refuses it fails the start with Retry, and with Start
        // fresh too once it refused several starts (S1): a keystore that lost the key never
        // gives it back.
        match hub_store::data_key::unlock_or_create(resolved.path()).await {
            Ok(_) => clear_keystore_refusals(resolved.path(), KeystoreCredential::DataKey),
            Err(error) if error.failure_kind() == StoreFailureKind::KeystoreUnavailable => {
                let failure =
                    classify_keystore_refusal(resolved.path(), KeystoreCredential::DataKey);
                return Err(
                    if failure == DesktopStartupFailure::KeystoreUnavailablePersistent {
                        DesktopOpenError::DataKeyRefused(error)
                    } else {
                        DesktopOpenError::Store(error)
                    },
                );
            }
            Err(error) => return Err(error.into()),
        }
        if crate::log_capture::persist(resolved.path()).is_err() {
            tracing::warn!("persistent logs are unavailable");
        }
        let mut state = Self::open_with_network(data_dir, None)?;
        state.deadhand = DesktopDeadhand::new(wiped);
        #[cfg(target_os = "ios")]
        {
            state.backup_exclusion_failed = backup_exclusion_failed;
            crate::ios_background::install(state.app());
        }
        // FT-08: the same transfer assertion starts the `dataSync` service on Android.
        #[cfg(target_os = "android")]
        crate::android_background::install_transfer_assertion(state.app());
        Ok(state)
    }

    /// A read of a ready account's store: shares `operations` with other reads, checks the
    /// account, and runs `work` off the async worker. `work` changes no account state the
    /// commands own; the lazy writes a read may do (index chunks, the own read marker,
    /// settled permissions) are serialised by their own room-owner or `rooms` lock.
    pub(crate) async fn read_ready<T>(
        &self,
        work: impl FnOnce() -> Result<T, DesktopStateError>,
    ) -> Result<T, DesktopStateError> {
        let _operation = self.operations.read().await;
        self.ready_account()?;
        hub_app::run_store_work(work)
    }

    /// A write command's start: excludes every other command, checks the account, and runs
    /// `work` off the async worker.
    pub(crate) async fn write_ready<T>(
        &self,
        work: impl FnOnce() -> Result<T, DesktopStateError>,
    ) -> Result<T, DesktopStateError> {
        let _operation = self.operations.write().await;
        self.ready_account()?;
        hub_app::run_store_work(work)
    }

    /// M5/T2: a ready account's device vault must still open with the OS keystore. Run after the
    /// state is managed: the keystore can show a prompt on Linux and macOS, so the check has a
    /// deadline and the start continues when it passes ([`DEVICE_VAULT_CHECK_DEADLINE`]): "not
    /// known yet" is not a failure, and the network start unlocks as before. A vault the keystore
    /// refuses for good fails the start (Start fresh); a keystore refusal or an unavailable
    /// keystore is its own code and allows Retry first (T1). A vault sealed with the app password
    /// waits for it.
    pub(crate) async fn device_vault_check(&self) -> Option<DesktopStartupFailure> {
        if !matches!(*self.account.lock_unpoisoned(), StartupAccount::Ready(_)) {
            return None;
        }
        let unlocked = within_deadline(
            DEVICE_VAULT_CHECK_DEADLINE,
            self.app.unlock_local_device_platform_user(),
        )
        .await;
        match unlocked {
            None => {
                tracing::warn!(
                    "the device vault check passed its deadline; the start continues and the network retries"
                );
                None
            }
            Some(Ok(device)) => {
                clear_keystore_refusals(
                    self.app.store().data_dir(),
                    KeystoreCredential::DeviceVault,
                );
                device.lock();
                None
            }
            Some(Err(hub_app::LocalDeviceUnlockError::AppPasswordLocked)) => None,
            Some(Err(error)) => {
                let mut failure = device_vault_failure(&error);
                if failure == Some(DesktopStartupFailure::KeystoreUnavailable) {
                    failure = Some(classify_keystore_refusal(
                        self.app.store().data_dir(),
                        KeystoreCredential::DeviceVault,
                    ));
                }
                match failure {
                    Some(DesktopStartupFailure::StoreCorrupt) => {
                        tracing::warn!(%error, "the device vault is unreadable")
                    }
                    Some(DesktopStartupFailure::KeystoreUnavailablePersistent) => tracing::warn!(
                        %error,
                        "the OS keystore has refused the device vault on several starts; Start fresh is offered"
                    ),
                    Some(_) => tracing::warn!(
                        %error,
                        "the OS keystore did not release the device vault; Retry first"
                    ),
                    None => {
                        tracing::warn!(%error, "the device vault did not open at start; the network retries")
                    }
                }
                failure
            }
        }
    }
    async fn finish_open_runtime(
        mut self,
        disabled: bool,
        mode: EndpointMode,
        operator: mailbox_settings::CatalogSources,
    ) -> Result<Self, DesktopOpenError> {
        self.mailbox_settings = DesktopMailboxSettings::open(self.app.store().data_dir(), operator);
        // A choice this start cannot honour degrades the mailbox only; the app still opens.
        self.mailbox_settings.install_at_start(&self.app);
        if !disabled {
            self.network
                .get_mut()
                .configure(DesktopNetworkConfig::configured(
                    mode,
                    self.relay_settings.choice(),
                    self.relay_status.clone(),
                ));
            let account = *self.account.lock_unpoisoned();
            self.set_network_condition_for_generation(
                self.network_generation_value.load(Ordering::Acquire),
                NetworkCondition::healthy(initial_network_status(account, true)),
            );
        }
        Ok(self)
    }

    fn open_with_network(
        data_dir: Option<&Path>,
        network_config: Option<DesktopNetworkConfig>,
    ) -> Result<Self, DesktopOpenError> {
        Self::open_with_network_progress(
            data_dir,
            network_config,
            Some(&crate::startup_recovery::set_startup_phase),
        )
    }

    /// Opens the store and its app settings without the startup record's progress flag: a light
    /// runtime of an inactive account must not move the startup phase of the page.
    fn open_with_network_progress(
        data_dir: Option<&Path>,
        network_config: Option<DesktopNetworkConfig>,
        progress: Option<&dyn Fn(bool)>,
    ) -> Result<Self, DesktopOpenError> {
        let app = HubApp::open_with_compaction(data_dir, progress)?;
        let app = Arc::new(app);
        let backup_production = backup_production::load_backup_policy(&app);
        #[cfg(feature = "runtime-e2e")]
        crate::runtime_e2e::install_registry(&app);
        let schema_version = app.store().schema_version()?;
        let pairing_recovery = app.pairing_recovery_status()?;
        let pending_restore = app.account_restore_status()?;
        let account = if let Some(status) = pending_restore {
            terminal_restore_account(&app, &status)
                .unwrap_or(StartupAccount::Restoring(status.account_id))
        } else if pairing_recovery.is_some() {
            StartupAccount::Uninitialized
        } else {
            match app.activate_local_account() {
                Ok(Some(identity)) => StartupAccount::Ready(identity),
                Ok(None) => StartupAccount::Uninitialized,
                Err(error) => match app.store().local_identity()? {
                    Some(identity) if activation_error_is_retryable(&error) => {
                        tracing::warn!(%error, "account activation will be retried");
                        StartupAccount::Recovering(identity)
                    }
                    // M5: an account this start cannot open -- an OS keystore that no longer
                    // unlocks its vault, damaged account data -- has no way forward inside the
                    // app. The start fails, offering Retry and Start fresh.
                    _ => return Err(DesktopOpenError::AccountActivation(error)),
                },
            }
        };
        let network_status = initial_network_status(account, network_config.is_some());
        let joiner_pairing = if matches!(account, StartupAccount::Uninitialized) {
            JoinerPairingState::from_recovery(pairing_recovery)
        } else {
            JoinerPairingState::Idle
        };
        let (content_resource_signals, _) =
            tokio::sync::watch::channel(ContentResourceSignals::unknown());
        let (network_generation, _) = tokio::sync::broadcast::channel(1);
        let session_id = NEXT_DESKTOP_SESSION_ID.fetch_add(1, Ordering::Relaxed);
        let voice = DesktopVoice::open(Arc::clone(&app));
        let dm_calls = DesktopDmCalls::open(&app);
        // Installed by `finish_open_runtime` once the operator catalog is known: a provisional
        // install against an empty catalog refused the Mixed choice and released every enrollment.
        let mailbox_settings =
            DesktopMailboxSettings::open(app.store().data_dir(), Default::default());
        let mut connection_privacy = DesktopConnectionPrivacy::open(app.store().data_dir());
        connection_privacy.mode_override = network_config.as_ref().map(DesktopNetworkConfig::mode);
        let link_previews = DesktopLinkPreviews::open(app.store().data_dir());
        let relay_settings = DesktopRelaySettings::open(app.store().data_dir());
        let presence_settings = DesktopPresenceSettings::open(app.store().data_dir());
        let activity_status = DesktopActivityStatus::open(app.store().data_dir());
        let poke_settings = DesktopPokeSettings::open(app.store().data_dir());
        let push_settings =
            DesktopPushSettings::open(app.store().data_dir(), connection_privacy.is_private());
        let webxdc_catalog = DesktopWebxdcCatalog::open(app.store().data_dir());
        let yapp_storage = yapp_storage::DesktopYappStorage::open(app.store().data_dir());
        let yapp_notify = Arc::new(crate::yapp_notify::YappNotifyStore::open(
            app.store().data_dir().join(crate::yapp_notify::FILE),
        ));
        let sticker_catalog = DesktopStickerCatalog::open(app.store().data_dir());
        let mirror_spaces = DesktopMirrorSpaces::open(app.store().data_dir());
        let space_wake_wakers = DesktopSpaceWakers::open(app.store().data_dir());
        let syncing_spaces = DesktopSyncingSpaces::open(app.store().data_dir());
        let space_relay_trust = DesktopSpaceRelayTrust::open(app.store().data_dir());
        let device_book = DeviceBook::open(
            app.store().data_dir(),
            app.store().local_identity().ok().flatten().map(|identity| {
                (
                    encode_id(identity.device_id().as_bytes()),
                    identity.device_generation(),
                )
            }),
        );
        let local_device_labels = LocalDeviceLabelOverrides::open(app.store().data_dir());
        let (default_name, platform) = device_book::local_label();
        let overrides_unreadable = local_device_labels.is_unreadable();
        let explicit_name = if overrides_unreadable {
            None
        } else {
            app.store()
                .local_identity()
                .ok()
                .flatten()
                .and_then(|identity| {
                    let device_id = encode_id(identity.device_id().as_bytes());
                    local_device_labels.name(&device_id, identity.device_generation())
                })
        };
        if let Some(name) = explicit_name {
            app.set_local_device_label(&name, platform);
        } else if !overrides_unreadable {
            app.init_local_device_label(&default_name, platform);
        }
        let app_lock = DesktopAppLock::open(&app);
        let screen_share = Arc::new(DesktopScreenShare::open(app.store().data_dir()));
        app.screen_share()
            .set_stream_volume(screen_share.stream_volume());
        #[cfg(all(desktop, feature = "gui"))]
        crate::screen_share_control::install(&app);
        // No selection outlives a run, so the copies an earlier one staged for pasted files go.
        composer_attachments::sweep_staged_files(app.store().data_dir());
        let state = Self {
            #[cfg(target_os = "ios")]
            backup_exclusion_failed: false,
            app,
            session_id,
            revision: Arc::new(AtomicU64::new(0)),
            schema_version,
            account: Mutex::new(account),
            restore_backup_selections: Mutex::default(),
            operations: tokio::sync::RwLock::new(()),
            joiner_pairing: Mutex::new(joiner_pairing),
            joiner_pairing_task: Mutex::new(None),
            approver_comparison: Arc::new(Mutex::new(None)),
            approval_cancel: tokio::sync::watch::channel(0).0,
            approval_running: Arc::new(AtomicBool::new(false)),
            pairing_invitation: Mutex::new(None),
            pairing_invitation_task: Mutex::new(None),
            next_pairing_attempt: AtomicU64::new(0),
            account_lifecycle: Mutex::new(AccountLifecycleState::Idle),
            network: AsyncMutex::new(DesktopNetwork::new(network_config, session_id)),
            network_owner_transition: AsyncMutex::new(()),
            restore_execution: AsyncMutex::new(()),
            restore_owner: Mutex::new(None),
            restore_preferences: AsyncMutex::new(None),
            restore_progress: tokio::sync::watch::channel(None).0,
            content_blobs: AsyncMutex::new(None),
            content_reconciliation: AsyncMutex::new(None),
            network_content_installed: std::sync::atomic::AtomicBool::new(false),
            attachment_fetch_slots: tokio::sync::Semaphore::new(MAX_CONCURRENT_ATTACHMENT_FETCHES),
            lifecycle_serialization: AsyncMutex::new(()),
            terminal_shutdown_outcome: Mutex::new(None),
            shutdown_failure: Mutex::new(None),
            #[cfg(test)]
            content_test_gates: AsyncMutex::new(
                attachment_selections::DesktopContentTestGates::default(),
            ),
            attachment_selections: Mutex::new(AttachmentSelectionRegistry::default()),
            dropped_paths: Mutex::default(),
            pending_pastes: Arc::default(),
            dm_attachment_transfers: Mutex::new(DmAttachmentTransfers::default()),
            dm_photo_choice: Arc::default(),
            scoped_fetch_cancellations: ScopedFetchCancellations::default(),
            content_resource_signals,
            device_revocation_notice: Mutex::new(None),
            device_revocation_events: tokio::sync::broadcast::channel(16).0,
            #[cfg(test)]
            content_custody_gate: Mutex::new(None),
            last_foreground: Mutex::new(None),
            network_condition: Mutex::new(NetworkCondition::healthy(network_status)),
            network_generation_value: AtomicU64::new(0),
            network_generation_exhausted: AtomicBool::new(false),
            network_generation,
            network_start_retry: tokio::sync::watch::channel(None).0,
            friend_invite: Mutex::new(None),
            friend_code_previews: Mutex::new(short_codes::FriendCodePreviews::default()),
            bot_add_preview: Mutex::new(None),
            #[cfg(test)]
            friend_invite_publication_gates: AsyncMutex::new(
                FriendInvitePublicationTestGates::default(),
            ),
            #[cfg(test)]
            friend_control_gates: AsyncMutex::new(NetworkOperationTestGates::default()),
            #[cfg(test)]
            delivery_action_gates: AsyncMutex::new(NetworkOperationTestGates::default()),
            #[cfg(test)]
            pairing_approval_gates: AsyncMutex::new(NetworkOperationTestGates::default()),
            #[cfg(test)]
            contact_mutation_gates: AsyncMutex::new(NetworkOperationTestGates::default()),
            #[cfg(test)]
            device_revoke_gates: AsyncMutex::new(NetworkOperationTestGates::default()),
            #[cfg(test)]
            removal_resync_override: std::sync::Mutex::new(None),
            #[cfg(test)]
            joiner_pairing_start_gates: AsyncMutex::new(NetworkOperationTestGates::default()),
            #[cfg(test)]
            device_unlock_gates: AsyncMutex::new(NetworkOperationTestGates::default()),
            #[cfg(test)]
            device_unlocks: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            dm_open_profile_card_asks: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            account_export_gates: AsyncMutex::new(NetworkOperationTestGates::default()),
            #[cfg(test)]
            account_lifecycle_gates: AsyncMutex::new(NetworkOperationTestGates::default()),
            #[cfg(test)]
            shutdown_teardown_gate: AsyncMutex::new(None),
            content_storage_degraded: AtomicBool::new(false),
            shutting_down: AtomicBool::new(false),
            voice,
            dm_calls,
            mailbox_settings,
            relay_settings,
            connection_privacy,
            link_previews,
            relay_status: RelayStatusPublisher::default(),
            presence_settings,
            activity_status,
            poke_settings,
            push_settings,
            webxdc_catalog,
            yapp_storage,
            yapp_outgoing: yapp_outgoing::YappOutgoing::default(),
            yapp_notify,
            sticker_catalog,
            backup_production,
            mirror_spaces,
            space_wake_wakers,
            syncing_spaces,
            sync_uploads: Arc::new(SyncUploads::default()),
            space_relay_trust,
            device_book,
            local_device_labels,
            app_lock,
            chat_lock: Arc::new(DesktopChatLock::open()),
            deadhand: DesktopDeadhand::new(false),
            screen_share,
        };
        state.install_dm_automatic_download_rule();
        state.apply_presence_settings();
        #[cfg(feature = "gui")]
        state.apply_poke_settings();
        state.apply_receipt_settings();
        state.apply_mirror_spaces();
        state.apply_space_wake_wakers();
        state.apply_space_relay_trust();
        Ok(state)
    }

    pub fn snapshot(&self) -> Result<AppSnapshot, DesktopStateError> {
        let account = *self
            .account
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        self.snapshot_for(account, self.revision.load(Ordering::Acquire))
    }

    /// Builds `account`'s snapshot off the runtime worker (R-DESK-1): the account
    /// projection may rebuild the account view.
    fn snapshot_for(
        &self,
        account: StartupAccount,
        revision: u64,
    ) -> Result<AppSnapshot, DesktopStateError> {
        hub_app::run_store_work(|| self.build_snapshot(account, revision))
    }

    /// Multi-account Seeder: opens this inactive slot's blob store the way the open account's
    /// content start does (damage recovery and pin reconciliation included) and answers it.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(crate) async fn open_seeder_blobs(&self) -> Result<FilesystemBlobStore, String> {
        self.initialize_content_storage()
            .await
            .map_err(|error| error.to_string())?;
        self.content_blobs
            .lock()
            .await
            .clone()
            .ok_or_else(|| "the content store did not open".to_owned())
    }

    /// Multi-account Seeder: shuts this inactive slot's blob store down, so a full open of the
    /// slot finds it free. Nothing when none was opened.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(crate) async fn close_seeder_blobs(&self) {
        let blobs = self.content_blobs.lock().await.take();
        if let Some(blobs) = blobs
            && let Err(error) = blobs.shutdown().await
        {
            tracing::warn!(%error, "inactive runtime: the blob store did not shut down cleanly");
        }
    }

    /// Since when this slot hides its status from its Spaces, while sharing is off.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(crate) fn presence_hidden_since_ms(&self) -> Option<u64> {
        self.presence_settings.hidden_since_ms()
    }

    pub(crate) async fn initialize_content_storage(
        &self,
    ) -> Result<ContentStorageInitializationReport, DesktopContentInitializationError> {
        let generation = self.network_generation_value.load(Ordering::Acquire);
        let _lifecycle = self.lifecycle_serialization.lock().await;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopContentInitializationError::ShuttingDown);
        }
        let reconciliation_now_ms = now_ms();
        let mut content_blobs = self.content_blobs.lock().await;
        if let Some(blobs) = content_blobs.as_ref() {
            let report = self
                .start_content_reconciliation(blobs, reconciliation_now_ms)
                .await?;
            self.set_content_storage_degraded_for_generation(generation, report.degraded());
            return Ok(report);
        }
        let root = self.app.store().data_dir().join(CONTENT_BLOB_DIRECTORY);
        let data_dir = self.app.store().data_dir().to_path_buf();
        // SD-1: a content store that is not there (removed, or never made) starts empty; every
        // pin and Space owner `hub.redb` still names must be checked against it, so the audit
        // runs whether or not the last session closed cleanly.
        let mut replaced = !root.exists();
        let blobs =
            match FilesystemBlobStore::load_with_key(&root, self.app.store().data_key()).await {
                Ok(blobs) => {
                    clear_content_store_retry(&data_dir);
                    blobs
                }
                Err(error) if error.is_corruption() => {
                    let decision = record_content_store_corruption(
                        &data_dir,
                        content_store_run_id(),
                        reconciliation_now_ms,
                    );
                    if decision == ContentStoreCorruption::Wait {
                        return Err(ContentPinReconciliationError::from(error).into());
                    }
                    // D4: a different app run found the same damage, or it has stayed for an hour;
                    // move the folder aside and open an empty store. The forced audit below drops
                    // pins and Space owners with no blob behind (SD-1).
                    clear_content_store_retry(&data_dir);
                    let moved = crate::startup_recovery::move_path_aside(
                        &root,
                        hub_core::time::unix_now_ms_saturating() / 1_000,
                    )
                    .map_err(|source| {
                        DesktopContentInitializationError::Reconciliation(
                            ContentPinReconciliationError::BlobStore(
                                hub_net::BlobStoreError::upstream(
                                    "move the damaged content store aside",
                                    source,
                                ),
                            ),
                        )
                    })?;
                    tracing::warn!(
                        moved = %moved.display(),
                        "the content store was damaged; opening an empty one"
                    );
                    replaced = true;
                    FilesystemBlobStore::load_with_key(&root, self.app.store().data_key())
                        .await
                        .map_err(ContentPinReconciliationError::from)?
                }
                Err(error) => return Err(ContentPinReconciliationError::from(error).into()),
            };
        if replaced {
            self.app
                .store()
                .content_pins()
                .restart_content_pin_audit_for_new_blob_store()
                .map_err(ContentPinReconciliationError::from)?;
        }
        let initialization = self
            .start_content_reconciliation(&blobs, reconciliation_now_ms)
            .await;
        match initialization {
            Ok(report) => {
                if self.shutting_down.load(Ordering::Acquire) {
                    let _ = blobs.shutdown().await;
                    return Err(DesktopContentInitializationError::ShuttingDown);
                }
                self.network.lock().await.install_content_runtime(
                    AccountContentRuntimeConfig::new(
                        blobs.clone(),
                        self.content_resource_signals.subscribe(),
                    ),
                );
                self.network_content_installed
                    .store(true, Ordering::Release);
                *content_blobs = Some(blobs);
                self.set_content_storage_degraded_for_generation(generation, report.degraded());
                Ok(report)
            }
            Err(error) => {
                let _ = blobs.shutdown().await;
                Err(error.into())
            }
        }
    }

    /// SW-17: makes sure the content runtime the account network runs with is installed, so a
    /// command that starts the network lazily (`DesktopNetwork::ensure_running`) right after an
    /// app start starts it instead of failing as stopped: the app's own network start may not
    /// have opened the content storage yet. Opens it single-flight, as that start does, or waits
    /// for an opening already running; a failure leaves the command to its own unavailable
    /// error. Called before the command takes any lock: content setup installs its runtime
    /// under the `network` lock and runs under `lifecycle_serialization`, so waiting for it with
    /// either of those, `operations` or `network_owner_transition` held could deadlock.
    pub(crate) async fn open_network_content(&self) {
        if self.network_content_installed.load(Ordering::Acquire) {
            return;
        }
        {
            // An opening already running finishes first; it is not run twice.
            let _lifecycle = self.lifecycle_serialization.lock().await;
            // T30: as the app's own start, nothing opens before the app password is entered.
            if self.network_content_installed.load(Ordering::Acquire)
                || self.shutting_down.load(Ordering::Acquire)
                || self.app_password_keys_sealed()
            {
                return;
            }
        }
        if let Err(error) = self.initialize_content_storage().await {
            tracing::debug!(?error, "content storage did not open for a network command");
        }
    }

    /// Opens content storage outside Tauri setup. Initialization is
    /// single-flight and idempotent, so this may race `start_network`'s lazy
    /// initialization. The degraded flag is always applied independently of
    /// any network generation; the returned revision also covers a change the
    /// generation-scoped path inside initialization already published.
    pub(crate) async fn start_content_storage(&self) -> Option<u64> {
        let before = self.revision.load(Ordering::Acquire);
        let degraded = match self.initialize_content_storage().await {
            Ok(report) => report.degraded(),
            Err(DesktopContentInitializationError::ShuttingDown) => return None,
            Err(error) => {
                tracing::warn!(%error, detail = ?error, "content storage did not open");
                true
            }
        };
        self.set_content_storage_degraded_if_active(degraded)
            .or_else(|| {
                let after = self.revision.load(Ordering::Acquire);
                (after != before).then_some(after)
            })
    }

    /// SW-22: opens content storage, and when it does not open, tries again
    /// in the background ([`CONTENT_STORAGE_FIRST_RETRY`] doubling to
    /// [`CONTENT_STORAGE_LAST_RETRY`]) until it opens or the app shuts down;
    /// the network runs without it meanwhile (`start_network`). Once it
    /// opens, a network that started without it restarts to serve and fetch
    /// files again. `published` gets every revision this publishes.
    pub(crate) async fn keep_opening_content_storage(&self, mut published: impl FnMut(u64)) {
        let mut delay = CONTENT_STORAGE_FIRST_RETRY;
        loop {
            if let Some(revision) = self.start_content_storage().await {
                published(revision);
            }
            if self.shutting_down.load(Ordering::Acquire) {
                return;
            }
            if self.content_blobs.lock().await.is_some() {
                break;
            }
            if self
                .until_shutdown(tokio::time::sleep(delay))
                .await
                .is_none()
            {
                return;
            }
            delay = (delay * 2).min(CONTENT_STORAGE_LAST_RETRY);
        }
        if let Some(revision) = self.restart_network_for_content().await {
            published(revision);
        }
    }

    /// Restarts a network that started without content storage, now that it
    /// opened, so files are served and fetched again.
    async fn restart_network_for_content(&self) -> Option<u64> {
        let before = self.revision.load(Ordering::Acquire);
        let restarted = {
            let generation = self.network_generation_value.load(Ordering::Acquire);
            let _transition = self.network_owner_transition.lock().await;
            let mut network = self.network.lock().await;
            if self.shutting_down.load(Ordering::Acquire) || !network.runs_without_content() {
                return None;
            }
            tracing::info!(
                "desktop network: content storage opened; restarting the network to serve files"
            );
            let restarted = self
                .restart_network_for_settings(&mut network, generation)
                .await;
            if restarted {
                self.push_settings.network_changed();
            }
            restarted
        };
        if restarted {
            let _ = self.prepare_friend_invite_if_network_running().await;
        }
        let after = self.revision.load(Ordering::Acquire);
        (after != before).then_some(after)
    }

    async fn start_content_reconciliation(
        &self,
        blobs: &FilesystemBlobStore,
        _now_ms: u64,
    ) -> Result<ContentStorageInitializationReport, ContentPinReconciliationError> {
        let mut runtime = self.content_reconciliation.lock().await;
        if runtime.is_none() {
            *runtime = Some(hub_app::ContentPinReconciliationRuntime::spawn(
                Arc::clone(&self.app),
                blobs.clone(),
            )?);
        }
        Ok(ContentStorageInitializationReport {
            content_pins: ContentPinReconciliationReport::default(),
            gc_deferred: false,
            follow_up: ContentGcFollowUp::Idle,
        })
    }

    async fn initialize_open_content_storage(
        &self,
        blobs: &FilesystemBlobStore,
        now_ms: u64,
    ) -> Result<ContentStorageInitializationReport, ContentPinReconciliationError> {
        let (gc_deferred, recovery_gave_way) =
            Self::recover_content_gc(&self.app, blobs, now_ms).await?;
        // BE-03: names the pins own attachment uploads still lack -- once after
        // every start, and after a pin failure that followed a committed send.
        // A pass that cannot name one is asked for again on the next one.
        if let Err(error) = self
            .app
            .scoped_rooms()
            .repair_scoped_attachment_pins(blobs)
            .await
        {
            tracing::warn!(?error, "own attachment pins were not repaired");
        }
        self.app.wake_content_reconciliation();
        let failed = self
            .content_reconciliation
            .lock()
            .await
            .as_ref()
            .is_some_and(|runtime| runtime.degraded());
        let report = ContentPinReconciliationReport {
            unrepaired: usize::from(failed),
            ..Default::default()
        };
        // Test round 1, T38: copies of others' files past the contribution
        // limits or retention are released first, so the collection below
        // reclaims them once their grace ends. A copy not released now is
        // tried again on the next pass.
        let _ = hub_app::enforce_content_custody(&self.app, now_ms).await;
        let (collection_deferred, collection_follow_up) =
            Self::collect_content_gc(&self.app, blobs, now_ms).await?;
        Ok(ContentStorageInitializationReport {
            content_pins: report,
            gc_deferred: gc_deferred || collection_deferred,
            follow_up: if recovery_gave_way {
                ContentGcFollowUp::GaveWay
            } else {
                collection_follow_up
            },
        })
    }

    /// Finishes the collection claims a pass left: whether one failed for a
    /// reason other than content in use (storage degraded), and whether one
    /// gave way to content in use (a serve, a transfer), which runs again
    /// later and degrades nothing.
    async fn recover_content_gc(
        app: &HubApp,
        blobs: &FilesystemBlobStore,
        now_ms: u64,
    ) -> Result<(bool, bool), ContentPinReconciliationError> {
        let recovery = recover_content_gc_claims(app, blobs, now_ms).await?;
        let deferred = recovery
            .failures
            .iter()
            .any(|failure| !failure.error.is_deferred_by_use());
        let gave_way = recovery
            .failures
            .iter()
            .any(|failure| failure.error.is_deferred_by_use());
        if let Some(failure) = recovery
            .failures
            .into_iter()
            .find(|failure| failure.error.is_terminal())
        {
            return Err(failure.error.into());
        }
        Ok((deferred, gave_way))
    }

    /// One bounded collection pass (BE-02): whether it stopped for a reason
    /// other than content in use, and what the GC loop does next: retry soon
    /// when it gave way to content in use, continue when it filled its batch.
    async fn collect_content_gc(
        app: &HubApp,
        blobs: &FilesystemBlobStore,
        now_ms: u64,
    ) -> Result<(bool, ContentGcFollowUp), ContentPinReconciliationError> {
        let pass = collect_content_gc_pass(app, blobs, now_ms, CONTENT_GC_BATCH_LIMIT).await;
        match pass.stopped {
            Some(error) if error.is_terminal() => Err(error.into()),
            Some(error) if error.is_deferred_by_use() => Ok((false, ContentGcFollowUp::GaveWay)),
            Some(_) => Ok((true, ContentGcFollowUp::Idle)),
            None if pass.completed.len() >= CONTENT_GC_BATCH_LIMIT => {
                Ok((false, ContentGcFollowUp::Backlog))
            }
            None => Ok((false, ContentGcFollowUp::Idle)),
        }
    }

    /// One maintenance pass, and whether the GC loop runs the collection
    /// again soon (BE-02).
    pub async fn run_content_gc_maintenance(
        &self,
    ) -> Result<ContentGcFollowUp, ContentPinReconciliationError> {
        if self.shutting_down.load(Ordering::Acquire) {
            return Ok(ContentGcFollowUp::Idle);
        }
        let now_ms = now_ms();
        let content_blobs = self.content_blobs.lock().await;
        let Some(blobs) = content_blobs.as_ref() else {
            return Ok(ContentGcFollowUp::Idle);
        };
        let result = self.initialize_open_content_storage(blobs, now_ms).await;
        self.set_content_storage_degraded_if_active(
            result.as_ref().map_or(true, |report| report.degraded()),
        );
        result.map(|report| report.follow_up)
    }

    /// The collection alone, again (BE-02): the claims a pass left and one
    /// bounded collection pass, without the whole-store reconciliation of a
    /// maintenance pass. Run by the GC loop a few times after a pass whose
    /// collection gave way to content in use, so a device that is always
    /// serving still collects within minutes, and after each pass that filled
    /// its batch while one still does (pass-3 D2-04).
    pub async fn retry_content_gc_collection(
        &self,
    ) -> Result<ContentGcFollowUp, ContentPinReconciliationError> {
        if self.shutting_down.load(Ordering::Acquire) {
            return Ok(ContentGcFollowUp::Idle);
        }
        let now_ms = now_ms();
        let content_blobs = self.content_blobs.lock().await;
        let Some(blobs) = content_blobs.as_ref() else {
            return Ok(ContentGcFollowUp::Idle);
        };
        let result = async {
            let (recovery_deferred, recovery_gave_way) =
                Self::recover_content_gc(&self.app, blobs, now_ms).await?;
            let (collection_deferred, collection_follow_up) =
                Self::collect_content_gc(&self.app, blobs, now_ms).await?;
            Ok::<_, ContentPinReconciliationError>((
                recovery_deferred || collection_deferred,
                if recovery_gave_way {
                    ContentGcFollowUp::GaveWay
                } else {
                    collection_follow_up
                },
            ))
        }
        .await;
        self.set_content_storage_degraded_if_active(
            result.as_ref().map_or(true, |(deferred, _)| *deferred),
        );
        result.map(|(_, follow_up)| follow_up)
    }

    #[must_use]
    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    /// #37: `HubApp::message_clock_notice`.
    #[must_use]
    pub fn message_clock_notice(&self) -> Option<MessageClockNotice> {
        self.app
            .message_clock_notice()
            .map(|notice| MessageClockNotice {
                offset_ms: notice.offset_ms,
                corrected: notice.corrected,
            })
    }

    #[must_use]
    pub fn subscribe_state_invalidations(
        &self,
    ) -> tokio::sync::broadcast::Receiver<StateInvalidation> {
        self.app.subscribe_state_invalidations()
    }

    /// Note 33, S3: accepted mini app updates of this account.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn subscribe_webxdc_updates(
        &self,
    ) -> tokio::sync::broadcast::Receiver<hub_app::webxdc::WebxdcUpdateNotice> {
        self.app.subscribe_webxdc_updates()
    }

    /// The store behind this state, for mini app tests that seed an instance.
    #[cfg(test)]
    pub(crate) fn store_for_test(&self) -> &hub_store::Store {
        self.app.store()
    }

    /// Conversations a sibling device read; the host dismisses their notices here.
    #[must_use]
    pub(crate) fn subscribe_reads_elsewhere(
        &self,
    ) -> tokio::sync::broadcast::Receiver<(hub_core::ids::AccountId, hub_app::ReadElsewhere)> {
        self.app.subscribe_reads_elsewhere()
    }

    /// What the account endpoint's relays do now.
    #[must_use]
    pub(crate) fn relay_status_now(&self) -> RelayStatusUpdate {
        self.relay_status.current()
    }

    /// Every change of what the account endpoint's relays do (plan slice N1).
    #[must_use]
    pub(crate) fn subscribe_relay_status(&self) -> tokio::sync::watch::Receiver<RelayStatusUpdate> {
        self.relay_status.subscribe()
    }

    #[must_use]
    pub const fn event_session_id(&self) -> u64 {
        self.session_id
    }

    #[must_use]
    pub fn event_account_id(&self) -> Option<AccountId> {
        let account_id = match *self.account.lock_unpoisoned() {
            StartupAccount::Ready(identity)
            | StartupAccount::Recovering(identity)
            | StartupAccount::RecoveryRequired(Some(identity)) => Some(identity.account_id()),
            StartupAccount::Restoring(account_id) => Some(account_id),
            StartupAccount::Uninitialized | StartupAccount::RecoveryRequired(None) => None,
        };
        account_id.or_else(|| {
            self.app
                .store()
                .pending_paired_identity()
                .ok()
                .flatten()
                .map(|identity| identity.account_id())
        })
    }

    /// True when no `create_account`/`import_account`/`resume_account_backup`/
    /// `confirm_account_backup` call currently holds the `account_lifecycle`
    /// reservation. Called by `joiner_pairing`'s `reserve_fresh_pairing_start`
    /// / `reserve_recovery_pairing_start` (under the same short `operations`
    /// acquisition those use for their own checks) so a pairing start and an
    /// account create/import can never both be mid-flight: whichever installs
    /// its reservation first under `operations` wins, and the loser sees
    /// `AccountExists` - the same error it would see once the winner commits
    /// and `self.account` stops being `Uninitialized`.
    fn require_account_lifecycle_idle(&self) -> Result<(), DesktopStateError> {
        match *self.account_lifecycle.lock_unpoisoned() {
            AccountLifecycleState::Idle => Ok(()),
            AccountLifecycleState::Reserved(_) => Err(DesktopStateError::AccountExists),
        }
    }

    /// Installs an `account_lifecycle` reservation under a short `operations`
    /// acquisition, performing every pre-check the following platform vault
    /// call relied on today: joiner-pairing inactivity and an uninitialized
    /// account for `Create`/`Import`, or an existing local (pending-backup)
    /// account for `BackupResume`/`BackupConfirm`. `operations` is released
    /// as soon as this returns - the caller runs its vault call with no lock
    /// held - and the reservation itself is released back to `Idle` when the
    /// returned guard drops (i.e. whenever the command returns, by any
    /// path), mirroring `ShutdownCancellationGuard`'s always-runs-on-drop
    /// shape. A collision with another reservation (of any kind) reuses the
    /// error the affected state would already report once the winner
    /// commits, so no new error surface is introduced: `AccountExists` for
    /// `Create`/`Import` (matching `require_uninitialized`), and
    /// `BackupNotPending` for `BackupResume`/`BackupConfirm` (matching
    /// `require_local_account`).
    ///
    /// Behavior change from before this reservation existed: a second
    /// `resume_account_backup`/`confirm_account_backup` that arrives while
    /// one is already in flight used to simply queue behind the single
    /// `operations` lock and run once the first finished. It now fails fast
    /// with `BackupNotPending` instead of serializing, the same as a second
    /// `create_account`/`import_account` already did. This is intentional:
    /// serializing would require holding `operations` (or another lock)
    /// across the unlocked vault call, defeating the point of this slice.
    async fn reserve_account_lifecycle(
        &self,
        kind: AccountLifecycleKind,
    ) -> Result<AccountLifecycleReservation<'_>, DesktopStateError> {
        let _operation = self.operations.write().await;
        let account = *self
            .account
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        match kind {
            AccountLifecycleKind::Create | AccountLifecycleKind::Import => {
                self.require_joiner_pairing_inactive()?;
                require_uninitialized(account)?;
            }
            AccountLifecycleKind::BackupResume | AccountLifecycleKind::BackupConfirm => {
                require_local_account(account)?;
            }
        }
        let mut lifecycle = self.account_lifecycle.lock_unpoisoned();
        match *lifecycle {
            AccountLifecycleState::Idle => {
                *lifecycle = AccountLifecycleState::Reserved(kind);
                drop(lifecycle);
                Ok(AccountLifecycleReservation { state: self })
            }
            AccountLifecycleState::Reserved(existing) => Err(match existing {
                AccountLifecycleKind::Create | AccountLifecycleKind::Import => {
                    DesktopStateError::AccountExists
                }
                AccountLifecycleKind::BackupResume | AccountLifecycleKind::BackupConfirm => {
                    DesktopStateError::BackupNotPending
                }
            }),
        }
    }

    /// Creates an account without an app password.
    #[cfg(test)]
    pub async fn create_account(&self) -> Result<AccountBackupResponse, DesktopStateError> {
        self.create_account_with_password(None).await
    }

    /// Creates the account; with `password` its device keys are sealed with
    /// that app password (test round 1, T30; see `state/app_lock.rs`).
    pub async fn create_account_with_password(
        &self,
        password: Option<String>,
    ) -> Result<AccountBackupResponse, DesktopStateError> {
        let password = password.map(app_lock::app_password_input).transpose()?;
        let _reservation = self
            .reserve_account_lifecycle(AccountLifecycleKind::Create)
            .await?;
        #[cfg(test)]
        enter_network_operation_gate(&self.account_lifecycle_gates, |gates| {
            gates.before_network.clone()
        })
        .await;
        let outcome = self
            .app
            .create_account_platform_user(password.as_ref())
            .await
            .map_err(map_initialization_error)?;
        let backup_words = outcome
            .account()
            .backup_words()
            .map(str::to_owned)
            .map(Zeroizing::new)
            .ok_or(DesktopStateError::BackupUnavailable)?;
        // `create_account_platform_user` is durable once it returns `Ok`: the
        // account now exists in the store/vault regardless of what happens
        // below. Committing the in-memory projection here never starts any
        // new live resource (no task, no network generation), so - unlike
        // `joiner_pairing`'s `Starting` reservation, which must not install
        // `Active` after shutdown began - there is nothing unsafe about
        // completing this step even if `shutting_down` flipped true while
        // the vault call was outstanding. Skipping it would lose the created
        // account's in-memory projection for a session that is still
        // current, which rule 2 forbids, so it always runs.
        let _operation = self.operations.write().await;
        let account = {
            let mut account = self
                .account
                .lock()
                .map_err(|_| DesktopStateError::StateUnavailable)?;
            require_uninitialized(*account)?;
            *account = account_from_outcome(&outcome);
            *account
        };
        if password.is_some() {
            self.app_password_created();
        }
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        Ok(AccountBackupResponse {
            snapshot: self.snapshot_for(account, revision)?,
            verification_positions: BACKUP_VERIFICATION_POSITIONS,
            backup_words,
        })
    }

    pub async fn resume_account_backup(&self) -> Result<AccountBackupResponse, DesktopStateError> {
        let _reservation = self
            .reserve_account_lifecycle(AccountLifecycleKind::BackupResume)
            .await?;
        #[cfg(test)]
        enter_network_operation_gate(&self.account_lifecycle_gates, |gates| {
            gates.before_network.clone()
        })
        .await;
        let result = self.app.reveal_pending_backup_platform_user().await;
        // Unlike `confirm`, revealing backup words changes nothing durable:
        // it only returns secret material. Revalidate under the lock that
        // will hand it back - shutdown began, or the account left the
        // pending-backup state while the vault call ran unlocked - and if
        // stale, scrub whatever was revealed (`result`'s `Zeroizing` payload
        // zeroizes on drop) instead of returning it to a session that can no
        // longer be trusted with it.
        let _operation = self.operations.write().await;
        let account = *self
            .account
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        if self.shutting_down.load(Ordering::Acquire) || require_local_account(account).is_err() {
            drop(result);
            return Err(DesktopStateError::BackupNotPending);
        }
        let backup_words = result.map_err(map_backup_resume_error)?;
        Ok(AccountBackupResponse {
            snapshot: self.snapshot_for(account, self.revision())?,
            verification_positions: BACKUP_VERIFICATION_POSITIONS,
            backup_words,
        })
    }

    pub async fn confirm_account_backup(
        &self,
        verification_words: Vec<String>,
    ) -> Result<AppSnapshot, DesktopStateError> {
        if verification_words.len() != BACKUP_VERIFICATION_WORDS
            || verification_words
                .iter()
                .any(|word| word.is_empty() || word.len() > MAX_BACKUP_WORD_INPUT_BYTES)
        {
            return Err(DesktopStateError::BackupInputInvalid);
        }
        let verification_words = Zeroizing::new(verification_words);
        let _reservation = self
            .reserve_account_lifecycle(AccountLifecycleKind::BackupConfirm)
            .await?;
        #[cfg(test)]
        enter_network_operation_gate(&self.account_lifecycle_gates, |gates| {
            gates.before_network.clone()
        })
        .await;
        self.app
            .confirm_pending_backup_platform_user([
                verification_words[0].as_str(),
                verification_words[1].as_str(),
                verification_words[2].as_str(),
            ])
            .await
            .map_err(map_backup_confirmation_error)?;
        // Durable once `confirm_pending_backup_platform_user` returns `Ok`,
        // exactly like `create`/`import` above: the store write already
        // committed, so the in-memory projection below always runs rather
        // than pretending the confirmation didn't happen - it starts no new
        // live resource, so nothing is unsafe about running it after
        // shutdown began.
        let _operation = self.operations.write().await;
        let account = *self
            .account
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        self.snapshot_for(account, revision)
    }

    /// Imports an account without an app password.
    #[cfg(test)]
    pub async fn import_account(&self, words: String) -> Result<AppSnapshot, DesktopStateError> {
        self.import_account_with_password(words, None).await
    }

    /// Imports the account; with `password` its device keys are sealed with
    /// that app password (test round 1, T30; see `state/app_lock.rs`).
    pub async fn import_account_with_password(
        &self,
        words: String,
        password: Option<Zeroizing<String>>,
    ) -> Result<AppSnapshot, DesktopStateError> {
        if words.len() > MAX_SEED_INPUT_BYTES {
            return Err(DesktopStateError::SeedInputTooLong);
        }
        let words = Zeroizing::new(words);
        let password = password
            .map(app_lock::app_password_input_zeroizing)
            .transpose()?;
        let _reservation = self
            .reserve_account_lifecycle(AccountLifecycleKind::Import)
            .await?;
        #[cfg(test)]
        enter_network_operation_gate(&self.account_lifecycle_gates, |gates| {
            gates.before_network.clone()
        })
        .await;
        let outcome = self
            .app
            .import_account_platform_user(words.as_str(), password.as_ref())
            .await
            .map_err(map_initialization_error)?;
        // Durable once `import_account_platform_user` returns `Ok`; see the
        // comment in `create_account_with_password` above - the same
        // reasoning applies unchanged.
        let _operation = self.operations.write().await;
        let account = {
            let mut account = self
                .account
                .lock()
                .map_err(|_| DesktopStateError::StateUnavailable)?;
            require_uninitialized(*account)?;
            *account = account_from_restore_outcome(&outcome);
            *account
        };
        if password.is_some() {
            self.app_password_created();
        }
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        self.snapshot_for(account, revision)
    }

    async fn drive_relationship_recovery(
        &self,
        generation: u64,
        identity: LocalIdentity,
        generation_changes: &mut tokio::sync::broadcast::Receiver<u64>,
    ) -> RecoveryDriveOutcome {
        let account_id = identity.account_id();
        let mut snapshots = {
            let _transition = self.network_owner_transition.lock().await;
            let stale_runtime = {
                let mut network = self.network.lock().await;
                network.set_lifecycle_generation(generation);
                match network.recovery_account_id() {
                    Some(active_account) if active_account != account_id => {
                        network.take_recovery(active_account).ok().flatten()
                    }
                    _ => None,
                }
            };
            if let Some(runtime) = stale_runtime {
                let _ = runtime.shutdown().await;
            }
            let mut network = self.network.lock().await;
            if !self.network_generation_is_current(generation)
                || !self.account_is_recovering(account_id)
            {
                return RecoveryDriveOutcome::Stale;
            }
            match network.ensure_recovery_running(Arc::clone(&self.app), account_id) {
                Ok(snapshots) => snapshots,
                Err(error) => {
                    tracing::warn!(
                        ?error,
                        "account recovery: the relationship recovery did not start; recovery is required"
                    );
                    self.set_recovery_required(generation, account_id, identity);
                    return RecoveryDriveOutcome::Fatal;
                }
            }
        };

        loop {
            if !self.network_generation_is_current(generation)
                || !self.account_is_recovering(account_id)
            {
                return RecoveryDriveOutcome::Stale;
            }
            let snapshot = { snapshots.borrow().clone() };
            if let Some(snapshot) = snapshot {
                match relationship_recovery_snapshot_state(&snapshot) {
                    RelationshipRecoverySnapshotState::Pending => {}
                    RelationshipRecoverySnapshotState::Complete => {
                        return self
                            .finish_relationship_recovery(generation, identity)
                            .await;
                    }
                    RelationshipRecoverySnapshotState::Fatal => {
                        tracing::warn!(
                            running = snapshot.running,
                            fatal = snapshot.fatal,
                            disposition = ?snapshot.disposition,
                            "account recovery: the relationship recovery ended; recovery is required"
                        );
                        self.stop_relationship_recovery(generation, account_id)
                            .await;
                        self.set_recovery_required(generation, account_id, identity);
                        return RecoveryDriveOutcome::Fatal;
                    }
                }
            }

            run_before_generation_wait_hook(account_id, generation);
            tokio::select! {
                biased;
                changed = generation_changes.recv() => {
                    match changed {
                        Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            if !self.network_generation_is_current(generation) {
                                return RecoveryDriveOutcome::Stale;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                            return RecoveryDriveOutcome::Stale;
                        }
                    }
                }
                changed = snapshots.changed() => {
                    if changed.is_err() {
                        tracing::warn!(
                            "account recovery: the relationship recovery stopped reporting; recovery is required"
                        );
                        self.stop_relationship_recovery(generation, account_id).await;
                        self.set_recovery_required(generation, account_id, identity);
                        return RecoveryDriveOutcome::Fatal;
                    }
                }
            }
        }
    }

    async fn finish_relationship_recovery(
        &self,
        generation: u64,
        identity: LocalIdentity,
    ) -> RecoveryDriveOutcome {
        let account_id = identity.account_id();
        self.stop_relationship_recovery(generation, account_id)
            .await;
        if !self.network_generation_is_current(generation)
            || !self.account_is_recovering(account_id)
        {
            return RecoveryDriveOutcome::Stale;
        }
        match self.app.activate_local_account() {
            Ok(Some(activated)) if activated.account_id() == account_id => {
                if self.replace_recovering_account(
                    generation,
                    account_id,
                    StartupAccount::Ready(activated),
                ) {
                    RecoveryDriveOutcome::Ready
                } else {
                    RecoveryDriveOutcome::Stale
                }
            }
            Err(error) if activation_error_is_retryable(&error) => RecoveryDriveOutcome::Retry,
            _ => {
                self.set_recovery_required(generation, account_id, identity);
                RecoveryDriveOutcome::Fatal
            }
        }
    }

    async fn stop_relationship_recovery(&self, generation: u64, account_id: AccountId) {
        let _transition = self.network_owner_transition.lock().await;
        let runtime = {
            let mut network = self.network.lock().await;
            network.set_lifecycle_generation(generation);
            network.take_recovery(account_id).ok().flatten()
        };
        if let Some(runtime) = runtime {
            let _ = runtime.shutdown().await;
        }
    }

    fn begin_network_generation(&self) -> u64 {
        let generation = {
            let mut condition = self.network_condition.lock_unpoisoned();
            let current = self.network_generation_value.load(Ordering::Acquire);
            let generation = current
                .checked_add(1)
                .filter(|_| !self.network_generation_exhausted.load(Ordering::Acquire));
            let generation = generation.unwrap_or_else(|| {
                self.network_generation_exhausted
                    .store(true, Ordering::Release);
                self.shutting_down.store(true, Ordering::Release);
                self.commit_network_condition(
                    &mut condition,
                    NetworkCondition::failed(DesktopNetworkFailure::NetworkGenerationExhausted),
                );
                current
            });
            self.network_generation_value
                .store(generation, Ordering::Release);
            generation
        };
        self.dm_attachment_transfers
            .lock_unpoisoned()
            .cancel_all_fetches();
        let _ = self.network_generation.send(generation);
        generation
    }

    fn network_generation_is_current(&self, generation: u64) -> bool {
        !self.network_generation_exhausted.load(Ordering::Acquire)
            && self.network_generation_value.load(Ordering::Acquire) == generation
    }

    /// Runs `call`, a long network call made under the `network` lock, until it
    /// ends or shutdown begins, whichever comes first (`None`): the call is
    /// dropped then, and the lock it held is free for the shutdown waiting on
    /// it, which otherwise waits for the call to end on its own.
    ///
    /// Shutdown is what `shutdown_network_with_content_deadline` publishes:
    /// `shutting_down` first, then a new generation on `network_generation`,
    /// which is what wakes this. It is checked before `call` is polled, so a
    /// call is never started once shutdown began. Only a call whose drop leaves
    /// no lifecycle step half done belongs here, never a network start, a
    /// recovery or a shutdown, whose cleanup a drop skips.
    async fn until_shutdown<T>(&self, call: impl std::future::Future<Output = T>) -> Option<T> {
        // Subscribed before the flag is read: a shutdown that begins after the
        // read still sends to this receiver.
        let mut generation_changes = self.network_generation.subscribe();
        let shutdown = async {
            while !self.shutting_down.load(Ordering::Acquire) {
                match generation_changes.recv().await {
                    Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                }
            }
        };
        tokio::select! {
            biased;
            () = shutdown => None,
            output = call => Some(output),
        }
    }

    /// R-DESK-2: one of the attachment download slots, for the whole download.
    async fn attachment_fetch_slot(
        &self,
    ) -> Result<tokio::sync::SemaphorePermit<'_>, DesktopStateError> {
        self.attachment_fetch_slots
            .acquire()
            .await
            .map_err(|_| DesktopStateError::StateUnavailable)
    }

    /// Captures the session/generation/identity binding a transport command must stay
    /// current against while it performs network work outside `self.operations`.
    ///
    /// Takes `self.operations` only long enough to read that state; the returned
    /// context is later revalidated (via `network_operation_is_current`) under a
    /// fresh, short-lived `self.operations` acquisition once network work completes.
    /// `shutdown_error` is returned verbatim if shutdown has already begun; a
    /// non-ready account always surfaces `ready_account`'s own error, so a caller
    /// that needs a different not-ready mapping (pairing) must map the returned
    /// error itself.
    async fn capture_network_operation_context(
        &self,
        shutdown_error: DesktopStateError,
    ) -> Result<NetworkOperationContext, DesktopStateError> {
        let _operation = self.operations.write().await;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(shutdown_error);
        }
        let StartupAccount::Ready(identity) = self.ready_account()? else {
            unreachable!("ready_account returned a non-ready account");
        };
        Ok(NetworkOperationContext {
            session_id: self.session_id,
            network_generation: self.network_generation_value.load(Ordering::Acquire),
            identity,
        })
    }

    fn network_operation_is_current(&self, context: NetworkOperationContext) -> bool {
        !self.shutting_down.load(Ordering::Acquire)
            && self.session_id == context.session_id
            && self.network_generation_is_current(context.network_generation)
            && matches!(
                *self.account.lock_unpoisoned(),
                StartupAccount::Ready(identity) if identity == context.identity
            )
    }

    fn account_matches(&self, account_id: AccountId) -> bool {
        match *self.account.lock_unpoisoned() {
            StartupAccount::Ready(identity)
            | StartupAccount::Recovering(identity)
            | StartupAccount::RecoveryRequired(Some(identity)) => {
                identity.account_id() == account_id
            }
            StartupAccount::Restoring(current) => current == account_id,
            _ => false,
        }
    }

    fn account_is_recovering(&self, account_id: AccountId) -> bool {
        matches!(
            *self.account.lock_unpoisoned(),
            StartupAccount::Recovering(identity) if identity.account_id() == account_id
        )
    }

    fn replace_recovering_account(
        &self,
        generation: u64,
        account_id: AccountId,
        replacement: StartupAccount,
    ) -> bool {
        let Ok(_condition) = self.network_condition.lock() else {
            return false;
        };
        if self.shutting_down.load(Ordering::Acquire)
            || !self.network_generation_is_current(generation)
        {
            return false;
        }
        let mut account = self.account.lock_unpoisoned();
        if !matches!(*account, StartupAccount::Recovering(identity) if identity.account_id() == account_id)
        {
            return false;
        }
        *account = replacement;
        self.revision.fetch_add(1, Ordering::AcqRel);
        true
    }

    fn set_recovery_required(
        &self,
        generation: u64,
        account_id: AccountId,
        identity: LocalIdentity,
    ) {
        let _ = self.replace_recovering_account(
            generation,
            account_id,
            StartupAccount::RecoveryRequired(Some(identity)),
        );
    }

    /// Refreshes the network condition after a durable local mutation (a
    /// contact decision or a device revoke) whose caller released
    /// `self.operations` before running this. The resulting condition is
    /// attributed to `generation` (via the generation-scoped setter) rather
    /// than "whatever generation happens to be active now", so a result
    /// raced by a newer network generation is dropped instead of clobbering
    /// a fresher condition. Runs under `network_owner_transition` ->
    /// `network`, matching every other transport command's lock order.
    ///
    /// Shared by `ignore_contact`, `block_contact`, `unblock_contact` (via
    /// `commit_contact_mutation`) and `device::revoke_device`.
    async fn refresh_network_after_mutation_for_generation(&self, generation: u64) -> Option<u64> {
        let _transition = self.network_owner_transition.lock().await;
        let mut network = self.network.lock().await;
        if !network.is_configured() {
            return self.set_network_condition_for_generation(
                generation,
                NetworkCondition::healthy(NetworkStatus::Unconfigured),
            );
        }
        let mut revision = NetworkCondition::while_refreshing(&network)
            .and_then(|progress| self.set_network_condition_for_generation(generation, progress));
        let condition = match network.refresh_after_mutation(Arc::clone(&self.app)).await {
            Ok(true) => NetworkCondition::healthy(NetworkStatus::Ready),
            Ok(false) => NetworkCondition::healthy(NetworkStatus::Unconfigured),
            Err(error) => {
                NetworkCondition::failed(DesktopNetworkFailure::Supervisor(error.failure_class()))
            }
        };
        revision = self
            .set_network_condition_for_generation(generation, condition)
            .or(revision);
        revision
    }

    async fn refresh_network_for_invalidation(&self, binding: NetworkRefreshBinding) {
        let mut network = self.network.lock().await;
        if !self.network_refresh_binding_is_current(binding) {
            return;
        }
        if !network.is_configured() {
            self.set_network_condition_for_generation(
                binding.network_generation,
                NetworkCondition::healthy(NetworkStatus::Unconfigured),
            );
            return;
        }
        if let Some(progress) = NetworkCondition::while_refreshing(&network) {
            self.set_network_condition_for_generation(binding.network_generation, progress);
        }
        let condition = match network.refresh_after_mutation(Arc::clone(&self.app)).await {
            Ok(true) => NetworkCondition::healthy(NetworkStatus::Ready),
            Ok(false) => NetworkCondition::healthy(NetworkStatus::Unconfigured),
            Err(error) => {
                NetworkCondition::failed(DesktopNetworkFailure::Supervisor(error.failure_class()))
            }
        };
        if self.network_refresh_binding_is_current(binding) {
            self.set_network_condition_for_generation(binding.network_generation, condition);
        }
    }

    pub async fn ignore_contact(
        &self,
        peer_account_id: String,
        request_id: String,
    ) -> Result<AppSnapshot, DesktopStateError> {
        let peer_account = parse_account_id(&peer_account_id)?;
        let request_id = parse_request_id(&request_id)?;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::FriendNetworkUnavailable);
        }
        let context = self
            .capture_network_operation_context(DesktopStateError::FriendNetworkUnavailable)
            .await?;
        let device = self
            .app
            .unlock_local_device_platform_user()
            .await
            .map_err(map_device_unlock_error)?;
        let (result, mutation_revision) = {
            let _operation = self.operations.write().await;
            if !self.network_operation_is_current(context) {
                device.lock();
                return Err(DesktopStateError::FriendNetworkUnavailable);
            }
            let result = self
                .app
                .friend_private_decisions()
                .ignore(device.signing_device(), peer_account, request_id, now_ms())
                .map(|_| ());
            device.lock();
            let mutation_revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
            (result, mutation_revision)
        };
        self.commit_contact_mutation(context, result, mutation_revision)
            .await
    }

    /// Takes an ignored request off the Ignored list (test 0.0.1 #62). Without a request id it
    /// lifts an ignore a restored backup carried without its request (BKP-03).
    pub async fn remove_ignored_request(
        &self,
        peer_account_id: String,
        request_id: Option<String>,
    ) -> Result<AppSnapshot, DesktopStateError> {
        let peer_account = parse_account_id(&peer_account_id)?;
        let request_id = request_id.as_deref().map(parse_request_id).transpose()?;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::FriendNetworkUnavailable);
        }
        let context = self
            .capture_network_operation_context(DesktopStateError::FriendNetworkUnavailable)
            .await?;
        let device = self
            .app
            .unlock_local_device_platform_user()
            .await
            .map_err(map_device_unlock_error)?;
        let (result, mutation_revision) = {
            let _operation = self.operations.write().await;
            if !self.network_operation_is_current(context) {
                device.lock();
                return Err(DesktopStateError::FriendNetworkUnavailable);
            }
            let decisions = self.app.friend_private_decisions();
            let result = match request_id {
                Some(request_id) => decisions
                    .remove_ignored(device.signing_device(), peer_account, request_id, now_ms())
                    .map(|_| ()),
                None => decisions.remove_restored_ignore(peer_account),
            };
            device.lock();
            let mutation_revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
            (result, mutation_revision)
        };
        self.commit_contact_mutation(context, result, mutation_revision)
            .await
    }

    /// Plan slice S40c: blocks `peer_account_id`, friend or not -- a Space
    /// member from the member list included -- and ends any friendship with
    /// them for both sides without telling them of the block
    /// (`FriendPrivateDecisionAuthoring::block_ending_friendship`).
    pub async fn block_contact(
        &self,
        peer_account_id: String,
    ) -> Result<AppSnapshot, DesktopStateError> {
        let peer_account = parse_account_id(&peer_account_id)?;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::FriendNetworkUnavailable);
        }
        let context = self
            .capture_network_operation_context(DesktopStateError::FriendNetworkUnavailable)
            .await?;
        let device = self
            .app
            .unlock_local_device_platform_user()
            .await
            .map_err(map_device_unlock_error)?;
        let (result, mutation_revision) = {
            let _operation = self.operations.write().await;
            if !self.network_operation_is_current(context) {
                device.lock();
                return Err(DesktopStateError::FriendNetworkUnavailable);
            }
            let result = self
                .app
                .friend_private_decisions()
                .block_ending_friendship(device.signing_device(), peer_account, now_ms())
                .map(|_| ());
            device.lock();
            let mutation_revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
            (result, mutation_revision)
        };
        self.commit_contact_mutation(context, result, mutation_revision)
            .await
    }

    /// Plan slice S40b: lifts the local account's block of `peer_account_id`
    /// (`FriendPrivateDecisionAuthoring::unblock`); no friendship comes back,
    /// and either side may send a new request. Refused
    /// `contact_not_blocked` when the contact is not blocked.
    pub async fn unblock_contact(
        &self,
        peer_account_id: String,
    ) -> Result<AppSnapshot, DesktopStateError> {
        let peer_account = parse_account_id(&peer_account_id)?;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::FriendNetworkUnavailable);
        }
        let context = self
            .capture_network_operation_context(DesktopStateError::FriendNetworkUnavailable)
            .await?;
        let device = self
            .app
            .unlock_local_device_platform_user()
            .await
            .map_err(map_device_unlock_error)?;
        let (result, mutation_revision) = {
            let _operation = self.operations.write().await;
            if !self.network_operation_is_current(context) {
                device.lock();
                return Err(DesktopStateError::FriendNetworkUnavailable);
            }
            let result = self
                .app
                .friend_private_decisions()
                .unblock(device.signing_device(), peer_account, now_ms())
                .map(|_| ());
            device.lock();
            let mutation_revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
            (result, mutation_revision)
        };
        self.commit_contact_mutation(context, result, mutation_revision)
            .await
    }

    /// Removes a friend without blocking it
    /// (`FriendPrivateDecisionAuthoring::remove_friend`): the friendship ends
    /// on both sides, nothing records a block, and either side may send a
    /// new request later. Refused `contact_not_friend` when the contact is
    /// not a friend.
    pub async fn remove_friend(
        &self,
        peer_account_id: String,
    ) -> Result<AppSnapshot, DesktopStateError> {
        let peer_account = parse_account_id(&peer_account_id)?;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::FriendNetworkUnavailable);
        }
        let context = self
            .capture_network_operation_context(DesktopStateError::FriendNetworkUnavailable)
            .await?;
        let device = self
            .app
            .unlock_local_device_platform_user()
            .await
            .map_err(map_device_unlock_error)?;
        let (result, mutation_revision) = {
            let _operation = self.operations.write().await;
            if !self.network_operation_is_current(context) {
                device.lock();
                return Err(DesktopStateError::FriendNetworkUnavailable);
            }
            let result = self
                .app
                .friend_private_decisions()
                .remove_friend(device.signing_device(), peer_account, now_ms())
                .map(|_| ());
            device.lock();
            let mutation_revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
            (result, mutation_revision)
        };
        self.commit_contact_mutation(context, result, mutation_revision)
            .await
    }

    /// T49: answers the words on whichever side this session belongs to. It takes no
    /// `network`, `network_owner_transition` or `operations` lock: `approve_pairing` waits for
    /// this answer with neither network lock held.
    /// Answers the words on either side. For a code this device showed, `picked` carries the
    /// four words the person tapped: the host compares them, and a wrong set is a mismatch
    /// that ends the pairing (HUNT-pairing-1), so trying sets reveals nothing.
    pub fn answer_pairing_words(
        &self,
        session_id: String,
        matches: bool,
        picked: Option<Vec<String>>,
    ) -> Result<AppSnapshot, DesktopStateError> {
        let session_id = parse_pairing_session_id(&session_id)?;
        let stated = if matches {
            hub_app::PairingComparisonDecision::Match
        } else {
            hub_app::PairingComparisonDecision::Mismatch
        };
        if self.answer_joiner_pairing_words(session_id, stated)? {
            self.revision.fetch_add(1, Ordering::AcqRel);
            return self.snapshot();
        }
        {
            let mut comparison = self
                .approver_comparison
                .lock()
                .map_err(|_| DesktopStateError::StateUnavailable)?;
            let Some(active) = comparison.as_mut() else {
                return Err(DesktopStateError::PairingNotActive);
            };
            if active.session_id != session_id {
                return Err(DesktopStateError::PairingNotActive);
            }
            let matches = matches
                && (active.candidates.is_none()
                    || picked
                        .as_deref()
                        .is_some_and(|picked| picked_words_match(&active.prompt.words, picked)));
            let decision = if matches {
                hub_app::PairingComparisonDecision::Match
            } else {
                hub_app::PairingComparisonDecision::Mismatch
            };
            active.confirmed = matches;
            if let Some(answer) = active.answer.take() {
                let _ = answer.send(decision);
            }
        }
        self.revision.fetch_add(1, Ordering::AcqRel);
        if let Some(account_id) = self.event_account_id() {
            self.app.notify_account_state_changed(account_id);
        }
        self.snapshot()
    }

    fn pairing_context_unavailable(&self, phase: &'static str) -> DesktopStateError {
        tracing::warn!(phase, "pairing approval context unavailable");
        DesktopStateError::PairingUnavailable
    }

    /// Releases the root [`Self::open_root_for_action`] opened. Another
    /// action, such as a shown pairing code, may still hold it.
    pub(crate) fn close_root_action(&self) {
        self.app.close_root_action();
    }

    /// Opens the root for a person's action with the app password the UI
    /// collected. Returns whether this action opened it (and must close it
    /// again when it ends). Without a password the action opens it as before.
    pub(crate) async fn open_root_for_action(
        &self,
        root_password: Option<String>,
    ) -> Result<bool, DesktopStateError> {
        if !self
            .app
            .app_password_status()
            .map_err(app_lock::map_app_password_error)?
            .password_set()
        {
            return Ok(false);
        }
        let password = root_password.ok_or(DesktopStateError::AppLock(
            AppLockErrorKind::CurrentRequired,
        ))?;
        let password = app_lock::app_password_input(password)?;
        self.app
            .open_local_root_with_password(password, now_ms())
            .await
            .map_err(device::map_root_unlock_error)?;
        Ok(true)
    }

    pub async fn approve_pairing(
        &self,
        pairing_code: String,
        root_password: Option<String>,
    ) -> Result<ApprovedPairingResponse, DesktopStateError> {
        let mut pairing_code = Zeroizing::new(pairing_code);
        if pairing_code.len() > MAX_PAIRING_CODE_INPUT_BYTES {
            return Err(DesktopStateError::PairingCodeTooLong);
        }
        // UX-2: a typed short code redeems to the new device's long code; the approval then
        // runs unchanged, words included.
        if hub_app::is_pairing_short_code_text(&pairing_code) {
            let registry = self.network.lock().await.pairing_short_code_registry();
            let Some(registry) = registry else {
                return Err(DesktopStateError::PairingNetworkNotReady);
            };
            pairing_code = hub_app::resolve_pairing_short_code(
                registry.as_ref(),
                &pairing_code,
                hub_core::time::unix_now_ms_saturating(),
                &hub_app::PAIRING_SHORT_CODE_LOOKUP_BUDGET,
            )
            .await
            .map_err(|error| {
                short_code_pairing_error(&error, DesktopStateError::PairingCodeExpired)
            })?;
        }
        let code =
            hub_core::pairing_code::decode_pairing_code(pairing_code.trim()).map_err(|error| {
                match error {
                    hub_core::pairing_code::PairingCodeError::Unsupported => {
                        DesktopStateError::CodeUnsupported
                    }
                    _ => DesktopStateError::InvalidPairingCode,
                }
            })?;
        let qr = match code {
            hub_core::pairing_code::PairingCode::Offer(qr) => qr,
            hub_core::pairing_code::PairingCode::Invitation(_) => {
                return Err(DesktopStateError::PairingCodeForNewDevice);
            }
        };
        if self.approval_running.load(Ordering::Acquire) {
            return Err(DesktopStateError::PairingInProgress);
        }
        // A password-sealed root is opened for the approval through the UI's
        // existing app-password prompt; the guard drops it when approval ends.
        let root_opened = self.open_root_for_action(root_password).await?;
        let _root_guard = root_opened.then(|| CloseRootOnDrop(&self.app));
        // Feeding a code to this device ends the code it was showing.
        self.cancel_open_pairing_invitation();
        self.approve_pairing_payload(&qr, hub_app::PairingOrigin::ScannedOffer)
            .await
    }
    /// The approval body shared by a scanned `hubpair:` code and this device's own claimed
    /// `hubjoin:` code.
    pub(crate) async fn approve_pairing_payload(
        &self,
        qr: &hub_core::pairing::PairingQrPayload,
        origin: hub_app::PairingOrigin,
    ) -> Result<ApprovedPairingResponse, DesktopStateError> {
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(self.pairing_context_unavailable("shutdown"));
        }
        let _running = ApprovalRunning::claim(&self.approval_running)
            .ok_or(DesktopStateError::PairingInProgress)?;
        // The shown code races the person's wait. Clone the handle before the origin moves
        // into the approval.
        let invitation = match &origin {
            hub_app::PairingOrigin::OwnInvitation(handle) => Some(handle.clone()),
            hub_app::PairingOrigin::ScannedOffer => None,
        };
        let mut context = self
            .capture_network_operation_context(DesktopStateError::PairingUnavailable)
            .await
            .map_err(|error| match error {
                DesktopStateError::StateUnavailable => error,
                _ => self.pairing_context_unavailable("capture"),
            })?;
        // SW-17: before any lock (see `open_network_content`).
        self.open_network_content().await;
        // Booked as the approval starts, before it commits the device, so an approval that
        // crashes after its commit still knows when the device was added.
        self.device_book.note_added(
            &encode_id(qr.offer.initiator_device_id.as_bytes()),
            qr.offer.proposed_device_generation,
            now_ms(),
        );
        let (begin_result, configured, running, failure) = {
            let _network_owner = self.network_owner_transition.lock().await;
            #[cfg(test)]
            enter_network_operation_gate(&self.pairing_approval_gates, |gates| {
                gates.before_network.clone()
            })
            .await;
            let mut network = self.network.lock().await;
            // No approval effect yet: a queued same-device startup may have advanced
            // transport generation. Never rebind another account, a lock or shutdown.
            let current = NetworkOperationContext {
                network_generation: self.network_generation_value.load(Ordering::Acquire),
                ..context
            };
            if self.network_operation_is_current(current) && self.require_app_unlocked().is_ok() {
                context = current;
            }
            if !self.network_operation_is_current(context)
                || self.require_app_unlocked().is_err()
                || network
                    .running_identity()
                    .is_some_and(|identity| identity != context.identity)
            {
                tracing::warn!(
                    context_current = self.network_operation_is_current(context),
                    generation_current =
                        self.network_generation_is_current(context.network_generation),
                    app_unlocked = self.require_app_unlocked().is_ok(),
                    runtime_identity_matches = network
                        .running_identity()
                        .is_none_or(|id| id == context.identity),
                    "pairing approval binding rejected"
                );
                return Err(self.pairing_context_unavailable("before_transport"));
            }
            // UX-4: the person may cancel while this connects. Dropping the begin future
            // before the words leaves nothing behind: no authority was used yet, and the new
            // device sees its connection end.
            let mut cancel = self.approval_cancel.subscribe();
            cancel.mark_unchanged();
            let result = tokio::select! {
                biased;
                _ = cancel.changed() => {
                    tracing::info!("pairing approval: cancelled while connecting");
                    return Err(DesktopStateError::PairingCancelled);
                }
                result = network.begin_pairing_approval(Arc::clone(&self.app), qr, origin) => result,
            };
            // A live comparison behind a transport the approval no longer owns would leave the
            // joiner waiting: end it before refusing.
            let result = match result {
                Ok(begun) if network.running_identity() != Some(context.identity) => {
                    begun.abandon().await;
                    return Err(self.pairing_context_unavailable("after_transport_identity"));
                }
                result => result,
            };
            let failure = pairing_network_failure(result.as_ref().err());
            (
                result,
                network.is_configured(),
                network.is_running(),
                failure,
            )
        };
        let begun = match begin_result {
            Ok(begun) => begun,
            Err(error) => {
                self.clear_approver_comparison();
                return self
                    .commit_pairing_approval(context, Err(error), configured, running, failure)
                    .await;
            }
        };
        // D2: a code this device showed gets three fresh decoys from the same word list,
        // shuffled with the four words here, so the UI never learns which four are right. A
        // scanned code has no picker, so it needs none.
        let candidates = match &invitation {
            Some(_) => {
                let mut entropy = hub_crypto::OsEntropy;
                match hub_crypto::pairing::pairing_comparison_decoys(
                    &begun.prompt().words,
                    &mut entropy,
                )
                .and_then(|decoys| {
                    shuffled_word_candidates(&begun.prompt().words, decoys, &mut entropy)
                }) {
                    Ok(candidates) => Some(candidates),
                    Err(error) => {
                        self.clear_approver_comparison();
                        begun.abandon().await;
                        return self
                            .commit_pairing_approval(
                                context,
                                Err(AccountPairingApprovalError::Crypto(error).into()),
                                configured,
                                running,
                                failure,
                            )
                            .await;
                    }
                }
            }
            None => None,
        };
        // D2: the words wait outside `network` and `network_owner_transition`, so another
        // network command can run while the person reads. A shown code that ends during the
        // words (cancel, expiry, app lock) counts as "They don't match": the approval is
        // abandoned and the joiner is told with close code 3, without waiting for the person.
        let decision = {
            let comparison_gate = DesktopComparisonGate {
                comparison: Arc::clone(&self.approver_comparison),
                revision: Arc::clone(&self.revision),
                app: Arc::clone(&self.app),
                account_id: context.identity.account_id(),
                candidates,
            };
            let waiting = tokio::time::timeout_at(
                begun.deadline(),
                comparison_gate.decide(begun.prompt().clone()),
            );
            match &invitation {
                Some(handle) => tokio::select! {
                    biased;
                    end = handle.ended() => {
                        self.clear_approver_comparison();
                        begun.abandon().await;
                        return self
                            .commit_pairing_approval(
                                context,
                                Err(AccountPairingApprovalError::Invitation(end).into()),
                                configured,
                                running,
                                failure,
                            )
                            .await;
                    }
                    decision = waiting => decision.ok(),
                },
                None => waiting.await.ok(),
            }
        };
        // D2: polling X2 until the joining person answers also runs outside both locks. A
        // mismatch, timeout or rejected re-check ends the joiner with close code 3 there. The
        // snapshot keeps the words with `confirmed` set until this wait ends, so the dialog
        // shows "Waiting for the new device…" instead of falling back to "Connecting".
        let finished = begun.finish_comparison(decision).await;
        self.clear_approver_comparison();
        let confirmed = match finished {
            Ok(confirmed) => confirmed,
            Err(error) => {
                return self
                    .commit_pairing_approval(
                        context,
                        Err(error.into()),
                        configured,
                        running,
                        failure,
                    )
                    .await;
            }
        };
        let (result, configured, running, failure) = {
            let _network_owner = self.network_owner_transition.lock().await;
            let mut network = self.network.lock().await;
            // The wait released the locks: the code and authority are re-checked in the
            // approval, and the transport binding must still be the one the words were for.
            let current = NetworkOperationContext {
                network_generation: self.network_generation_value.load(Ordering::Acquire),
                ..context
            };
            if self.network_operation_is_current(current) && self.require_app_unlocked().is_ok() {
                context = current;
            }
            if !self.network_operation_is_current(context)
                || self.require_app_unlocked().is_err()
                || network
                    .running_identity()
                    .is_some_and(|identity| identity != context.identity)
            {
                confirmed.abandon().await;
                return Err(self.pairing_context_unavailable("after_wait"));
            }
            let result = network.finish_pairing_approval(confirmed).await;
            let failure = pairing_network_failure(result.as_ref().err());
            if result.is_ok() && network.running_identity() != Some(context.identity) {
                return Err(self.pairing_context_unavailable("after_transport_identity"));
            }
            (
                result,
                network.is_configured(),
                network.is_running(),
                failure,
            )
        };
        self.commit_pairing_approval(context, result, configured, running, failure)
            .await
    }

    /// UX-4: cancels this device's running approval. While it connects, the approval stops
    /// with `PairingCancelled`; while the words are shown, it is the person's "They don't
    /// match". Nothing to cancel is not an error.
    pub fn cancel_pairing_approval(&self) -> Result<AppSnapshot, DesktopStateError> {
        self.approval_cancel
            .send_modify(|generation| *generation = generation.wrapping_add(1));
        if let Some(active) = self
            .approver_comparison
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?
            .as_mut()
            && let Some(answer) = active.answer.take()
        {
            active.confirmed = false;
            let _ = answer.send(hub_app::PairingComparisonDecision::Mismatch);
        }
        self.revision.fetch_add(1, Ordering::AcqRel);
        self.snapshot()
    }

    /// Test-only: the right four words of an approver picker, the way a person reading the
    /// new device would pick them; `None` outside a picker.
    #[cfg(test)]
    pub(crate) fn right_picked_words_for_test(&self) -> Option<Vec<String>> {
        self.approver_comparison
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .filter(|active| active.candidates.is_some())
            .map(|active| {
                active
                    .prompt
                    .words
                    .iter()
                    .map(|word| (*word).to_owned())
                    .collect()
            })
    }

    pub(crate) fn clear_approver_comparison(&self) {
        *self
            .approver_comparison
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }

    /// Cancels a shown pairing code and clears the approver comparison: a swap
    /// ends both before the old account's network goes.
    pub(crate) fn cancel_shown_pairing_code(&self) {
        if let Some(snapshot) = self.pairing_invitation_snapshot()
            && let Ok(session_id) = parse_pairing_session_id(&snapshot.session_id)
        {
            let _ = self.cancel_pairing_invitation(session_id);
        }
        self.cancel_pairing_invitation_task();
        self.clear_approver_comparison();
    }

    /// Whether a pairing, a restore or a salvage holds this account's data:
    /// a swap asks first, because each of them writes into the account it
    /// started on.
    pub(crate) fn account_setup_running(&self) -> bool {
        let restore = self
            .restore_owner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_some();
        let invitation = self
            .pairing_invitation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_some();
        let joining = self
            .joiner_pairing_task
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_some();
        let approval = self
            .approver_comparison
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_some();
        restore || invitation || joining || approval || crate::state::salvage::salvage_running()
    }

    /// Publishes a finished approval attempt once, under `operations`, and never a stale one.
    async fn commit_pairing_approval(
        &self,
        context: NetworkOperationContext,
        result: Result<hub_app::AccountPairingApprovalReport, DesktopPairingNetworkError>,
        configured: bool,
        running: bool,
        failure: Option<AccountNetworkFailureClass>,
    ) -> Result<ApprovedPairingResponse, DesktopStateError> {
        #[cfg(test)]
        enter_network_operation_gate(&self.pairing_approval_gates, |gates| {
            gates.before_commit.clone()
        })
        .await;
        let _operation = self.operations.write().await;
        if !self.network_operation_is_current(context) {
            return Err(self.pairing_context_unavailable("commit"));
        }
        self.set_runtime_network_status_for_generation(
            context.network_generation,
            configured,
            running,
            failure,
        );
        let report = result.map_err(|error| {
            self.revision.fetch_add(1, Ordering::AcqRel);
            // The code the UI gets is coarse; "Save logs" carries the cause.
            tracing::warn!(error = ?error, "pairing approval failed");
            match error {
                DesktopPairingNetworkError::Unconfigured => {
                    self.pairing_context_unavailable("unconfigured")
                }
                DesktopPairingNetworkError::Approval(
                    AccountPairingApprovalError::NetworkNotReady(_),
                ) => DesktopStateError::PairingNetworkNotReady,
                DesktopPairingNetworkError::Approval(AccountPairingApprovalError::Approval(
                    error,
                )) if matches!(*error, hub_app::PairingApprovalError::CodeAlreadyUsed) => {
                    DesktopStateError::PairingCodeUsed
                }
                DesktopPairingNetworkError::Approval(AccountPairingApprovalError::Approval(
                    error,
                )) if matches!(
                    *error,
                    hub_app::PairingApprovalError::JoinerKeystoreUnavailable
                ) =>
                {
                    DesktopStateError::PairingJoinerKeystore
                }
                DesktopPairingNetworkError::Approval(AccountPairingApprovalError::RootUnlock(
                    error,
                )) => device::map_root_unlock_error(error),
                DesktopPairingNetworkError::Approval(AccountPairingApprovalError::Approval(
                    error,
                )) if matches!(
                    *error,
                    hub_app::PairingApprovalError::Authorization(
                        hub_app::PairingRootAuthorizationError::DeviceLimitReached { .. }
                    )
                ) =>
                {
                    DesktopStateError::PairingDeviceLimit
                }
                DesktopPairingNetworkError::Approval(AccountPairingApprovalError::Comparison(
                    error,
                )) => match error {
                    hub_app::PairingComparisonError::Mismatch => {
                        DesktopStateError::PairingWordsMismatch
                    }
                    hub_app::PairingComparisonError::TimedOut => {
                        DesktopStateError::PairingWordsTimedOut
                    }
                    _ => DesktopStateError::PairingWordsRejected,
                },
                DesktopPairingNetworkError::Approval(error) => approval_failure_error(&error),
                _ => DesktopStateError::PairingApproval,
            }
        })?;
        *self
            .friend_invite
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)? = None;
        self.device_book.note_added(
            &encode_id(report.bootstrap.device_id.as_bytes()),
            report.bootstrap.device_generation,
            now_ms(),
        );
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        Ok(ApprovedPairingResponse {
            snapshot: self.snapshot_for(StartupAccount::Ready(context.identity), revision)?,
            paired_device_id: encode_id(report.bootstrap.device_id.as_bytes()),
            paired_device_generation: report.bootstrap.device_generation,
        })
    }

    /// Finishes an `ignore_contact`/`block_contact`/`unblock_contact` call
    /// after its durable local mutation has already been attempted (and, on
    /// success, already stands) under a short `self.operations` acquisition.
    /// Runs the network refresh outside `self.operations`, then revalidates
    /// `context` under a
    /// fresh, final `self.operations` acquisition before publishing a
    /// revision or snapshot. A stale `context` at that point rejects the
    /// result without undoing the mutation, matching the friendship/delivery
    /// command contract: the durable local effect already stands.
    async fn commit_contact_mutation(
        &self,
        context: NetworkOperationContext,
        result: Result<(), FriendPrivateDecisionError>,
        mutation_revision: u64,
    ) -> Result<AppSnapshot, DesktopStateError> {
        #[cfg(test)]
        enter_network_operation_gate(&self.contact_mutation_gates, |gates| {
            gates.before_network.clone()
        })
        .await;
        let refresh_revision = self
            .refresh_network_after_mutation_for_generation(context.network_generation)
            .await;
        #[cfg(test)]
        enter_network_operation_gate(&self.contact_mutation_gates, |gates| {
            gates.before_commit.clone()
        })
        .await;
        let _operation = self.operations.write().await;
        if !self.network_operation_is_current(context) {
            return Err(DesktopStateError::FriendNetworkUnavailable);
        }
        match result {
            Err(error) => Err(map_friend_decision_error(error)),
            Ok(()) => {
                let revision = refresh_revision.unwrap_or(mutation_revision);
                self.snapshot_for(StartupAccount::Ready(context.identity), revision)
            }
        }
    }

    /// The revision an invalidation batch of `invalidated_account_id`'s state
    /// is told to the frontend with, or `None` once that account is no
    /// longer this state's own or the state shuts down.
    ///
    /// MC3 F1-b: only a `serialize` batch waits for `self.operations` -- a
    /// full one, or one naming a scope whose frontend reader compares
    /// revisions: the snapshot's account, or a direct conversation,
    /// activity or delivery, whose page reads its data before its revision,
    /// so a page read in flight must take its revision before this batch
    /// takes a newer one. A batch of Space scopes alone never waits: the
    /// scoped queries refetch whatever the revision, and every one of them
    /// holds `self.operations`, so waiting put each event behind every
    /// query the last one woke. The revision still only grows. The network
    /// refresh a batch may ask for runs apart
    /// ([`Self::refresh_network_after_invalidation_for_binding`]).
    pub async fn apply_state_invalidation(
        &self,
        invalidated_account_id: AccountId,
        serialize: bool,
    ) -> Option<u64> {
        if !self.invalidation_is_current(invalidated_account_id) {
            return None;
        }
        if serialize {
            let _operation = self.operations.write().await;
            if !self.invalidation_is_current(invalidated_account_id) {
                return None;
            }
        }
        Some(self.revision.fetch_add(1, Ordering::AcqRel) + 1)
    }

    /// MC3 F1-b: refreshes the network condition after invalidations named
    /// the account's routes or were lost, apart from the invalidation loop,
    /// which never waits for it. The account is checked under
    /// `self.operations` first, which is released before the refresh takes
    /// `network_owner_transition`, as before. `None` once the account is no
    /// longer this state's own or the state shuts down; otherwise the
    /// revision the refreshed condition is told with.
    #[cfg(all(test, windows))]
    pub async fn refresh_network_after_invalidation(
        &self,
        invalidated_account_id: AccountId,
    ) -> Option<u64> {
        let binding = self.network_refresh_binding(invalidated_account_id)?;
        self.refresh_network_after_invalidation_for_binding(binding)
            .await
    }

    pub(crate) fn network_refresh_binding(
        &self,
        account_id: AccountId,
    ) -> Option<NetworkRefreshBinding> {
        // Pending restore has no transport authority. Its dedicated retry owner
        // handles progress; ordinary route invalidations must not start a network.
        if matches!(
            *self.account.lock_unpoisoned(),
            StartupAccount::Restoring(_)
        ) {
            return None;
        }
        let binding = NetworkRefreshBinding {
            account_id,
            session_id: self.session_id,
            network_generation: self.network_generation_value.load(Ordering::Acquire),
            identity: self.network_refresh_identity()?,
        };
        self.network_refresh_binding_is_current(binding)
            .then_some(binding)
    }

    fn network_refresh_identity(&self) -> Option<Option<LocalIdentity>> {
        Some(match *self.account.lock_unpoisoned() {
            StartupAccount::Ready(identity) | StartupAccount::Recovering(identity) => {
                Some(identity)
            }
            StartupAccount::RecoveryRequired(identity) => identity,
            StartupAccount::Uninitialized | StartupAccount::Restoring(_) => None,
        })
    }

    pub(crate) fn network_refresh_binding_is_current(
        &self,
        binding: NetworkRefreshBinding,
    ) -> bool {
        self.invalidation_is_current(binding.account_id)
            && self.session_id == binding.session_id
            && self.network_generation_is_current(binding.network_generation)
            && self.network_refresh_identity() == Some(binding.identity)
    }

    pub(crate) async fn refresh_network_after_invalidation_for_binding(
        &self,
        binding: NetworkRefreshBinding,
    ) -> Option<u64> {
        let invalidated_account_id = binding.account_id;
        if !self.network_refresh_binding_is_current(binding) {
            return None;
        }
        let before = self.network_refresh_digest().await;
        let context = match self
            .capture_network_operation_context(DesktopStateError::FriendNetworkUnavailable)
            .await
        {
            Ok(context) => context,
            Err(_) => {
                // Recovery states already participated in route refresh before this
                // notice was added. They cannot prove a Ready-device notice, but
                // must still retain their existing refresh/recovery behavior.
                {
                    let _operation = self.operations.write().await;
                    if !self.network_refresh_binding_is_current(binding) {
                        return None;
                    }
                }
                let _transition = self.network_owner_transition.lock().await;
                if !self.network_refresh_binding_is_current(binding) {
                    return None;
                }
                self.refresh_network_for_invalidation(binding).await;
                if !self.network_refresh_binding_is_current(binding) {
                    return None;
                }
                let changed = before != self.network_refresh_digest().await;
                if !self.network_refresh_binding_is_current(binding) {
                    return None;
                }
                return changed.then(|| self.revision.fetch_add(1, Ordering::AcqRel) + 1);
            }
        };
        if context.identity.account_id() != invalidated_account_id
            || !self.network_refresh_binding_is_current(binding)
        {
            return None;
        }
        {
            let _transition = self.network_owner_transition.lock().await;
            if !self.network_operation_is_current(context) {
                return None;
            }
            let revoked = self
                .device_revocation_at(context)
                .is_ok_and(|status| status.revoked);
            if !revoked {
                self.refresh_network_for_invalidation(binding).await;
            }
            if !self.network_operation_is_current(context) {
                return None;
            }
            if self
                .device_revocation_at(context)
                .is_ok_and(|status| status.revoked)
            {
                // Exact fresh root-governance proof, never an inferred cause of an error.
                // Preserve the ready local account and all its data; retire only transport.
                let stopped = {
                    let mut network = self.network.lock().await;
                    if !self.network_operation_is_current(context)
                        || !self
                            .device_revocation_at(context)
                            .is_ok_and(|status| status.revoked)
                    {
                        return None;
                    }
                    network.shutdown().await
                };
                if !self.network_operation_is_current(context) {
                    return None;
                }
                if stopped.is_ok() {
                    self.set_network_condition_for_generation(
                        context.network_generation,
                        NetworkCondition::failed(DesktopNetworkFailure::DeviceRevoked),
                    );
                } else {
                    self.set_network_condition_for_generation(
                        context.network_generation,
                        NetworkCondition::failed(DesktopNetworkFailure::NetworkShutdown),
                    );
                }
            }
        }
        if !self.network_operation_is_current(context)
            || !self.network_refresh_binding_is_current(binding)
        {
            return None;
        }
        if self
            .begin_root_reconcile_restore(context.network_generation, context.identity)
            .await
        {
            let mut changes = self.network_generation.subscribe();
            if self
                .drive_account_restore(
                    context.network_generation,
                    context.identity.account_id(),
                    &mut changes,
                )
                .await
                == RecoveryDriveOutcome::Ready
            {
                return self.start_network().await;
            }
            return None;
        }
        self.publish_device_revocation(context);
        if let Ok(Some(snapshot)) = self.prepare_friend_invite_if_network_running().await {
            return Some(snapshot.revision());
        }
        let changed = before != self.network_refresh_digest().await;
        if !self.network_refresh_binding_is_current(binding) {
            return None;
        }
        changed.then(|| self.revision.fetch_add(1, Ordering::AcqRel) + 1)
    }
    /// Whether an invalidation of `account_id`'s state still concerns this
    /// state: it is not shutting down, and `account_id` is its own.
    fn invalidation_is_current(&self, account_id: AccountId) -> bool {
        !self.shutting_down.load(Ordering::Acquire) && self.event_account_id() == Some(account_id)
    }

    fn network_condition(&self) -> NetworkCondition {
        self.network_condition.lock().map_or_else(
            |_| NetworkCondition::failed(DesktopNetworkFailure::AccountStateUnavailable),
            |condition| *condition,
        )
    }

    #[cfg(test)]
    pub(crate) fn network_failure_code(&self) -> Option<&'static str> {
        self.network_condition()
            .failure
            .map(DesktopNetworkFailure::as_code)
    }

    pub(crate) fn network_diagnostic_condition(&self) -> (&'static str, Option<&'static str>) {
        let condition = self.network_condition();
        (
            condition.status.as_code(),
            condition.failure.map(DesktopNetworkFailure::as_code),
        )
    }

    fn set_runtime_network_status_for_generation(
        &self,
        generation: u64,
        configured: bool,
        running: bool,
        failure: Option<AccountNetworkFailureClass>,
    ) {
        let Ok(mut current) = self.network_condition.lock() else {
            return;
        };
        if self.shutting_down.load(Ordering::Acquire)
            || !self.network_generation_is_current(generation)
        {
            return;
        }
        // A late result from the retired runtime cannot clear replacement-start feedback.
        // The retry worker claims a new generation before it establishes the new outcome.
        if *self.network_start_retry.borrow() == Some(generation) {
            return;
        }
        let condition = if let Some(failure) = failure {
            NetworkCondition::failed(DesktopNetworkFailure::Supervisor(failure))
        } else if !configured {
            NetworkCondition::healthy(NetworkStatus::Unconfigured)
        } else if running {
            NetworkCondition::healthy(NetworkStatus::Ready)
        } else if current.failure.is_some() {
            *current
        } else {
            NetworkCondition::failed(DesktopNetworkFailure::RuntimeUnavailable)
        };
        self.commit_network_condition(&mut current, condition);
    }

    #[cfg(test)]
    fn set_network_error(&self, failure: DesktopNetworkFailure) -> Option<u64> {
        self.set_network_condition(NetworkCondition::failed(failure))
    }

    #[cfg(test)]
    fn set_network_condition(&self, next: NetworkCondition) -> Option<u64> {
        let Ok(mut current) = self.network_condition.lock() else {
            return None;
        };
        self.commit_network_condition(&mut current, next)
    }

    fn set_network_condition_for_generation(
        &self,
        generation: u64,
        mut next: NetworkCondition,
    ) -> Option<u64> {
        let Ok(mut current) = self.network_condition.lock() else {
            return None;
        };
        if self.shutting_down.load(Ordering::Acquire)
            || !self.network_generation_is_current(generation)
        {
            return None;
        }
        if next.status == NetworkStatus::Starting
            && next.failure.is_none()
            && current.status == NetworkStatus::Starting
        {
            next.failure = current.failure;
        }
        self.commit_network_condition(&mut current, next)
    }

    /// Restarts a running network so a changed setting applies (plan slices
    /// M07i and N1: the mailbox and relay choices apply at a start only), the
    /// network state following it as through any start; `true` once it runs
    /// again. Transient replacement-start failures hand off to the startup worker.
    async fn restart_network_for_settings(
        &self,
        network: &mut DesktopNetwork,
        generation: u64,
    ) -> bool {
        if network.is_running() {
            self.set_network_condition_for_generation(
                generation,
                NetworkCondition::healthy(NetworkStatus::Starting),
            );
        }
        let result = network.restart(Arc::clone(&self.app)).await;
        let retry = matches!(&result, Err(DesktopNetworkRestartError::Start(error)) if error.is_transient());
        let condition = match result {
            Ok(true) => NetworkCondition::healthy(NetworkStatus::Ready),
            Ok(false) => return false,
            Err(DesktopNetworkRestartError::Start(error)) if retry => {
                NetworkCondition::retrying(DesktopNetworkFailure::Supervisor(error.failure_class()))
            }
            Err(
                DesktopNetworkRestartError::Start(error)
                | DesktopNetworkRestartError::Shutdown(DesktopNetworkShutdownError::Supervisor(
                    error,
                )),
            ) => NetworkCondition::failed(DesktopNetworkFailure::Supervisor(error.failure_class())),
            Err(DesktopNetworkRestartError::Shutdown(_)) => {
                NetworkCondition::failed(DesktopNetworkFailure::NetworkShutdown)
            }
        };
        self.set_network_condition_for_generation(generation, condition);
        if retry
            && self.network_generation_is_current(generation)
            && !self.shutting_down.load(Ordering::Acquire)
        {
            self.network_start_retry.send_replace(Some(generation));
        }
        if condition.status == NetworkStatus::Ready
            && let Some(account) = self.event_account_id()
        {
            self.app.notify_account_state_changed(account);
        }
        condition.status == NetworkStatus::Ready
    }

    fn commit_network_condition(
        &self,
        current: &mut NetworkCondition,
        next: NetworkCondition,
    ) -> Option<u64> {
        if *current == next {
            return None;
        }
        *current = next;
        Some(self.revision.fetch_add(1, Ordering::AcqRel) + 1)
    }

    fn set_content_storage_degraded(&self, degraded: bool) -> Option<u64> {
        let previous = self
            .content_storage_degraded
            .swap(degraded, Ordering::AcqRel);
        if previous == degraded {
            return None;
        }
        Some(self.revision.fetch_add(1, Ordering::AcqRel) + 1)
    }

    fn set_content_storage_degraded_if_active(&self, degraded: bool) -> Option<u64> {
        let Ok(_condition) = self.network_condition.lock() else {
            return None;
        };
        if self.shutting_down.load(Ordering::Acquire) {
            return None;
        }
        self.set_content_storage_degraded(degraded)
    }

    fn set_content_storage_degraded_for_generation(
        &self,
        generation: u64,
        degraded: bool,
    ) -> Option<u64> {
        let Ok(_condition) = self.network_condition.lock() else {
            return None;
        };
        if self.shutting_down.load(Ordering::Acquire)
            || !self.network_generation_is_current(generation)
        {
            return None;
        }
        self.set_content_storage_degraded(degraded)
    }

    fn set_shutdown_condition(
        &self,
        next: NetworkCondition,
        content_storage_degraded: Option<bool>,
    ) -> Option<u64> {
        let Ok(mut current) = self.network_condition.lock() else {
            return None;
        };
        let content_revision = content_storage_degraded
            .and_then(|degraded| self.set_content_storage_degraded(degraded));
        self.commit_network_condition(&mut current, next)
            .or(content_revision)
    }
}

fn pairing_network_failure(
    error: Option<&DesktopPairingNetworkError>,
) -> Option<AccountNetworkFailureClass> {
    match error {
        Some(DesktopPairingNetworkError::Supervisor(error)) => Some(error.failure_class()),
        Some(DesktopPairingNetworkError::Approval(AccountPairingApprovalError::Network(error))) => {
            Some(error.failure_class())
        }
        Some(DesktopPairingNetworkError::Approval(
            AccountPairingApprovalError::AccountStateRefreshFailed(error),
        )) => Some(error.failure_class()),
        Some(DesktopPairingNetworkError::Approval(
            AccountPairingApprovalError::AuthorizationRefreshFailed { refresh, .. }
            | AccountPairingApprovalError::ActivationRefreshFailed { refresh, .. },
        )) => Some(refresh.failure_class()),
        _ => None,
    }
}

fn require_uninitialized(account: StartupAccount) -> Result<(), DesktopStateError> {
    if matches!(account, StartupAccount::Uninitialized) {
        Ok(())
    } else {
        Err(DesktopStateError::AccountExists)
    }
}

fn require_local_account(account: StartupAccount) -> Result<(), DesktopStateError> {
    if matches!(
        account,
        StartupAccount::Ready(_)
            | StartupAccount::Recovering(_)
            | StartupAccount::RecoveryRequired(Some(_))
    ) {
        Ok(())
    } else {
        Err(DesktopStateError::BackupNotPending)
    }
}

const fn initial_network_status(
    account: StartupAccount,
    network_configured: bool,
) -> NetworkStatus {
    if !network_configured {
        NetworkStatus::Unconfigured
    } else if matches!(account, StartupAccount::Ready(_)) {
        NetworkStatus::Stopped
    } else {
        NetworkStatus::WaitingForAccount
    }
}

impl NetworkStatus {
    const fn as_code(self) -> &'static str {
        match self {
            Self::Unconfigured => "unconfigured",
            Self::WaitingForAccount => "waiting_for_account",
            Self::Starting => "starting",
            Self::Ready => "ready",
            Self::Error => "error",
            Self::Stopped => "stopped",
        }
    }
}

fn account_from_outcome(outcome: &AccountInitializationOutcome) -> StartupAccount {
    let identity = outcome.account().identity();
    if outcome.is_ready() {
        StartupAccount::Ready(identity)
    } else if outcome
        .recovery_error()
        .is_some_and(activation_error_is_retryable)
    {
        StartupAccount::Recovering(identity)
    } else {
        StartupAccount::RecoveryRequired(Some(identity))
    }
}

fn account_from_restore_outcome(outcome: &hub_app::AccountRestoreOutcome) -> StartupAccount {
    match outcome {
        hub_app::AccountRestoreOutcome::Pending(status) => {
            StartupAccount::Restoring(status.account_id)
        }
        hub_app::AccountRestoreOutcome::Ready(account) => StartupAccount::Ready(account.identity()),
        hub_app::AccountRestoreOutcome::RecoveryRequired { account, error } => {
            if activation_error_is_retryable(error) {
                StartupAccount::Recovering(account.identity())
            } else {
                StartupAccount::RecoveryRequired(Some(account.identity()))
            }
        }
    }
}

fn restore_identity_matches(
    status: &hub_app::AccountRestoreStatus,
    identity: LocalIdentity,
) -> bool {
    status.account_id == identity.account_id()
        && status.device_id == identity.device_id()
        && status.device_generation == identity.device_generation()
        && status.endpoint_id == identity.iroh_endpoint_id()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RecoveryDriveOutcome {
    Ready,
    Retry,
    Fatal,
    Stale,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RelationshipRecoverySnapshotState {
    Pending,
    Complete,
    Fatal,
}

fn terminal_restore_account(
    app: &HubApp,
    status: &hub_app::AccountRestoreStatus,
) -> Option<StartupAccount> {
    if status.phase != hub_app::AccountRestorePhase::Ready {
        return None;
    }
    let identity = app
        .store()
        .local_identity()
        .ok()
        .flatten()
        .filter(|identity| restore_identity_matches(status, *identity))?;
    match app.activate_local_account() {
        Ok(Some(active)) if active == identity => Some(StartupAccount::Ready(identity)),
        Err(error) if activation_error_is_retryable(&error) => {
            Some(StartupAccount::Recovering(identity))
        }
        Err(error) => {
            tracing::warn!(%error, "restored account could not be activated");
            Some(StartupAccount::RecoveryRequired(Some(identity)))
        }
        _ => None,
    }
}

fn relationship_recovery_snapshot_state(
    snapshot: &RelationshipPublicationRuntimeSnapshot,
) -> RelationshipRecoverySnapshotState {
    if !snapshot.running
        || snapshot.fatal
        || snapshot.disposition == hub_app::RelationshipPublicationRuntimeDisposition::Fatal
    {
        RelationshipRecoverySnapshotState::Fatal
    } else if snapshot.disposition == hub_app::RelationshipPublicationRuntimeDisposition::Healthy
        && snapshot.pending_estimate == 0
        && !snapshot.degraded
    {
        RelationshipRecoverySnapshotState::Complete
    } else {
        RelationshipRecoverySnapshotState::Pending
    }
}

fn activation_error_is_retryable(error: &LocalAccountActivationError) -> bool {
    let LocalAccountActivationError::RelationshipPublicationRecovery(error) = error else {
        return false;
    };
    error.is_retryable()
}

#[cfg(test)]
type BeforeGenerationWaitHook = Box<dyn FnOnce() + Send + 'static>;

#[cfg(test)]
static BEFORE_GENERATION_WAIT_HOOKS: std::sync::OnceLock<
    std::sync::Mutex<std::collections::BTreeMap<(AccountId, u64), BeforeGenerationWaitHook>>,
> = std::sync::OnceLock::new();

#[cfg(test)]
fn set_before_generation_wait_hook(
    account_id: AccountId,
    generation: u64,
    hook: BeforeGenerationWaitHook,
) {
    BEFORE_GENERATION_WAIT_HOOKS
        .get_or_init(|| std::sync::Mutex::new(std::collections::BTreeMap::new()))
        .lock()
        .expect("generation wait hook lock")
        .insert((account_id, generation), hook);
}

#[cfg(test)]
fn run_before_generation_wait_hook(account_id: AccountId, generation: u64) {
    let hook = BEFORE_GENERATION_WAIT_HOOKS
        .get_or_init(|| std::sync::Mutex::new(std::collections::BTreeMap::new()))
        .lock()
        .expect("generation wait hook lock")
        .remove(&(account_id, generation));
    if let Some(hook) = hook {
        hook();
    }
}

#[cfg(not(test))]
fn run_before_generation_wait_hook(_account_id: AccountId, _generation: u64) {}

fn map_initialization_error(error: AccountInitializationError) -> DesktopStateError {
    match error {
        AccountInitializationError::Crypto(
            CryptoError::InvalidMnemonic | CryptoError::UnsupportedMnemonicWordCount { .. },
        ) => DesktopStateError::InvalidSeedPhrase,
        AccountInitializationError::Store(StoreError::IdentityInitConflict) => {
            DesktopStateError::AccountExists
        }
        AccountInitializationError::Vault(error) => {
            map_platform_vault_error(error).unwrap_or(DesktopStateError::AccountInitialization)
        }
        _ => DesktopStateError::AccountInitialization,
    }
}

fn map_backup_resume_error(error: AccountBackupError) -> DesktopStateError {
    match error {
        AccountBackupError::AccountNotInitialized | AccountBackupError::NotPending => {
            DesktopStateError::BackupNotPending
        }
        AccountBackupError::Vault(VaultAccessError::Vault(error)) => {
            map_platform_vault_error(error).unwrap_or(DesktopStateError::BackupResumeFailed)
        }
        _ => DesktopStateError::BackupResumeFailed,
    }
}

fn map_backup_confirmation_error(error: AccountBackupError) -> DesktopStateError {
    match error {
        AccountBackupError::VerificationMismatch => DesktopStateError::BackupVerificationFailed,
        AccountBackupError::AccountNotInitialized | AccountBackupError::NotPending => {
            DesktopStateError::BackupNotPending
        }
        AccountBackupError::Vault(VaultAccessError::Vault(error)) => {
            map_platform_vault_error(error).unwrap_or(DesktopStateError::BackupResumeFailed)
        }
        _ => DesktopStateError::BackupResumeFailed,
    }
}

pub(super) const fn map_platform_vault_error(error: VaultError) -> Option<DesktopStateError> {
    match error {
        VaultError::ProtectorUnavailable => Some(DesktopStateError::PlatformVaultUnavailable),
        VaultError::ProtectionFailed | VaultError::UnlockFailed => {
            Some(DesktopStateError::PlatformVaultAccessFailed)
        }
        _ => None,
    }
}

/// Drops the root one action opened with the app password when the action
/// ends, on success, error or cancellation.
struct CloseRootOnDrop<'a>(&'a hub_app::HubApp);

impl Drop for CloseRootOnDrop<'_> {
    fn drop(&mut self) {
        self.0.close_root_action();
    }
}

pub(super) fn map_device_unlock_error(error: LocalDeviceUnlockError) -> DesktopStateError {
    match error {
        LocalDeviceUnlockError::AppPasswordLocked => {
            DesktopStateError::AppLock(AppLockErrorKind::Locked)
        }
        LocalDeviceUnlockError::Vault(VaultAccessError::Vault(error)) => {
            map_platform_vault_error(error).unwrap_or(DesktopStateError::DeviceUnlock)
        }
        _ => DesktopStateError::DeviceUnlock,
    }
}

/// Note 33, S3: a mini app use case's refusal as its command code.
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn map_webxdc_error(error: hub_app::webxdc::WebxdcError) -> DesktopStateError {
    use hub_app::webxdc::WebxdcError;
    DesktopStateError::Webxdc(match error {
        WebxdcError::UnknownInstance => "webxdc_instance_missing",
        WebxdcError::InvalidUpdate => "webxdc_invalid_update",
        WebxdcError::UpdateConflict => "webxdc_update_conflict",
        WebxdcError::BundleUnavailable | WebxdcError::Attachment(_) => "webxdc_bundle_missing",
        WebxdcError::InstanceMessageMissing => "webxdc_instance_missing",
        WebxdcError::TooFast { .. } => "webxdc_too_fast",
        WebxdcError::Full => "webxdc_storage_full",
        WebxdcError::Store(_) | WebxdcError::Archive(_) => "webxdc_unavailable",
    })
}

fn map_friend_decision_error(error: FriendPrivateDecisionError) -> DesktopStateError {
    match error {
        FriendPrivateDecisionError::NotBlocked => DesktopStateError::ContactNotBlocked,
        FriendPrivateDecisionError::NotFriends => DesktopStateError::ContactNotFriend,
        _ => DesktopStateError::FriendDecision,
    }
}

pub(crate) fn parse_account_id(value: &str) -> Result<AccountId, DesktopStateError> {
    if value.len() != 64 {
        return Err(DesktopStateError::InvalidAccountId);
    }
    let bytes = data_encoding::HEXLOWER
        .decode(value.as_bytes())
        .map_err(|_| DesktopStateError::InvalidAccountId)?;
    let bytes: [u8; 32] = bytes
        .try_into()
        .map_err(|_| DesktopStateError::InvalidAccountId)?;
    Ok(AccountId::from_bytes(bytes))
}

fn parse_request_id(value: &str) -> Result<FriendRequestId, DesktopStateError> {
    if value.len() != 32 {
        return Err(DesktopStateError::InvalidRequestId);
    }
    let bytes = data_encoding::HEXLOWER
        .decode(value.as_bytes())
        .map_err(|_| DesktopStateError::InvalidRequestId)?;
    let bytes: [u8; 16] = bytes
        .try_into()
        .map_err(|_| DesktopStateError::InvalidRequestId)?;
    Ok(FriendRequestId::from_bytes(bytes))
}

fn parse_delivery_id(value: &str) -> Result<DeliveryId, DesktopStateError> {
    if value.len() != 32 {
        return Err(DesktopStateError::InvalidDeliveryId);
    }
    let bytes = data_encoding::HEXLOWER
        .decode(value.as_bytes())
        .map_err(|_| DesktopStateError::InvalidDeliveryId)?;
    let bytes: [u8; 16] = bytes
        .try_into()
        .map_err(|_| DesktopStateError::InvalidDeliveryId)?;
    Ok(DeliveryId::from_bytes(bytes))
}
/// #37, the device clock warning: how far off this device's clock is (positive: behind), by
/// our servers or, without them, by signed peer times; and whether message stamps are corrected
/// meanwhile.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageClockNotice {
    pub offset_ms: i64,
    pub corrected: bool,
}

/// The system clock in Unix milliseconds. D14, CLK-A20: a clock before 1970 or before this
/// build (a reset RTC) reads as the time floor instead of failing, so unlocking, the app
/// password and every write keep working while the date is wrong; the clock notice tells the
/// user.
fn now_ms() -> u64 {
    hub_core::time::unix_now_ms_saturating()
}

fn serialize_secret<S>(value: &Zeroizing<String>, serializer: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    serializer.serialize_str(value.as_str())
}

pub(crate) fn encode_id(bytes: &[u8]) -> String {
    use std::fmt::Write;

    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(&mut encoded, "{byte:02x}").expect("writing to a String cannot fail");
    }
    encoded
}

#[cfg(test)]
#[path = "state/account_lifecycle_lock_tests.rs"]
mod account_lifecycle_lock_tests;
#[cfg(test)]
#[path = "state/content_storage_recovery_tests.rs"]
mod content_storage_recovery_tests;
#[cfg(test)]
#[path = "state/device_unlock_lock_tests.rs"]
mod device_unlock_lock_tests;
#[cfg(test)]
#[path = "state/friend_control_tests.rs"]
mod friend_control_tests;
#[cfg(test)]
#[path = "state/joiner_pairing_lock_tests.rs"]
mod joiner_pairing_lock_tests;
#[cfg(all(test, windows))]
#[path = "state/light_tests.rs"]
mod light_tests;
#[cfg(test)]
#[path = "state/network_operation_lock_tests.rs"]
mod network_operation_lock_tests;
#[cfg(test)]
#[path = "state/recovery_test_support.rs"]
mod recovery_test_support;
#[cfg(test)]
#[path = "state/recovery_tests.rs"]
mod recovery_tests;
#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "../../../../crates/hub-app/tests/support/seeded_fresh_account.rs"]
mod seeded_fresh_account;

#[cfg(all(test, windows))]
mod restore_pending_tests {
    use super::*;
    const SEED: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    #[tokio::test]
    async fn pending_restore_password_restart_and_lock_never_install_authority() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state
            .import_account_with_password(
                SEED.to_owned(),
                Some(zeroize::Zeroizing::new("restore password".to_owned())),
            )
            .await
            .unwrap();
        let generation = state.network_generation_value.load(Ordering::Acquire);
        state.app_lock().unwrap();
        assert!(state.network_generation_value.load(Ordering::Acquire) > generation);
        assert!(state.app_password_keys_sealed());
        assert!(state.app.store().local_identity().unwrap().is_none());
        drop(state);
        let reopened = DesktopState::open(Some(directory.path())).unwrap();
        assert!(reopened.app_password_keys_sealed());
        assert!(matches!(
            *reopened.account.lock().unwrap(),
            StartupAccount::Restoring(_)
        ));
        assert!(matches!(
            reopened
                .app_unlock("restore password".to_owned())
                .await
                .unwrap(),
            app_lock::AppUnlock::Unlocked {
                keys_opened: true,
                ..
            }
        ));
        assert!(!reopened.app_password_keys_sealed());
        assert!(reopened.app.store().local_identity().unwrap().is_none());
        let AccountSnapshot::RecoveryRequired {
            restore_status: Some(status),
            ..
        } = reopened.snapshot().unwrap().account
        else {
            panic!("unlock must preserve pending restore until actual history recovery");
        };
        assert!(!status.retrying);
    }

    #[tokio::test]
    async fn staged_restore_survives_reopen_without_authority_or_pairing_entry() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        let imported = state.import_account(SEED.to_owned()).await.unwrap();
        let AccountSnapshot::RecoveryRequired {
            restore_status: Some(status),
            account_id: Some(account_id),
            ..
        } = imported.account
        else {
            panic!("staged restore must expose its recovery status");
        };
        assert_eq!(status.phase, "pending");
        assert!(!status.retrying);
        assert_eq!(status.binding.account_id, account_id);
        assert!(state.app.store().local_identity().unwrap().is_none());
        assert!(
            state
                .network_refresh_binding(state.event_account_id().unwrap())
                .is_none()
        );
        assert!(matches!(
            state.create_account().await,
            Err(DesktopStateError::AccountExists)
        ));
        assert!(matches!(
            state.import_account(SEED.to_owned()).await,
            Err(DesktopStateError::AccountExists)
        ));
        drop(state);
        let reopened = DesktopState::open(Some(directory.path())).unwrap();
        assert!(matches!(
            *reopened.account.lock().unwrap(),
            StartupAccount::Restoring(_)
        ));
        assert!(reopened.joiner_pairing_snapshot().unwrap().is_none());
        assert!(reopened.app.store().local_identity().unwrap().is_none());
        let AccountSnapshot::RecoveryRequired {
            restore_status: Some(restored),
            ..
        } = reopened.snapshot().unwrap().account
        else {
            panic!("restart must not hide pending restore under empty onboarding");
        };
        assert_eq!(restored.binding.account_id, status.binding.account_id);
        assert_eq!(
            restored.binding.local_device_id,
            status.binding.local_device_id
        );
        assert_eq!(
            restored.binding.attempt_generation,
            status.binding.attempt_generation
        );
        assert_ne!(restored.binding.session_id, status.binding.session_id);
        assert!(!restored.retrying);
    }
}

#[cfg(all(test, windows))]
mod route_refresh_binding_tests {
    use super::*;
    use std::{future::Future, task::Poll};

    async fn ready() -> (tempfile::TempDir, DesktopState, NetworkRefreshBinding) {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        let binding = state
            .network_refresh_binding(state.event_account_id().unwrap())
            .unwrap();
        (directory, state, binding)
    }

    #[tokio::test]
    async fn unchanged_route_refresh_does_not_publish_a_snapshot_revision() {
        let (_directory, state, binding) = ready().await;
        state
            .refresh_network_after_invalidation_for_binding(binding)
            .await;
        let before = state.revision();
        let digest = state.network_refresh_digest().await;
        assert_eq!(
            state
                .refresh_network_after_invalidation_for_binding(binding)
                .await,
            None
        );
        assert_eq!(state.revision(), before);
        assert_eq!(state.network_refresh_digest().await, digest);
    }

    #[tokio::test]
    async fn changed_network_health_still_publishes_the_current_report() {
        let (_directory, state, binding) = ready().await;
        state
            .refresh_network_after_invalidation_for_binding(binding)
            .await;
        state.set_network_condition_for_generation(
            binding.network_generation,
            NetworkCondition::healthy(NetworkStatus::Ready),
        );
        let before = state.revision();
        let revision = state
            .refresh_network_after_invalidation_for_binding(binding)
            .await
            .unwrap();
        assert!(revision > before);
        assert_eq!(
            state.network_condition().status,
            NetworkStatus::Unconfigured
        );
        assert_eq!(
            state
                .refresh_network_after_invalidation_for_binding(binding)
                .await,
            None
        );
        assert_eq!(state.revision(), revision);
    }

    #[tokio::test]
    async fn queued_route_refresh_never_rebinds_same_account_to_new_generation() {
        let (_directory, state, binding) = ready().await;
        state.begin_network_generation();
        let before = state.revision();
        assert_eq!(
            state
                .refresh_network_after_invalidation_for_binding(binding)
                .await,
            None
        );
        assert_eq!(state.revision(), before);
        let current = state.network_refresh_binding(binding.account_id()).unwrap();
        assert_ne!(binding.network_generation, current.network_generation);
        // Make the accepted current binding produce an observable health change.
        state.set_network_condition_for_generation(
            current.network_generation,
            NetworkCondition::healthy(NetworkStatus::Ready),
        );
        assert!(
            state
                .refresh_network_after_invalidation_for_binding(current)
                .await
                .is_some()
        );
        assert_eq!(
            state.network_condition().status,
            NetworkStatus::Unconfigured
        );
    }

    #[tokio::test]
    async fn delayed_route_refresh_cannot_overwrite_new_generation_condition() {
        let (_directory, state, binding) = ready().await;
        let network = state.network.lock().await;
        let mut pending =
            std::pin::pin!(state.refresh_network_after_invalidation_for_binding(binding));
        assert!(
            std::future::poll_fn(|cx| Poll::Ready(pending.as_mut().poll(cx).is_pending())).await
        );
        let newer = state.begin_network_generation();
        state.set_network_condition_for_generation(
            newer,
            NetworkCondition::healthy(NetworkStatus::Stopped),
        );
        let before = state.revision();
        drop(network);
        assert_eq!(pending.await, None);
        assert_eq!(state.revision(), before);
        assert_eq!(state.network_condition().status, NetworkStatus::Stopped);
        assert_eq!(
            state.set_network_condition_for_generation(
                binding.network_generation,
                NetworkCondition::healthy(NetworkStatus::Ready)
            ),
            None
        );
        assert_eq!(state.network_condition().status, NetworkStatus::Stopped);
    }

    #[tokio::test]
    async fn stopped_route_refresh_cannot_publish_after_waiting_for_network() {
        let (_directory, state, binding) = ready().await;
        let network = state.network.lock().await;
        let mut pending =
            std::pin::pin!(state.refresh_network_after_invalidation_for_binding(binding));
        assert!(
            std::future::poll_fn(|cx| Poll::Ready(pending.as_mut().poll(cx).is_pending())).await
        );
        state.shutting_down.store(true, Ordering::Release);
        let before = state.revision();
        drop(network);
        assert_eq!(pending.await, None);
        assert_eq!(state.revision(), before);
    }

    #[tokio::test]
    async fn queued_route_refresh_rejects_same_account_other_device_identity() {
        const SEED: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
        let local_dir = tempfile::tempdir().unwrap();
        let sibling_dir = tempfile::tempdir().unwrap();
        let local = DesktopState::open(Some(local_dir.path())).unwrap();
        let sibling = DesktopState::open(Some(sibling_dir.path())).unwrap();
        local
            .create_seeded_account_fixture(SEED.into())
            .await
            .unwrap();
        sibling
            .create_seeded_account_fixture(SEED.into())
            .await
            .unwrap();
        let identity = local.app.store().local_identity().unwrap().unwrap();
        let sibling_identity = sibling.app.store().local_identity().unwrap().unwrap();
        assert_eq!(identity.account_id(), sibling_identity.account_id());
        assert_ne!(identity.device_id(), sibling_identity.device_id());
        let binding = local
            .network_refresh_binding(identity.account_id())
            .unwrap();
        *local.account.lock().unwrap() = StartupAccount::Ready(sibling_identity);
        let before = local.revision();
        assert_eq!(
            local
                .refresh_network_after_invalidation_for_binding(binding)
                .await,
            None
        );
        assert_eq!(local.revision(), before);
    }
}

#[cfg(feature = "runtime-e2e")]
impl DesktopState {
    /// The durable store, for the release gate's read-only fingerprint diagnostics.
    pub(crate) fn runtime_e2e_store(&self) -> &hub_store::Store {
        self.app.store()
    }
}

#[cfg(all(test, windows))]
mod mailbox_test_support;
