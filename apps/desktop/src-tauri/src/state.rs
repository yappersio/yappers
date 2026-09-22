use std::{
    collections::BTreeMap,
    fmt,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use hub_app::{
    AccountBackupError, AccountContentRuntimeConfig, AccountInitializationError,
    AccountInitializationOutcome, AccountNetworkFailureClass, AccountPairingApprovalError,
    AccountProjectionError, BACKUP_VERIFICATION_POSITIONS, BACKUP_VERIFICATION_WORDS,
    ContentPinReconciliationError, ContentPinReconciliationReport, ContentResourceSignals,
    FriendPrivateDecisionError, HubApp, LocalAccountActivationError, LocalDeviceUnlockError,
    ProfileAuthoringError, RelationshipPublicationRuntimeSnapshot, RoomCreationError,
    SpaceAttachmentReconciliationReport, StateInvalidation, collect_next_content_gc,
    reconcile_content_pins, reconcile_space_attachment_storage, recover_content_gc_claims,
};
use hub_core::{
    ids::{AccountId, DeliveryId, FriendRequestId},
    pairing_code::decode_pairing_qr,
};
use hub_crypto::{CryptoError, VaultError};
use hub_mailbox::{MailboxConfigError, MailboxService, MailboxServiceConfig, MailboxServiceError};
use hub_net::{EndpointMode, FilesystemBlobStore};
use hub_store::{LocalIdentity, StoreError, VaultAccessError};
use serde::{Serialize, Serializer};
use tokio::sync::Mutex as AsyncMutex;
use zeroize::Zeroizing;

use crate::network::{
    DesktopNetwork, DesktopNetworkConfig, DesktopNetworkConfigError, DesktopPairingNetworkError,
    DesktopSpaceNetworkDiagnosticSnapshot,
};
use crate::projection::{ReadyAccountSnapshot, ready_account_snapshot};

const MAX_SEED_INPUT_BYTES: usize = 512;
const MAX_BACKUP_WORD_INPUT_BYTES: usize = 32;
const MAX_PAIRING_CODE_INPUT_BYTES: usize = 2 * 1024;
const CONTENT_BLOB_DIRECTORY: &str = "content-blobs";
const EMBEDDED_MAILBOX_DIRECTORY: &str = "embedded-mailbox";
const CONTENT_OPERATION_DRAIN_TIMEOUT: Duration = Duration::from_secs(4);
const CONTENT_CLEANUP_DRAIN_TIMEOUT: Duration = Duration::from_secs(1);
static NEXT_DESKTOP_SESSION_ID: AtomicU64 = AtomicU64::new(1);

mod friendship;
pub use friendship::FriendControlResponse;
#[cfg(test)]
use friendship::FriendInvitePublicationTestGates;
mod joiner_pairing;
pub(crate) use joiner_pairing::{
    JoinerPairingAction, JoinerPairingAttemptError, StartedJoinerPairing,
};
use joiner_pairing::{JoinerPairingSnapshot, JoinerPairingState};
mod message;
pub use message::{
    ClearConversationHistoryResponse, ConversationPageResponse, MarkConversationReadResponse,
};
mod packet;
#[cfg(test)]
use friendship::{
    FriendDeliveryPathSnapshot, MAX_DISPLAY_NAME_INPUT_BYTES, MAX_FRIEND_INVITE_INPUT_BYTES,
    normalize_friend_invite_input,
};
pub use packet::{
    ActivityCursorSnapshot, ActivityPageResponse, DeliveryActionResponse, PacketDeliveryResponse,
    RecentActivityResponse,
};
mod content;
pub use content::{ContentResourcePolicyInput, ContentResourceSettingsResponse};
mod content_lifecycle;
use content_lifecycle::DesktopContentCleanupRuntime;
mod attachment_selections;
use attachment_selections::AttachmentSelectionRegistry;
mod device;
pub use device::DeviceRevokeResponse;
mod device_unlock;
mod profile;
mod rooms;
mod scoped_attachments;
mod scoped_space_settings;
mod scoped_spaces;
mod space_projection_diagnostic;
pub use rooms::{
    AcceptSpaceInviteResponse, ApplySpaceMessageActionResponse, ApproveSpaceJoinRequestResponse,
    CreateSpaceResponse, DiscardSpaceAttachmentSelectionResponse, ExportSpaceAttachmentResponse,
    FetchSpaceAttachmentResponse, IncomingSpaceInvitesPageResponse, MarkSpaceChannelReadResponse,
    OutgoingSpaceInvitesPageResponse, PickSpaceAttachmentsResponse, RetrySpaceFreshnessResponse,
    SendSpaceMessageResponse, SpaceAttachmentSelectionRefInput, SpaceAttachmentStateResponse,
    SpaceCategoryMutationResponse, SpaceChannelCategoryAssignmentInput,
    SpaceChannelMutationResponse, SpaceChannelTopicChangeInput, SpaceDetailResponse,
    SpaceFreshnessDiagnosticResponse, SpaceGovernanceChangeInput, SpaceGovernanceMutationResponse,
    SpaceJoinLinkResponse, SpaceJoinPolicy, SpaceJoinRequestsPageResponse, SpaceJoinResumeResponse,
    SpaceLinkExportResponse, SpaceLinkRevokeResponse, SpaceLinkWriteResponse,
    SpaceMembersPageResponse, SpaceMessageActionInput, SpaceMessageSearchPageResponse,
    SpaceMessagesPageResponse, SpaceMetadataMutationResponse, SpaceVisibility, SpacesPageResponse,
};
pub use scoped_attachments::{
    ScopedAttachmentSelectionRef, ScopedExportAttachmentResponse, ScopedFetchAttachmentResponse,
    ScopedSendAttachmentsResponse,
};
pub use scoped_space_settings::{
    ScopedApproveJoinRequestResponse, ScopedCreateCategoryResponse, ScopedDenyJoinRequestResponse,
    ScopedFetchSpaceAvatarResponse, ScopedJoinLinkResponse, ScopedJoinPolicyResponse,
    ScopedMessageSearchResponse, ScopedOperationResponse, ScopedPendingJoinRequestsResponse,
    ScopedRedeemJoinLinkResponse, ScopedSpaceAvatarImageResponse,
};
pub(crate) use scoped_spaces::ScopedErrorKind;
pub use scoped_spaces::{
    ScopedCancelInviteResponse, ScopedCreateChannelResponse, ScopedCreateSpaceResponse,
    ScopedDeleteMessageResponse, ScopedInviteLinkResponse, ScopedMarkChannelReadResponse,
    ScopedMessagePageResponse, ScopedMessageSentResponse, ScopedRedeemInviteLinkResponse,
    ScopedSpaceChannelsResponse, ScopedSpaceListResponse, ScopedSpaceMembersResponse,
};
#[cfg(test)]
pub(crate) use space_projection_diagnostic::SpaceProjectionFailureCount;
pub(crate) use space_projection_diagnostic::{
    SPACE_PROJECTION_PROVENANCE_COUNT, SpaceProjectionDiagnosticSnapshot,
    SpaceProjectionFailureRecord, SpaceProjectionProvenance,
};

pub struct DesktopState {
    app: Arc<HubApp>,
    session_id: u64,
    revision: AtomicU64,
    schema_version: u64,
    account: Mutex<StartupAccount>,
    operations: AsyncMutex<()>,
    joiner_pairing: Mutex<JoinerPairingState>,
    joiner_pairing_task: Mutex<Option<joiner_pairing::JoinerPairingTaskSlot>>,
    next_pairing_attempt: AtomicU64,
    account_lifecycle: Mutex<AccountLifecycleState>,
    network: AsyncMutex<DesktopNetwork>,
    embedded_mailbox: AsyncMutex<Option<MailboxService>>,
    embedded_mailbox_config: Option<EmbeddedMailboxConfig>,
    network_owner_transition: AsyncMutex<()>,
    content_blobs: AsyncMutex<Option<FilesystemBlobStore>>,
    content_cleanup_runtime: AsyncMutex<Option<DesktopContentCleanupRuntime>>,
    lifecycle_serialization: AsyncMutex<()>,
    terminal_shutdown_outcome: Mutex<Option<DesktopShutdownOutcome>>,
    shutdown_failure: Mutex<Option<DesktopNetworkFailure>>,
    space_projection_diagnostic: space_projection_diagnostic::SpaceProjectionDiagnosticRuntime,
    #[cfg(test)]
    content_test_gates: AsyncMutex<rooms::DesktopContentTestGates>,
    #[cfg(test)]
    space_message_test_gate: rooms::DesktopSpaceMessageTestGate,
    attachment_selections: Mutex<AttachmentSelectionRegistry>,
    content_resource_signals: tokio::sync::watch::Sender<ContentResourceSignals>,
    network_condition: Mutex<NetworkCondition>,
    mailbox_status: AtomicU8,
    network_generation_value: AtomicU64,
    network_generation_exhausted: AtomicBool,
    network_generation: tokio::sync::broadcast::Sender<u64>,
    friend_invite: Mutex<Option<String>>,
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
    #[cfg(test)]
    joiner_pairing_start_gates: AsyncMutex<NetworkOperationTestGates>,
    #[cfg(test)]
    embedded_mailbox_publication_gate: AsyncMutex<Option<NetworkOperationTestGate>>,
    #[cfg(test)]
    device_unlock_gates: AsyncMutex<NetworkOperationTestGates>,
    #[cfg(test)]
    account_lifecycle_gates: AsyncMutex<NetworkOperationTestGates>,
    /// Parks `shutdown_network_with_content_deadlines` immediately before
    /// `shutdown_content_storage`, after `self.operations` has already been
    /// released for the network/mailbox teardown - lets tests observe that
    /// operations-only queries and post-flag commands are not blocked behind
    /// the rest of teardown. See M09 lock-narrowing notes on
    /// `shutdown_network_with_content_deadlines`.
    #[cfg(test)]
    shutdown_teardown_gate: AsyncMutex<Option<NetworkOperationTestGate>>,
    content_storage_degraded: AtomicBool,
    shutting_down: AtomicBool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DesktopShutdownOutcome {
    revision: Option<u64>,
    clean: bool,
    content_operations_drained: bool,
    content_cleanup_drained: bool,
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
        if let Ok(mut lifecycle) = self.state.account_lifecycle.lock() {
            *lifecycle = AccountLifecycleState::Idle;
        }
    }
}

impl DesktopShutdownOutcome {
    #[must_use]
    pub const fn is_clean(self) -> bool {
        self.clean
    }

    #[cfg(test)]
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
    #[must_use]
    pub const fn content_cleanup_drained(self) -> bool {
        self.content_cleanup_drained
    }

    #[cfg(test)]
    pub(crate) const fn for_test(clean: bool) -> Self {
        Self {
            revision: None,
            clean,
            content_operations_drained: clean,
            content_cleanup_drained: clean,
        }
    }
}

#[derive(Default)]
pub(crate) struct SiblingRecoveryDiagnostic {
    pub(crate) account_created_rooms: Option<u16>,
    pub(crate) sources: Option<u16>,
    pub(crate) candidates: Option<u16>,
    pub(crate) failure: Option<&'static str>,
    pub(crate) joined_space_states: Vec<(&'static str, &'static str, u16)>,
    pub(crate) target_lifecycle_state: Option<&'static str>,
    pub(crate) target_authority_state: Option<&'static str>,
    pub(crate) target_room_pseudonym: Option<hub_app::MetadataCorrelationPseudonym>,
}

#[derive(Clone, Debug)]
struct EmbeddedMailboxConfig {
    data_dir: PathBuf,
    mode: EndpointMode,
}

const CONTENT_GC_BATCH_LIMIT: usize = 8;

#[derive(Clone, Copy)]
enum StartupAccount {
    Uninitialized,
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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DesktopNetworkFailure {
    AccountStateUnavailable,
    ContentStorage,
    EmbeddedMailboxConfig,
    EmbeddedMailboxService,
    EmbeddedMailboxRoute,
    RuntimeUnavailable,
    NetworkGenerationExhausted,
    Supervisor(AccountNetworkFailureClass),
    NetworkShutdown,
    MailboxShutdown,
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
            Self::ContentStorage => "content_storage",
            Self::EmbeddedMailboxConfig => "embedded_mailbox_config",
            Self::EmbeddedMailboxService => "embedded_mailbox_service",
            Self::EmbeddedMailboxRoute => "embedded_mailbox_route",
            Self::RuntimeUnavailable => "runtime_unavailable",
            Self::NetworkGenerationExhausted => "network_generation_exhausted",
            Self::Supervisor(failure) => failure.as_code(),
            Self::NetworkShutdown => "network_shutdown",
            Self::MailboxShutdown => "mailbox_shutdown",
            Self::ShutdownInterrupted => "shutdown_interrupted",
            Self::ContentShutdown => "content_shutdown",
            Self::JoinerPairingShutdown => "joiner_pairing_shutdown",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum MailboxStatus {
    Disabled,
    Starting,
    Ready,
    Degraded,
    Stopped,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSnapshot {
    revision: u64,
    backend: BackendSnapshot,
    account: AccountSnapshot,
}

impl AppSnapshot {
    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.revision
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct BackendSnapshot {
    store_open: bool,
    schema_version: u64,
    supported_schema_version: u64,
    content_storage_degraded: bool,
    network: NetworkSnapshot,
    mailbox: MailboxSnapshot,
}

#[derive(Debug, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum NetworkSnapshot {
    Unconfigured,
    WaitingForAccount,
    Starting,
    Ready,
    Error,
    Stopped,
}

#[derive(Debug, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum MailboxSnapshot {
    Disabled,
    Starting,
    Ready,
    Degraded,
    Stopped,
}

#[derive(Debug, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum AccountSnapshot {
    Uninitialized {
        pairing: Option<JoinerPairingSnapshot>,
    },
    Ready(ReadyAccountSnapshot),
    RecoveryRequired {
        account_id: Option<String>,
        device_id: Option<String>,
        device_generation: Option<u32>,
        backup_pending: bool,
    },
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
    ClockUnavailable,
    InvalidAccountId,
    InvalidRequestId,
    InvalidDeliveryId,
    InvalidArchiveSequence,
    InvalidPairingCode,
    PairingCodeTooLong,
    PairingUnavailable,
    PairingApproval,
    PairingInProgress,
    PairingNotActive,
    PairingStart,
    PairingRecovery,
    FriendInviteTooLong,
    InvalidFriendInvite,
    LegacyFriendCodeUnsupported,
    DisplayNameTooLong,
    InvalidDisplayName,
    FriendNetworkUnavailable,
    FriendInviteServiceUnreachable,
    FriendInviteRegistrationRejected,
    FriendInvitePreparation,
    FriendControl,
    ContentTypeTooLong,
    InvalidContentType,
    PacketPayloadTooLarge,
    PacketNetworkUnavailable,
    PacketDelivery,
    ActivityProjection,
    MessageHistory,
    ContentResourcePolicy,
    ContentResourcePolicyRefreshPending,
    DeliveryAction,
    DeliveryNotRetryable,
    InvalidDeviceId,
    CannotRevokeLocalDevice,
    DeviceGenerationUnknown,
    DeviceGenerationNotActive,
    DeviceAdminRequired,
    DeviceAdminUnavailable,
    RootSeedMismatch,
    DeviceAdminImport,
    DeviceRevoke,
    DeviceUnlock,
    FriendDecision,
    ProfileTextTooLong,
    ProfileUpdate,
    ProfileRefreshPending,
    InvalidSpaceId,
    InvalidSpaceChannelId,
    InvalidSpaceCategoryId,
    InvalidSpaceCursor,
    InvalidSpaceMutation,
    InvalidSpaceChannelMutation,
    InvalidSpaceCategoryMutation,
    SpacePageLimitInvalid,
    SpaceNotFound,
    SpaceChannelNotFound,
    SpaceChannelArchived,
    SpaceCategoryNotFound,
    SpaceCategoryArchived,
    SpaceHistoryUnavailable,
    SpaceAccessDenied,
    SpaceAdminRequired,
    SpaceStaleRevision,
    SpaceReadCursorUnavailable,
    SpaceReadConflict,
    SpaceAuthorityUnavailable,
    SpaceMessageAuthority(Box<hub_app::sync::RoomAuthorityRegistryError>),
    SpaceMessageDurableMismatch(SpaceMessageDurableMismatchState),
    InvalidSpaceAvatar,
    SpaceAvatarStorage,
    SpaceAvatarSigning,
    SpaceProjection,
    SpaceDetailProjection(SpaceProjectionProvenance),
    SpaceListProjection(SpaceProjectionProvenance),
    SpaceGovernance(Box<hub_app::RoomGovernanceAuthoringError>),
    SpaceIdempotencyEntropyUnavailable,
    SpaceCreate(Box<RoomCreationError>),
    SpaceInviteNotFound,
    SpaceInviteInactive,
    SpaceJoinRequestNotFound,
    InvalidSpaceJoinLink,
    InvalidSpaceJoinResumeRef,
    SpaceJoinNetworkUnavailable,
    SpaceJoinResponseInvalid,
    SpaceJoinStorage,
    SpaceJoinStatusUnavailable,
    SpaceJoinPolicyMismatch,
    SpaceShareLinkState,
    InvalidSpaceMessageId,
    InvalidSpaceMessage,
    InvalidSpaceSearchQuery,
    SpaceMessageDeleted,
    SpaceMessageDeliveryFailed,
    SpaceMessageAuthoring(Box<hub_app::RoomMessageAuthoringError>),
    SpaceSearchProjectionChanged,
    SpaceSearchReductionLimit,
    SpaceFreshnessUnavailable,
    SpaceFreshnessAccessDenied,
    SpaceAttachmentSelectionInvalid,
    SpaceAttachmentSelectionExpired,
    SpaceAttachmentSelectionInUse,
    SpaceAttachmentSelectionCapacity,
    SpaceAttachmentPickerUnavailable,
    SpaceAttachmentSourceUnavailable,
    SpaceAttachmentStorageUnavailable,
    SpaceAttachmentPreparation,
    SpaceAttachmentRetryPending,
    SpaceAttachmentRecoveryRequired,
    InvalidSpaceAttachmentId,
    SpaceAttachmentNetworkUnavailable,
    SpaceAttachmentAuthorityUnavailable,
    SpaceAttachmentState,
    SpaceAttachmentInputInvalid,
    SpaceAttachmentUnavailable,
    SpaceAttachmentProviderUnavailable,
    SpaceAttachmentStaleAuthority,
    SpaceAttachmentFetch,
    SpaceAttachmentVerification,
    SpaceAttachmentCustody,
    SpaceAttachmentRequestLimit,
    SpaceAttachmentEntropyUnavailable,
    SpaceAttachmentTimeUnavailable,
    SpaceAttachmentDenied,
    SpaceAttachmentKeyGrantUnavailable,
    SpaceAttachmentKeyGrantFailed,
    SpaceAttachmentCiphertextUnavailable,
    SpaceAttachmentCiphertextMismatch,
    SpaceAttachmentDestinationInvalid,
    SpaceAttachmentStagingUnavailable,
    SpaceAttachmentOpen,
    Scoped(ScopedErrorKind),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SpaceMessageDurableMismatchState {
    Ready,
    Quarantined,
    Changed,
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
    pub(crate) fn create_space_diagnostic(&self) -> Option<&'static str> {
        let Self::SpaceCreate(error) = self else {
            return None;
        };
        Some(match error.as_ref() {
            RoomCreationError::InvalidInput
            | RoomCreationError::IdempotencyConflict
            | RoomCreationError::Limit(_)
            | RoomCreationError::Canonical(_)
            | RoomCreationError::Crypto(_) => "validation",
            RoomCreationError::AccountAuthorityUnavailable | RoomCreationError::Authority(_) => {
                "authority"
            }
            RoomCreationError::InvalidTrustedState => "trusted_state",
            RoomCreationError::SourceSequenceExhausted
            | RoomCreationError::ConcurrentSourceUpdates => "concurrent_source",
            RoomCreationError::Unavailable => "unavailable",
            RoomCreationError::Store(_)
            | RoomCreationError::RoomCoreStore(_)
            | RoomCreationError::Source(_) => "store",
            RoomCreationError::Document(_) => "document",
            RoomCreationError::Publication(_) => "publication",
            RoomCreationError::CreatorMembership(error) => match error.as_ref() {
                hub_app::RoomMembershipAuthoringError::ConcurrentSourceUpdates => {
                    "creator_membership_concurrent_source"
                }
                hub_app::RoomMembershipAuthoringError::CommittedProjectionPending { .. } => {
                    "creator_membership_committed_projection"
                }
                hub_app::RoomMembershipAuthoringError::CommittedRecoveryPending { .. } => {
                    "creator_membership_committed_recovery"
                }
                hub_app::RoomMembershipAuthoringError::Publication(_) => {
                    "creator_membership_publication"
                }
                hub_app::RoomMembershipAuthoringError::Store(_)
                | hub_app::RoomMembershipAuthoringError::Source(_) => "creator_membership_store",
                hub_app::RoomMembershipAuthoringError::AccountNotInitialized
                | hub_app::RoomMembershipAuthoringError::LocalDeviceMismatch
                | hub_app::RoomMembershipAuthoringError::LocalDeviceInactive
                | hub_app::RoomMembershipAuthoringError::LocalAccountNotMember
                | hub_app::RoomMembershipAuthoringError::Room(_) => "creator_membership_authority",
                hub_app::RoomMembershipAuthoringError::Recovery(error) => match error {
                    hub_app::AccountCoreRecoveryError::LocalIdentityMismatch => {
                        "creator_membership_account_core_identity"
                    }
                    hub_app::AccountCoreRecoveryError::SourceSequenceExhausted => {
                        "creator_membership_account_core_source_sequence"
                    }
                    hub_app::AccountCoreRecoveryError::RecoveryDidNotAdvance => {
                        "creator_membership_account_core_did_not_advance"
                    }
                    hub_app::AccountCoreRecoveryError::WatermarkAheadOfSource => {
                        "creator_membership_account_core_watermark"
                    }
                    hub_app::AccountCoreRecoveryError::ValidationStateUnavailable => {
                        "creator_membership_account_core_validation_state"
                    }
                    hub_app::AccountCoreRecoveryError::Store(_) => {
                        "creator_membership_account_core_store"
                    }
                    hub_app::AccountCoreRecoveryError::Source(_) => {
                        "creator_membership_account_core_source"
                    }
                    hub_app::AccountCoreRecoveryError::Document(_) => {
                        "creator_membership_account_core_document"
                    }
                    hub_app::AccountCoreRecoveryError::Cursor(_) => {
                        "creator_membership_account_core_cursor"
                    }
                    hub_app::AccountCoreRecoveryError::Publication(_) => {
                        "creator_membership_account_core_publication"
                    }
                },
                hub_app::RoomMembershipAuthoringError::Rebuild(error) => match error {
                    hub_app::RebuildAccountViewError::Store(error) => match error {
                        hub_store::AccountViewCheckpointStoreError::Store(_) => {
                            "creator_membership_account_view_checkpoint_store"
                        }
                        hub_store::AccountViewCheckpointStoreError::Governance(_) => {
                            "creator_membership_account_view_governance"
                        }
                        hub_store::AccountViewCheckpointStoreError::Source(_) => {
                            "creator_membership_account_view_source"
                        }
                        hub_store::AccountViewCheckpointStoreError::Manifest(_) => {
                            "creator_membership_account_view_manifest"
                        }
                        hub_store::AccountViewCheckpointStoreError::Document(_) => {
                            "creator_membership_account_view_document"
                        }
                        hub_store::AccountViewCheckpointStoreError::Relationship(_) => {
                            "creator_membership_account_view_relationship"
                        }
                        hub_store::AccountViewCheckpointStoreError::PairingCatchUp(_) => {
                            "creator_membership_account_view_pairing_catch_up"
                        }
                        hub_store::AccountViewCheckpointStoreError::CandidateChanged => {
                            "creator_membership_account_view_candidate_changed"
                        }
                        hub_store::AccountViewCheckpointStoreError::CandidateMismatch => {
                            "creator_membership_account_view_candidate_mismatch"
                        }
                        hub_store::AccountViewCheckpointStoreError::InvalidCheckpoint => {
                            "creator_membership_account_view_invalid_checkpoint"
                        }
                        hub_store::AccountViewCheckpointStoreError::InvalidPublication => {
                            "creator_membership_account_view_invalid_publication"
                        }
                        hub_store::AccountViewCheckpointStoreError::UsageMismatch => {
                            "creator_membership_account_view_usage_mismatch"
                        }
                        hub_store::AccountViewCheckpointStoreError::PeerGovernance => {
                            "creator_membership_account_view_peer_governance"
                        }
                    },
                    hub_app::RebuildAccountViewError::Authority(_) => {
                        "creator_membership_account_view_authority"
                    }
                    hub_app::RebuildAccountViewError::Prepare(error) => match error.as_ref() {
                        hub_app::AccountViewPublicationError::Store(_) => {
                            "creator_membership_account_view_store"
                        }
                        hub_app::AccountViewPublicationError::GovernanceStore(_) => {
                            "creator_membership_account_view_governance_store"
                        }
                        hub_app::AccountViewPublicationError::Governance(_) => {
                            "creator_membership_account_view_governance"
                        }
                        hub_app::AccountViewPublicationError::Manifest(_) => {
                            "creator_membership_account_view_manifest"
                        }
                        hub_app::AccountViewPublicationError::DocumentCatalog(_) => {
                            "creator_membership_account_view_document_catalog"
                        }
                        hub_app::AccountViewPublicationError::Source(_) => {
                            "creator_membership_account_view_source"
                        }
                        hub_app::AccountViewPublicationError::Account(_) => {
                            "creator_membership_account_view_account"
                        }
                        hub_app::AccountViewPublicationError::Document(_) => {
                            "creator_membership_account_view_document"
                        }
                        hub_app::AccountViewPublicationError::RelationshipDocument(_) => {
                            "creator_membership_account_view_relationship_document"
                        }
                        hub_app::AccountViewPublicationError::View(_) => {
                            "creator_membership_account_view_view"
                        }
                        hub_app::AccountViewPublicationError::Canonical(_) => {
                            "creator_membership_account_view_canonical"
                        }
                        hub_app::AccountViewPublicationError::Limit(_) => {
                            "creator_membership_account_view_limit"
                        }
                        hub_app::AccountViewPublicationError::PeerGovernance(_) => {
                            "creator_membership_account_view_peer_governance"
                        }
                        hub_app::AccountViewPublicationError::RelationshipStoreShape(_) => {
                            "creator_membership_account_view_relationship_store_shape"
                        }
                        hub_app::AccountViewPublicationError::RelationshipStoreBuild(_) => {
                            "creator_membership_account_view_relationship_store_build"
                        }
                        hub_app::AccountViewPublicationError::RelationshipPolicy(_) => {
                            "creator_membership_account_view_relationship_policy"
                        }
                        hub_app::AccountViewPublicationError::Lane(_) => {
                            "creator_membership_account_view_lane"
                        }
                        hub_app::AccountViewPublicationError::Direction(_) => {
                            "creator_membership_account_view_direction"
                        }
                        hub_app::AccountViewPublicationError::Pair(_) => {
                            "creator_membership_account_view_pair"
                        }
                        hub_app::AccountViewPublicationError::Private(_) => {
                            "creator_membership_account_view_private"
                        }
                        hub_app::AccountViewPublicationError::EvidenceMismatch => {
                            "creator_membership_account_view_evidence_mismatch"
                        }
                        hub_app::AccountViewPublicationError::SyncedRelationshipDescriptorMismatch => {
                            "creator_membership_account_view_synced_descriptor_mismatch"
                        }
                        hub_app::AccountViewPublicationError::SyncedRelationshipGovernanceMismatch => {
                            "creator_membership_account_view_synced_governance_mismatch"
                        }
                        hub_app::AccountViewPublicationError::SyncedRelationshipPeerAuthorityMissing => {
                            "creator_membership_account_view_synced_peer_authority_missing"
                        }
                    },
                },
                hub_app::RoomMembershipAuthoringError::Document(_) => "creator_membership_document",
                hub_app::RoomMembershipAuthoringError::InvalidMemberGrant
                | hub_app::RoomMembershipAuthoringError::InvalidProvider
                | hub_app::RoomMembershipAuthoringError::InvalidCreatorGenesis
                | hub_app::RoomMembershipAuthoringError::MembershipEpochExhausted
                | hub_app::RoomMembershipAuthoringError::SourceSequenceExhausted
                | hub_app::RoomMembershipAuthoringError::OperationRejected
                | hub_app::RoomMembershipAuthoringError::Canonical(_)
                | hub_app::RoomMembershipAuthoringError::Limit(_)
                | hub_app::RoomMembershipAuthoringError::Crypto(_) => {
                    "creator_membership_validation"
                }
            },
            RoomCreationError::Recovery(_) => "recovery",
            RoomCreationError::Admission(_) => "admission",
        })
    }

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
    match error {
        ProfileAuthoringError::CommittedProjectionPending { .. }
        | ProfileAuthoringError::CommittedRecoveryPending { .. } => {
            DesktopStateError::ProfileRefreshPending
        }
        _ => DesktopStateError::ProfileUpdate,
    }
}

#[derive(Debug, thiserror::Error)]
pub enum DesktopOpenError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    NetworkConfig(#[from] DesktopNetworkConfigError),
    #[error(transparent)]
    MailboxConfig(#[from] MailboxConfigError),
    #[error(transparent)]
    MailboxService(#[from] MailboxServiceError),
    #[error(transparent)]
    PairingRecovery(#[from] hub_app::PairingRecoveryError),
    #[error(transparent)]
    ContentStorage(#[from] DesktopContentInitializationError),
}

/// Startup can show a schema error without constructing a replacement account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DesktopStartupFailure {
    SchemaResetRequired,
}

impl DesktopStartupFailure {
    pub(crate) fn from_open_error(error: &DesktopOpenError) -> Option<Self> {
        match error {
            DesktopOpenError::Store(
                StoreError::UnsupportedSchema { .. }
                | StoreError::MissingSchema
                | StoreError::TableSetMismatch,
            ) => Some(Self::SchemaResetRequired),
            _ => None,
        }
    }

    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::SchemaResetRequired => "store_schema_reset_required",
        }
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
    attachments: SpaceAttachmentReconciliationReport,
    gc_deferred: bool,
}

impl ContentStorageInitializationReport {
    fn degraded(&self) -> bool {
        self.attachments.unavailable_pins > 0 || self.gc_deferred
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
    pub async fn network_route_report(&self) -> Option<hub_app::AccountNetworkRouteReport> {
        self.network.lock().await.route_report()
    }

    pub fn sibling_recovery_diagnostic(
        &self,
        space_id: Option<&str>,
    ) -> Result<SiblingRecoveryDiagnostic, DesktopStateError> {
        let target_room_id = space_id.map(rooms::parse_room_id).transpose()?;
        let target_room_pseudonym = target_room_id.map(|room_id| {
            hub_app::MetadataCorrelationPseudonym::from_local_value("room", room_id.as_bytes())
        });
        let Ok(Some(identity)) = self.app.store().local_identity() else {
            return Ok(SiblingRecoveryDiagnostic {
                failure: Some("identity_unavailable"),
                target_room_pseudonym,
                ..SiblingRecoveryDiagnostic::default()
            });
        };
        let created_rooms = self
            .app
            .rebuild_account_view(identity.account_id())
            .ok()
            .and_then(|checkpoint| {
                u16::try_from(checkpoint.snapshot.id_body.created_rooms.len()).ok()
            });
        let mut target_lifecycle_state = None;
        let joined_space_states = self
            .app
            .room_lifecycle_runtime_projection(identity.account_id())
            .map(|projection| {
                let mut counts = BTreeMap::new();
                for room in projection.rooms {
                    let Some(state) = room.joined_space_state else {
                        continue;
                    };
                    let state = joined_space_state_name(state);
                    if target_room_id == Some(room.room_id) {
                        target_lifecycle_state = Some(state);
                    }
                    let key = (state, room_authority_state(&self.app, room.room_id));
                    let count = counts.entry(key).or_insert(0_u16);
                    *count = count.saturating_add(1);
                }
                counts
                    .into_iter()
                    .map(|((state, authority), count)| (state, authority, count))
                    .collect()
            })
            .unwrap_or_default();
        let target_authority_state =
            target_room_id.map(|room_id| room_authority_state(&self.app, room_id));
        Ok(
            match self.app.plan_room_sibling_recovery_sources(identity) {
                Ok(plan) => SiblingRecoveryDiagnostic {
                    account_created_rooms: created_rooms,
                    sources: u16::try_from(plan.sources.len()).ok(),
                    candidates: u16::try_from(
                        plan.sources
                            .iter()
                            .map(|source| source.candidates.len())
                            .sum::<usize>(),
                    )
                    .ok(),
                    failure: None,
                    joined_space_states,
                    target_lifecycle_state,
                    target_authority_state,
                    target_room_pseudonym,
                },
                Err(error) => SiblingRecoveryDiagnostic {
                    account_created_rooms: created_rooms,
                    sources: None,
                    candidates: None,
                    failure: Some(classify_sibling_plan_failure(&error)),
                    joined_space_states,
                    target_lifecycle_state,
                    target_authority_state,
                    target_room_pseudonym,
                },
            },
        )
    }

    pub async fn account_sync_diagnostic(&self) -> Option<hub_app::AccountSyncRuntimeSnapshot> {
        self.network.lock().await.account_sync_snapshot()
    }

    pub async fn space_network_diagnostic_snapshot(&self) -> DesktopSpaceNetworkDiagnosticSnapshot {
        self.network.lock().await.space_diagnostic_snapshot()
    }

    pub fn metadata_session_correlation_snapshot(
        &self,
    ) -> hub_app::MetadataSessionCorrelationSnapshot {
        self.app.metadata_session_correlation_snapshot()
    }

    #[cfg(debug_assertions)]
    pub(crate) fn space_projection_diagnostic_snapshot(
        &self,
    ) -> Option<SpaceProjectionDiagnosticSnapshot> {
        self.space_projection_diagnostic.snapshot()
    }

    pub async fn device_sync_diagnostics(
        &self,
    ) -> Result<Vec<hub_app::LocalDiagnosticRecord>, DesktopStateError> {
        self.sync_diagnostics(hub_app::LocalDiagnosticProtocol::DeviceSync)
            .await
    }

    pub async fn room_sync_diagnostics(
        &self,
    ) -> Result<Vec<hub_app::LocalDiagnosticRecord>, DesktopStateError> {
        self.sync_diagnostics(hub_app::LocalDiagnosticProtocol::RoomSync)
            .await
    }

    pub async fn room_sibling_bootstrap_diagnostics(
        &self,
    ) -> Result<Vec<hub_app::LocalDiagnosticRecord>, DesktopStateError> {
        self.sync_diagnostics(hub_app::LocalDiagnosticProtocol::RoomSiblingBootstrap)
            .await
    }

    pub async fn friend_packet_rejection_diagnostics(
        &self,
    ) -> Result<Vec<hub_app::LocalDiagnosticRecord>, DesktopStateError> {
        let _operation = self.operations.lock().await;
        let StartupAccount::Ready(identity) = self.ready_account()? else {
            unreachable!("ready_account returned a non-ready account")
        };
        self.app
            .activity()
            .recent_friend_packet_rejections(identity.account_id(), 8)
            .map_err(|_| DesktopStateError::ActivityProjection)
    }

    async fn sync_diagnostics(
        &self,
        protocol: hub_app::LocalDiagnosticProtocol,
    ) -> Result<Vec<hub_app::LocalDiagnosticRecord>, DesktopStateError> {
        let _operation = self.operations.lock().await;
        let StartupAccount::Ready(identity) = self.ready_account()? else {
            unreachable!("ready_account returned a non-ready account")
        };
        self.app
            .activity()
            .recent_local_diagnostics_for_protocol(identity.account_id(), protocol, 8)
            .map_err(|_| DesktopStateError::ActivityProjection)
    }
    #[cfg(test)]
    pub fn open(data_dir: Option<&Path>) -> Result<Self, DesktopOpenError> {
        Self::open_with_network(data_dir, None)
    }

    pub async fn open_embedded(data_dir: Option<&Path>) -> Result<Self, DesktopOpenError> {
        let disabled = std::env::var_os(crate::network::HUB_NETWORK_DISABLED_ENV)
            .is_some_and(|value| value == "1");
        let mode = if std::env::var_os(crate::network::HUB_NETWORK_LOCAL_ONLY_ENV)
            .is_some_and(|value| value == "1")
        {
            EndpointMode::LocalOnly
        } else {
            EndpointMode::Public
        };
        Self::open_embedded_with_options(data_dir, disabled, mode).await
    }

    async fn open_embedded_with_options(
        data_dir: Option<&Path>,
        disabled: bool,
        mode: EndpointMode,
    ) -> Result<Self, DesktopOpenError> {
        let mut state = Self::open_with_network(data_dir, None)?;
        if disabled {
            return Ok(state);
        }
        let mailbox_dir = state
            .app
            .store()
            .data_dir()
            .join(EMBEDDED_MAILBOX_DIRECTORY);
        state.embedded_mailbox_config = Some(EmbeddedMailboxConfig {
            data_dir: mailbox_dir,
            mode,
        });
        let _ = state.ensure_embedded_mailbox().await;
        Ok(state)
    }

    fn open_with_network(
        data_dir: Option<&Path>,
        network_config: Option<DesktopNetworkConfig>,
    ) -> Result<Self, DesktopOpenError> {
        let app = HubApp::open(data_dir)?;
        let app = Arc::new(app);
        let schema_version = app.store().schema_version()?;
        let pairing_recovery = app.pairing_recovery_status()?;
        let account = if pairing_recovery.is_some() {
            StartupAccount::Uninitialized
        } else {
            match app.activate_local_account() {
                Ok(Some(identity)) => StartupAccount::Ready(identity),
                Ok(None) => StartupAccount::Uninitialized,
                Err(error) => match app.store().local_identity()? {
                    Some(identity) if activation_error_is_retryable(&error) => {
                        StartupAccount::Recovering(identity)
                    }
                    identity => StartupAccount::RecoveryRequired(identity),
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
        Ok(Self {
            app,
            session_id,
            revision: AtomicU64::new(0),
            schema_version,
            account: Mutex::new(account),
            operations: AsyncMutex::new(()),
            joiner_pairing: Mutex::new(joiner_pairing),
            joiner_pairing_task: Mutex::new(None),
            next_pairing_attempt: AtomicU64::new(0),
            account_lifecycle: Mutex::new(AccountLifecycleState::Idle),
            network: AsyncMutex::new(DesktopNetwork::new(network_config, session_id)),
            embedded_mailbox: AsyncMutex::new(None),
            embedded_mailbox_config: None,
            network_owner_transition: AsyncMutex::new(()),
            content_blobs: AsyncMutex::new(None),
            content_cleanup_runtime: AsyncMutex::new(None),
            lifecycle_serialization: AsyncMutex::new(()),
            terminal_shutdown_outcome: Mutex::new(None),
            shutdown_failure: Mutex::new(None),
            space_projection_diagnostic:
                space_projection_diagnostic::SpaceProjectionDiagnosticRuntime::default(),
            #[cfg(test)]
            content_test_gates: AsyncMutex::new(rooms::DesktopContentTestGates::default()),
            #[cfg(test)]
            space_message_test_gate: rooms::DesktopSpaceMessageTestGate::default(),
            attachment_selections: Mutex::new(AttachmentSelectionRegistry::default()),
            content_resource_signals,
            network_condition: Mutex::new(NetworkCondition::healthy(network_status)),
            mailbox_status: AtomicU8::new(MailboxStatus::Disabled as u8),
            network_generation_value: AtomicU64::new(0),
            network_generation_exhausted: AtomicBool::new(false),
            network_generation,
            friend_invite: Mutex::new(None),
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
            joiner_pairing_start_gates: AsyncMutex::new(NetworkOperationTestGates::default()),
            #[cfg(test)]
            embedded_mailbox_publication_gate: AsyncMutex::new(None),
            #[cfg(test)]
            device_unlock_gates: AsyncMutex::new(NetworkOperationTestGates::default()),
            #[cfg(test)]
            account_lifecycle_gates: AsyncMutex::new(NetworkOperationTestGates::default()),
            #[cfg(test)]
            shutdown_teardown_gate: AsyncMutex::new(None),
            content_storage_degraded: AtomicBool::new(false),
            shutting_down: AtomicBool::new(false),
        })
    }

    pub fn snapshot(&self) -> Result<AppSnapshot, DesktopStateError> {
        let account = *self
            .account
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        self.build_snapshot(account, self.revision.load(Ordering::Acquire))
    }

    pub(crate) async fn initialize_content_storage(
        &self,
    ) -> Result<ContentStorageInitializationReport, DesktopContentInitializationError> {
        let generation = self.network_generation_value.load(Ordering::Acquire);
        let _lifecycle = self.lifecycle_serialization.lock().await;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopContentInitializationError::ShuttingDown);
        }
        let reconciliation_now_ms =
            now_ms().map_err(|_| ContentPinReconciliationError::ClockUnavailable)?;
        let mut content_blobs = self.content_blobs.lock().await;
        if let Some(blobs) = content_blobs.as_ref() {
            let report = self
                .initialize_open_content_storage(blobs, reconciliation_now_ms)
                .await?;
            self.set_content_storage_degraded_for_generation(generation, report.degraded());
            return Ok(report);
        }
        let root = self.app.store().data_dir().join(CONTENT_BLOB_DIRECTORY);
        let blobs = FilesystemBlobStore::load(root)
            .await
            .map_err(ContentPinReconciliationError::from)?;
        let initialization = self
            .initialize_open_content_storage(&blobs, reconciliation_now_ms)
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
                *content_blobs = Some(blobs);
                let mut cleanup_runtime = self.content_cleanup_runtime.lock().await;
                if cleanup_runtime.is_none() {
                    *cleanup_runtime =
                        Some(DesktopContentCleanupRuntime::start(Arc::clone(&self.app)));
                }
                self.set_content_storage_degraded_for_generation(generation, report.degraded());
                Ok(report)
            }
            Err(error) => {
                let _ = blobs.shutdown().await;
                Err(error.into())
            }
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
            Err(_) => true,
        };
        self.set_content_storage_degraded_if_active(degraded)
            .or_else(|| {
                let after = self.revision.load(Ordering::Acquire);
                (after != before).then_some(after)
            })
    }

    async fn ensure_embedded_mailbox(&self) -> Result<(), DesktopStateError> {
        self.ensure_embedded_mailbox_for_generation(
            self.network_generation_value.load(Ordering::Acquire),
        )
        .await
    }

    async fn ensure_embedded_mailbox_for_generation(
        &self,
        generation: u64,
    ) -> Result<(), DesktopStateError> {
        let Some(embedded) = self.embedded_mailbox_config.as_ref() else {
            return Ok(());
        };
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::FriendNetworkUnavailable);
        }
        let mut owner = self.embedded_mailbox.lock().await;
        if owner.is_some() {
            return Ok(());
        }
        self.mailbox_status
            .store(MailboxStatus::Starting as u8, Ordering::Release);
        let config =
            match MailboxServiceConfig::load_or_create(Some(&embedded.data_dir), embedded.mode) {
                Ok(config) => config,
                Err(_) => {
                    self.mailbox_status
                        .store(MailboxStatus::Degraded as u8, Ordering::Release);
                    self.set_network_condition_for_generation(
                        generation,
                        NetworkCondition::failed(DesktopNetworkFailure::EmbeddedMailboxConfig),
                    );
                    return Err(DesktopStateError::FriendInviteServiceUnreachable);
                }
            };
        let service = match MailboxService::start(config).await {
            Ok(service) => service,
            Err(_) => {
                self.mailbox_status
                    .store(MailboxStatus::Degraded as u8, Ordering::Release);
                self.set_network_condition_for_generation(
                    generation,
                    NetworkCondition::failed(DesktopNetworkFailure::EmbeddedMailboxService),
                );
                return Err(DesktopStateError::FriendInviteServiceUnreachable);
            }
        };
        #[cfg(test)]
        let gate = { self.embedded_mailbox_publication_gate.lock().await.clone() };
        #[cfg(test)]
        if let Some(gate) = gate {
            gate.enter().await;
        }
        let mailbox =
            match hub_app::DefaultMailboxRoute::from_endpoint_addr(service.endpoint_addr()) {
                Ok(mailbox) => mailbox,
                Err(_) => {
                    self.mailbox_status
                        .store(MailboxStatus::Degraded as u8, Ordering::Release);
                    self.set_network_condition_for_generation(
                        generation,
                        NetworkCondition::failed(DesktopNetworkFailure::EmbeddedMailboxRoute),
                    );
                    let _ = service.shutdown().await;
                    return Err(DesktopStateError::FriendInvitePreparation);
                }
            };
        let account_status = {
            self.account
                .lock()
                .ok()
                .map(|account| initial_network_status(*account, true))
        };
        let Some(account_status) = account_status else {
            self.set_network_condition_for_generation(
                generation,
                NetworkCondition::failed(DesktopNetworkFailure::AccountStateUnavailable),
            );
            let _ = service.shutdown().await;
            return Err(DesktopStateError::StateUnavailable);
        };
        let mut network = self.network.lock().await;
        if !network.is_configured() {
            network.configure(DesktopNetworkConfig::embedded(embedded.mode, mailbox));
        }
        let status = if network.is_running() {
            NetworkStatus::Ready
        } else {
            account_status
        };
        self.set_network_condition_for_generation(generation, NetworkCondition::healthy(status));
        *owner = Some(service);
        self.mailbox_status
            .store(MailboxStatus::Ready as u8, Ordering::Release);
        Ok(())
    }

    async fn initialize_open_content_storage(
        &self,
        blobs: &FilesystemBlobStore,
        now_ms: u64,
    ) -> Result<ContentStorageInitializationReport, ContentPinReconciliationError> {
        let recovery = recover_content_gc_claims(&self.app, blobs, now_ms).await?;
        let mut gc_deferred = !recovery.failures.is_empty();
        if let Some(failure) = recovery
            .failures
            .into_iter()
            .find(|failure| failure.error.is_terminal())
        {
            return Err(failure.error.into());
        }
        let attachments = reconcile_space_attachment_storage(&self.app, blobs, now_ms).await?;
        let report = reconcile_content_pins(&self.app, blobs, now_ms).await?;
        for _ in 0..CONTENT_GC_BATCH_LIMIT {
            match collect_next_content_gc(&self.app, blobs, now_ms).await {
                Ok(Some(_)) => {}
                Ok(None) => break,
                Err(error) if error.is_terminal() => return Err(error.into()),
                Err(_) => {
                    gc_deferred = true;
                    break;
                }
            }
        }
        Ok(ContentStorageInitializationReport {
            content_pins: report,
            attachments,
            gc_deferred,
        })
    }

    pub async fn run_content_gc_maintenance(&self) -> Result<(), ContentPinReconciliationError> {
        if self.shutting_down.load(Ordering::Acquire) {
            return Ok(());
        }
        let now_ms = match now_ms() {
            Ok(now_ms) => now_ms,
            Err(_) => {
                self.set_content_storage_degraded_if_active(true);
                return Err(ContentPinReconciliationError::ClockUnavailable);
            }
        };
        let content_blobs = self.content_blobs.lock().await;
        let Some(blobs) = content_blobs.as_ref() else {
            return Ok(());
        };
        let result = self.initialize_open_content_storage(blobs, now_ms).await;
        self.set_content_storage_degraded_if_active(
            result.as_ref().map_or(true, |report| report.degraded()),
        );
        result.map(|_| ())
    }

    #[must_use]
    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    #[must_use]
    pub fn subscribe_state_invalidations(
        &self,
    ) -> tokio::sync::broadcast::Receiver<StateInvalidation> {
        self.app.subscribe_state_invalidations()
    }

    #[must_use]
    pub const fn event_session_id(&self) -> u64 {
        self.session_id
    }

    #[must_use]
    pub fn event_account_id(&self) -> Option<AccountId> {
        let account_id = self.account.lock().ok().and_then(|account| match *account {
            StartupAccount::Ready(identity)
            | StartupAccount::Recovering(identity)
            | StartupAccount::RecoveryRequired(Some(identity)) => Some(identity.account_id()),
            StartupAccount::Uninitialized | StartupAccount::RecoveryRequired(None) => None,
        });
        account_id.or_else(|| {
            self.app
                .store()
                .pending_paired_identity()
                .ok()
                .flatten()
                .map(|identity| identity.account_id())
        })
    }

    pub(crate) async fn avatar_resolution_context(
        &self,
    ) -> Option<(Arc<HubApp>, FilesystemBlobStore, AccountId)> {
        let account_id = self.event_account_id()?;
        let blobs = self.content_blobs.lock().await.as_ref()?.clone();
        if self.event_account_id() != Some(account_id) {
            return None;
        }
        Some((Arc::clone(&self.app), blobs, account_id))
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
        match *self
            .account_lifecycle
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?
        {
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
        let _operation = self.operations.lock().await;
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
        let mut lifecycle = self
            .account_lifecycle
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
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

    pub async fn create_account(&self) -> Result<AccountBackupResponse, DesktopStateError> {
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
            .create_account_platform_user()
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
        let _operation = self.operations.lock().await;
        let account = {
            let mut account = self
                .account
                .lock()
                .map_err(|_| DesktopStateError::StateUnavailable)?;
            require_uninitialized(*account)?;
            *account = account_from_outcome(&outcome);
            *account
        };
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        Ok(AccountBackupResponse {
            snapshot: self.build_snapshot(account, revision)?,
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
        let _operation = self.operations.lock().await;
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
            snapshot: self.build_snapshot(account, self.revision())?,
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
        let _operation = self.operations.lock().await;
        let account = *self
            .account
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        self.build_snapshot(account, revision)
    }

    pub async fn import_account(&self, words: String) -> Result<AppSnapshot, DesktopStateError> {
        if words.len() > MAX_SEED_INPUT_BYTES {
            return Err(DesktopStateError::SeedInputTooLong);
        }
        let words = Zeroizing::new(words);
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
            .import_account_platform_user(words.as_str())
            .await
            .map_err(map_initialization_error)?;
        // Durable once `import_account_platform_user` returns `Ok`; see the
        // comment in `create_account` above - the same reasoning applies
        // unchanged.
        let _operation = self.operations.lock().await;
        let account = {
            let mut account = self
                .account
                .lock()
                .map_err(|_| DesktopStateError::StateUnavailable)?;
            require_uninitialized(*account)?;
            *account = account_from_outcome(&outcome);
            *account
        };
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        self.build_snapshot(account, revision)
    }

    pub async fn start_network(&self) -> Option<u64> {
        if self.shutting_down.load(Ordering::Acquire) {
            return None;
        }
        let generation = {
            let _operation = self.operations.lock().await;
            if self.shutting_down.load(Ordering::Acquire) {
                return None;
            }
            self.begin_network_generation()
        };
        {
            let network = self.network.lock().await;
            if !network.is_configured() {
                return if self.network_condition().failure.is_some() {
                    None
                } else {
                    self.set_network_condition_for_generation(
                        generation,
                        NetworkCondition::healthy(NetworkStatus::Unconfigured),
                    )
                };
            }
        }
        let content_storage_open = self.content_blobs.lock().await.is_some();
        if !content_storage_open {
            match self.initialize_content_storage().await {
                Ok(report) => {
                    self.set_content_storage_degraded_for_generation(generation, report.degraded());
                }
                Err(_) => {
                    self.set_content_storage_degraded_for_generation(generation, true);
                    return self.set_network_condition_for_generation(
                        generation,
                        NetworkCondition::failed(DesktopNetworkFailure::ContentStorage),
                    );
                }
            }
        }
        let mut generation_changes = self.network_generation.subscribe();
        let mut revision = None;
        loop {
            if !self.network_generation_is_current(generation) {
                return revision;
            }
            if self.shutting_down.load(Ordering::Acquire) {
                return revision;
            }
            let account = match self.account.lock() {
                Ok(account) => *account,
                Err(_) => {
                    return self
                        .set_network_condition_for_generation(
                            generation,
                            NetworkCondition::failed(
                                DesktopNetworkFailure::AccountStateUnavailable,
                            ),
                        )
                        .or(revision);
                }
            };
            match account {
                StartupAccount::Ready(identity) => {
                    revision = self
                        .set_network_condition_for_generation(
                            generation,
                            NetworkCondition::healthy(NetworkStatus::Starting),
                        )
                        .or(revision);
                    {
                        let _transition = self.network_owner_transition.lock().await;
                        let mut network = self.network.lock().await;
                        if !self.network_generation_is_current(generation)
                            || !self.account_matches(identity.account_id())
                        {
                            return revision;
                        }
                        let condition = match network
                            .ensure_running_for_session(Arc::clone(&self.app), generation)
                            .await
                        {
                            Ok(true) => NetworkCondition::healthy(NetworkStatus::Ready),
                            Ok(false) => NetworkCondition::healthy(NetworkStatus::Unconfigured),
                            Err(error) => NetworkCondition::failed(
                                DesktopNetworkFailure::Supervisor(error.failure_class()),
                            ),
                        };
                        revision = self
                            .set_network_condition_for_generation(generation, condition)
                            .or(revision);
                    }
                    return revision;
                }
                StartupAccount::Recovering(identity) => {
                    revision = self
                        .set_network_condition_for_generation(
                            generation,
                            NetworkCondition::healthy(NetworkStatus::Starting),
                        )
                        .or(revision);
                    match self
                        .drive_relationship_recovery(generation, identity, &mut generation_changes)
                        .await
                    {
                        RecoveryDriveOutcome::Ready => continue,
                        RecoveryDriveOutcome::Retry => continue,
                        RecoveryDriveOutcome::Fatal => {
                            revision = self
                                .set_network_condition_for_generation(
                                    generation,
                                    NetworkCondition::healthy(NetworkStatus::WaitingForAccount),
                                )
                                .or(revision);
                            return revision;
                        }
                        RecoveryDriveOutcome::Stale => return revision,
                    }
                }
                StartupAccount::Uninitialized | StartupAccount::RecoveryRequired(_) => {
                    revision = self
                        .set_network_condition_for_generation(
                            generation,
                            NetworkCondition::healthy(NetworkStatus::WaitingForAccount),
                        )
                        .or(revision);
                    return revision;
                }
            }
        }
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
                Err(_) => {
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
            let mut condition = self
                .network_condition
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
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
        let _ = self.network_generation.send(generation);
        generation
    }

    fn network_generation_is_current(&self, generation: u64) -> bool {
        !self.network_generation_exhausted.load(Ordering::Acquire)
            && self.network_generation_value.load(Ordering::Acquire) == generation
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
        let _operation = self.operations.lock().await;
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
            && self.account.lock().is_ok_and(|account| {
                matches!(*account, StartupAccount::Ready(identity) if identity == context.identity)
            })
    }

    fn account_matches(&self, account_id: AccountId) -> bool {
        self.account.lock().is_ok_and(|account| match *account {
            StartupAccount::Ready(identity)
            | StartupAccount::Recovering(identity)
            | StartupAccount::RecoveryRequired(Some(identity)) => {
                identity.account_id() == account_id
            }
            _ => false,
        })
    }

    fn account_is_recovering(&self, account_id: AccountId) -> bool {
        self.account.lock().is_ok_and(|account| {
            matches!(*account, StartupAccount::Recovering(identity) if identity.account_id() == account_id)
        })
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
        let Ok(mut account) = self.account.lock() else {
            return false;
        };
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
    /// Shared by `ignore_contact`, `block_contact` (via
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
        let mut revision = self.set_network_condition_for_generation(
            generation,
            NetworkCondition::healthy(NetworkStatus::Starting),
        );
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

    async fn refresh_network_for_invalidation(&self) {
        let mut network = self.network.lock().await;
        if !network.is_configured() {
            self.store_network_condition_if_active(NetworkCondition::healthy(
                NetworkStatus::Unconfigured,
            ));
            return;
        }
        self.store_network_condition_if_active(NetworkCondition::healthy(NetworkStatus::Starting));
        let condition = match network.refresh_after_mutation(Arc::clone(&self.app)).await {
            Ok(true) => NetworkCondition::healthy(NetworkStatus::Ready),
            Ok(false) => NetworkCondition::healthy(NetworkStatus::Unconfigured),
            Err(error) => {
                NetworkCondition::failed(DesktopNetworkFailure::Supervisor(error.failure_class()))
            }
        };
        self.store_network_condition_if_active(condition);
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
            let _operation = self.operations.lock().await;
            if !self.network_operation_is_current(context) {
                device.lock();
                return Err(DesktopStateError::FriendNetworkUnavailable);
            }
            let result = self
                .app
                .friend_private_decisions()
                .ignore(device.signing_device(), peer_account, request_id, now_ms()?)
                .map(|_| ());
            device.lock();
            let mutation_revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
            (result, mutation_revision)
        };
        self.commit_contact_mutation(context, result, mutation_revision)
            .await
    }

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
            let _operation = self.operations.lock().await;
            if !self.network_operation_is_current(context) {
                device.lock();
                return Err(DesktopStateError::FriendNetworkUnavailable);
            }
            let result = self
                .app
                .friend_private_decisions()
                .block(device.signing_device(), peer_account, now_ms()?)
                .map(|_| ());
            device.lock();
            let mutation_revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
            (result, mutation_revision)
        };
        self.commit_contact_mutation(context, result, mutation_revision)
            .await
    }

    pub async fn approve_pairing(
        &self,
        pairing_code: String,
    ) -> Result<ApprovedPairingResponse, DesktopStateError> {
        let pairing_code = Zeroizing::new(pairing_code);
        if pairing_code.len() > MAX_PAIRING_CODE_INPUT_BYTES {
            return Err(DesktopStateError::PairingCodeTooLong);
        }
        let qr = decode_pairing_qr(pairing_code.trim())
            .map_err(|_| DesktopStateError::InvalidPairingCode)?;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::PairingUnavailable);
        }
        let context = self
            .capture_network_operation_context(DesktopStateError::PairingUnavailable)
            .await
            .map_err(|error| match error {
                DesktopStateError::StateUnavailable => error,
                _ => DesktopStateError::PairingUnavailable,
            })?;
        let (result, configured, running, failure) = {
            let _network_owner = self.network_owner_transition.lock().await;
            if !self.network_operation_is_current(context) {
                return Err(DesktopStateError::PairingUnavailable);
            }
            #[cfg(test)]
            enter_network_operation_gate(&self.pairing_approval_gates, |gates| {
                gates.before_network.clone()
            })
            .await;
            let mut network = self.network.lock().await;
            if !self.network_operation_is_current(context)
                || network
                    .running_identity()
                    .is_some_and(|identity| identity != context.identity)
            {
                return Err(DesktopStateError::PairingUnavailable);
            }
            let result = network.approve_pairing(Arc::clone(&self.app), &qr).await;
            let failure = pairing_network_failure(result.as_ref().err());
            if result.is_ok() && network.running_identity() != Some(context.identity) {
                return Err(DesktopStateError::PairingUnavailable);
            }
            (
                result,
                network.is_configured(),
                network.is_running(),
                failure,
            )
        };
        #[cfg(test)]
        enter_network_operation_gate(&self.pairing_approval_gates, |gates| {
            gates.before_commit.clone()
        })
        .await;
        let _operation = self.operations.lock().await;
        if !self.network_operation_is_current(context) {
            return Err(DesktopStateError::PairingUnavailable);
        }
        self.set_runtime_network_status_for_generation(
            context.network_generation,
            configured,
            running,
            failure,
        );
        let report = result.map_err(|error| {
            self.revision.fetch_add(1, Ordering::AcqRel);
            match error {
                DesktopPairingNetworkError::Unconfigured => DesktopStateError::PairingUnavailable,
                DesktopPairingNetworkError::Approval(AccountPairingApprovalError::RootUnlock(
                    error,
                )) => device::map_root_unlock_error(error),
                _ => DesktopStateError::PairingApproval,
            }
        })?;
        *self
            .friend_invite
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)? = None;
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        Ok(ApprovedPairingResponse {
            snapshot: self.build_snapshot(StartupAccount::Ready(context.identity), revision)?,
            paired_device_id: encode_id(report.bootstrap.device_id.as_bytes()),
            paired_device_generation: report.bootstrap.device_generation,
        })
    }

    /// Finishes an `ignore_contact`/`block_contact` call after its durable
    /// local mutation has already been attempted (and, on success, already
    /// stands) under a short `self.operations` acquisition. Runs the network
    /// refresh outside `self.operations`, then revalidates `context` under a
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
        let _operation = self.operations.lock().await;
        if !self.network_operation_is_current(context) {
            return Err(DesktopStateError::FriendNetworkUnavailable);
        }
        match result {
            Err(error) => Err(map_friend_decision_error(error)),
            Ok(()) => {
                let revision = refresh_revision.unwrap_or(mutation_revision);
                self.build_snapshot(StartupAccount::Ready(context.identity), revision)
            }
        }
    }

    pub async fn apply_state_invalidation(
        &self,
        invalidated_account_id: AccountId,
        refresh_network: bool,
    ) -> Option<u64> {
        if self.shutting_down.load(Ordering::Acquire) {
            return None;
        }
        {
            let _operation = self.operations.lock().await;
            if self.shutting_down.load(Ordering::Acquire)
                || self.event_account_id() != Some(invalidated_account_id)
            {
                return None;
            }
        }
        if refresh_network {
            let _transition = self.network_owner_transition.lock().await;
            if self.shutting_down.load(Ordering::Acquire)
                || self.event_account_id() != Some(invalidated_account_id)
            {
                return None;
            }
            self.refresh_network_for_invalidation().await;
        }
        if self.shutting_down.load(Ordering::Acquire)
            || self.event_account_id() != Some(invalidated_account_id)
        {
            return None;
        }
        Some(self.revision.fetch_add(1, Ordering::AcqRel) + 1)
    }

    pub async fn shutdown_network(&self) -> DesktopShutdownOutcome {
        self.shutdown_network_with_content_deadlines(
            CONTENT_OPERATION_DRAIN_TIMEOUT,
            CONTENT_CLEANUP_DRAIN_TIMEOUT,
        )
        .await
    }

    async fn shutdown_network_with_content_deadlines(
        &self,
        operation_drain_timeout: Duration,
        cleanup_drain_timeout: Duration,
    ) -> DesktopShutdownOutcome {
        self.app.close_content_operations();
        let shutdown_generation = {
            let _operation = self.operations.lock().await;
            self.shutting_down.store(true, Ordering::Release);
            self.begin_network_generation()
        };
        let _lifecycle = self.lifecycle_serialization.lock().await;
        let cached = self
            .terminal_shutdown_outcome
            .lock()
            .ok()
            .and_then(|outcome| *outcome);
        if let Some(outcome) = cached {
            return outcome;
        }
        let mut cancellation = ShutdownCancellationGuard {
            state: self,
            armed: true,
        };
        if !self.shutdown_joiner_pairing().await {
            let _ =
                self.record_shutdown_failure(DesktopNetworkFailure::JoinerPairingShutdown, false);
        }

        let content_operations_drained = self
            .app
            .wait_for_content_operations(tokio::time::Instant::now() + operation_drain_timeout)
            .await;
        let cleanup_runtime_clean = if content_operations_drained {
            match self.content_cleanup_runtime.lock().await.take() {
                Some(runtime) => {
                    runtime
                        .shutdown(tokio::time::Instant::now() + cleanup_drain_timeout)
                        .await
                }
                None => true,
            }
        } else {
            false
        };
        let content_cleanup_drained = self
            .app
            .drain_pending_content_cleanups(tokio::time::Instant::now() + cleanup_drain_timeout)
            .await;
        let content_clean =
            content_operations_drained && cleanup_runtime_clean && content_cleanup_drained;
        // `self.operations` is not re-acquired here: `shutting_down` and the
        // network generation were already published atomically under the
        // first `self.operations` critical section above, before content
        // draining began. Every command family's commit phase revalidates
        // against that flag/generation (`network_operation_is_current`,
        // `device_binding_is_current`, or an explicit `shutting_down` check)
        // when it reacquires `self.operations`, so a command that read the
        // flag as clear before it flipped is rejected there regardless of
        // whether shutdown itself is still holding `self.operations` at that
        // moment. `network`, `embedded_mailbox`, `content_cleanup_runtime`
        // and `content_blobs` each carry their own `AsyncMutex`, so the
        // teardown below is already serialized against concurrent access to
        // those resources without help from `self.operations`. Holding
        // `self.operations` through this whole tail (as before M09) only
        // blocked unrelated operations-only queries - e.g. `recent_activity`,
        // `activity_page` - behind the full teardown for no correctness
        // reason; see `start_network`, which bumps the same generation under
        // a brief `self.operations` hold and then runs its own
        // `network_owner_transition` + `network` work with it released.
        let (network_condition, network_clean) = {
            let _transition = self.network_owner_transition.lock().await;
            let mut network = self.network.lock().await;
            network.set_lifecycle_generation(shutdown_generation);
            let configured = network.is_configured();
            match network.shutdown().await {
                Ok(_) if configured => (NetworkCondition::healthy(NetworkStatus::Stopped), true),
                Ok(_) => (NetworkCondition::healthy(NetworkStatus::Unconfigured), true),
                Err(crate::network::DesktopNetworkShutdownError::Supervisor(error)) => (
                    NetworkCondition::failed(DesktopNetworkFailure::Supervisor(
                        error.failure_class(),
                    )),
                    false,
                ),
                Err(
                    crate::network::DesktopNetworkShutdownError::Recovery(_)
                    | crate::network::DesktopNetworkShutdownError::Join(_),
                ) => (
                    NetworkCondition::failed(DesktopNetworkFailure::NetworkShutdown),
                    false,
                ),
            }
        };
        if !network_clean {
            let failure = network_condition
                .failure
                .unwrap_or(DesktopNetworkFailure::NetworkShutdown);
            let _ = self.record_shutdown_failure(failure, false);
        }
        let mailbox_clean = match self.embedded_mailbox.lock().await.take() {
            Some(service) => service.shutdown().await.is_ok(),
            None => true,
        };
        self.mailbox_status.store(
            if mailbox_clean {
                MailboxStatus::Stopped
            } else {
                MailboxStatus::Degraded
            } as u8,
            Ordering::Release,
        );
        if !mailbox_clean {
            let _ = self.record_shutdown_failure(DesktopNetworkFailure::MailboxShutdown, false);
        }
        #[cfg(test)]
        {
            let gate = { self.shutdown_teardown_gate.lock().await.clone() };
            if let Some(gate) = gate {
                gate.enter().await;
            }
        }
        let blob_storage_clean = if content_operations_drained {
            self.shutdown_content_storage().await.is_ok()
        } else {
            false
        };
        if content_operations_drained && (!cleanup_runtime_clean || !blob_storage_clean) {
            let _ = self.record_shutdown_failure(DesktopNetworkFailure::ContentShutdown, true);
        }
        let recorded_failure = self.recorded_shutdown_failure();
        let clean = content_clean
            && network_clean
            && mailbox_clean
            && blob_storage_clean
            && recorded_failure.is_none();
        let condition = if let Some(failure) = recorded_failure {
            NetworkCondition::failed(failure)
        } else if !content_clean || !blob_storage_clean {
            NetworkCondition::failed(DesktopNetworkFailure::ContentShutdown)
        } else {
            network_condition
        };
        let outcome = DesktopShutdownOutcome {
            revision: self
                .set_shutdown_condition(condition, Some(!content_clean || !blob_storage_clean)),
            clean,
            content_operations_drained,
            content_cleanup_drained,
        };
        if content_operations_drained && content_cleanup_drained {
            self.cache_terminal_shutdown_outcome(outcome);
        }
        cancellation.armed = false;
        outcome
    }

    pub(crate) fn consume_shutdown_outcome(&self, outcome: Option<DesktopShutdownOutcome>) -> bool {
        let Some(outcome) = outcome else {
            let _ = self.record_shutdown_failure(DesktopNetworkFailure::ShutdownInterrupted, true);
            return false;
        };
        outcome.is_clean()
    }

    fn record_shutdown_failure(
        &self,
        failure: DesktopNetworkFailure,
        content_storage_degraded: bool,
    ) -> Option<u64> {
        let selected = {
            let mut recorded = self
                .shutdown_failure
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if recorded.is_none_or(|current| {
                shutdown_failure_priority(failure) > shutdown_failure_priority(current)
            }) {
                *recorded = Some(failure);
            }
            recorded.unwrap_or(failure)
        };
        self.set_shutdown_condition(
            NetworkCondition::failed(selected),
            content_storage_degraded.then_some(true),
        )
    }

    fn recorded_shutdown_failure(&self) -> Option<DesktopNetworkFailure> {
        *self
            .shutdown_failure
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn cache_terminal_shutdown_outcome(&self, outcome: DesktopShutdownOutcome) {
        if let Ok(mut cached) = self.terminal_shutdown_outcome.lock()
            && cached.is_none()
        {
            *cached = Some(outcome);
        }
    }

    async fn shutdown_content_storage(&self) -> Result<(), hub_net::BlobStoreError> {
        let blobs = self.content_blobs.lock().await.take();
        match blobs {
            Some(blobs) => blobs.shutdown().await,
            None => Ok(()),
        }
    }

    fn build_snapshot(
        &self,
        account: StartupAccount,
        revision: u64,
    ) -> Result<AppSnapshot, DesktopStateError> {
        Ok(AppSnapshot {
            revision,
            backend: BackendSnapshot {
                store_open: true,
                schema_version: self.schema_version,
                supported_schema_version: hub_store::Store::supported_schema_version(),
                content_storage_degraded: self.content_storage_degraded.load(Ordering::Acquire),
                network: self.network_condition().status.into(),
                mailbox: self.mailbox_status().into(),
            },
            account: account_snapshot(
                &self.app,
                account,
                now_ms()?,
                self.friend_invite
                    .lock()
                    .map_err(|_| DesktopStateError::StateUnavailable)?
                    .clone(),
                self.joiner_pairing_snapshot()?,
            )?,
        })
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

    fn mailbox_status(&self) -> MailboxStatus {
        match self.mailbox_status.load(Ordering::Acquire) {
            value if value == MailboxStatus::Disabled as u8 => MailboxStatus::Disabled,
            value if value == MailboxStatus::Starting as u8 => MailboxStatus::Starting,
            value if value == MailboxStatus::Ready as u8 => MailboxStatus::Ready,
            value if value == MailboxStatus::Stopped as u8 => MailboxStatus::Stopped,
            _ => MailboxStatus::Degraded,
        }
    }

    fn set_runtime_network_status(
        &self,
        configured: bool,
        running: bool,
        failure: Option<AccountNetworkFailureClass>,
    ) {
        let Ok(mut current) = self.network_condition.lock() else {
            return;
        };
        if self.shutting_down.load(Ordering::Acquire) {
            return;
        }
        let condition = if let Some(failure) = failure {
            NetworkCondition::failed(DesktopNetworkFailure::Supervisor(failure))
        } else if !configured {
            NetworkCondition::healthy(NetworkStatus::Unconfigured)
        } else if running {
            NetworkCondition::healthy(NetworkStatus::Ready)
        } else if current.status == NetworkStatus::Error {
            *current
        } else {
            NetworkCondition::failed(DesktopNetworkFailure::RuntimeUnavailable)
        };
        self.commit_network_condition(&mut current, condition);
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
        let condition = if let Some(failure) = failure {
            NetworkCondition::failed(DesktopNetworkFailure::Supervisor(failure))
        } else if !configured {
            NetworkCondition::healthy(NetworkStatus::Unconfigured)
        } else if running {
            NetworkCondition::healthy(NetworkStatus::Ready)
        } else if current.status == NetworkStatus::Error {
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
        next: NetworkCondition,
    ) -> Option<u64> {
        let Ok(mut current) = self.network_condition.lock() else {
            return None;
        };
        if self.shutting_down.load(Ordering::Acquire)
            || !self.network_generation_is_current(generation)
        {
            return None;
        }
        self.commit_network_condition(&mut current, next)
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

    fn store_network_condition_if_active(&self, next: NetworkCondition) {
        if let Ok(mut current) = self.network_condition.lock()
            && !self.shutting_down.load(Ordering::Acquire)
        {
            *current = next;
        }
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

const fn shutdown_failure_priority(failure: DesktopNetworkFailure) -> u8 {
    match failure {
        DesktopNetworkFailure::Supervisor(_) | DesktopNetworkFailure::NetworkShutdown => 4,
        DesktopNetworkFailure::MailboxShutdown => 3,
        DesktopNetworkFailure::ShutdownInterrupted => 2,
        DesktopNetworkFailure::ContentShutdown | DesktopNetworkFailure::JoinerPairingShutdown => 1,
        _ => 4,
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

fn room_authority_state(app: &hub_app::HubApp, room_id: hub_core::ids::RoomId) -> &'static str {
    use hub_app::sync::RoomAuthorityRegistryError as Error;
    match app.current_room_authority(room_id) {
        Ok(_) => "current",
        Err(Error::StaleAccountAuthority) => "stale_account_authority",
        Err(Error::MissingRoom) => "missing_room",
        Err(Error::RoomInstalling) => "installing",
        Err(Error::RoomQuarantined) => "quarantined",
        Err(Error::RevisionChanged { .. }) => "revision_changed",
        Err(_) => "unavailable",
    }
}

fn classify_sibling_plan_failure(error: &hub_app::RoomSiblingRecoveryPlanError) -> &'static str {
    match error {
        hub_app::RoomSiblingRecoveryPlanError::Rebuild(_) => "rebuild",
        hub_app::RoomSiblingRecoveryPlanError::Manifest(_) => "manifest",
        hub_app::RoomSiblingRecoveryPlanError::DeviceRoute(_) => "device_route",
        hub_app::RoomSiblingRecoveryPlanError::PreparedIntent(_) => "prepared_intent",
        hub_app::RoomSiblingRecoveryPlanError::CurrentStateChanged => "current_state_changed",
        hub_app::RoomSiblingRecoveryPlanError::LocalDeviceNotActive => "local_device_not_active",
        hub_app::RoomSiblingRecoveryPlanError::LocalDeviceBindingMismatch => {
            "local_device_binding_mismatch"
        }
        hub_app::RoomSiblingRecoveryPlanError::InvalidSelectedBinding => "invalid_selected_binding",
        hub_app::RoomSiblingRecoveryPlanError::ProjectionOverflow => "projection_overflow",
        hub_app::RoomSiblingRecoveryPlanError::Clock => "clock",
    }
}

const fn joined_space_state_name(state: hub_app::JoinedSpaceLifecycleState) -> &'static str {
    match state {
        hub_app::JoinedSpaceLifecycleState::Known => "known",
        hub_app::JoinedSpaceLifecycleState::BootstrapPending => "bootstrap_pending",
        hub_app::JoinedSpaceLifecycleState::LocallyVerifiedStale => "locally_verified_stale",
        hub_app::JoinedSpaceLifecycleState::CatchingUp => "catching_up",
        hub_app::JoinedSpaceLifecycleState::Ready => "ready",
        hub_app::JoinedSpaceLifecycleState::Degraded => "degraded",
        hub_app::JoinedSpaceLifecycleState::Unavailable => "unavailable",
        hub_app::JoinedSpaceLifecycleState::Revoked => "revoked",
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

impl From<NetworkStatus> for NetworkSnapshot {
    fn from(status: NetworkStatus) -> Self {
        match status {
            NetworkStatus::Unconfigured => Self::Unconfigured,
            NetworkStatus::WaitingForAccount => Self::WaitingForAccount,
            NetworkStatus::Starting => Self::Starting,
            NetworkStatus::Ready => Self::Ready,
            NetworkStatus::Error => Self::Error,
            NetworkStatus::Stopped => Self::Stopped,
        }
    }
}

impl From<MailboxStatus> for MailboxSnapshot {
    fn from(status: MailboxStatus) -> Self {
        match status {
            MailboxStatus::Disabled => Self::Disabled,
            MailboxStatus::Starting => Self::Starting,
            MailboxStatus::Ready => Self::Ready,
            MailboxStatus::Degraded => Self::Degraded,
            MailboxStatus::Stopped => Self::Stopped,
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

pub(super) fn map_device_unlock_error(error: LocalDeviceUnlockError) -> DesktopStateError {
    match error {
        LocalDeviceUnlockError::Vault(VaultAccessError::Vault(error)) => {
            map_platform_vault_error(error).unwrap_or(DesktopStateError::DeviceUnlock)
        }
        _ => DesktopStateError::DeviceUnlock,
    }
}

fn map_friend_decision_error(_: FriendPrivateDecisionError) -> DesktopStateError {
    DesktopStateError::FriendDecision
}

fn parse_account_id(value: &str) -> Result<AccountId, DesktopStateError> {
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

fn account_snapshot(
    app: &HubApp,
    account: StartupAccount,
    now_ms: u64,
    friend_invite: Option<String>,
    pairing: Option<JoinerPairingSnapshot>,
) -> Result<AccountSnapshot, DesktopStateError> {
    Ok(match account {
        StartupAccount::Uninitialized => AccountSnapshot::Uninitialized { pairing },
        StartupAccount::Ready(identity) => AccountSnapshot::Ready(ready_account_snapshot(
            app,
            identity,
            now_ms,
            friend_invite,
        )?),
        StartupAccount::Recovering(identity) => recovery_required_snapshot(app, Some(identity))?,
        StartupAccount::RecoveryRequired(identity) => recovery_required_snapshot(app, identity)?,
    })
}

fn recovery_required_snapshot(
    app: &HubApp,
    identity: Option<LocalIdentity>,
) -> Result<AccountSnapshot, DesktopStateError> {
    Ok(AccountSnapshot::RecoveryRequired {
        account_id: identity.map(|value| encode_id(value.account_id().as_bytes())),
        device_id: identity.map(|value| encode_id(value.device_id().as_bytes())),
        device_generation: identity.map(|value| value.device_generation()),
        backup_pending: identity
            .map(|value| app.account_backup_pending(value.account_id()))
            .transpose()
            .map_err(|_| DesktopStateError::BackupProjection)?
            .unwrap_or(false),
    })
}

fn now_ms() -> Result<u64, DesktopStateError> {
    let milliseconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| DesktopStateError::ClockUnavailable)?
        .as_millis();
    u64::try_from(milliseconds).map_err(|_| DesktopStateError::ClockUnavailable)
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
#[path = "state/device_unlock_lock_tests.rs"]
mod device_unlock_lock_tests;
#[cfg(test)]
#[path = "state/friend_control_tests.rs"]
mod friend_control_tests;
#[cfg(test)]
#[path = "state/joiner_pairing_lock_tests.rs"]
mod joiner_pairing_lock_tests;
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
