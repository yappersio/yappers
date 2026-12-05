//! The refusal every command and the headless server answer with: a stable code, and for some
//! codes the entry or time they name. Moved out of `commands` so builds without the app (the
//! headless server) share it.
use crate::state::DesktopStateError;
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct CommandError {
    code: &'static str,
    /// The refused entry of a list input, for the codes that name one: a
    /// relay URL's position (plan slice N1).
    #[serde(skip_serializing_if = "Option::is_none")]
    entry: Option<usize>,
    /// When the next app password entry is allowed, for the codes that name
    /// it (test round 1, T30).
    #[serde(rename = "retryAtMs", skip_serializing_if = "Option::is_none")]
    retry_at_ms: Option<u64>,
    /// How long until the next soundboard play is allowed, for
    /// `soundboard_rate_limited`.
    #[serde(rename = "retryAfterMs", skip_serializing_if = "Option::is_none")]
    retry_after_ms: Option<u64>,
}

impl CommandError {
    /// A refusal that carries only its code.
    pub(crate) const fn from_code(code: &'static str) -> Self {
        Self {
            code,
            entry: None,
            retry_at_ms: None,
            retry_after_ms: None,
        }
    }

    /// The refusal's code.
    pub(crate) const fn code(&self) -> &'static str {
        self.code
    }
}

impl From<DesktopStateError> for CommandError {
    fn from(error: DesktopStateError) -> Self {
        if let Some(diagnostic) = error.account_projection_diagnostic() {
            eprintln!(
                "Hub desktop projection failed: code=account_projection_failed cause={}",
                diagnostic.code()
            );
        }
        let entry = match &error {
            DesktopStateError::RelayUrlsInvalid(error) => error.index(),
            DesktopStateError::ServerLinkRelayUnreachable { index }
            | DesktopStateError::RelayUnreachable { index } => Some(*index),
            _ => None,
        };
        let retry_at_ms = match &error {
            DesktopStateError::AppLock(kind) => kind.retry_at_ms(),
            _ => None,
        };
        let retry_after_ms = match &error {
            DesktopStateError::SoundboardRateLimited { retry_after_ms } => Some(*retry_after_ms),
            _ => None,
        };
        let code = match error {
            DesktopStateError::StateUnavailable => "state_unavailable",
            DesktopStateError::GifProviderUnavailable => "gif_provider_unavailable",
            DesktopStateError::GifProviderInvalid => "gif_provider_invalid",
            DesktopStateError::ConnectionPrivacyUnavailable => "connection_privacy_unavailable",
            DesktopStateError::ConnectionPrivacyRestart => "connection_privacy_restart",
            DesktopStateError::LinkPreviewsUnavailable => "link_previews_unavailable",
            DesktopStateError::PushSettingsUnavailable => "push_settings_unavailable",
            DesktopStateError::InvalidPushToken => "invalid_push_token",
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
            DesktopStateError::InvalidAccountId => "invalid_account_id",
            DesktopStateError::InvalidRequestId => "invalid_request_id",
            DesktopStateError::DmHistoryShare(code) => code,
            DesktopStateError::InvalidDeliveryId => "invalid_delivery_id",
            DesktopStateError::InvalidArchiveSequence => "invalid_archive_sequence",
            DesktopStateError::InvalidPairingCode => "invalid_pairing_code",
            DesktopStateError::PairingCodeTooLong => "pairing_code_too_long",
            DesktopStateError::PairingUnavailable => "pairing_unavailable",
            DesktopStateError::PairingApproval => "pairing_approval_failed",
            DesktopStateError::PairingCodeExpired => "pairing_code_expired",
            DesktopStateError::PairingDeviceUnreachable => "pairing_device_unreachable",
            DesktopStateError::PairingClockSkew => "pairing_clock_skew",
            DesktopStateError::PairingInvitationExpired => "pairing_invitation_expired",
            DesktopStateError::PairingCancelled => "pairing_cancelled",
            DesktopStateError::PairingShortCodeNotFound => "pairing_short_code_not_found",
            DesktopStateError::PairingShortCodeRateLimited => "pairing_short_code_rate_limited",
            DesktopStateError::PairingWordsMismatch => "pairing_words_mismatch",
            DesktopStateError::PairingWordsRejected => "pairing_words_rejected",
            DesktopStateError::PairingWordsTimedOut => "pairing_words_timed_out",
            DesktopStateError::PairingCodeUsed => "pairing_code_used",
            DesktopStateError::PairingJoinerKeystore => "pairing_joiner_keystore_unavailable",
            DesktopStateError::PairingCodeForNewDevice => "pairing_code_for_new_device",
            DesktopStateError::PairingCodeForExistingDevice => "pairing_code_for_existing_device",
            DesktopStateError::PairingDeviceLimit => "pairing_device_limit",
            DesktopStateError::PairingInProgress => "pairing_in_progress",
            DesktopStateError::PairingNotActive => "pairing_not_active",
            DesktopStateError::PairingStart => "pairing_start_failed",
            DesktopStateError::PairingNetworkNotReady => "pairing_network_not_ready",
            DesktopStateError::PairingRecovery => "pairing_recovery_required",
            DesktopStateError::FriendInviteTooLong => "friend_invite_too_long",
            DesktopStateError::InvalidFriendInvite => "invalid_friend_invite",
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
            DesktopStateError::FriendRequestNotSynced => "friend_request_not_synced",
            DesktopStateError::FriendLimitReached => "friend_limit_reached",
            DesktopStateError::FriendAlreadyFriends => "friend_already_friends",
            DesktopStateError::FriendRouteUnavailable => "friend_route_unavailable",
            DesktopStateError::ContentTypeTooLong => "content_type_too_long",
            DesktopStateError::InvalidContentType => "invalid_content_type",
            DesktopStateError::PacketPayloadTooLarge => "packet_payload_too_large",
            DesktopStateError::InvalidSendRequest => "invalid_send_request",
            DesktopStateError::PendingSendsFull => "pending_sends_full",
            DesktopStateError::PendingSendStorage => "pending_send_storage_failed",
            DesktopStateError::SendRequestMismatch => "send_request_mismatch",
            DesktopStateError::PacketNetworkUnavailable => "packet_network_unavailable",
            DesktopStateError::PacketDelivery => "packet_delivery_failed",
            DesktopStateError::ActivityProjection => "activity_projection_failed",
            DesktopStateError::MessageHistory => "message_history_failed",
            DesktopStateError::DirectMessageReplyOutsideConversation => {
                "direct_message_reply_outside_conversation"
            }
            DesktopStateError::GifInvalid => "gif_invalid",
            DesktopStateError::DirectMessageChangeUnavailable => {
                "direct_message_change_unavailable"
            }
            DesktopStateError::DirectMessageEditEmpty => "direct_message_edit_empty",
            DesktopStateError::DirectMessageReactionUnavailable => {
                "direct_message_reaction_unavailable"
            }
            DesktopStateError::DirectMessageReactionAtCapacity => {
                "direct_message_reaction_at_capacity"
            }
            DesktopStateError::PollMessageNotEditable => "poll_message_not_editable",
            DesktopStateError::PollNotFound => "poll_not_found",
            DesktopStateError::PollClosed => "poll_closed",
            DesktopStateError::PollAlreadyEnded => "poll_already_ended",
            DesktopStateError::PollNotAuthor => "poll_not_author",
            DesktopStateError::PollInvalidChoices => "poll_invalid_choices",
            DesktopStateError::PollSetupFailed => "poll_setup_failed",
            DesktopStateError::DmPinTargetMissing => "dm_pin_target_missing",
            DesktopStateError::ContentResourcePolicy => "content_resource_policy_failed",
            DesktopStateError::ContentResourcePolicyStale => "content_resource_policy_stale",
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
            DesktopStateError::DeviceNotRevoked => "device_not_revoked",
            DesktopStateError::RootSeedMismatch => "root_seed_mismatch",
            DesktopStateError::DeviceAdminImport => "device_admin_import_failed",
            DesktopStateError::DeviceRevoke => "device_revoke_failed",
            DesktopStateError::DeviceUnlock => "device_unlock_failed",
            DesktopStateError::DeviceCleanupNotRemoved => "device_cleanup_not_removed",
            DesktopStateError::FriendDecision => "friend_decision_failed",
            DesktopStateError::ContactNotBlocked => "contact_not_blocked",
            DesktopStateError::ContactNotFriend => "contact_not_friend",
            DesktopStateError::CodeMalformed => "code_malformed",
            DesktopStateError::CodeUnsupported => "code_unsupported",
            DesktopStateError::CodeNotFound => "code_not_found",
            DesktopStateError::CodeExpired => "code_expired",
            DesktopStateError::CodeUnreachable => "code_unreachable",
            DesktopStateError::CodeWrongKind => "code_wrong_kind",
            DesktopStateError::CodeTargetChanged => "code_target_changed",
            DesktopStateError::BotAddUnavailable => "bot_add_unavailable",
            DesktopStateError::BotAddInvalidMode => "bot_add_invalid_mode",
            DesktopStateError::BotAddPendingApproval => "bot_add_pending_approval",
            DesktopStateError::SpaceCodesFull => "space_codes_full",
            DesktopStateError::MemberFriendCodeUnavailable => "member_friend_code_unavailable",
            DesktopStateError::MemberUnreachable => "member_unreachable",
            DesktopStateError::MemberInviteTimedOut => "member_invite_timeout",
            DesktopStateError::MemberRefusesFriendRequests => "member_friend_requests_refused",
            DesktopStateError::MemberInviteBusy => "member_invite_busy",
            DesktopStateError::FriendRequestOnProbation => "friend_request_on_probation",
            DesktopStateError::FriendRequestSettingUnavailable => {
                "friend_request_setting_unavailable"
            }
            DesktopStateError::ShortCodeFailed => "short_code_failed",
            DesktopStateError::ProfileTextTooLong => "profile_text_too_long",
            DesktopStateError::ProfileUpdate => "profile_update_failed",
            DesktopStateError::ProfileRefreshPending => "profile_refresh_pending",
            DesktopStateError::ProfileAvatarInvalid(error) => profile_avatar_code(error),
            DesktopStateError::ProfileAvatarUnavailable => "profile_avatar_unavailable",
            DesktopStateError::ProfileBannerInvalid => "profile_banner_invalid",
            DesktopStateError::InvalidSpaceId => "invalid_space_id",
            DesktopStateError::InvalidSpaceChannelId => "invalid_space_channel_id",
            DesktopStateError::SpaceAuthorityUnavailable => "space_authority_unavailable",
            DesktopStateError::SpaceAttachmentSelectionInvalid => {
                "space_attachment_selection_invalid"
            }
            DesktopStateError::AttachmentMetadataUnremovable => "attachment_metadata_unremovable",
            DesktopStateError::SpaceAttachmentSelectionExpired => {
                "space_attachment_selection_expired"
            }
            DesktopStateError::SpaceAttachmentSelectionInUse => "space_attachment_selection_in_use",
            DesktopStateError::SpaceAttachmentSelectionCapacity => {
                "space_attachment_selection_capacity"
            }
            DesktopStateError::SpaceAttachmentSelectionEntropyUnavailable => "backend_unavailable",
            DesktopStateError::SpaceAttachmentPickerUnavailable => {
                "space_attachment_picker_unavailable"
            }
            DesktopStateError::SpaceAttachmentSourceUnavailable => {
                "space_attachment_source_unavailable"
            }
            DesktopStateError::AttachmentProtectionFailed => "attachment_protection_failed",
            DesktopStateError::AttachmentSaveIntentChanged => "attachment_save_intent_changed",
            DesktopStateError::AttachmentFetchIntentChanged => "attachment_fetch_intent_changed",
            DesktopStateError::AttachmentAutomaticDownloadLimit => {
                "attachment_automatic_download_limit"
            }
            DesktopStateError::SpaceAttachmentSelectionFull => "space_attachment_selection_full",
            DesktopStateError::SpaceAttachmentPasteTooLarge => "space_attachment_paste_too_large",
            DesktopStateError::SpaceAttachmentPasteInvalid => "space_attachment_paste_invalid",
            DesktopStateError::SpaceAttachmentStagingUnavailable => {
                "space_attachment_staging_unavailable"
            }
            DesktopStateError::MailboxSettingsUnavailable => "mailbox_settings_unavailable",
            DesktopStateError::MailboxSettingsInUse => "mailbox_settings_in_use",
            DesktopStateError::RelayUrlsInvalid(error) => relay_urls_code(error),
            DesktopStateError::RelaySettingsUnavailable => "relay_settings_unavailable",
            DesktopStateError::ServerLinkInvalid(error) => error.code(),
            DesktopStateError::ServerLinkRelayUnreachable { .. } => "server_link_relay_unreachable",
            DesktopStateError::RelayUnreachable { .. } => "relay_unreachable",
            DesktopStateError::PresenceSettingsUnavailable => "presence_settings_unavailable",
            DesktopStateError::ActivitySettingsUnavailable => "activity_settings_unavailable",
            DesktopStateError::ActivityStatusUnavailable => "activity_status_unavailable",
            DesktopStateError::ReceiptSettingsUnavailable => "receipt_settings_unavailable",
            DesktopStateError::Scoped(kind) => kind.code(),
            DesktopStateError::SoundboardRateLimited { .. } => "soundboard_rate_limited",
            DesktopStateError::PokeSettingsUnavailable => "poke_settings_unavailable",
            DesktopStateError::DmCall(kind) => kind.code(),
            DesktopStateError::DmAttachment(kind) => kind.code(),
            DesktopStateError::AppLock(kind) => kind.code(),
            DesktopStateError::ScreenShare(kind) => kind.code(),
            DesktopStateError::Webxdc(code) => code,
        };
        Self {
            code,
            entry,
            retry_at_ms,
            retry_after_ms,
        }
    }
}

/// The stable code of a refused custom relay list (plan slice N1).
const fn relay_urls_code(error: hub_net::CustomRelaysError) -> &'static str {
    match error {
        hub_net::CustomRelaysError::Empty => "relay_urls_empty",
        hub_net::CustomRelaysError::TooMany => "relay_urls_too_many",
        hub_net::CustomRelaysError::Invalid { .. } => "relay_url_invalid",
        hub_net::CustomRelaysError::Scheme { .. } => "relay_url_scheme",
        hub_net::CustomRelaysError::TooLong { .. } => "relay_url_too_long",
        hub_net::CustomRelaysError::Duplicate { .. } => "relay_url_duplicate",
    }
}

/// The stable code of a refused profile photo (test round 1, T9).
const fn profile_avatar_code(error: hub_core::profile_avatar::SmallAvatarError) -> &'static str {
    use hub_core::profile_avatar::SmallAvatarError;
    match error {
        SmallAvatarError::Empty => "profile_avatar_empty",
        SmallAvatarError::TooLarge => "profile_avatar_too_large",
        SmallAvatarError::UnsupportedType => "profile_avatar_unsupported_type",
        SmallAvatarError::Animated => "profile_avatar_animated",
        SmallAvatarError::Dimensions => "profile_avatar_dimensions",
        SmallAvatarError::Malformed => "profile_avatar_malformed",
    }
}
