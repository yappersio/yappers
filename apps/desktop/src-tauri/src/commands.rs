use serde::Serialize;
use std::{future::Future, pin::Pin};
use tauri::{AppHandle, Manager, State};

use hub_app::{RoomApprovalJoinRequestAction, RoomApprovalJoinRequestQueryRecord};
use hub_core::ids::{AccountId, RoomId};

use crate::state::{
    AccountBackupResponse, ActivityCursorSnapshot, ActivityPageResponse, AppSnapshot,
    ApprovedPairingResponse, ClearConversationHistoryResponse, ContentResourcePolicyInput,
    ContentResourceSettingsResponse, ConversationPageResponse, DeliveryActionResponse,
    DesktopState, DesktopStateError, DeviceRevokeResponse, DiscardSpaceAttachmentSelectionResponse,
    FriendControlResponse, IncomingSpaceInvitesPageResponse, JoinerPairingAction,
    JoinerPairingAttemptError, MarkConversationReadResponse, PacketDeliveryResponse,
    PickSpaceAttachmentsResponse, RecentActivityResponse, SendSpaceMessageResponse,
    SpaceAttachmentSelectionRefInput, SpaceDetailResponse, SpaceMembersPageResponse,
    SpaceMessagesPageResponse, SpacesPageResponse, StartedJoinerPairing, encode_id,
};

#[derive(Debug, Serialize)]
pub struct CommandError {
    code: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    diagnostic: Option<&'static str>,
}

type BoxedCommandFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, CommandError>> + Send + 'a>>;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoveSpaceAttachmentSelectionFileResponse {
    selection: Option<PickSpaceAttachmentsResponse>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpaceApprovalJoinRequestsPageResponse {
    revision: String,
    account_id: String,
    space_id: String,
    space_revision: String,
    pending_count: String,
    intake_epoch: String,
    records: Vec<SpaceApprovalJoinRequest>,
    next_cursor: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SpaceApprovalJoinRequest {
    request_digest: String,
    requester_account_id: String,
    requested_at_ms: String,
    expires_at_ms: String,
    allowed_actions: Vec<SpaceApprovalJoinRequestAction>,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum SpaceApprovalJoinRequestAction {
    Accept,
    Deny,
}

impl
    From<(
        u64,
        AccountId,
        RoomId,
        u64,
        u64,
        u64,
        Vec<RoomApprovalJoinRequestQueryRecord>,
        Option<String>,
    )> for SpaceApprovalJoinRequestsPageResponse
{
    fn from(
        (
            revision,
            account_id,
            room_id,
            room_revision,
            pending_count,
            intake_epoch,
            records,
            next_cursor,
        ): (
            u64,
            AccountId,
            RoomId,
            u64,
            u64,
            u64,
            Vec<RoomApprovalJoinRequestQueryRecord>,
            Option<String>,
        ),
    ) -> Self {
        Self {
            revision: revision.to_string(),
            account_id: encode_id(account_id.as_bytes()),
            space_id: encode_id(room_id.as_bytes()),
            space_revision: room_revision.to_string(),
            pending_count: pending_count.to_string(),
            intake_epoch: intake_epoch.to_string(),
            records: records.into_iter().map(Into::into).collect(),
            next_cursor,
        }
    }
}

impl From<RoomApprovalJoinRequestQueryRecord> for SpaceApprovalJoinRequest {
    fn from(record: RoomApprovalJoinRequestQueryRecord) -> Self {
        Self {
            request_digest: encode_id(record.request_digest.as_bytes()),
            requester_account_id: encode_id(record.requester_account_id.as_bytes()),
            requested_at_ms: record.requested_at_ms.to_string(),
            expires_at_ms: record.expires_at_ms.to_string(),
            allowed_actions: record.actions.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<RoomApprovalJoinRequestAction> for SpaceApprovalJoinRequestAction {
    fn from(action: RoomApprovalJoinRequestAction) -> Self {
        match action {
            RoomApprovalJoinRequestAction::Accept => Self::Accept,
            RoomApprovalJoinRequestAction::Deny => Self::Deny,
        }
    }
}

fn space_message_authoring_diagnostic(error: &hub_app::RoomMessageAuthoringError) -> &'static str {
    use hub_app::RoomMessageAuthoringError as Error;
    match error {
        Error::AccountNotInitialized => "account_not_initialized",
        Error::AccountAuthorityUnavailable => "account_authority_unavailable",
        Error::LocalDeviceMismatch => "local_device_mismatch",
        Error::LocalDeviceInactive => "local_device_inactive",
        Error::AccessDenied => "access_denied",
        Error::InvalidMentionTarget => "invalid_mention_target",
        Error::MissingChannel => "missing_channel",
        Error::ArchivedChannel => "archived_channel",
        Error::NoActiveSegment => "no_active_segment",
        Error::ActiveSegmentMaxAgeReached => "active_segment_max_age_reached",
        Error::ActiveSegmentClockRollback => "active_segment_clock_rollback",
        Error::ExpectedSegmentMismatch => "expected_segment_mismatch",
        Error::InvalidInput => "invalid_input",
        Error::IdempotencyConflict => "idempotency_conflict",
        Error::InvalidTrustedState => "invalid_trusted_state",
        Error::MissingMessage => "missing_message",
        Error::DeletedMessage => "deleted_message",
        Error::StaleRevision { .. } => "stale_revision",
        Error::MissingThreadParent => "missing_thread_parent",
        Error::SegmentSequenceExhausted => "segment_sequence_exhausted",
        Error::IndexSequenceExhausted => "index_sequence_exhausted",
        Error::InvalidRetentionTarget => "invalid_retention_target",
        Error::RetentionRequiresRotation => "retention_requires_rotation",
        Error::AuthorSequenceExhausted => "author_sequence_exhausted",
        Error::Unavailable => "unavailable",
        Error::Store(_) => "store",
        Error::Limit(_) => "limit",
        Error::Canonical(_) => "canonical",
        Error::Crypto(_) => "crypto",
        Error::ChannelIndexStaging(_) => "channel_index_staging",
        Error::SegmentStaging(_) => "segment_staging",
        Error::Admission(error) => room_message_admission_diagnostic(error),
        Error::Authority(_) => "authority",
        Error::Outbox(_) => "outbox",
    }
}

fn room_authority_diagnostic(error: &hub_app::sync::RoomAuthorityRegistryError) -> &'static str {
    use hub_app::sync::RoomAuthorityRegistryError as Error;
    match error {
        Error::Unavailable => "authority_unavailable",
        Error::MissingRoom => "authority_missing_room",
        Error::RoomInstalling => "authority_room_installing",
        Error::RoomQuarantined => "authority_room_quarantined",
        Error::MissingDocument => "authority_missing_document",
        Error::MissingDurableRoom => "authority_missing_durable_room",
        Error::MissingDurableDocument => "authority_missing_durable_document",
        Error::DurableMismatch => "authority_durable_mismatch",
        Error::ProjectionIndexAmbiguous => "authority_projection_index_ambiguous",
        Error::ProjectionCandidateIndexInvalid => "authority_projection_candidate_index_invalid",
        Error::ProjectionChannelIndexMissing => "authority_projection_channel_index_missing",
        Error::ProjectionTransitionInvalid => "authority_projection_transition_invalid",
        Error::ProjectionSegmentNotActive => "authority_projection_segment_not_active",
        Error::ProjectionSegmentCoreHeadsMismatch => {
            "authority_projection_segment_core_heads_mismatch"
        }
        Error::ProjectionSegmentPriorLanesMismatch => {
            "authority_projection_segment_prior_lanes_mismatch"
        }
        Error::ProjectionSegmentBaseLanesMismatch => {
            "authority_projection_segment_base_lanes_mismatch"
        }
        Error::ProjectionSegmentNextLanesMismatch => {
            "authority_projection_segment_next_lanes_mismatch"
        }
        Error::ProjectionSegmentMaterializationMismatch => {
            "authority_projection_segment_materialization_mismatch"
        }
        Error::StaleAccountAuthority => "authority_stale_account",
        Error::RevisionChanged { .. } => "authority_revision_changed",
        Error::PhysicalBlobOperationRequired
        | Error::InvalidDocument
        | Error::AlreadyInstalled
        | Error::AuthorityBindingLimit
        | Error::MissingSessionAuthorityGuard
        | Error::RoomCommitScopeMismatch
        | Error::MissingPreparedRoomAuthority
        | Error::MissingPeerUpdate
        | Error::InvalidJoinApprovalCommit
        | Error::InvalidInviteIntentCommit
        | Error::InvalidBrandingCommit
        | Error::MissingForwardOperation
        | Error::AmbiguousForwardOperation
        | Error::InvalidForwardTarget
        | Error::RecoveryOverlayScopeMismatch
        | Error::RecoveryOverlayOrderMismatch
        | Error::RecoveryOverlayDocumentConflict
        | Error::RecoveryOverlayBindingConflict
        | Error::RecoveryOverlayCandidateInUse
        | Error::BrandingClockUnavailable
        | Error::BrandingClockOverflow
        | Error::BrandingLocalIdUnavailable
        | Error::PostDurableQuarantineFailed { .. }
        | Error::CoreStore(_)
        | Error::ChannelIndexStore(_)
        | Error::SegmentStore(_)
        | Error::ChannelCatchUpStore(_)
        | Error::JoinedClosureStore(_)
        | Error::GovernanceStore(_)
        | Error::PeerGovernanceStore(_)
        | Error::RoomAccountAuthorityStore(_)
        | Error::ExistingRecoveryStore(_)
        | Error::PeerSyncStore(_)
        | Error::Store(_)
        | Error::Entropy(_) => "authority_other",
    }
}

fn message_durable_mismatch_diagnostic(
    state: crate::state::SpaceMessageDurableMismatchState,
) -> &'static str {
    use crate::state::SpaceMessageDurableMismatchState as State;
    match state {
        State::Ready => "authority_durable_mismatch_ready",
        State::Quarantined => "authority_durable_mismatch_quarantined",
        State::Changed => "authority_durable_mismatch_changed",
    }
}

fn room_message_admission_diagnostic(
    error: &hub_app::sync::RoomDocumentAdmissionError,
) -> &'static str {
    use hub_app::sync::RoomDocumentAdmissionError as Error;
    match error {
        Error::AccountAuthorityUnavailable(_) => "admission_account_authority",
        Error::StaleRoomAuthority | Error::CommitAuthorizationRejected | Error::Authority(_) => {
            "admission_current_authority"
        }
        Error::GovernanceStore(_) | Error::PeerGovernanceStore(_) => "admission_frontier",
        Error::SnapshotScopeMismatch
        | Error::RoomCoreProofUnavailable
        | Error::InvalidRoomFreezeEvidence
        | Error::InvalidBootstrapEvidence
        | Error::InvalidLocalMetadataAcceptance
        | Error::InvalidRetentionEvidence
        | Error::SegmentAlreadyAccepted
        | Error::InvalidRecoveryTarget
        | Error::InvalidTerminalGovernanceAcceptance
        | Error::InvalidStagedAuthoritySet
        | Error::ManifestAuthority(_)
        | Error::Crypto(_)
        | Error::RoomTerminalGovernanceStore(_)
        | Error::Source(_)
        | Error::Store(_)
        | Error::RoomCoreStore(_)
        | Error::RoomChannelIndexStore(_)
        | Error::RoomSegmentStore(_)
        | Error::RoomRetentionStore(_)
        | Error::RoomDurabilityStore(_)
        | Error::RoomRetentionQuarantine(_)
        | Error::RoomRetentionCompaction(_)
        | Error::RoomFreeze(_)
        | Error::RoomGenesisFreeze(_)
        | Error::RoomAccountAuthority(_)
        | Error::ExistingRecoveryShape(_)
        | Error::ExistingRecoveryStore(_)
        | Error::ManifestStore(_)
        | Error::CoreStaging(_)
        | Error::Genesis(_)
        | Error::CoreAdmission(_)
        | Error::ChannelStaging(_)
        | Error::SegmentStaging(_)
        | Error::ChannelAdmission(_)
        | Error::SegmentAdmission(_)
        | Error::ChannelCatchUp(_)
        | Error::RetainedClosure(_)
        | Error::PendingRetentionRetry(_) => "admission",
    }
}

impl From<DesktopStateError> for CommandError {
    fn from(error: DesktopStateError) -> Self {
        let diagnostic = match &error {
            DesktopStateError::SpaceDetailProjection(provenance)
            | DesktopStateError::SpaceListProjection(provenance) => Some(provenance.code()),
            DesktopStateError::SpaceMessageAuthoring(error) => {
                Some(space_message_authoring_diagnostic(error))
            }
            DesktopStateError::SpaceMessageAuthority(error) => {
                Some(room_authority_diagnostic(error))
            }
            DesktopStateError::SpaceMessageDurableMismatch(state) => {
                Some(message_durable_mismatch_diagnostic(*state))
            }
            _ => None,
        };
        if let Some(diagnostic) = error.account_projection_diagnostic() {
            eprintln!(
                "Hub desktop projection failed: code=account_projection_failed cause={}",
                diagnostic.code()
            );
        }
        let code = match error {
            DesktopStateError::StateUnavailable => "state_unavailable",
            DesktopStateError::AccountExists => "account_exists",
            DesktopStateError::InvalidSeedPhrase => "invalid_seed_phrase",
            DesktopStateError::SeedInputTooLong => "seed_input_too_long",
            DesktopStateError::BackupUnavailable => "backup_unavailable",
            DesktopStateError::BackupNotPending => "backup_not_pending",
            DesktopStateError::BackupInputInvalid => "backup_input_invalid",
            DesktopStateError::BackupVerificationFailed => "backup_verification_failed",
            DesktopStateError::BackupResumeFailed => "backup_resume_failed",
            DesktopStateError::BackupProjection => "backup_projection_failed",
            DesktopStateError::AccountInitialization => "account_initialization_failed",
            DesktopStateError::PlatformVaultUnavailable => "platform_vault_unavailable",
            DesktopStateError::PlatformVaultAccessFailed => "platform_vault_access_failed",
            DesktopStateError::AccountProjection(_) => "account_projection_failed",
            DesktopStateError::DeviceProjection => "device_projection_failed",
            DesktopStateError::ClockUnavailable => "clock_unavailable",
            DesktopStateError::InvalidAccountId => "invalid_account_id",
            DesktopStateError::InvalidRequestId => "invalid_request_id",
            DesktopStateError::InvalidDeliveryId => "invalid_delivery_id",
            DesktopStateError::InvalidArchiveSequence => "invalid_archive_sequence",
            DesktopStateError::InvalidPairingCode => "invalid_pairing_code",
            DesktopStateError::PairingCodeTooLong => "pairing_code_too_long",
            DesktopStateError::PairingUnavailable => "pairing_unavailable",
            DesktopStateError::PairingApproval => "pairing_approval_failed",
            DesktopStateError::PairingInProgress => "pairing_in_progress",
            DesktopStateError::PairingNotActive => "pairing_not_active",
            DesktopStateError::PairingStart => "pairing_start_failed",
            DesktopStateError::PairingRecovery => "pairing_recovery_required",
            DesktopStateError::FriendInviteTooLong => "friend_invite_too_long",
            DesktopStateError::InvalidFriendInvite => "invalid_friend_invite",
            DesktopStateError::LegacyFriendCodeUnsupported => "legacy_friend_code_unsupported",
            DesktopStateError::DisplayNameTooLong => "display_name_too_long",
            DesktopStateError::InvalidDisplayName => "invalid_display_name",
            DesktopStateError::FriendNetworkUnavailable => "friend_network_unavailable",
            DesktopStateError::FriendInviteServiceUnreachable => {
                "friend_invite_service_unreachable"
            }
            DesktopStateError::FriendInviteRegistrationRejected => {
                "friend_invite_registration_rejected"
            }
            DesktopStateError::FriendInvitePreparation => "friend_invite_preparation_failed",
            DesktopStateError::FriendControl => "friend_control_failed",
            DesktopStateError::ContentTypeTooLong => "content_type_too_long",
            DesktopStateError::InvalidContentType => "invalid_content_type",
            DesktopStateError::PacketPayloadTooLarge => "packet_payload_too_large",
            DesktopStateError::PacketNetworkUnavailable => "packet_network_unavailable",
            DesktopStateError::PacketDelivery => "packet_delivery_failed",
            DesktopStateError::ActivityProjection => "activity_projection_failed",
            DesktopStateError::MessageHistory => "message_history_failed",
            DesktopStateError::ContentResourcePolicy => "content_resource_policy_failed",
            DesktopStateError::ContentResourcePolicyRefreshPending => {
                "content_resource_policy_refresh_pending"
            }
            DesktopStateError::DeliveryAction => "delivery_action_failed",
            DesktopStateError::DeliveryNotRetryable => "delivery_not_retryable",
            DesktopStateError::InvalidDeviceId => "invalid_device_id",
            DesktopStateError::CannotRevokeLocalDevice => "cannot_revoke_local_device",
            DesktopStateError::DeviceGenerationUnknown => "device_generation_unknown",
            DesktopStateError::DeviceGenerationNotActive => "device_generation_not_active",
            DesktopStateError::DeviceAdminRequired => "device_admin_required",
            DesktopStateError::DeviceAdminUnavailable => "device_admin_unavailable",
            DesktopStateError::RootSeedMismatch => "root_seed_mismatch",
            DesktopStateError::DeviceAdminImport => "device_admin_import_failed",
            DesktopStateError::DeviceRevoke => "device_revoke_failed",
            DesktopStateError::DeviceUnlock => "device_unlock_failed",
            DesktopStateError::FriendDecision => "friend_decision_failed",
            DesktopStateError::ProfileTextTooLong => "profile_text_too_long",
            DesktopStateError::ProfileUpdate => "profile_update_failed",
            DesktopStateError::ProfileRefreshPending => "profile_refresh_pending",
            DesktopStateError::InvalidSpaceId => "invalid_space_id",
            DesktopStateError::InvalidSpaceChannelId => "invalid_space_channel_id",
            DesktopStateError::InvalidSpaceCursor => "invalid_space_cursor",
            DesktopStateError::SpacePageLimitInvalid => "space_page_limit_invalid",
            DesktopStateError::SpaceNotFound => "space_not_found",
            DesktopStateError::SpaceChannelNotFound => "space_channel_not_found",
            DesktopStateError::SpaceChannelArchived => "space_channel_archived",
            DesktopStateError::SpaceHistoryUnavailable => "space_history_unavailable",
            DesktopStateError::SpaceAccessDenied => "space_access_denied",
            DesktopStateError::SpaceAdminRequired => "space_admin_required",
            DesktopStateError::SpaceStaleRevision => "space_stale_revision",
            DesktopStateError::SpaceReadCursorUnavailable => "space_read_cursor_unavailable",
            DesktopStateError::SpaceReadConflict => "space_read_conflict",
            DesktopStateError::SpaceAuthorityUnavailable => "space_authority_unavailable",
            DesktopStateError::SpaceMessageAuthority(_) => "space_authority_unavailable",
            DesktopStateError::SpaceMessageDurableMismatch(_) => "space_authority_unavailable",
            DesktopStateError::SpaceProjection
            | DesktopStateError::SpaceDetailProjection(_)
            | DesktopStateError::SpaceListProjection(_)
            | DesktopStateError::SpaceMessageAuthoring(_) => "backend_unavailable",
            DesktopStateError::SpaceIdempotencyEntropyUnavailable => {
                "space_idempotency_entropy_unavailable"
            }
            DesktopStateError::SpaceJoinPolicyMismatch => "space_join_policy_mismatch",
            DesktopStateError::InvalidSpaceMessageId => "invalid_space_message_id",
            DesktopStateError::InvalidSpaceMessage => "space_message_invalid",
            DesktopStateError::SpaceMessageDeleted => "space_message_deleted",
            DesktopStateError::SpaceMessageDeliveryFailed => "space_message_delivery_failed",
            DesktopStateError::SpaceAttachmentSelectionInvalid => {
                "space_attachment_selection_invalid"
            }
            DesktopStateError::SpaceAttachmentSelectionExpired => {
                "space_attachment_selection_expired"
            }
            DesktopStateError::SpaceAttachmentSelectionInUse => "space_attachment_selection_in_use",
            DesktopStateError::SpaceAttachmentSelectionCapacity => {
                "space_attachment_selection_capacity"
            }
            DesktopStateError::SpaceAttachmentPickerUnavailable => {
                "space_attachment_picker_unavailable"
            }
            DesktopStateError::SpaceAttachmentSourceUnavailable => {
                "space_attachment_source_unavailable"
            }
            DesktopStateError::SpaceAttachmentStorageUnavailable => {
                "space_attachment_storage_unavailable"
            }
            DesktopStateError::SpaceAttachmentPreparation => "space_attachment_preparation_failed",
            DesktopStateError::SpaceAttachmentRetryPending => "space_attachment_retry_pending",
            DesktopStateError::SpaceAttachmentRecoveryRequired => {
                "space_attachment_recovery_required"
            }
            DesktopStateError::Scoped(kind) => kind.code(),
        };
        Self { code, diagnostic }
    }
}

#[tauri::command]
pub fn get_app_snapshot(app: AppHandle) -> Result<AppSnapshot, CommandError> {
    match app.try_state::<DesktopState>() {
        Some(state) => state.snapshot().map_err(Into::into),
        None => Err(CommandError {
            code: app
                .try_state::<crate::state::DesktopStartupFailure>()
                .map_or("store_unavailable", |failure| failure.code()),
            diagnostic: None,
        }),
    }
}

#[derive(Debug, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DesktopBuildProvenance {
    source_sha: &'static str,
    worktree_state: &'static str,
    profile: &'static str,
    features: Vec<&'static str>,
    frontend_dist_sha256: &'static str,
}

#[tauri::command]
pub fn get_desktop_build_provenance() -> DesktopBuildProvenance {
    let features = env!("HUB_DESKTOP_BUILD_FEATURES")
        .split(',')
        .filter(|feature| !feature.is_empty())
        .collect();
    DesktopBuildProvenance {
        source_sha: env!("HUB_DESKTOP_BUILD_SOURCE_SHA"),
        worktree_state: env!("HUB_DESKTOP_BUILD_WORKTREE_STATE"),
        profile: env!("HUB_DESKTOP_BUILD_PROFILE"),
        features,
        frontend_dist_sha256: env!("HUB_DESKTOP_BUILD_FRONTEND_DIST_SHA256"),
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountSyncDiagnostic {
    trigger: &'static str,
    report: AccountSyncDiagnosticReport,
    routes: Option<NetworkRouteDiagnostic>,
    device_sync: Vec<DeviceSyncDiagnostic>,
    room_sync: Vec<DeviceSyncDiagnostic>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkRouteDiagnostic {
    delivery_routes: u16,
    room_join_bootstrap_routes: u16,
    direct_only_peers: u16,
    unresolved_delivery_peers: u16,
    manifest_refresh_routes: u16,
    unresolved_manifest_devices: u16,
    account_sync_routes: u16,
    unresolved_account_sync_devices: u16,
    joined_space_peer_routes: u16,
    static_contact_route_candidates: u16,
    static_same_account_device_route_candidates: u16,
}

fn network_route_diagnostic(routes: hub_app::AccountNetworkRouteReport) -> NetworkRouteDiagnostic {
    NetworkRouteDiagnostic {
        delivery_routes: routes.delivery_routes,
        room_join_bootstrap_routes: routes.room_join_bootstrap_routes,
        direct_only_peers: routes.direct_only_peers,
        unresolved_delivery_peers: routes.unresolved_delivery_peers,
        manifest_refresh_routes: routes.manifest_refresh_routes,
        unresolved_manifest_devices: routes.unresolved_manifest_devices,
        account_sync_routes: routes.account_sync_routes,
        unresolved_account_sync_devices: routes.unresolved_account_sync_devices,
        joined_space_peer_routes: routes.joined_space_peer_routes,
        static_contact_route_candidates: routes.static_contact_route_candidates,
        static_same_account_device_route_candidates: routes
            .static_same_account_device_route_candidates,
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpaceNetworkDiagnostic {
    routes: Option<NetworkRouteDiagnostic>,
    delivery: Option<DeliveryRetryDiagnostic>,
    terminal_governance: Option<TerminalGovernanceRetryDiagnostic>,
    room_live: Option<RoomLiveDiagnostic>,
    network_state: &'static str,
    network_failure: Option<&'static str>,
    network_owner: &'static str,
    last_refresh_failure: Option<&'static str>,
    lifecycle: NetworkLifecycleTraceDiagnostic,
    metadata_session: MetadataSessionTraceDiagnostic,
    #[cfg(debug_assertions)]
    space_projection: Option<SpaceProjectionSummaryDiagnostic>,
    account_created_rooms: Option<u16>,
    sibling_recovery_sources: Option<u16>,
    sibling_recovery_candidates: Option<u16>,
    sibling_recovery_failure: Option<&'static str>,
    joined_space_states: Vec<JoinedSpaceStateDiagnostic>,
    target_lifecycle_state: Option<&'static str>,
    target_authority_state: Option<&'static str>,
    target_room_pseudonym: Option<String>,
    room_live_selection_source: &'static str,
    room_live_provider_directory: &'static str,
    room_join_request_route_selection: &'static str,
    sibling_bootstrap: Vec<DeviceSyncDiagnostic>,
    room_sync: Vec<DeviceSyncDiagnostic>,
    friend_packet_rejections: Vec<FriendPacketRejectionDiagnostic>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct NetworkLifecycleTraceDiagnostic {
    capacity: u16,
    dropped: u64,
    first_ambiguous: Option<NetworkLifecycleEventDiagnostic>,
    events: Vec<NetworkLifecycleEventDiagnostic>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct NetworkLifecycleEventDiagnostic {
    event_sequence: u64,
    relative_monotonic_bucket: u64,
    desktop_session_ordinal: u64,
    network_generation: u64,
    transition_id: u64,
    account_state: &'static str,
    owner_before: &'static str,
    operation: &'static str,
    primary_outcome: &'static str,
    cleanup_disposition: &'static str,
    cleanup_writer: &'static str,
    child_runtime: Option<&'static str>,
    join_outcome: &'static str,
    caller_cancelled: bool,
    owner_after: &'static str,
    first_ambiguous: bool,
}

fn network_lifecycle_event_diagnostic(
    event: crate::network::DesktopNetworkLifecycleEvent,
) -> NetworkLifecycleEventDiagnostic {
    NetworkLifecycleEventDiagnostic {
        event_sequence: event.event_sequence,
        relative_monotonic_bucket: event.relative_monotonic_bucket,
        desktop_session_ordinal: event.desktop_session_ordinal,
        network_generation: event.network_generation,
        transition_id: event.transition_id,
        account_state: event.account_state,
        owner_before: event.owner_before,
        operation: event.operation,
        primary_outcome: event.primary_outcome,
        cleanup_disposition: event.cleanup_disposition,
        cleanup_writer: event.cleanup_writer,
        child_runtime: event.child_runtime,
        join_outcome: event.join_outcome,
        caller_cancelled: event.caller_cancelled,
        owner_after: event.owner_after,
        first_ambiguous: event.first_ambiguous,
    }
}

fn network_lifecycle_diagnostic(
    trace: crate::network::DesktopNetworkLifecycleTraceSnapshot,
) -> NetworkLifecycleTraceDiagnostic {
    NetworkLifecycleTraceDiagnostic {
        capacity: trace.capacity,
        dropped: trace.dropped,
        first_ambiguous: trace
            .first_ambiguous
            .map(network_lifecycle_event_diagnostic),
        events: trace
            .events
            .into_iter()
            .map(network_lifecycle_event_diagnostic)
            .collect(),
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct MetadataSessionTraceDiagnostic {
    capacity: u16,
    dropped: String,
    high_water: String,
    events: Vec<MetadataSessionEventDiagnostic>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct MetadataSessionEventDiagnostic {
    event_sequence: String,
    relative_time_bucket: u32,
    client_label: Option<&'static str>,
    room_pseudonym: Option<String>,
    metadata_operation_pseudonym: Option<String>,
    metadata_head_pseudonym: Option<String>,
    channel_metadata_generation_or_revision: Option<String>,
    local_room_revision: Option<String>,
    remote_advertised_room_revision: Option<String>,
    account_manifest_generation: Option<String>,
    canonical_route_generation: Option<String>,
    canonical_route_digest_prefix: Option<String>,
    canonical_route_expiry_bucket: Option<u32>,
    scoped_provider_sequence: Option<String>,
    scoped_route_matches_canonical: Option<bool>,
    lifecycle_state_before: Option<&'static str>,
    lifecycle_transition: Option<&'static str>,
    lifecycle_state_after: Option<&'static str>,
    selection_trigger: Option<&'static str>,
    candidate_count: Option<u16>,
    candidate_disposition: Option<&'static str>,
    selected_candidate_pseudonym: Option<String>,
    worker_state: Option<&'static str>,
    session_state: Option<&'static str>,
    connect_outcome: Option<&'static str>,
    alpn_outcome: Option<&'static str>,
    hub_authorization_outcome: Option<&'static str>,
    authority_conflict_variant: Option<&'static str>,
    joined_lifecycle_attempt_pseudonym: Option<String>,
    room_sync_session_pseudonym: Option<String>,
    invalidation_scope: Option<&'static str>,
    source_invalidation_sequence: Option<String>,
    room_sync_work_id_pseudonym: Option<String>,
    room_sync_trigger: Option<&'static str>,
    room_sync_outcome: Option<&'static str>,
    metadata_head_seen: Option<bool>,
    metadata_change_seen: Option<bool>,
    metadata_commit_outcome: Option<&'static str>,
    projection_invalidation_outcome: Option<&'static str>,
    visible_channel_count: Option<u16>,
}

#[cfg(debug_assertions)]
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct SpaceProjectionSummaryDiagnostic {
    variant_capacity: u16,
    total_attempts: String,
    attempts_saturated: bool,
    first_failure: Option<SpaceProjectionFailureDiagnostic>,
    last_failure: Option<SpaceProjectionFailureDiagnostic>,
    counts_by_closed_variant: Vec<SpaceProjectionCountDiagnostic>,
    last_success_attempt_ordinal: Option<String>,
}

#[cfg(debug_assertions)]
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct SpaceProjectionFailureDiagnostic {
    attempt_ordinal: String,
    relative_time_bucket: u32,
    provenance: &'static str,
    response_built: bool,
    query_exited: bool,
}

#[cfg(debug_assertions)]
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct SpaceProjectionCountDiagnostic {
    provenance: &'static str,
    count: String,
}

#[cfg(debug_assertions)]
fn space_projection_diagnostic(
    snapshot: crate::state::SpaceProjectionDiagnosticSnapshot,
) -> SpaceProjectionSummaryDiagnostic {
    SpaceProjectionSummaryDiagnostic {
        variant_capacity: u16::try_from(crate::state::SPACE_PROJECTION_PROVENANCE_COUNT)
            .expect("Space projection provenance count fits u16"),
        total_attempts: snapshot.total_attempts.to_string(),
        attempts_saturated: snapshot.attempts_saturated,
        first_failure: snapshot
            .first_failure
            .map(space_projection_failure_diagnostic),
        last_failure: snapshot
            .last_failure
            .map(space_projection_failure_diagnostic),
        counts_by_closed_variant: snapshot
            .counts
            .into_iter()
            .map(|entry| SpaceProjectionCountDiagnostic {
                provenance: entry.provenance.code(),
                count: entry.count.to_string(),
            })
            .collect(),
        last_success_attempt_ordinal: snapshot
            .last_success_attempt_ordinal
            .map(|ordinal| ordinal.to_string()),
    }
}

#[cfg(debug_assertions)]
fn space_projection_failure_diagnostic(
    record: crate::state::SpaceProjectionFailureRecord,
) -> SpaceProjectionFailureDiagnostic {
    SpaceProjectionFailureDiagnostic {
        attempt_ordinal: record.attempt_ordinal.to_string(),
        relative_time_bucket: record.relative_time_bucket,
        provenance: record.provenance.code(),
        response_built: record.response_built,
        query_exited: record.query_exited,
    }
}

fn metadata_session_diagnostic(
    trace: hub_app::MetadataSessionCorrelationSnapshot,
) -> MetadataSessionTraceDiagnostic {
    MetadataSessionTraceDiagnostic {
        capacity: trace.capacity,
        dropped: trace.dropped.to_string(),
        high_water: trace.high_water.to_string(),
        events: trace
            .events
            .into_iter()
            .map(metadata_session_event_diagnostic)
            .collect(),
    }
}

fn metadata_session_event_diagnostic(
    event: hub_app::MetadataSessionCorrelationEvent,
) -> MetadataSessionEventDiagnostic {
    MetadataSessionEventDiagnostic {
        event_sequence: event.event_sequence.to_string(),
        relative_time_bucket: event.relative_time_bucket,
        client_label: event.client_label,
        room_pseudonym: encode_metadata_pseudonym(event.room_pseudonym),
        metadata_operation_pseudonym: encode_metadata_pseudonym(event.metadata_operation_pseudonym),
        metadata_head_pseudonym: encode_metadata_pseudonym(event.metadata_head_pseudonym),
        channel_metadata_generation_or_revision: encode_optional_u64(
            event.channel_metadata_generation_or_revision,
        ),
        local_room_revision: encode_optional_u64(event.local_room_revision),
        remote_advertised_room_revision: encode_optional_u64(event.remote_advertised_room_revision),
        account_manifest_generation: encode_optional_u64(event.account_manifest_generation),
        canonical_route_generation: encode_optional_u64(event.canonical_route_generation),
        canonical_route_digest_prefix: event
            .canonical_route_digest_prefix
            .map(|prefix| data_encoding::HEXLOWER.encode(&prefix)),
        canonical_route_expiry_bucket: event.canonical_route_expiry_bucket,
        scoped_provider_sequence: encode_optional_u64(event.scoped_provider_sequence),
        scoped_route_matches_canonical: event.scoped_route_matches_canonical,
        lifecycle_state_before: event.lifecycle_state_before,
        lifecycle_transition: event.lifecycle_transition,
        lifecycle_state_after: event.lifecycle_state_after,
        selection_trigger: event.selection_trigger,
        candidate_count: event.candidate_count,
        candidate_disposition: event.candidate_disposition,
        selected_candidate_pseudonym: encode_metadata_pseudonym(event.selected_candidate_pseudonym),
        worker_state: event.worker_state,
        session_state: event.session_state,
        connect_outcome: event.connect_outcome,
        alpn_outcome: event.alpn_outcome,
        hub_authorization_outcome: event.hub_authorization_outcome,
        authority_conflict_variant: event.authority_conflict_variant,
        joined_lifecycle_attempt_pseudonym: encode_metadata_pseudonym(
            event.joined_lifecycle_attempt_pseudonym,
        ),
        room_sync_session_pseudonym: encode_metadata_pseudonym(event.room_sync_session_pseudonym),
        invalidation_scope: event.invalidation_scope,
        source_invalidation_sequence: encode_optional_u64(event.source_invalidation_sequence),
        room_sync_work_id_pseudonym: encode_metadata_pseudonym(event.room_sync_work_id_pseudonym),
        room_sync_trigger: event.room_sync_trigger,
        room_sync_outcome: event.room_sync_outcome,
        metadata_head_seen: event.metadata_head_seen,
        metadata_change_seen: event.metadata_change_seen,
        metadata_commit_outcome: event.metadata_commit_outcome,
        projection_invalidation_outcome: event.projection_invalidation_outcome,
        visible_channel_count: event.visible_channel_count,
    }
}

fn encode_metadata_pseudonym(
    value: Option<hub_app::MetadataCorrelationPseudonym>,
) -> Option<String> {
    value.map(|value| data_encoding::HEXLOWER.encode(&value.as_bytes()))
}

fn encode_optional_u64(value: Option<u64>) -> Option<String> {
    value.map(|value| value.to_string())
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RoomLiveDiagnostic {
    connected_workers: u32,
    selected_external_peers: u32,
    selected_external_rooms: u32,
    prewarm_rooms_considered: u32,
    prewarm_directory_candidates: u32,
    prewarm_retry_ineligible: u32,
    prewarm_directory_peers: u32,
    prewarm_directory_failures: u32,
    prewarm_directory_failure: Option<RoomLivePrewarmDirectoryFailure>,
    prewarm_dial_ready: u32,
    prewarm_dial_pending: u32,
    prewarm_runs: u32,
    prewarm_targets: u32,
    prewarm_ensure_ok: u32,
    prewarm_ensure_fail: u32,
    prewarm_selection_ok: u32,
    prewarm_selection_fail: u32,
    prewarm_ready: bool,
    renewal_ticks: u32,
    renewal_immediate_runs: u32,
    renewal_eligible_rooms: u32,
    renewal_author_ok: u32,
    renewal_author_fail: u32,
    renewal_enqueue_ok: u32,
    renewal_enqueue_full: u32,
    renewal_enqueue_closed: u32,
    renewal_send_ok: u32,
    renewal_send_no_session: u32,
    renewal_send_target_changed: u32,
    renewal_send_network_fail: u32,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum RoomLivePrewarmDirectoryFailure {
    SnapshotChanged,
    InvalidEvidence,
    ClockOverflow,
    Store,
    Authority,
    AccountAuthority,
    ProviderLocalIdentityUnavailable,
    ProviderInvalidHint,
    ProviderRouteExpired,
    ProviderRouteConflicted,
    ProviderInvalidProviderAddress,
    ProviderInvalidAuthorityAddress,
    ProviderInvalidAuthorityBinding,
    ProviderAmbiguousAuthorityRoute,
    ProviderLifecycleDirectory,
    ProviderLifecycleHealth,
    ProviderLocalDeviceMismatch,
    ProviderLocalDeviceUnauthorized,
    ProviderLocalDeviceRouteEnvelopeUnavailable,
    ProviderClockOverflow,
    ProviderSequenceExhausted,
    ProviderSequenceConflict,
    ProviderDeviceRouteEnvelope,
    ProviderRoomDeviceRoute,
    ProviderSiblingProviderRoute,
    ProviderHintStore,
    ProviderRoomAccountAuthority,
    ProviderAuthority,
    ProviderAccountAuthority,
    ProviderCrypto,
    ProviderStore,
}

fn room_live_prewarm_directory_failure(code: &'static str) -> RoomLivePrewarmDirectoryFailure {
    match code {
        "snapshot_changed" => RoomLivePrewarmDirectoryFailure::SnapshotChanged,
        "invalid_evidence" => RoomLivePrewarmDirectoryFailure::InvalidEvidence,
        "clock_overflow" => RoomLivePrewarmDirectoryFailure::ClockOverflow,
        "store" => RoomLivePrewarmDirectoryFailure::Store,
        "authority" => RoomLivePrewarmDirectoryFailure::Authority,
        "account_authority" => RoomLivePrewarmDirectoryFailure::AccountAuthority,
        "provider_local_identity_unavailable" => {
            RoomLivePrewarmDirectoryFailure::ProviderLocalIdentityUnavailable
        }
        "provider_invalid_hint" => RoomLivePrewarmDirectoryFailure::ProviderInvalidHint,
        "provider_route_expired" => RoomLivePrewarmDirectoryFailure::ProviderRouteExpired,
        "provider_route_conflicted" => RoomLivePrewarmDirectoryFailure::ProviderRouteConflicted,
        "provider_invalid_provider_address" => {
            RoomLivePrewarmDirectoryFailure::ProviderInvalidProviderAddress
        }
        "provider_invalid_authority_address" => {
            RoomLivePrewarmDirectoryFailure::ProviderInvalidAuthorityAddress
        }
        "provider_invalid_authority_binding" => {
            RoomLivePrewarmDirectoryFailure::ProviderInvalidAuthorityBinding
        }
        "provider_ambiguous_authority_route" => {
            RoomLivePrewarmDirectoryFailure::ProviderAmbiguousAuthorityRoute
        }
        "provider_lifecycle_directory" => {
            RoomLivePrewarmDirectoryFailure::ProviderLifecycleDirectory
        }
        "provider_lifecycle_health" => RoomLivePrewarmDirectoryFailure::ProviderLifecycleHealth,
        "provider_local_device_mismatch" => {
            RoomLivePrewarmDirectoryFailure::ProviderLocalDeviceMismatch
        }
        "provider_local_device_unauthorized" => {
            RoomLivePrewarmDirectoryFailure::ProviderLocalDeviceUnauthorized
        }
        "provider_local_device_route_envelope_unavailable" => {
            RoomLivePrewarmDirectoryFailure::ProviderLocalDeviceRouteEnvelopeUnavailable
        }
        "provider_clock_overflow" => RoomLivePrewarmDirectoryFailure::ProviderClockOverflow,
        "provider_sequence_exhausted" => RoomLivePrewarmDirectoryFailure::ProviderSequenceExhausted,
        "provider_sequence_conflict" => RoomLivePrewarmDirectoryFailure::ProviderSequenceConflict,
        "provider_device_route_envelope" => {
            RoomLivePrewarmDirectoryFailure::ProviderDeviceRouteEnvelope
        }
        "provider_room_device_route" => RoomLivePrewarmDirectoryFailure::ProviderRoomDeviceRoute,
        "provider_sibling_provider_route" => {
            RoomLivePrewarmDirectoryFailure::ProviderSiblingProviderRoute
        }
        "provider_hint_store" => RoomLivePrewarmDirectoryFailure::ProviderHintStore,
        "provider_room_account_authority" => {
            RoomLivePrewarmDirectoryFailure::ProviderRoomAccountAuthority
        }
        "provider_authority" => RoomLivePrewarmDirectoryFailure::ProviderAuthority,
        "provider_account_authority" => RoomLivePrewarmDirectoryFailure::ProviderAccountAuthority,
        "provider_crypto" => RoomLivePrewarmDirectoryFailure::ProviderCrypto,
        "provider_store" => RoomLivePrewarmDirectoryFailure::ProviderStore,
        _ => unreachable!("RoomLive prewarm directory failure is a closed enum"),
    }
}

fn room_live_diagnostic(value: hub_app::RoomLiveDiagnosticSnapshot) -> RoomLiveDiagnostic {
    RoomLiveDiagnostic {
        connected_workers: value.connected_workers,
        selected_external_peers: value.selected_external_peers,
        selected_external_rooms: value.selected_external_rooms,
        prewarm_rooms_considered: value.prewarm_rooms_considered,
        prewarm_directory_candidates: value.prewarm_directory_candidates,
        prewarm_retry_ineligible: value.prewarm_retry_ineligible,
        prewarm_directory_peers: value.prewarm_directory_peers,
        prewarm_directory_failures: value.prewarm_directory_failures,
        prewarm_directory_failure: value
            .prewarm_directory_failure
            .map(|failure| room_live_prewarm_directory_failure(failure.as_code())),
        prewarm_dial_ready: value.prewarm_dial_ready,
        prewarm_dial_pending: value.prewarm_dial_pending,
        prewarm_runs: value.prewarm_runs,
        prewarm_targets: value.prewarm_targets,
        prewarm_ensure_ok: value.prewarm_ensure_ok,
        prewarm_ensure_fail: value.prewarm_ensure_fail,
        prewarm_selection_ok: value.prewarm_selection_ok,
        prewarm_selection_fail: value.prewarm_selection_fail,
        prewarm_ready: value.prewarm_ready,
        renewal_ticks: value.renewal_ticks,
        renewal_immediate_runs: value.renewal_immediate_runs,
        renewal_eligible_rooms: value.renewal_eligible_rooms,
        renewal_author_ok: value.renewal_author_ok,
        renewal_author_fail: value.renewal_author_fail,
        renewal_enqueue_ok: value.renewal_enqueue_ok,
        renewal_enqueue_full: value.renewal_enqueue_full,
        renewal_enqueue_closed: value.renewal_enqueue_closed,
        renewal_send_ok: value.renewal_send_ok,
        renewal_send_no_session: value.renewal_send_no_session,
        renewal_send_target_changed: value.renewal_send_target_changed,
        renewal_send_network_fail: value.renewal_send_network_fail,
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FriendPacketRejectionDiagnostic {
    failure_family: &'static str,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryRetryDiagnostic {
    trigger: &'static str,
    routes_considered: u32,
    attempted: u32,
    delivered: u32,
    deferred: u32,
    unsupported: u32,
    mailbox_acknowledged: u32,
    mailbox_failed: u32,
    failed_routes: u32,
    room_invites_planned: u32,
    room_invites_ready: u32,
    room_invites_terminal: u32,
    room_invites_deferred: u32,
    room_invites_attempted: u32,
    room_invites_delivered: u32,
    room_invites_failed: u32,
    room_invites_mailbox_acknowledged: u32,
    room_invites_mailbox_failed: u32,
    room_join_requests_planned: u32,
    room_join_requests_ready: u32,
    room_join_requests_terminal: u32,
    room_join_requests_deferred: u32,
    room_join_requests_attempted: u32,
    room_join_requests_delivered: u32,
    room_join_requests_failed: u32,
    room_join_requests_mailbox_acknowledged: u32,
    room_join_requests_mailbox_failed: u32,
    room_join_grants_planned: u32,
    room_join_grants_ready: u32,
    room_join_grants_terminal: u32,
    room_join_grants_deferred: u32,
    room_join_grants_attempted: u32,
    room_join_grants_delivered: u32,
    room_join_grants_failed: u32,
    room_join_grants_mailbox_acknowledged: u32,
    room_join_grants_mailbox_failed: u32,
    exact_backoff_waiting: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    representative_backoff_lane: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    representative_backoff_attempt_count: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    representative_backoff_deadline: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    representative_failure_lane: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    representative_failure_stage: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    representative_failure_code: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    retained_failure_lane: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    retained_failure_stage: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    retained_failure_code: Option<u16>,
}

fn exact_delivery_lane(lane: hub_app::ExactDeliveryLane) -> &'static str {
    match lane {
        hub_app::ExactDeliveryLane::Generic => "generic",
        hub_app::ExactDeliveryLane::RoomInvite => "room_invite",
        hub_app::ExactDeliveryLane::RoomJoinRequest => "room_join_request",
        hub_app::ExactDeliveryLane::RoomJoinGrant => "room_join_grant",
    }
}

fn exact_delivery_failure_stage(stage: hub_app::ExactDeliveryFailureStage) -> &'static str {
    match stage {
        hub_app::ExactDeliveryFailureStage::RouteAuthority => "route_authority",
        hub_app::ExactDeliveryFailureStage::Connect => "connect",
        hub_app::ExactDeliveryFailureStage::Stream => "stream",
        hub_app::ExactDeliveryFailureStage::Frame => "frame",
        hub_app::ExactDeliveryFailureStage::Resource => "resource",
        hub_app::ExactDeliveryFailureStage::Timeout => "timeout",
        hub_app::ExactDeliveryFailureStage::ReceiptSettlement => "receipt_settlement",
    }
}

fn exact_delivery_deadline(deadline: hub_app::ExactDeliveryDeadlineBucket) -> &'static str {
    match deadline {
        hub_app::ExactDeliveryDeadlineBucket::WithinThirtySeconds => "within_30_seconds",
        hub_app::ExactDeliveryDeadlineBucket::WithinTwoMinutes => "within_2_minutes",
        hub_app::ExactDeliveryDeadlineBucket::WithinFiveMinutes => "within_5_minutes",
        hub_app::ExactDeliveryDeadlineBucket::Later => "later",
    }
}

fn delivery_retry_diagnostic(
    snapshot: hub_app::DeliveryRetryRuntimeSnapshot,
) -> DeliveryRetryDiagnostic {
    let report = snapshot.report;
    let representative_backoff = report.exact.representative_backoff;
    let representative_failure = report.exact.representative_failure;
    let retained_failure = snapshot.retained_exact_failure;
    DeliveryRetryDiagnostic {
        trigger: match snapshot.trigger {
            hub_app::DeliveryRetryTrigger::Startup => "startup",
            hub_app::DeliveryRetryTrigger::Interval => "interval",
            hub_app::DeliveryRetryTrigger::EndpointAddressChanged => "endpoint_address_changed",
            hub_app::DeliveryRetryTrigger::RecoveryCoalesced => "recovery_coalesced",
            hub_app::DeliveryRetryTrigger::Manual => "manual",
        },
        routes_considered: report.routes_considered,
        attempted: report.attempted,
        delivered: report.delivered,
        deferred: report.deferred,
        unsupported: report.unsupported,
        mailbox_acknowledged: report.mailbox_acknowledged,
        mailbox_failed: report.mailbox_failed,
        failed_routes: report.failed_routes,
        room_invites_planned: report.room_invites_planned,
        room_invites_ready: report.room_invites_ready,
        room_invites_terminal: report.room_invites_terminal,
        room_invites_deferred: report.room_invites_deferred,
        room_invites_attempted: report.room_invites_attempted,
        room_invites_delivered: report.room_invites_delivered,
        room_invites_failed: report.room_invites_failed,
        room_invites_mailbox_acknowledged: report.room_invites_mailbox_acknowledged,
        room_invites_mailbox_failed: report.room_invites_mailbox_failed,
        room_join_requests_planned: report.room_join_requests_planned,
        room_join_requests_ready: report.room_join_requests_ready,
        room_join_requests_terminal: report.room_join_requests_terminal,
        room_join_requests_deferred: report.room_join_requests_deferred,
        room_join_requests_attempted: report.room_join_requests_attempted,
        room_join_requests_delivered: report.room_join_requests_delivered,
        room_join_requests_failed: report.room_join_requests_failed,
        room_join_requests_mailbox_acknowledged: report.room_join_requests_mailbox_acknowledged,
        room_join_requests_mailbox_failed: report.room_join_requests_mailbox_failed,
        room_join_grants_planned: report.room_join_grants_planned,
        room_join_grants_ready: report.room_join_grants_ready,
        room_join_grants_terminal: report.room_join_grants_terminal,
        room_join_grants_deferred: report.room_join_grants_deferred,
        room_join_grants_attempted: report.room_join_grants_attempted,
        room_join_grants_delivered: report.room_join_grants_delivered,
        room_join_grants_failed: report.room_join_grants_failed,
        room_join_grants_mailbox_acknowledged: report.room_join_grants_mailbox_acknowledged,
        room_join_grants_mailbox_failed: report.room_join_grants_mailbox_failed,
        exact_backoff_waiting: report.exact.backoff_waiting,
        representative_backoff_lane: representative_backoff
            .map(|value| exact_delivery_lane(value.lane)),
        representative_backoff_attempt_count: representative_backoff
            .map(|value| value.attempt_count),
        representative_backoff_deadline: representative_backoff
            .map(|value| exact_delivery_deadline(value.deadline_bucket)),
        representative_failure_lane: representative_failure
            .map(|value| exact_delivery_lane(value.lane)),
        representative_failure_stage: representative_failure
            .map(|value| exact_delivery_failure_stage(value.stage)),
        representative_failure_code: representative_failure.map(|value| value.code.get()),
        retained_failure_lane: retained_failure.map(|value| exact_delivery_lane(value.lane)),
        retained_failure_stage: retained_failure
            .map(|value| exact_delivery_failure_stage(value.stage)),
        retained_failure_code: retained_failure.map(|value| value.code.get()),
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalGovernanceRetryDiagnostic {
    trigger: &'static str,
    records_considered: u32,
    deferred: u32,
    backoff_waiting: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    representative_backoff_lane: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    representative_backoff_attempt_count: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    representative_backoff_deadline: Option<&'static str>,
    claimed: u32,
    cas_conflicts: u32,
    succeeded: u32,
    failed: u32,
    route_authority_failed: u32,
    connect_failed: u32,
    session_sync_admission_failed: u32,
    receipt_settlement_failed: u32,
    timed_out: u32,
    task_failed: u32,
    outgoing_considered: u32,
    acceptance_considered: u32,
    outgoing_timed_out: u32,
    acceptance_timed_out: u32,
    outgoing_task_failed: u32,
    acceptance_task_failed: u32,
    outgoing_failure_stage: Option<&'static str>,
    outgoing_failure_code: Option<u16>,
    acceptance_failure_stage: Option<&'static str>,
    acceptance_failure_code: Option<u16>,
    runtime_failure_code: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    retained_failure_kind: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    retained_failure_lane: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    retained_failure_stage: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    retained_failure_code: Option<u16>,
    peak_concurrency: u16,
}

#[derive(Default)]
struct TerminalGovernanceRetainedFailureDiagnostic {
    kind: Option<&'static str>,
    lane: Option<&'static str>,
    stage: Option<&'static str>,
    code: Option<u16>,
}

fn terminal_governance_lane(lane: hub_app::RoomTerminalGovernanceRetryLane) -> &'static str {
    match lane {
        hub_app::RoomTerminalGovernanceRetryLane::Outgoing => "outgoing",
        hub_app::RoomTerminalGovernanceRetryLane::Acceptance => "acceptance",
    }
}

fn terminal_governance_deadline(
    deadline: hub_app::RoomTerminalGovernanceRetryDeadlineBucket,
) -> &'static str {
    match deadline {
        hub_app::RoomTerminalGovernanceRetryDeadlineBucket::Within30Seconds => "within_30_seconds",
        hub_app::RoomTerminalGovernanceRetryDeadlineBucket::Within2Minutes => "within_2_minutes",
        hub_app::RoomTerminalGovernanceRetryDeadlineBucket::Within5Minutes => "within_5_minutes",
        hub_app::RoomTerminalGovernanceRetryDeadlineBucket::Later => "later",
    }
}

fn terminal_governance_failure_stage(
    stage: hub_app::RoomTerminalGovernanceRetryFailureStage,
) -> &'static str {
    match stage {
        hub_app::RoomTerminalGovernanceRetryFailureStage::RouteAuthority => "route_authority",
        hub_app::RoomTerminalGovernanceRetryFailureStage::Connect => "connect",
        hub_app::RoomTerminalGovernanceRetryFailureStage::SessionSyncAdmission => {
            "session_sync_admission"
        }
        hub_app::RoomTerminalGovernanceRetryFailureStage::ReceiptSettlement => "receipt_settlement",
    }
}

fn terminal_governance_retained_driver_diagnostic(
    lane: hub_app::RoomTerminalGovernanceRetryLane,
    stage: hub_app::RoomTerminalGovernanceRetryFailureStage,
    code: u16,
) -> TerminalGovernanceRetainedFailureDiagnostic {
    TerminalGovernanceRetainedFailureDiagnostic {
        kind: Some("driver"),
        lane: Some(terminal_governance_lane(lane)),
        stage: Some(terminal_governance_failure_stage(stage)),
        code: Some(code),
    }
}

fn terminal_governance_retained_failure_diagnostic(
    failure: Option<hub_app::RoomTerminalGovernanceRetainedFailure>,
) -> TerminalGovernanceRetainedFailureDiagnostic {
    match failure {
        Some(hub_app::RoomTerminalGovernanceRetainedFailure::Driver { lane, failure }) => {
            terminal_governance_retained_driver_diagnostic(lane, failure.stage, failure.code())
        }
        Some(hub_app::RoomTerminalGovernanceRetainedFailure::TimedOut { lane }) => {
            TerminalGovernanceRetainedFailureDiagnostic {
                kind: Some("timed_out"),
                lane: Some(terminal_governance_lane(lane)),
                ..Default::default()
            }
        }
        Some(hub_app::RoomTerminalGovernanceRetainedFailure::TaskFailed { lane }) => {
            TerminalGovernanceRetainedFailureDiagnostic {
                kind: Some("task_failed"),
                lane: Some(terminal_governance_lane(lane)),
                ..Default::default()
            }
        }
        Some(hub_app::RoomTerminalGovernanceRetainedFailure::Runtime { code }) => {
            TerminalGovernanceRetainedFailureDiagnostic {
                kind: Some("runtime"),
                code: Some(code.get()),
                ..Default::default()
            }
        }
        None => TerminalGovernanceRetainedFailureDiagnostic::default(),
    }
}

fn terminal_governance_diagnostic(
    snapshot: hub_app::RoomTerminalGovernanceRetryRuntimeSnapshot,
) -> TerminalGovernanceRetryDiagnostic {
    let report = snapshot.report;
    let representative_backoff = report.representative_backoff;
    let retained_failure =
        terminal_governance_retained_failure_diagnostic(snapshot.retained_failure);
    TerminalGovernanceRetryDiagnostic {
        trigger: match snapshot.trigger {
            hub_app::RoomTerminalGovernanceRetryTrigger::Startup => "startup",
            hub_app::RoomTerminalGovernanceRetryTrigger::Interval => "interval",
            hub_app::RoomTerminalGovernanceRetryTrigger::Wake => "wake",
            hub_app::RoomTerminalGovernanceRetryTrigger::Manual => "manual",
        },
        records_considered: report.records_considered,
        deferred: report.deferred,
        backoff_waiting: report.backoff_waiting,
        representative_backoff_lane: representative_backoff
            .map(|value| terminal_governance_lane(value.lane)),
        representative_backoff_attempt_count: representative_backoff
            .map(|value| value.attempt_count),
        representative_backoff_deadline: representative_backoff
            .map(|value| terminal_governance_deadline(value.deadline_bucket)),
        claimed: report.claimed,
        cas_conflicts: report.cas_conflicts,
        succeeded: report.succeeded,
        failed: report.failed,
        route_authority_failed: report.route_authority_failed,
        connect_failed: report.connect_failed,
        session_sync_admission_failed: report.session_sync_admission_failed,
        receipt_settlement_failed: report.receipt_settlement_failed,
        timed_out: report.timed_out,
        task_failed: report.task_failed,
        outgoing_considered: report.outgoing_considered,
        acceptance_considered: report.acceptance_considered,
        outgoing_timed_out: report.outgoing_timed_out,
        acceptance_timed_out: report.acceptance_timed_out,
        outgoing_task_failed: report.outgoing_task_failed,
        acceptance_task_failed: report.acceptance_task_failed,
        outgoing_failure_stage: report
            .outgoing_failure_stage
            .map(terminal_governance_failure_stage),
        outgoing_failure_code: report.outgoing_failure_code,
        acceptance_failure_stage: report
            .acceptance_failure_stage
            .map(terminal_governance_failure_stage),
        acceptance_failure_code: report.acceptance_failure_code,
        runtime_failure_code: report.runtime_failure_code,
        retained_failure_kind: retained_failure.kind,
        retained_failure_lane: retained_failure.lane,
        retained_failure_stage: retained_failure.stage,
        retained_failure_code: retained_failure.code,
        peak_concurrency: report.peak_concurrency,
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JoinedSpaceStateDiagnostic {
    state: &'static str,
    authority: &'static str,
    count: u16,
}

#[tauri::command]
pub async fn get_space_network_diagnostic(
    space_id: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<SpaceNetworkDiagnostic, CommandError> {
    let network_diagnostic = state.space_network_diagnostic_snapshot().await;
    let metadata_session =
        metadata_session_diagnostic(state.metadata_session_correlation_snapshot());
    #[cfg(debug_assertions)]
    let space_projection = state
        .space_projection_diagnostic_snapshot()
        .map(space_projection_diagnostic);
    let routes = network_diagnostic.routes.map(network_route_diagnostic);
    let room_sync = state
        .room_sync_diagnostics()
        .await?
        .into_iter()
        .map(sync_diagnostic)
        .collect();
    let sibling_bootstrap = state
        .room_sibling_bootstrap_diagnostics()
        .await?
        .into_iter()
        .map(sync_diagnostic)
        .collect();
    let friend_packet_rejections = state
        .friend_packet_rejection_diagnostics()
        .await?
        .into_iter()
        .filter_map(|record| record.friend_packet_failure)
        .map(|failure| FriendPacketRejectionDiagnostic {
            failure_family: friend_packet_failure_family(failure),
        })
        .collect();
    let last_refresh_failure = network_diagnostic.last_refresh_failure;
    let (network_state, network_failure) = state.network_diagnostic_condition();
    let delivery = network_diagnostic.delivery.map(delivery_retry_diagnostic);
    let terminal_governance = network_diagnostic
        .terminal_governance
        .map(terminal_governance_diagnostic);
    let room_live = network_diagnostic.room_live.map(room_live_diagnostic);
    let recovery = state.sibling_recovery_diagnostic(space_id.as_deref())?;
    Ok(SpaceNetworkDiagnostic {
        routes,
        delivery,
        terminal_governance,
        room_live,
        network_state,
        network_failure,
        network_owner: network_diagnostic.network_owner,
        last_refresh_failure,
        lifecycle: network_lifecycle_diagnostic(network_diagnostic.lifecycle),
        metadata_session,
        #[cfg(debug_assertions)]
        space_projection,
        account_created_rooms: recovery.account_created_rooms,
        sibling_recovery_sources: recovery.sources,
        sibling_recovery_candidates: recovery.candidates,
        sibling_recovery_failure: recovery.failure,
        joined_space_states: recovery
            .joined_space_states
            .into_iter()
            .map(|(state, authority, count)| JoinedSpaceStateDiagnostic {
                state,
                authority,
                count,
            })
            .collect(),
        target_lifecycle_state: recovery.target_lifecycle_state,
        target_authority_state: recovery.target_authority_state,
        target_room_pseudonym: encode_metadata_pseudonym(recovery.target_room_pseudonym),
        room_live_selection_source: "current_room_authority_and_provider_hints",
        room_live_provider_directory: "wired_current_room_provider_book",
        room_join_request_route_selection: "deterministic_known_contact_delivery_route",
        sibling_bootstrap,
        room_sync,
        friend_packet_rejections,
    })
}

const fn friend_packet_failure_family(
    failure: hub_app::LocalDiagnosticFriendPacketFailure,
) -> &'static str {
    match failure {
        hub_app::LocalDiagnosticFriendPacketFailure::Carrier => "carrier",
        hub_app::LocalDiagnosticFriendPacketFailure::ManifestProof => "manifest_proof",
        hub_app::LocalDiagnosticFriendPacketFailure::SenderAuthority => "sender_authority",
        hub_app::LocalDiagnosticFriendPacketFailure::DeviceRoute => "device_route",
        hub_app::LocalDiagnosticFriendPacketFailure::PacketCrypto => "packet_crypto",
        hub_app::LocalDiagnosticFriendPacketFailure::Payload => "payload",
        hub_app::LocalDiagnosticFriendPacketFailure::DurableIngress => "durable_ingress",
        hub_app::LocalDiagnosticFriendPacketFailure::LocalAuthority => "local_authority",
        hub_app::LocalDiagnosticFriendPacketFailure::Receipt => "receipt",
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceSyncDiagnostic {
    occurred_at_ms: u64,
    direction: &'static str,
    outcome: &'static str,
    failure_code: Option<u16>,
    byte_count: u64,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountSyncDiagnosticReport {
    routes_considered: u32,
    succeeded: u32,
    deferred: u32,
    failed: u32,
    documents_processed: u32,
    account_core_applied_changes: u32,
    account_core_sent_bytes: u64,
    account_core_received_bytes: u64,
    local_state_failures: u32,
    route_unavailable_failures: u32,
    peer_authority_failures: u32,
    catalog_failures: u32,
    peer_governance_failures: u32,
    device_sync_failures: u32,
    manifest_refresh_failures: u32,
    runtime_task_failures: u32,
    attempt_timeout_failures: u32,
    last_catalog_failure: Option<&'static str>,
    last_device_sync_failure: Option<&'static str>,
}

#[tauri::command]
pub async fn get_account_sync_diagnostic(
    state: State<'_, DesktopState>,
) -> Result<Option<AccountSyncDiagnostic>, CommandError> {
    let Some(snapshot) = state.account_sync_diagnostic().await else {
        return Ok(None);
    };
    let device_sync = state
        .device_sync_diagnostics()
        .await?
        .into_iter()
        .map(sync_diagnostic)
        .collect();
    let room_sync = state
        .room_sync_diagnostics()
        .await?
        .into_iter()
        .map(sync_diagnostic)
        .collect();
    let report = snapshot.report;
    let routes = state
        .network_route_report()
        .await
        .map(network_route_diagnostic);
    Ok(Some(AccountSyncDiagnostic {
        trigger: match snapshot.trigger {
            hub_app::AccountSyncTrigger::Startup => "startup",
            hub_app::AccountSyncTrigger::AccountMutation => "account_mutation",
            hub_app::AccountSyncTrigger::Interval => "interval",
            hub_app::AccountSyncTrigger::RouteUpsert => "route_upsert",
            hub_app::AccountSyncTrigger::RecoveryCoalesced => "recovery_coalesced",
        },
        room_sync,
        routes,
        report: AccountSyncDiagnosticReport {
            routes_considered: report.routes_considered,
            succeeded: report.succeeded,
            deferred: report.deferred,
            failed: report.failed,
            documents_processed: report.documents_processed,
            account_core_applied_changes: report.account_core_applied_changes,
            account_core_sent_bytes: report.account_core_sent_bytes,
            account_core_received_bytes: report.account_core_received_bytes,
            local_state_failures: report.local_state_failures,
            route_unavailable_failures: report.route_unavailable_failures,
            peer_authority_failures: report.peer_authority_failures,
            catalog_failures: report.catalog_failures,
            peer_governance_failures: report.peer_governance_failures,
            device_sync_failures: report.device_sync_failures,
            manifest_refresh_failures: report.manifest_refresh_failures,
            runtime_task_failures: report.runtime_task_failures,
            attempt_timeout_failures: report.attempt_timeout_failures,
            last_catalog_failure: report.last_catalog_failure,
            last_device_sync_failure: report.last_device_sync_failure.map(
                |failure| match failure {
                    hub_app::AccountDeviceSyncFailure::Connect => "connect",
                    hub_app::AccountDeviceSyncFailure::Stream => "stream",
                    hub_app::AccountDeviceSyncFailure::Frame => "frame",
                    hub_app::AccountDeviceSyncFailure::Wire => "wire",
                    hub_app::AccountDeviceSyncFailure::Document => "document",
                    hub_app::AccountDeviceSyncFailure::Authority => "authority",
                    hub_app::AccountDeviceSyncFailure::CatchUp => "catch_up",
                    hub_app::AccountDeviceSyncFailure::Session => "session",
                    hub_app::AccountDeviceSyncFailure::RelationshipSession(detail) => {
                        detail.relationship_diagnostic_name()
                    }
                    hub_app::AccountDeviceSyncFailure::RelationshipRegistry => {
                        "relationship_registry"
                    }
                    hub_app::AccountDeviceSyncFailure::Store => "store",
                    hub_app::AccountDeviceSyncFailure::AccountViewCheckpoint => {
                        "account_view_checkpoint"
                    }
                    hub_app::AccountDeviceSyncFailure::Rebuild => "rebuild",
                    hub_app::AccountDeviceSyncFailure::UnexpectedDocument => "unexpected_document",
                    hub_app::AccountDeviceSyncFailure::InvalidTarget => "invalid_target",
                    hub_app::AccountDeviceSyncFailure::AuthenticatedEndpointChanged => {
                        "authenticated_endpoint_changed"
                    }
                    hub_app::AccountDeviceSyncFailure::UnexpectedRecordKind => {
                        "unexpected_record_kind"
                    }
                    hub_app::AccountDeviceSyncFailure::RemoteInvalidOpen => "remote_invalid_open",
                    hub_app::AccountDeviceSyncFailure::RemoteUnauthorized => "remote_unauthorized",
                    hub_app::AccountDeviceSyncFailure::RemoteLimitExceeded => {
                        "remote_limit_exceeded"
                    }
                    hub_app::AccountDeviceSyncFailure::RemoteProtocol(detail) => {
                        detail.remote_diagnostic_name()
                    }
                    hub_app::AccountDeviceSyncFailure::RemoteConflict => "remote_conflict",
                    hub_app::AccountDeviceSyncFailure::RemoteInternal => "remote_internal",
                    hub_app::AccountDeviceSyncFailure::ConnectionTimeout => "connection_timeout",
                },
            ),
        },
        device_sync,
    }))
}

fn sync_diagnostic(record: hub_app::LocalDiagnosticRecord) -> DeviceSyncDiagnostic {
    DeviceSyncDiagnostic {
        occurred_at_ms: record.occurred_at_ms,
        direction: match record.observation.direction {
            hub_app::LocalDiagnosticDirection::Inbound => "inbound",
            hub_app::LocalDiagnosticDirection::Outbound => "outbound",
            hub_app::LocalDiagnosticDirection::Internal => "internal",
        },
        outcome: match record.observation.outcome {
            hub_app::LocalDiagnosticOutcome::Connected => "connected",
            hub_app::LocalDiagnosticOutcome::Accepted => "accepted",
            hub_app::LocalDiagnosticOutcome::Rejected => "rejected",
            hub_app::LocalDiagnosticOutcome::Malformed => "malformed",
            hub_app::LocalDiagnosticOutcome::InvalidSignature => "invalid_signature",
            hub_app::LocalDiagnosticOutcome::TimedOut => "timed_out",
            hub_app::LocalDiagnosticOutcome::RateLimited => "rate_limited",
            hub_app::LocalDiagnosticOutcome::RetryScheduled => "retry_scheduled",
            hub_app::LocalDiagnosticOutcome::TransportError => "transport_error",
            hub_app::LocalDiagnosticOutcome::Progress => "progress",
            hub_app::LocalDiagnosticOutcome::Completed => "completed",
            hub_app::LocalDiagnosticOutcome::Cancelled => "cancelled",
            hub_app::LocalDiagnosticOutcome::AuthorityRecoveryRequired => {
                "authority_recovery_required"
            }
            hub_app::LocalDiagnosticOutcome::AuthorityUnavailable => "authority_unavailable",
            hub_app::LocalDiagnosticOutcome::AuthorityConflict => "authority_conflict",
        },
        failure_code: record
            .observation
            .room_sync_failure
            .map(hub_app::LocalDiagnosticRoomSyncFailure::code),
        byte_count: record.observation.byte_count,
    }
}

#[tauri::command(async)]
pub fn create_account(
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> BoxedCommandFuture<'_, AccountBackupResponse> {
    Box::pin(async move {
        let response = state.create_account().await.map_err(CommandError::from)?;
        emit_revision(&app, response.revision());
        crate::spawn_network_start(app);
        Ok(response)
    })
}

#[tauri::command]
pub async fn resume_account_backup(
    state: State<'_, DesktopState>,
) -> Result<AccountBackupResponse, CommandError> {
    state
        .resume_account_backup()
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn confirm_account_backup(
    verification_words: Vec<String>,
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<AppSnapshot, CommandError> {
    let snapshot = state
        .confirm_account_backup(verification_words)
        .await
        .map_err(CommandError::from)?;
    emit_revision(&app, snapshot.revision());
    Ok(snapshot)
}

#[tauri::command(async)]
pub fn import_account(
    words: String,
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> BoxedCommandFuture<'_, AppSnapshot> {
    Box::pin(async move {
        let snapshot = state
            .import_account(words)
            .await
            .map_err(CommandError::from)?;
        emit_revision(&app, snapshot.revision());
        crate::spawn_network_start(app);
        Ok(snapshot)
    })
}

#[tauri::command]
pub async fn enable_device_admin(
    words: String,
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<AppSnapshot, CommandError> {
    let snapshot = state
        .enable_device_admin(words)
        .await
        .map_err(CommandError::from)?;
    emit_revision(&app, snapshot.revision());
    Ok(snapshot)
}

#[tauri::command]
pub async fn start_device_pairing(
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<AppSnapshot, CommandError> {
    let started = match state.prepare_joiner_pairing().await {
        Ok(started) => started,
        Err(error) => {
            emit_revision(&app, state.revision());
            return Err(error.into());
        }
    };
    Ok(spawn_joiner_pairing(app, started))
}

#[tauri::command]
pub async fn resume_device_pairing(
    session_id: String,
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<AppSnapshot, CommandError> {
    let action = match state.prepare_pairing_recovery(&session_id).await {
        Ok(action) => action,
        Err(error) => {
            emit_revision(&app, state.revision());
            return Err(error.into());
        }
    };
    Ok(finish_pairing_action(app, action))
}

#[tauri::command]
pub async fn cancel_device_pairing(
    session_id: String,
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<AppSnapshot, CommandError> {
    let action = state
        .cancel_joiner_pairing(&session_id)
        .await
        .map_err(CommandError::from)?;
    Ok(finish_pairing_action(app, action))
}

fn finish_pairing_action(app: AppHandle, action: JoinerPairingAction) -> AppSnapshot {
    match action {
        JoinerPairingAction::Started(started) => spawn_joiner_pairing(app, started),
        JoinerPairingAction::Snapshot {
            snapshot,
            account_ready,
        } => {
            emit_revision(&app, snapshot.revision());
            if account_ready {
                crate::spawn_network_start(app);
            }
            snapshot
        }
    }
}

fn spawn_joiner_pairing(app: AppHandle, started: StartedJoinerPairing) -> AppSnapshot {
    let StartedJoinerPairing {
        attempt_id,
        attempt,
        cancel,
        task_registration,
        snapshot,
    } = started;
    let task_app = app.clone();
    let progress_app = app.clone();
    let pairing_task = tokio::spawn(async move {
        attempt
            .complete(cancel, move |progress| {
                if let Some(revision) = progress_app
                    .state::<DesktopState>()
                    .update_joiner_pairing_progress(attempt_id, progress)
                {
                    emit_revision(&progress_app, revision);
                }
            })
            .await
    });
    let task = tokio::spawn(async move {
        let result = match pairing_task.await {
            Ok(result) => result,
            Err(_) => Err(JoinerPairingAttemptError::TaskFailed),
        };
        if let Some(completion) = task_app
            .state::<DesktopState>()
            .finish_joiner_pairing(attempt_id, result)
            .await
        {
            emit_revision(&task_app, completion.revision);
            if completion.account_ready {
                crate::spawn_network_start(task_app.clone());
            }
        }
    });
    if let Err(task) = task_registration.send(task) {
        task.abort();
    }
    emit_revision(&app, snapshot.revision());
    snapshot
}

#[tauri::command]
pub async fn ignore_contact(
    peer_account_id: String,
    request_id: String,
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<AppSnapshot, CommandError> {
    let result = state.ignore_contact(peer_account_id, request_id).await;
    match result {
        Ok(snapshot) => {
            emit_revision(&app, snapshot.revision());
            Ok(snapshot)
        }
        Err(error) => {
            emit_revision(&app, state.revision());
            Err(error.into())
        }
    }
}

#[tauri::command]
pub async fn block_contact(
    peer_account_id: String,
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<AppSnapshot, CommandError> {
    let result = state.block_contact(peer_account_id).await;
    match result {
        Ok(snapshot) => {
            emit_revision(&app, snapshot.revision());
            Ok(snapshot)
        }
        Err(error) => {
            emit_revision(&app, state.revision());
            Err(error.into())
        }
    }
}

#[tauri::command]
pub async fn update_profile(
    display_name: String,
    about: String,
    status: String,
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<AppSnapshot, CommandError> {
    let result = state.update_profile(display_name, about, status).await;
    emit_snapshot_result(&app, &state, result)
}

#[tauri::command]
pub async fn approve_pairing(
    pairing_code: String,
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<ApprovedPairingResponse, CommandError> {
    let result = state.approve_pairing(pairing_code).await;
    match result {
        Ok(response) => {
            emit_revision(&app, response.revision());
            Ok(response)
        }
        Err(error) => {
            emit_revision(&app, state.revision());
            Err(error.into())
        }
    }
}

#[tauri::command]
pub async fn prepare_friend_invite(
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<AppSnapshot, CommandError> {
    emit_snapshot_result(&app, &state, state.prepare_friend_invite().await)
}

#[tauri::command]
pub async fn request_friend(
    friend_invite: String,
    display_name: String,
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<FriendControlResponse, CommandError> {
    emit_friend_result(
        &app,
        &state,
        state.request_friend(friend_invite, display_name).await,
    )
}

#[tauri::command]
pub async fn accept_contact(
    request_id: String,
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<FriendControlResponse, CommandError> {
    emit_friend_result(&app, &state, state.accept_contact(request_id).await)
}

#[tauri::command]
pub async fn send_packet(
    peer_account_id: String,
    content_type: String,
    payload: Vec<u8>,
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<PacketDeliveryResponse, CommandError> {
    let result = state
        .send_packet(peer_account_id, content_type, payload)
        .await;
    match result {
        Ok(response) => {
            emit_revision(&app, response.revision());
            Ok(response)
        }
        Err(error) => {
            emit_revision(&app, state.revision());
            Err(error.into())
        }
    }
}

#[tauri::command]
pub async fn get_recent_activity(
    state: State<'_, DesktopState>,
) -> Result<RecentActivityResponse, CommandError> {
    state.recent_activity().await.map_err(Into::into)
}

#[tauri::command]
pub async fn get_spaces_page(
    cursor: Option<String>,
    limit: usize,
    state: State<'_, DesktopState>,
) -> Result<SpacesPageResponse, CommandError> {
    state.spaces_page(cursor, limit).await.map_err(Into::into)
}

#[tauri::command]
pub async fn get_space_detail(
    space_id: String,
    state: State<'_, DesktopState>,
) -> Result<SpaceDetailResponse, CommandError> {
    state.space_detail(space_id).await.map_err(Into::into)
}

#[tauri::command]
pub async fn get_space_messages(
    space_id: String,
    channel_id: String,
    cursor: Option<String>,
    limit: usize,
    state: State<'_, DesktopState>,
) -> Result<SpaceMessagesPageResponse, CommandError> {
    state
        .space_messages(space_id, channel_id, cursor, limit)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn get_incoming_space_invites_page(
    cursor: Option<String>,
    limit: usize,
    state: State<'_, DesktopState>,
) -> Result<IncomingSpaceInvitesPageResponse, CommandError> {
    state
        .incoming_space_invites_page(cursor, limit)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn get_space_approval_join_requests(
    space_id: String,
    cursor: Option<String>,
    limit: usize,
    state: State<'_, DesktopState>,
) -> Result<SpaceApprovalJoinRequestsPageResponse, CommandError> {
    state
        .space_approval_join_requests(space_id, cursor, limit)
        .await
        .map(Into::into)
        .map_err(Into::into)
}

#[tauri::command]
pub async fn get_space_members(
    space_id: String,
    cursor: Option<String>,
    limit: usize,
    state: State<'_, DesktopState>,
) -> Result<SpaceMembersPageResponse, CommandError> {
    state
        .space_members(space_id, cursor, limit)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn send_space_message(
    space_id: String,
    channel_id: String,
    expected_room_revision: String,
    text: Option<String>,
    mentioned_account_ids: Vec<String>,
    attachment_selection: Option<SpaceAttachmentSelectionRefInput>,
    state: State<'_, DesktopState>,
) -> Result<SendSpaceMessageResponse, CommandError> {
    state
        .send_space_message(
            space_id,
            channel_id,
            expected_room_revision,
            text,
            mentioned_account_ids,
            attachment_selection,
        )
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn pick_space_attachments(
    space_id: String,
    channel_id: String,
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<Option<PickSpaceAttachmentsResponse>, CommandError> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        use tauri_plugin_dialog::DialogExt;

        let selected =
            tokio::task::spawn_blocking(move || app.dialog().file().blocking_pick_files())
                .await
                .map_err(|_| {
                    CommandError::from(DesktopStateError::SpaceAttachmentPickerUnavailable)
                })?;
        let Some(selected) = selected else {
            return Ok(None);
        };
        let paths = selected
            .into_iter()
            .map(|path| {
                path.into_path().map_err(|_| {
                    CommandError::from(DesktopStateError::SpaceAttachmentSourceUnavailable)
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        return state
            .register_space_attachment_selection(space_id, channel_id, paths)
            .map(Some)
            .map_err(Into::into);
    }

    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = (space_id, channel_id, app, state);
        Err(DesktopStateError::SpaceAttachmentPickerUnavailable.into())
    }
}

#[tauri::command]
pub fn discard_space_attachment_selection(
    space_id: String,
    channel_id: String,
    selection_token: String,
    state: State<'_, DesktopState>,
) -> Result<DiscardSpaceAttachmentSelectionResponse, CommandError> {
    state
        .discard_space_attachment_selection(space_id, channel_id, selection_token)
        .map_err(Into::into)
}

#[tauri::command]
pub fn remove_space_attachment_selection_file(
    space_id: String,
    channel_id: String,
    selection_token: String,
    attachment_index: u32,
    expected_selection_generation: u32,
    state: State<'_, DesktopState>,
) -> Result<RemoveSpaceAttachmentSelectionFileResponse, CommandError> {
    state
        .remove_space_attachment_selection_file(
            space_id,
            channel_id,
            selection_token,
            attachment_index,
            expected_selection_generation,
        )
        .map(|selection| RemoveSpaceAttachmentSelectionFileResponse { selection })
        .map_err(Into::into)
}

#[tauri::command]
pub async fn get_conversation_page(
    peer_account_id: String,
    before_seq: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<ConversationPageResponse, CommandError> {
    state
        .conversation_page(peer_account_id, before_seq)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn mark_conversation_read(
    peer_account_id: String,
    archive_seq: String,
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<MarkConversationReadResponse, CommandError> {
    let response = state
        .mark_conversation_read(peer_account_id, archive_seq)
        .await
        .map_err(CommandError::from)?;
    emit_revision(&app, response.revision());
    Ok(response)
}

#[tauri::command]
pub async fn clear_conversation_history(
    peer_account_id: String,
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<ClearConversationHistoryResponse, CommandError> {
    let response = state
        .clear_conversation_history(peer_account_id)
        .await
        .map_err(CommandError::from)?;
    emit_revision(&app, response.revision());
    Ok(response)
}

#[tauri::command]
pub async fn get_content_resource_settings(
    state: State<'_, DesktopState>,
) -> Result<ContentResourceSettingsResponse, CommandError> {
    state.content_resource_settings().await.map_err(Into::into)
}

#[tauri::command]
pub async fn update_content_resource_settings(
    settings: ContentResourcePolicyInput,
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<ContentResourceSettingsResponse, CommandError> {
    let result = state.replace_content_resource_settings(settings).await;
    match result {
        Ok(response) => {
            emit_revision(&app, response.revision());
            Ok(response)
        }
        Err(error) => {
            emit_revision(&app, state.revision());
            Err(error.into())
        }
    }
}

#[tauri::command]
pub async fn revoke_device(
    device_id: String,
    device_generation: u32,
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<DeviceRevokeResponse, CommandError> {
    let result = state.revoke_device(device_id, device_generation).await;
    match result {
        Ok(response) => {
            emit_revision(&app, response.revision());
            Ok(response)
        }
        Err(error) => {
            emit_revision(&app, state.revision());
            Err(error.into())
        }
    }
}

#[tauri::command]
pub async fn get_activity_page(
    after: Option<ActivityCursorSnapshot>,
    state: State<'_, DesktopState>,
) -> Result<ActivityPageResponse, CommandError> {
    state.activity_page(after).await.map_err(Into::into)
}

#[tauri::command]
pub async fn retry_delivery(
    peer_account_id: String,
    delivery_id: String,
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<DeliveryActionResponse, CommandError> {
    let result = state.retry_delivery(peer_account_id, delivery_id).await;
    emit_delivery_action_result(&app, &state, result)
}

#[tauri::command]
pub async fn cancel_delivery(
    peer_account_id: String,
    delivery_id: String,
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<DeliveryActionResponse, CommandError> {
    let result = state.cancel_delivery(peer_account_id, delivery_id).await;
    emit_delivery_action_result(&app, &state, result)
}

fn emit_snapshot_result(
    app: &AppHandle,
    state: &DesktopState,
    result: Result<AppSnapshot, DesktopStateError>,
) -> Result<AppSnapshot, CommandError> {
    match result {
        Ok(snapshot) => {
            emit_revision(app, snapshot.revision());
            Ok(snapshot)
        }
        Err(error) => {
            emit_revision(app, state.revision());
            Err(error.into())
        }
    }
}

fn emit_friend_result(
    app: &AppHandle,
    state: &DesktopState,
    result: Result<FriendControlResponse, DesktopStateError>,
) -> Result<FriendControlResponse, CommandError> {
    match result {
        Ok(response) => {
            emit_revision(app, response.revision());
            Ok(response)
        }
        Err(error) => {
            emit_revision(app, state.revision());
            Err(error.into())
        }
    }
}

fn emit_delivery_action_result(
    app: &AppHandle,
    state: &DesktopState,
    result: Result<DeliveryActionResponse, DesktopStateError>,
) -> Result<DeliveryActionResponse, CommandError> {
    match result {
        Ok(response) => {
            emit_revision(app, response.revision());
            Ok(response)
        }
        Err(error) => {
            emit_revision(app, state.revision());
            Err(error.into())
        }
    }
}

pub(crate) fn emit_revision(app: &AppHandle, revision: u64) {
    crate::invalidation::emit_full(app, revision);
}

#[cfg(test)]
mod tests {
    use hub_core::ids::AccountId;
    use std::num::NonZeroU16;

    use super::{
        CommandError, DesktopStateError, FriendPacketRejectionDiagnostic, SpaceApprovalJoinRequest,
        SpaceApprovalJoinRequestAction, SpaceApprovalJoinRequestsPageResponse,
        SpaceNetworkDiagnostic, delivery_retry_diagnostic, get_desktop_build_provenance,
        network_route_diagnostic, terminal_governance_diagnostic,
        terminal_governance_retained_driver_diagnostic,
        terminal_governance_retained_failure_diagnostic,
    };

    #[test]
    fn desktop_build_provenance_is_canonical_and_bounded() {
        let provenance = get_desktop_build_provenance();
        assert_eq!(provenance.source_sha.len(), 40);
        assert!(
            provenance
                .source_sha
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        );
        assert!(!provenance.profile.is_empty());
        assert!(matches!(provenance.worktree_state, "clean" | "dirty"));
        assert!(provenance.features.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(provenance.features.len() <= 2);
        assert!(
            provenance
                .features
                .iter()
                .all(|feature| matches!(*feature, "custom-protocol" | "webdriver"))
        );
        assert_eq!(provenance.frontend_dist_sha256.len(), 64);
        assert!(
            provenance
                .frontend_dist_sha256
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        );
    }
    use hub_app::{
        AccountProjectionError, DeliveryRetryRuntimeReport, DeliveryRetryRuntimeSnapshot,
        DeliveryRetryTrigger, ExactDeliveryBackoff, ExactDeliveryDeadlineBucket,
        ExactDeliveryFailure, ExactDeliveryFailureStage, ExactDeliveryLane,
        ExactDeliveryRetryDiagnostics, RoomTerminalGovernanceRetainedFailure,
        RoomTerminalGovernanceRetryBackoff, RoomTerminalGovernanceRetryDeadlineBucket,
        RoomTerminalGovernanceRetryFailureStage, RoomTerminalGovernanceRetryLane,
        RoomTerminalGovernanceRetryRuntimeReport, RoomTerminalGovernanceRetryRuntimeSnapshot,
        RoomTerminalGovernanceRetryTrigger,
    };

    #[test]
    fn main_capability_keeps_minimal_runtime_permissions() {
        let capability: serde_json::Value =
            serde_json::from_str(include_str!("../capabilities/main.json")).unwrap();
        assert_eq!(
            capability["permissions"],
            serde_json::json!([
                "core:event:allow-listen",
                "core:event:allow-unlisten",
                "core:window:allow-close",
                "core:window:allow-is-visible",
                "deep-link:allow-get-current"
            ])
        );
    }

    #[test]
    fn terminal_governance_diagnostic_serializes_exact_contract() {
        let terminal_governance =
            terminal_governance_diagnostic(RoomTerminalGovernanceRetryRuntimeSnapshot {
                trigger: RoomTerminalGovernanceRetryTrigger::Wake,
                report: RoomTerminalGovernanceRetryRuntimeReport {
                    records_considered: 1,
                    deferred: 2,
                    backoff_waiting: 19,
                    representative_backoff: Some(RoomTerminalGovernanceRetryBackoff {
                        lane: RoomTerminalGovernanceRetryLane::Outgoing,
                        attempt_count: 3,
                        deadline_bucket: RoomTerminalGovernanceRetryDeadlineBucket::Within2Minutes,
                    }),
                    claimed: 3,
                    cas_conflicts: 4,
                    succeeded: 5,
                    failed: 6,
                    route_authority_failed: 7,
                    connect_failed: 8,
                    session_sync_admission_failed: 9,
                    receipt_settlement_failed: 10,
                    timed_out: 11,
                    task_failed: 12,
                    outgoing_timed_out: 13,
                    acceptance_timed_out: 14,
                    outgoing_task_failed: 15,
                    acceptance_task_failed: 16,
                    outgoing_considered: 17,
                    acceptance_considered: 18,
                    outgoing_failure_stage: Some(RoomTerminalGovernanceRetryFailureStage::Connect),
                    outgoing_failure_code: Some(31),
                    acceptance_failure_stage: Some(
                        RoomTerminalGovernanceRetryFailureStage::ReceiptSettlement,
                    ),
                    acceptance_failure_code: Some(41),
                    runtime_failure_code: Some(7),
                    peak_concurrency: 2,
                },
                retained_failure: Some(RoomTerminalGovernanceRetainedFailure::TimedOut {
                    lane: RoomTerminalGovernanceRetryLane::Acceptance,
                }),
            });
        let value = serde_json::to_value(SpaceNetworkDiagnostic {
            routes: None,
            delivery: None,
            terminal_governance: Some(terminal_governance),
            room_live: None,
            network_state: "ready",
            network_failure: None,
            network_owner: "full",
            last_refresh_failure: None,
            lifecycle: super::NetworkLifecycleTraceDiagnostic {
                capacity: 32,
                dropped: 0,
                first_ambiguous: None,
                events: Vec::new(),
            },
            metadata_session: super::MetadataSessionTraceDiagnostic {
                capacity: 128,
                dropped: "0".to_owned(),
                high_water: "0".to_owned(),
                events: Vec::new(),
            },
            #[cfg(debug_assertions)]
            space_projection: None,
            account_created_rooms: None,
            sibling_recovery_sources: None,
            sibling_recovery_candidates: None,
            sibling_recovery_failure: None,
            joined_space_states: Vec::new(),
            target_lifecycle_state: None,
            target_authority_state: None,
            target_room_pseudonym: None,
            room_live_selection_source: "current_room_authority_and_provider_hints",
            room_live_provider_directory: "wired_current_room_provider_book",
            room_join_request_route_selection: "deterministic_known_contact_delivery_route",
            sibling_bootstrap: Vec::new(),
            room_sync: Vec::new(),
            friend_packet_rejections: vec![FriendPacketRejectionDiagnostic {
                failure_family: "sender_authority",
            }],
        })
        .unwrap();

        assert!(value.get("terminal_governance").is_none());
        assert_eq!(
            value["friendPacketRejections"],
            serde_json::json!([{ "failureFamily": "sender_authority" }])
        );
        assert_eq!(
            value["terminalGovernance"],
            serde_json::json!({
                "trigger": "wake",
                "recordsConsidered": 1,
                "deferred": 2,
                "backoffWaiting": 19,
                "representativeBackoffLane": "outgoing",
                "representativeBackoffAttemptCount": 3,
                "representativeBackoffDeadline": "within_2_minutes",
                "claimed": 3,
                "casConflicts": 4,
                "succeeded": 5,
                "failed": 6,
                "routeAuthorityFailed": 7,
                "connectFailed": 8,
                "sessionSyncAdmissionFailed": 9,
                "receiptSettlementFailed": 10,
                "timedOut": 11,
                "taskFailed": 12,
                "outgoingConsidered": 17,
                "acceptanceConsidered": 18,
                "outgoingTimedOut": 13,
                "acceptanceTimedOut": 14,
                "outgoingTaskFailed": 15,
                "acceptanceTaskFailed": 16,
                "outgoingFailureStage": "connect",
                "outgoingFailureCode": 31,
                "acceptanceFailureStage": "receipt_settlement",
                "acceptanceFailureCode": 41,
                "runtimeFailureCode": 7,
                "retainedFailureKind": "timed_out",
                "retainedFailureLane": "acceptance",
                "peakConcurrency": 2
            })
        );

        let absent = serde_json::to_value(terminal_governance_diagnostic(
            RoomTerminalGovernanceRetryRuntimeSnapshot {
                trigger: RoomTerminalGovernanceRetryTrigger::Interval,
                report: RoomTerminalGovernanceRetryRuntimeReport::default(),
                retained_failure: None,
            },
        ))
        .unwrap();
        for field in [
            "representativeBackoffLane",
            "representativeBackoffAttemptCount",
            "representativeBackoffDeadline",
            "retainedFailureKind",
            "retainedFailureLane",
            "retainedFailureStage",
            "retainedFailureCode",
        ] {
            assert!(absent.get(field).is_none(), "unexpected field {field}");
        }
    }

    #[test]
    fn terminal_governance_retained_failure_maps_exact_fields() {
        let assert_fields =
            |value: super::TerminalGovernanceRetainedFailureDiagnostic, kind, lane, stage, code| {
                assert_eq!(value.kind, kind);
                assert_eq!(value.lane, lane);
                assert_eq!(value.stage, stage);
                assert_eq!(value.code, code);
            };

        assert_fields(
            terminal_governance_retained_driver_diagnostic(
                RoomTerminalGovernanceRetryLane::Outgoing,
                RoomTerminalGovernanceRetryFailureStage::Connect,
                31,
            ),
            Some("driver"),
            Some("outgoing"),
            Some("connect"),
            Some(31),
        );
        assert_fields(
            terminal_governance_retained_failure_diagnostic(Some(
                RoomTerminalGovernanceRetainedFailure::TimedOut {
                    lane: RoomTerminalGovernanceRetryLane::Acceptance,
                },
            )),
            Some("timed_out"),
            Some("acceptance"),
            None,
            None,
        );
        assert_fields(
            terminal_governance_retained_failure_diagnostic(Some(
                RoomTerminalGovernanceRetainedFailure::TaskFailed {
                    lane: RoomTerminalGovernanceRetryLane::Outgoing,
                },
            )),
            Some("task_failed"),
            Some("outgoing"),
            None,
            None,
        );
        assert_fields(
            terminal_governance_retained_failure_diagnostic(Some(
                RoomTerminalGovernanceRetainedFailure::Runtime {
                    code: NonZeroU16::new(7).unwrap(),
                },
            )),
            Some("runtime"),
            None,
            None,
            Some(7),
        );
        assert_fields(
            terminal_governance_retained_failure_diagnostic(None),
            None,
            None,
            None,
            None,
        );
    }

    #[test]
    fn room_live_diagnostic_serialization_is_closed_and_redacted() {
        let value = serde_json::to_value(super::room_live_diagnostic(
            hub_app::RoomLiveDiagnosticSnapshot::default(),
        ))
        .unwrap();
        let fields = value.as_object().unwrap();
        assert_eq!(fields.len(), 30);
        assert!(fields.contains_key("connectedWorkers"));
        assert!(fields.contains_key("prewarmReady"));
        assert!(fields.contains_key("prewarmDirectoryFailure"));
        assert!(fields.contains_key("prewarmDirectoryCandidates"));
        assert!(fields.contains_key("prewarmRetryIneligible"));
        assert!(fields.contains_key("renewalSendNetworkFail"));
        assert!(
            fields
                .values()
                .all(|value| value.is_u64() || value.is_boolean() || value.is_null())
        );
    }

    #[test]
    fn metadata_session_diagnostic_serialization_is_bounded_and_redacted() {
        let value = serde_json::to_value(super::metadata_session_diagnostic(
            hub_app::MetadataSessionCorrelationSnapshot {
                capacity: 128,
                dropped: 0,
                high_water: 1,
                events: vec![hub_app::MetadataSessionCorrelationEvent {
                    event_sequence: 1,
                    relative_time_bucket: 2,
                    room_pseudonym: Some(hub_app::MetadataCorrelationPseudonym::from_local_value(
                        "room",
                        b"raw-room-id",
                    )),
                    authority_conflict_variant: Some("peer_stale_room_authority"),
                    joined_lifecycle_attempt_pseudonym: Some(
                        hub_app::MetadataCorrelationPseudonym::from_local_value(
                            "joined-lifecycle-attempt",
                            b"raw-attempt-id",
                        ),
                    ),
                    room_sync_session_pseudonym: Some(
                        hub_app::MetadataCorrelationPseudonym::from_local_value(
                            "room-sync-session",
                            b"raw-session-id",
                        ),
                    ),
                    invalidation_scope: Some("space_authority"),
                    source_invalidation_sequence: Some(9),
                    visible_channel_count: Some(2),
                    ..hub_app::MetadataSessionCorrelationEvent::default()
                }],
            },
        ))
        .unwrap();

        assert_eq!(value["capacity"], 128);
        assert_eq!(value["dropped"], "0");
        assert_eq!(value["highWater"], "1");
        assert_eq!(value["events"][0]["eventSequence"], "1");
        assert_eq!(
            value["events"][0]["roomPseudonym"].as_str().unwrap().len(),
            16
        );
        assert_eq!(
            value["events"][0]["authorityConflictVariant"],
            "peer_stale_room_authority"
        );
        assert_eq!(value["events"][0]["invalidationScope"], "space_authority");
        assert_eq!(value["events"][0]["sourceInvalidationSequence"], "9");
        assert_eq!(
            value["events"][0]["joinedLifecycleAttemptPseudonym"]
                .as_str()
                .unwrap()
                .len(),
            16
        );
        assert_eq!(
            value["events"][0]["roomSyncSessionPseudonym"]
                .as_str()
                .unwrap()
                .len(),
            16
        );
        let encoded = serde_json::to_string(&value).unwrap();
        assert!(!encoded.contains("raw-room-id"));
        assert!(!encoded.contains("raw-attempt-id"));
        assert!(!encoded.contains("raw-session-id"));
        for forbidden in [
            "accountId",
            "deviceId",
            "endpointId",
            "address",
            "path",
            "secret",
        ] {
            assert!(!encoded.contains(forbidden));
        }
    }

    #[test]
    fn space_projection_diagnostic_serialization_is_closed_and_redacted() {
        let first = crate::state::SpaceProjectionFailureRecord {
            attempt_ordinal: 7,
            relative_time_bucket: 3,
            provenance: crate::state::SpaceProjectionProvenance::RoomQueryProjectionChanged,
            response_built: false,
            query_exited: true,
        };
        let snapshot = crate::state::SpaceProjectionDiagnosticSnapshot {
            total_attempts: 9,
            attempts_saturated: false,
            first_failure: Some(first),
            last_failure: Some(first),
            counts: std::array::from_fn(|index| crate::state::SpaceProjectionFailureCount {
                provenance: crate::state::SpaceProjectionProvenance::ALL[index],
                count: u64::from(index == 0),
            }),
            last_success_attempt_ordinal: Some(9),
        };
        let value = serde_json::to_value(super::space_projection_diagnostic(snapshot)).unwrap();
        assert_eq!(
            value["variantCapacity"],
            crate::state::SPACE_PROJECTION_PROVENANCE_COUNT
        );
        assert_eq!(value["totalAttempts"], "9");
        assert_eq!(
            value["firstFailure"]["provenance"],
            "room_query_projection_changed"
        );
        assert_eq!(
            value["countsByClosedVariant"].as_array().unwrap().len(),
            crate::state::SPACE_PROJECTION_PROVENANCE_COUNT
        );
        let encoded = serde_json::to_string(&value).unwrap();
        for forbidden in [
            "accountId",
            "roomId",
            "deviceId",
            "path",
            "address",
            "text",
            "secret",
        ] {
            assert!(!encoded.contains(forbidden));
        }
    }

    #[test]
    fn space_network_diagnostic_uses_closed_route_labels_and_redacts_room_ids() {
        let value = serde_json::to_value(SpaceNetworkDiagnostic {
            routes: Some(network_route_diagnostic(
                hub_app::AccountNetworkRouteReport {
                    delivery_routes: 1,
                    static_contact_route_candidates: 3,
                    static_same_account_device_route_candidates: 2,
                    ..hub_app::AccountNetworkRouteReport::default()
                },
            )),
            delivery: None,
            terminal_governance: None,
            room_live: None,
            network_state: "ready",
            network_failure: None,
            network_owner: "full",
            last_refresh_failure: None,
            lifecycle: super::NetworkLifecycleTraceDiagnostic {
                capacity: 32,
                dropped: 0,
                first_ambiguous: None,
                events: vec![super::NetworkLifecycleEventDiagnostic {
                    event_sequence: 1,
                    relative_monotonic_bucket: 1,
                    desktop_session_ordinal: 2,
                    network_generation: 3,
                    transition_id: 1,
                    account_state: "ready",
                    owner_before: "stopped",
                    operation: "full_start",
                    primary_outcome: "completed",
                    cleanup_disposition: "proven_clean",
                    cleanup_writer: "guard_complete",
                    child_runtime: None,
                    join_outcome: "not_applicable",
                    caller_cancelled: false,
                    owner_after: "full",
                    first_ambiguous: false,
                }],
            },
            metadata_session: super::MetadataSessionTraceDiagnostic {
                capacity: 128,
                dropped: "0".to_owned(),
                high_water: "0".to_owned(),
                events: Vec::new(),
            },
            #[cfg(debug_assertions)]
            space_projection: None,
            account_created_rooms: Some(2),
            sibling_recovery_sources: Some(2),
            sibling_recovery_candidates: Some(3),
            sibling_recovery_failure: None,
            joined_space_states: vec![super::JoinedSpaceStateDiagnostic {
                state: "ready",
                authority: "current",
                count: 2,
            }],
            target_lifecycle_state: Some("ready"),
            target_authority_state: Some("current"),
            target_room_pseudonym: Some("0102030405060708".to_owned()),
            room_live_selection_source: "current_room_authority_and_provider_hints",
            room_live_provider_directory: "wired_current_room_provider_book",
            room_join_request_route_selection: "deterministic_known_contact_delivery_route",
            sibling_bootstrap: Vec::new(),
            room_sync: Vec::new(),
            friend_packet_rejections: Vec::new(),
        })
        .unwrap();

        assert_eq!(
            value["roomLiveSelectionSource"],
            "current_room_authority_and_provider_hints"
        );
        assert_eq!(
            value["roomLiveProviderDirectory"],
            "wired_current_room_provider_book"
        );
        assert_eq!(
            value["roomJoinRequestRouteSelection"],
            "deterministic_known_contact_delivery_route"
        );
        assert_eq!(value["targetLifecycleState"], "ready");
        assert_eq!(value["targetAuthorityState"], "current");
        assert_eq!(value["targetRoomPseudonym"], "0102030405060708");
        assert_eq!(value["routes"]["deliveryRoutes"], 1);
        assert_eq!(value["routes"]["staticContactRouteCandidates"], 3);
        assert_eq!(value["routes"]["staticSameAccountDeviceRouteCandidates"], 2);
        assert!(value["routes"].get("roomLiveContactRoutes").is_none());
        assert!(
            value["routes"]
                .get("roomJoinRequestReceiverRoutes")
                .is_none()
        );
        assert_eq!(
            value["joinedSpaceStates"],
            serde_json::json!([{ "state": "ready", "authority": "current", "count": 2 }])
        );
        assert!(value["joinedSpaceStates"][0].get("roomId").is_none());
        assert_eq!(value["lifecycle"]["events"][0]["operation"], "full_start");
        let encoded = serde_json::to_string(&value).unwrap();
        for forbidden in [
            "accountId",
            "deviceId",
            "endpointId",
            "directAddress",
            "relayUrl",
            "path",
            "secret",
        ] {
            assert!(
                !encoded.contains(forbidden),
                "network lifecycle diagnostic exposed forbidden field {forbidden}"
            );
        }
    }

    #[test]
    fn space_list_projection_error_serializes_exact_diagnostic() {
        assert_eq!(
            serde_json::to_value(CommandError::from(DesktopStateError::SpaceListProjection(
                crate::state::SpaceProjectionProvenance::RoomQueryProjectionChanged,
            ),))
            .unwrap(),
            serde_json::json!({
                "code": "backend_unavailable",
                "diagnostic": "room_query_projection_changed",
            })
        );
    }

    #[test]
    fn delivery_retry_diagnostic_serializes_exact_delivery_contract() {
        let diagnostic = delivery_retry_diagnostic(DeliveryRetryRuntimeSnapshot {
            trigger: DeliveryRetryTrigger::RecoveryCoalesced,
            report: DeliveryRetryRuntimeReport {
                exact: ExactDeliveryRetryDiagnostics {
                    backoff_waiting: 1,
                    representative_backoff: Some(ExactDeliveryBackoff {
                        lane: ExactDeliveryLane::RoomJoinRequest,
                        attempt_count: 2,
                        deadline_bucket: ExactDeliveryDeadlineBucket::WithinTwoMinutes,
                    }),
                    representative_failure: Some(ExactDeliveryFailure {
                        lane: ExactDeliveryLane::RoomInvite,
                        stage: ExactDeliveryFailureStage::Connect,
                        code: NonZeroU16::new(31).unwrap(),
                    }),
                },
                ..DeliveryRetryRuntimeReport::default()
            },
            retained_exact_failure: Some(ExactDeliveryFailure {
                lane: ExactDeliveryLane::RoomJoinGrant,
                stage: ExactDeliveryFailureStage::ReceiptSettlement,
                code: NonZeroU16::new(41).unwrap(),
            }),
        });

        let value = serde_json::to_value(diagnostic).unwrap();
        let expected = [
            ("trigger", serde_json::json!("recovery_coalesced")),
            ("exactBackoffWaiting", serde_json::json!(1)),
            (
                "representativeBackoffLane",
                serde_json::json!("room_join_request"),
            ),
            ("representativeBackoffAttemptCount", serde_json::json!(2)),
            (
                "representativeBackoffDeadline",
                serde_json::json!("within_2_minutes"),
            ),
            (
                "representativeFailureLane",
                serde_json::json!("room_invite"),
            ),
            ("representativeFailureStage", serde_json::json!("connect")),
            ("representativeFailureCode", serde_json::json!(31)),
            ("retainedFailureLane", serde_json::json!("room_join_grant")),
            (
                "retainedFailureStage",
                serde_json::json!("receipt_settlement"),
            ),
            ("retainedFailureCode", serde_json::json!(41)),
        ];
        for (field, expected) in expected {
            assert_eq!(
                value.get(field),
                Some(&expected),
                "unexpected field {field}"
            );
        }

        let empty = serde_json::to_value(delivery_retry_diagnostic(DeliveryRetryRuntimeSnapshot {
            trigger: DeliveryRetryTrigger::Interval,
            report: DeliveryRetryRuntimeReport::default(),
            retained_exact_failure: None,
        }))
        .unwrap();
        for absent in [
            "representativeBackoffLane",
            "representativeBackoffAttemptCount",
            "representativeBackoffDeadline",
            "representativeFailureLane",
            "representativeFailureStage",
            "representativeFailureCode",
            "retainedFailureLane",
            "retainedFailureStage",
            "retainedFailureCode",
        ] {
            assert!(empty.get(absent).is_none(), "unexpected field {absent}");
        }
    }

    #[test]
    fn space_errors_serialize_to_stable_codes() {
        let cases = [
            (DesktopStateError::InvalidSpaceId, "invalid_space_id"),
            (
                DesktopStateError::InvalidSpaceChannelId,
                "invalid_space_channel_id",
            ),
            (
                DesktopStateError::InvalidSpaceCursor,
                "invalid_space_cursor",
            ),
            (
                DesktopStateError::SpacePageLimitInvalid,
                "space_page_limit_invalid",
            ),
            (DesktopStateError::SpaceNotFound, "space_not_found"),
            (
                DesktopStateError::SpaceChannelNotFound,
                "space_channel_not_found",
            ),
            (
                DesktopStateError::SpaceChannelArchived,
                "space_channel_archived",
            ),
            (
                DesktopStateError::SpaceHistoryUnavailable,
                "space_history_unavailable",
            ),
            (DesktopStateError::SpaceAccessDenied, "space_access_denied"),
            (
                DesktopStateError::SpaceAdminRequired,
                "space_admin_required",
            ),
            (
                DesktopStateError::SpaceStaleRevision,
                "space_stale_revision",
            ),
            (
                DesktopStateError::SpaceReadCursorUnavailable,
                "space_read_cursor_unavailable",
            ),
            (DesktopStateError::SpaceReadConflict, "space_read_conflict"),
            (
                DesktopStateError::SpaceAuthorityUnavailable,
                "space_authority_unavailable",
            ),
            (
                DesktopStateError::InvalidSpaceMessageId,
                "invalid_space_message_id",
            ),
            (
                DesktopStateError::InvalidSpaceMessage,
                "space_message_invalid",
            ),
            (
                DesktopStateError::SpaceMessageDeleted,
                "space_message_deleted",
            ),
            (
                DesktopStateError::SpaceMessageDeliveryFailed,
                "space_message_delivery_failed",
            ),
            (
                DesktopStateError::SpaceAttachmentSelectionInUse,
                "space_attachment_selection_in_use",
            ),
            (DesktopStateError::SpaceProjection, "backend_unavailable"),
            (
                DesktopStateError::SpaceIdempotencyEntropyUnavailable,
                "space_idempotency_entropy_unavailable",
            ),
            (
                DesktopStateError::PlatformVaultUnavailable,
                "platform_vault_unavailable",
            ),
            (
                DesktopStateError::PlatformVaultAccessFailed,
                "platform_vault_access_failed",
            ),
        ];
        for (error, code) in cases {
            assert_eq!(
                serde_json::to_value(CommandError::from(error)).unwrap(),
                serde_json::json!({ "code": code })
            );
        }
    }

    /// ADR 0055 plan slice S7b1a: every `scoped_`-prefixed error code is
    /// distinct and carries the shared prefix.
    #[test]
    fn scoped_error_codes_are_distinct_and_prefixed() {
        use crate::state::ScopedErrorKind;

        let codes = [
            ScopedErrorKind::InvalidInput.code(),
            ScopedErrorKind::NotMember.code(),
            ScopedErrorKind::NoChannelAccess.code(),
            ScopedErrorKind::NotFound.code(),
            ScopedErrorKind::Rejected.code(),
            ScopedErrorKind::NetworkUnavailable.code(),
            ScopedErrorKind::StorageUnavailable.code(),
            ScopedErrorKind::Internal.code(),
        ];
        for code in codes {
            assert!(
                code.starts_with("scoped_"),
                "scoped error code must be scoped_-prefixed: {code}"
            );
        }
        let mut sorted = codes.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(
            sorted.len(),
            codes.len(),
            "scoped error codes must be pairwise distinct"
        );
    }

    #[test]
    fn space_message_authoring_error_serializes_redacted_diagnostic() {
        let value = serde_json::to_value(CommandError::from(
            DesktopStateError::SpaceMessageAuthoring(Box::new(
                hub_app::RoomMessageAuthoringError::NoActiveSegment,
            )),
        ))
        .unwrap();
        assert_eq!(value["code"], "backend_unavailable");
        assert_eq!(value["diagnostic"], "no_active_segment");
        assert_eq!(value.as_object().unwrap().len(), 2);
    }

    #[test]
    fn space_message_authority_error_keeps_public_code_and_closed_diagnostic() {
        let value = serde_json::to_value(CommandError::from(
            DesktopStateError::SpaceMessageAuthority(Box::new(
                hub_app::sync::RoomAuthorityRegistryError::RoomInstalling,
            )),
        ))
        .unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "code": "space_authority_unavailable",
                "diagnostic": "authority_room_installing",
            })
        );
    }

    #[test]
    fn space_message_durable_mismatch_reports_only_closed_post_state() {
        let value = serde_json::to_value(CommandError::from(
            DesktopStateError::SpaceMessageDurableMismatch(
                crate::state::SpaceMessageDurableMismatchState::Quarantined,
            ),
        ))
        .unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "code": "space_authority_unavailable",
                "diagnostic": "authority_durable_mismatch_quarantined",
            })
        );
    }

    #[test]
    fn room_authority_projection_diagnostics_are_exact_and_closed() {
        use hub_app::sync::RoomAuthorityRegistryError as Error;
        for (error, expected) in [
            (
                Error::ProjectionIndexAmbiguous,
                "authority_projection_index_ambiguous",
            ),
            (
                Error::ProjectionCandidateIndexInvalid,
                "authority_projection_candidate_index_invalid",
            ),
            (
                Error::ProjectionChannelIndexMissing,
                "authority_projection_channel_index_missing",
            ),
            (
                Error::ProjectionTransitionInvalid,
                "authority_projection_transition_invalid",
            ),
            (
                Error::ProjectionSegmentNotActive,
                "authority_projection_segment_not_active",
            ),
            (
                Error::ProjectionSegmentCoreHeadsMismatch,
                "authority_projection_segment_core_heads_mismatch",
            ),
            (
                Error::ProjectionSegmentPriorLanesMismatch,
                "authority_projection_segment_prior_lanes_mismatch",
            ),
            (
                Error::ProjectionSegmentBaseLanesMismatch,
                "authority_projection_segment_base_lanes_mismatch",
            ),
            (
                Error::ProjectionSegmentNextLanesMismatch,
                "authority_projection_segment_next_lanes_mismatch",
            ),
            (
                Error::ProjectionSegmentMaterializationMismatch,
                "authority_projection_segment_materialization_mismatch",
            ),
        ] {
            assert_eq!(super::room_authority_diagnostic(&error), expected);
        }
    }

    #[test]
    fn space_message_admission_families_serialize_exact_diagnostics() {
        for (error, diagnostic) in [
            (
                hub_app::sync::RoomDocumentAdmissionError::AccountAuthorityUnavailable(
                    AccountId::from_bytes([0x41; 32]),
                ),
                "admission_account_authority",
            ),
            (
                hub_app::sync::RoomDocumentAdmissionError::StaleRoomAuthority,
                "admission_current_authority",
            ),
            (
                hub_app::sync::RoomDocumentAdmissionError::GovernanceStore(
                    hub_store::GovernanceStoreError::InvalidOperation,
                ),
                "admission_frontier",
            ),
            (
                hub_app::sync::RoomDocumentAdmissionError::SnapshotScopeMismatch,
                "admission",
            ),
        ] {
            let value = serde_json::to_value(CommandError::from(
                DesktopStateError::SpaceMessageAuthoring(Box::new(
                    hub_app::RoomMessageAuthoringError::Admission(Box::new(error)),
                )),
            ))
            .unwrap();
            assert_eq!(
                value,
                serde_json::json!({
                    "code": "backend_unavailable",
                    "diagnostic": diagnostic,
                })
            );
        }
    }

    #[test]
    fn space_projection_public_error_shape_is_unchanged() {
        assert_eq!(
            serde_json::to_value(CommandError::from(DesktopStateError::SpaceProjection)).unwrap(),
            serde_json::json!({ "code": "backend_unavailable" })
        );
    }

    #[test]
    fn space_detail_projection_error_serializes_exact_diagnostic() {
        assert_eq!(
            serde_json::to_value(CommandError::from(
                DesktopStateError::SpaceDetailProjection(
                    crate::state::SpaceProjectionProvenance::RoomQueryRuntime,
                ),
            ))
            .unwrap(),
            serde_json::json!({
                "code": "backend_unavailable",
                "diagnostic": "room_query_runtime",
            })
        );
    }

    #[test]
    fn approval_join_request_query_dto_serializes_only_safe_bounded_fields() {
        let value = serde_json::to_value(SpaceApprovalJoinRequestsPageResponse {
            revision: u64::MAX.to_string(),
            account_id: "11".repeat(32),
            space_id: "22".repeat(32),
            space_revision: "9007199254740993".into(),
            pending_count: "1".into(),
            intake_epoch: "9007199254740994".into(),
            records: vec![SpaceApprovalJoinRequest {
                request_digest: "33".repeat(32),
                requester_account_id: "44".repeat(32),
                requested_at_ms: "9007199254740995".into(),
                expires_at_ms: "9007199254740996".into(),
                allowed_actions: vec![
                    SpaceApprovalJoinRequestAction::Accept,
                    SpaceApprovalJoinRequestAction::Deny,
                ],
            }],
            next_cursor: Some(format!("0108{}", "55".repeat(144))),
        })
        .unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "revision": "18446744073709551615",
                "accountId": "11".repeat(32),
                "spaceId": "22".repeat(32),
                "spaceRevision": "9007199254740993",
                "pendingCount": "1",
                "intakeEpoch": "9007199254740994",
                "records": [{
                    "requestDigest": "33".repeat(32),
                    "requesterAccountId": "44".repeat(32),
                    "requestedAtMs": "9007199254740995",
                    "expiresAtMs": "9007199254740996",
                    "allowedActions": ["accept", "deny"]
                }],
                "nextCursor": format!("0108{}", "55".repeat(144))
            })
        );
        for absent in [
            "bearer",
            "proof",
            "endpoint",
            "deviceId",
            "projectionDigest",
        ] {
            assert!(value.get(absent).is_none(), "unexpected field {absent}");
            assert!(
                value["records"][0].get(absent).is_none(),
                "unexpected field {absent}"
            );
        }
    }

    #[test]
    fn account_projection_error_keeps_safe_cause_and_stable_public_code() {
        let error = DesktopStateError::AccountProjection(Box::new(
            AccountProjectionError::ProjectionSourceMismatch,
        ));
        assert_eq!(
            error.account_projection_diagnostic().unwrap().code(),
            "projection_source_mismatch"
        );
        assert_eq!(
            serde_json::to_value(CommandError::from(error)).unwrap(),
            serde_json::json!({ "code": "account_projection_failed" })
        );
    }
}
