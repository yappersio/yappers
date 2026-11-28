use crate::account_host::Active;
use crate::invalidation::InvalidationScope;
use serde::{Deserialize, Serialize};
use std::{future::Future, pin::Pin};
use tauri::{AppHandle, Manager};

use crate::state::{
    AccountBackupResponse, ActivityCursorSnapshot, ActivityPageResponse, AppSnapshot,
    ApprovedPairingResponse, ClearConversationHistoryResponse, ContentResourcePolicyInput,
    ContentResourcePreviewResponse, ContentResourceSettingsResponse, ConversationAroundResponse,
    ConversationPageResponse, ConversationPlaceholderSnapshot, CurrentDeviceRevocationResponse,
    DeliveryActionResponse, DesktopState, DesktopStateError, DeviceRevokeResponse,
    DirectPinnedMessagesResponse, DiscardSpaceAttachmentSelectionResponse, FriendControlResponse,
    GifInput, JoinerPairingAction, JoinerPairingAttemptError, MarkConversationReadResponse,
    MessageDeliverySnapshot, PacketDeliveryResponse, PickSpaceAttachmentsResponse,
    RecentActivityResponse, StartedJoinerPairing,
};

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

type BoxedCommandFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, CommandError>> + Send + 'a>>;

#[tauri::command]
pub async fn recovery_words_available(state: Active) -> bool {
    state.recovery_words_available()
}

/// M1: the reveal is confirmed by the host, never by the webview: the app password when one is
/// set, else the platform's user-presence prompt (macOS/iOS), else a native dialog on desktop.
/// Android and iOS without such a prompt answer `recovery_password_required`. `language` picks
/// the dialog's words, which the host owns.
#[tauri::command]
pub async fn reveal_recovery_words(
    password: Option<String>,
    language: RecoveryConfirmLocale,
    app: AppHandle,
    state: Active,
) -> Result<hub_app::RecoveryWords, CommandError> {
    state
        .reveal_recovery_words(password, language.presence_reason(), move || {
            confirm_reveal(app, language)
        })
        .await
}

/// The language of the host's reveal confirmation.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecoveryConfirmLocale {
    En,
    Tr,
    De,
    Es,
    Fr,
    #[serde(rename = "pt-BR")]
    PtBr,
}

impl RecoveryConfirmLocale {
    /// The reason a platform user-presence prompt shows.
    const fn presence_reason(self) -> &'static str {
        match self {
            Self::En => "Show your account recovery words.",
            Self::Tr => "Hesabının kurtarma kelimelerini göster.",
            Self::De => "Zeige deine Kontowiederherstellungswörter.",
            Self::Es => "Muestra tus palabras de recuperación de la cuenta.",
            Self::Fr => "Affiche tes mots de récupération de compte.",
            Self::PtBr => "Mostre suas palavras de recuperação da conta.",
        }
    }

    /// Title, text, confirm button, cancel button.
    #[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
    const fn copy(self) -> (&'static str, &'static str, &'static str, &'static str) {
        match self {
            Self::En => (
                "Show your recovery words?",
                "Anyone who sees these words can take over your account. Show them only where no one else can see your screen.",
                "Show words",
                "Cancel",
            ),
            Self::Tr => (
                "Kurtarma kelimelerin gösterilsin mi?",
                "Bu kelimeleri gören herkes hesabını ele geçirebilir. Onları yalnızca ekranını kimsenin göremediği bir yerde göster.",
                "Kelimeleri göster",
                "Vazgeç",
            ),
            Self::De => (
                "Wiederherstellungswörter anzeigen?",
                "Wer diese Wörter sieht, kann dein Konto übernehmen. Zeige sie nur dort, wo niemand sonst auf deinen Bildschirm sehen kann.",
                "Wörter anzeigen",
                "Abbrechen",
            ),
            Self::Es => (
                "¿Mostrar tus palabras de recuperación?",
                "Cualquiera que vea estas palabras puede tomar tu cuenta. Muéstralas solo donde nadie más pueda ver tu pantalla.",
                "Mostrar palabras",
                "Cancelar",
            ),
            Self::Fr => (
                "Afficher tes mots de récupération ?",
                "Toute personne qui voit ces mots peut s'emparer de ton compte. Ne les affiche que là où personne d'autre ne peut voir ton écran.",
                "Afficher les mots",
                "Annuler",
            ),
            Self::PtBr => (
                "Mostrar suas palavras de recuperação?",
                "Qualquer pessoa que vire estas palavras pode assumir sua conta. Mostre-as apenas onde ninguém mais possa ver sua tela.",
                "Mostrar palavras",
                "Cancelar",
            ),
        }
    }
}

/// M1: the host's own confirmation of a reveal: a native dialog over the main window, which no
/// webview input can answer. Mobile has none.
async fn confirm_reveal(
    app: AppHandle,
    language: RecoveryConfirmLocale,
) -> hub_app::HostConfirmation {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
        let (title, text, show, cancel) = language.copy();
        let (answer, answered) = tokio::sync::oneshot::channel();
        let mut dialog = app
            .dialog()
            .message(text)
            .title(title)
            .kind(MessageDialogKind::Warning)
            .buttons(MessageDialogButtons::OkCancelCustom(
                show.to_owned(),
                cancel.to_owned(),
            ));
        if let Some(window) = app.get_webview_window("main") {
            dialog = dialog.parent(&window);
        }
        dialog.show(move |confirmed| {
            let _ = answer.send(confirmed);
        });
        if answered.await == Ok(true) {
            hub_app::HostConfirmation::Confirmed
        } else {
            hub_app::HostConfirmation::Declined
        }
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = (app, language);
        hub_app::HostConfirmation::Unavailable
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoveSpaceAttachmentSelectionFileResponse {
    pub(crate) selection: Option<PickSpaceAttachmentsResponse>,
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
            DesktopStateError::ClockUnavailable => "clock_unavailable",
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
            DesktopStateError::PokeSettingsUnavailable => "poke_settings_unavailable",
            DesktopStateError::ReceiptSettingsUnavailable => "receipt_settings_unavailable",
            DesktopStateError::Scoped(kind) => kind.code(),
            DesktopStateError::SoundboardRateLimited { .. } => "soundboard_rate_limited",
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

/// Async (code review P5 #5): the snapshot may rebuild the account view, which never runs on
/// the UI thread.
#[tauri::command]
pub async fn get_app_snapshot(app: AppHandle) -> Result<AppSnapshot, CommandError> {
    // T2: a device-vault failure found after the state was managed is reported here, while the
    // state itself stays managed so Retry can check the vault again.
    if let Some(startup) = app.try_state::<crate::startup_recovery::DesktopStartup>() {
        startup.wait_for_open().await;
        if let Some(failure) = startup.vault_failure() {
            return Err(CommandError::from_code(failure.code()));
        }
    }
    opened_state(&app).await?.snapshot().map_err(Into::into)
}

/// Records the open account's unread badge in the registry, so the picker can show it without
/// opening this account's store. Only a page bound to the open session reaches this command.
#[tauri::command]
pub async fn accounts_report_unread(
    count: u32,
    active: crate::account_host::Active,
    app: AppHandle,
) -> Result<(), CommandError> {
    app.state::<crate::account_host::AccountHost>()
        .record_unread(active.runtime().slot(), count)
}

/// The two initial reads (snapshot and lock status) must not race the background open.
pub(crate) async fn opened_state(app: &AppHandle) -> Result<Active, CommandError> {
    if let Some(startup) = app.try_state::<crate::startup_recovery::DesktopStartup>() {
        startup.wait_for_open().await;
    }
    app.state::<crate::account_host::AccountHost>()
        .active()
        .map_err(CommandError::from_code)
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
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkRouteDiagnostic {
    delivery_routes: u16,
    direct_only_peers: u16,
    unresolved_delivery_peers: u16,
    manifest_refresh_routes: u16,
    unresolved_manifest_devices: u16,
    account_sync_routes: u16,
    unresolved_account_sync_devices: u16,
}

fn network_route_diagnostic(routes: hub_app::AccountNetworkRouteReport) -> NetworkRouteDiagnostic {
    NetworkRouteDiagnostic {
        delivery_routes: routes.delivery_routes,
        direct_only_peers: routes.direct_only_peers,
        unresolved_delivery_peers: routes.unresolved_delivery_peers,
        manifest_refresh_routes: routes.manifest_refresh_routes,
        unresolved_manifest_devices: routes.unresolved_manifest_devices,
        account_sync_routes: routes.account_sync_routes,
        unresolved_account_sync_devices: routes.unresolved_account_sync_devices,
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkDiagnostic {
    routes: Option<NetworkRouteDiagnostic>,
    delivery: Option<DeliveryRetryDiagnostic>,
    network_state: &'static str,
    network_failure: Option<&'static str>,
    network_owner: &'static str,
    last_refresh_failure: Option<&'static str>,
    lifecycle: NetworkLifecycleTraceDiagnostic,
    friend_packet_rejections: Vec<FriendPacketRejectionDiagnostic>,
    /// The latest Space file transfers, oldest first (#213).
    attachment_transfers: Vec<AttachmentTransferDiagnostic>,
}

/// One Space file transfer (#213): how many ciphertext bytes it fetched in how long, over how
/// many ranges and holders, and the transport the holders' blob connections ran on when it
/// ended (`direct`, `relay`, `mixed` or `unknown`) with their round trip.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentTransferDiagnostic {
    bytes: u64,
    elapsed_ms: u64,
    bytes_per_second: u64,
    ranges: u32,
    holders: u16,
    transport: &'static str,
    rtt_ms: Option<u32>,
    mean_range_ms: u32,
    retries: u32,
    stalls: u32,
    complete: bool,
}

fn attachment_transfer_diagnostic(
    transfer: hub_app::AttachmentTransferStats,
) -> AttachmentTransferDiagnostic {
    AttachmentTransferDiagnostic {
        bytes: transfer.bytes,
        elapsed_ms: transfer.elapsed_ms,
        bytes_per_second: transfer.bytes_per_second(),
        ranges: transfer.ranges,
        holders: transfer.holders,
        transport: match transfer.transport {
            hub_app::AttachmentTransferTransport::Direct => "direct",
            hub_app::AttachmentTransferTransport::Relay => "relay",
            hub_app::AttachmentTransferTransport::Mixed => "mixed",
            hub_app::AttachmentTransferTransport::Unknown => "unknown",
        },
        rtt_ms: transfer.rtt_ms,
        mean_range_ms: transfer.mean_range_ms,
        retries: transfer.retries,
        stalls: transfer.stalls,
        complete: transfer.complete,
    }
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
    }
}

fn exact_delivery_failure_stage(stage: hub_app::ExactDeliveryFailureStage) -> &'static str {
    match stage {
        hub_app::ExactDeliveryFailureStage::RouteAuthority => "route_authority",
        hub_app::ExactDeliveryFailureStage::Connect => "connect",
        hub_app::ExactDeliveryFailureStage::PeerLacksProtocol => "peer_lacks_protocol",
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
            hub_app::DeliveryRetryTrigger::NewWork => "new_work",
            hub_app::DeliveryRetryTrigger::Continue => "continue",
        },
        routes_considered: report.routes_considered,
        attempted: report.attempted,
        delivered: report.delivered,
        deferred: report.deferred,
        unsupported: report.unsupported,
        mailbox_acknowledged: report.mailbox_acknowledged,
        mailbox_failed: report.mailbox_failed,
        failed_routes: report.failed_routes,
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

#[tauri::command]
pub async fn get_network_diagnostic(state: Active) -> Result<NetworkDiagnostic, CommandError> {
    let network_diagnostic = state.network_diagnostic_snapshot().await;
    let friend_packet_rejections = state
        .friend_packet_rejection_diagnostics()
        .await?
        .into_iter()
        .filter_map(|record| record.friend_packet_failure)
        .map(|failure| FriendPacketRejectionDiagnostic {
            failure_family: friend_packet_failure_family(failure),
        })
        .collect();
    let (network_state, network_failure) = state.network_diagnostic_condition();
    Ok(NetworkDiagnostic {
        routes: network_diagnostic.routes.map(network_route_diagnostic),
        delivery: network_diagnostic.delivery.map(delivery_retry_diagnostic),
        network_state,
        network_failure,
        network_owner: network_diagnostic.network_owner,
        last_refresh_failure: network_diagnostic.last_refresh_failure,
        lifecycle: network_lifecycle_diagnostic(network_diagnostic.lifecycle),
        friend_packet_rejections,
        attachment_transfers: state
            .attachment_transfer_stats()
            .into_iter()
            .map(attachment_transfer_diagnostic)
            .collect(),
    })
}

#[tauri::command]
pub async fn get_connected_peers(
    state: Active,
) -> Result<crate::state::ConnectedPeersResponse, CommandError> {
    state.connected_peers().await.map_err(Into::into)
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
    skipped_contacts: u32,
    last_catalog_failure: Option<&'static str>,
    last_peer_governance_failure: Option<&'static str>,
    last_device_sync_failure: Option<&'static str>,
}

#[tauri::command]
pub async fn get_account_sync_diagnostic(
    state: Active,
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
            hub_app::AccountSyncTrigger::SiblingAhead => "sibling_ahead",
        },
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
            skipped_contacts: report.skipped_contacts,
            last_catalog_failure: report.last_catalog_failure,
            last_peer_governance_failure: report.last_peer_governance_failure,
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

#[tauri::command]
pub async fn get_dm_history_sync_status(
    state: Active,
) -> Result<crate::state::DmHistorySyncStatusResponse, CommandError> {
    state.get_dm_history_sync_status().await.map_err(Into::into)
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
        byte_count: record.observation.byte_count,
    }
}

/// `password`, when given, seals the new device's keys with that app password
/// (test round 1, T30).
#[tauri::command(async)]
pub fn create_account(
    password: Option<String>,
    app: AppHandle,
    state: Active,
) -> BoxedCommandFuture<'static, AccountBackupResponse> {
    Box::pin(async move {
        let response = state
            .create_account_with_password(password)
            .await
            .map_err(CommandError::from)?;
        emit_revision(&app, &state, response.revision());
        crate::app_lock_commands::emit_app_lock_status(&app);
        crate::spawn_network_start(app, state.runtime());
        Ok(response)
    })
}

#[tauri::command]
pub async fn resume_account_backup(state: Active) -> Result<AccountBackupResponse, CommandError> {
    state
        .resume_account_backup()
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn confirm_account_backup(
    verification_words: Vec<String>,
    app: AppHandle,
    state: Active,
) -> Result<AppSnapshot, CommandError> {
    let snapshot = state
        .confirm_account_backup(verification_words)
        .await
        .map_err(CommandError::from)?;
    emit_revision(&app, &state, snapshot.revision());
    Ok(snapshot)
}

/// `password`, when given, seals the new device's keys with that app password
/// (test round 1, T30).
#[tauri::command(async)]
pub fn import_account(
    words: String,
    password: Option<String>,
    app: AppHandle,
    state: Active,
) -> BoxedCommandFuture<'static, AppSnapshot> {
    Box::pin(async move {
        let snapshot = state
            .import_account_with_password(words, password.map(zeroize::Zeroizing::new))
            .await
            .map_err(CommandError::from)?;
        emit_revision(&app, &state, snapshot.revision());
        crate::app_lock_commands::emit_app_lock_status(&app);
        crate::spawn_network_start(app, state.runtime());
        Ok(snapshot)
    })
}

/// Drops a staged restore that installed nothing and returns to onboarding.
#[tauri::command(async)]
pub fn abandon_account_restore(
    app: AppHandle,
    state: Active,
) -> BoxedCommandFuture<'static, AppSnapshot> {
    Box::pin(async move {
        let snapshot = state
            .abandon_account_restore()
            .await
            .map_err(CommandError::from)?;
        emit_revision(&app, &state, snapshot.revision());
        crate::app_lock_commands::emit_app_lock_status(&app);
        crate::spawn_network_start(app, state.runtime());
        Ok(snapshot)
    })
}

/// #179 "Start empty": enter the restored account as soon as its device is authorized on a
/// verified history, with empty local data; a device or a trusted friend's copy syncs in later.
#[tauri::command]
pub async fn start_account_restore_empty(
    app: AppHandle,
    state: Active,
) -> Result<AppSnapshot, CommandError> {
    let snapshot = state.start_account_restore_empty()?;
    emit_revision(&app, &state, snapshot.revision());
    Ok(snapshot)
}

#[tauri::command]
pub async fn enable_device_admin(
    words: String,
    root_password: Option<String>,
    app: AppHandle,
    state: Active,
) -> Result<AppSnapshot, CommandError> {
    let snapshot = state
        .enable_device_admin(words, root_password)
        .await
        .map_err(CommandError::from)?;
    emit_revision(&app, &state, snapshot.revision());
    Ok(snapshot)
}

#[tauri::command]
pub async fn start_device_pairing(
    app: AppHandle,
    state: Active,
) -> Result<AppSnapshot, CommandError> {
    let started = match state.prepare_joiner_pairing().await {
        Ok(started) => started,
        Err(error) => {
            emit_failed(&app, &state);
            return Err(error.into());
        }
    };
    Ok(spawn_joiner_pairing(app, state.runtime(), started))
}

#[tauri::command]
pub async fn resume_device_pairing(
    session_id: String,
    app: AppHandle,
    state: Active,
) -> Result<AppSnapshot, CommandError> {
    let action = match state.prepare_pairing_recovery(&session_id).await {
        Ok(action) => action,
        Err(error) => {
            emit_failed(&app, &state);
            return Err(error.into());
        }
    };
    Ok(finish_pairing_action(app, state.runtime(), action))
}

#[tauri::command]
pub async fn cancel_device_pairing(
    session_id: String,
    app: AppHandle,
    state: Active,
) -> Result<AppSnapshot, CommandError> {
    let action = state
        .cancel_joiner_pairing(&session_id)
        .await
        .map_err(CommandError::from)?;
    Ok(finish_pairing_action(app, state.runtime(), action))
}

fn finish_pairing_action(
    app: AppHandle,
    runtime: &std::sync::Arc<crate::account_host::AccountRuntime>,
    action: JoinerPairingAction,
) -> AppSnapshot {
    match action {
        JoinerPairingAction::Started(started) => spawn_joiner_pairing(app, runtime, started),
        JoinerPairingAction::Snapshot {
            snapshot,
            account_ready,
        } => {
            emit_revision(&app, runtime.state(), snapshot.revision());
            if account_ready {
                crate::spawn_network_start(app, runtime);
            }
            snapshot
        }
    }
}

fn spawn_joiner_pairing(
    app: AppHandle,
    runtime: &std::sync::Arc<crate::account_host::AccountRuntime>,
    started: StartedJoinerPairing,
) -> AppSnapshot {
    let StartedJoinerPairing {
        attempt_id,
        attempt,
        cancel,
        task_registration,
        snapshot,
    } = started;
    let task_app = app.clone();
    let progress_app = app.clone();
    let progress_state = std::sync::Arc::clone(runtime.state());
    let pairing_task = tokio::spawn(async move {
        attempt
            .complete(cancel, move |progress| {
                if let Some(revision) =
                    progress_state.update_joiner_pairing_progress(attempt_id, progress)
                {
                    emit_revision(&progress_app, &progress_state, revision);
                }
            })
            .await
    });
    let task_state = std::sync::Arc::clone(runtime.state());
    let follow_up = std::sync::Arc::clone(runtime);
    let (done, task_done) = tokio::sync::oneshot::channel();
    let stop = std::sync::Arc::new(tokio::sync::Notify::new());
    let stop_wait = std::sync::Arc::clone(&stop);
    runtime.spawn("joiner-pairing", async move {
        tokio::select! {
            () = stop_wait.notified() => {}
            () = async {
                let result = match pairing_task.await {
                    Ok(result) => result,
                    Err(_) => Err(JoinerPairingAttemptError::TaskFailed),
                };
                if let Some(completion) = task_state.finish_joiner_pairing(attempt_id, result).await {
                    emit_revision(&task_app, &task_state, completion.revision);
                    if completion.account_ready {
                        crate::spawn_network_start(task_app.clone(), &follow_up);
                    }
                }
            } => {}
        }
        let _ = done.send(());
    });
    if task_registration.send(task_done).is_err() {
        stop.notify_one();
    }
    emit_revision(&app, runtime.state(), snapshot.revision());
    snapshot
}

/// Takes an ignored request off the Ignored list (test 0.0.1 #62).
#[tauri::command]
pub async fn remove_ignored_request(
    peer_account_id: String,
    request_id: Option<String>,
    app: AppHandle,
    state: Active,
) -> Result<AppSnapshot, CommandError> {
    let result = state
        .remove_ignored_request(peer_account_id, request_id)
        .await;
    match result {
        Ok(snapshot) => {
            emit_revision(&app, &state, snapshot.revision());
            Ok(snapshot)
        }
        Err(error) => {
            emit_failed(&app, &state);
            Err(error.into())
        }
    }
}

#[tauri::command]
pub async fn ignore_contact(
    peer_account_id: String,
    request_id: String,
    app: AppHandle,
    state: Active,
) -> Result<AppSnapshot, CommandError> {
    let result = state.ignore_contact(peer_account_id, request_id).await;
    match result {
        Ok(snapshot) => {
            emit_revision(&app, &state, snapshot.revision());
            Ok(snapshot)
        }
        Err(error) => {
            emit_failed(&app, &state);
            Err(error.into())
        }
    }
}

#[tauri::command]
pub async fn block_contact(
    peer_account_id: String,
    app: AppHandle,
    state: Active,
) -> Result<AppSnapshot, CommandError> {
    let result = state.block_contact(peer_account_id).await;
    match result {
        Ok(snapshot) => {
            emit_revision(&app, &state, snapshot.revision());
            Ok(snapshot)
        }
        Err(error) => {
            emit_failed(&app, &state);
            Err(error.into())
        }
    }
}

/// Plan slice S40b: lifts the local account's block of a contact.
#[tauri::command]
pub async fn unblock_contact(
    peer_account_id: String,
    app: AppHandle,
    state: Active,
) -> Result<AppSnapshot, CommandError> {
    let result = state.unblock_contact(peer_account_id).await;
    match result {
        Ok(snapshot) => {
            emit_revision(&app, &state, snapshot.revision());
            Ok(snapshot)
        }
        Err(error) => {
            emit_failed(&app, &state);
            Err(error.into())
        }
    }
}

/// Removes a friend without blocking it; the friendship ends on both sides.
#[tauri::command]
pub async fn remove_friend(
    peer_account_id: String,
    app: AppHandle,
    state: Active,
) -> Result<AppSnapshot, CommandError> {
    let result = state.remove_friend(peer_account_id).await;
    match result {
        Ok(snapshot) => {
            emit_revision(&app, &state, snapshot.revision());
            Ok(snapshot)
        }
        Err(error) => {
            emit_failed(&app, &state);
            Err(error.into())
        }
    }
}

/// Sets the profile's text and, test round 1, T9, does `avatar` to its
/// photo: absent keeps it, `{ kind: "remove" }` removes it and
/// `{ kind: "set", avatarBase64 }` sets a cropped, compressed PNG, WebP or
/// JPEG. A photo that is no small avatar is refused with a
/// `profile_avatar_*` code (`profile_avatar_code`). C25: `banner` does the
/// same to its banner, `{ kind: "set", key }` naming a built-in backdrop; a
/// key of no banner key's shape is refused with `profile_banner_invalid`.
#[tauri::command]
pub async fn update_profile(
    display_name: String,
    about: String,
    status: String,
    avatar: Option<crate::state::ProfileAvatarInput>,
    banner: Option<crate::state::ProfileBannerInput>,
    app: AppHandle,
    state: Active,
) -> Result<AppSnapshot, CommandError> {
    let result = state
        .update_profile(display_name, about, status, avatar, banner)
        .await;
    emit_snapshot_result(&app, &state, result)
}

/// Test round 1, T9: the small profile photo this device holds of
/// `account_id` -- the local account's, a friend's or a Space member's -- as
/// raw bytes: a [`tauri::ipc::Response`], which the webview receives as an
/// `ArrayBuffer`, no JSON and no base64. An empty one means this device
/// holds no photo of the account; `invalid_account_id` refuses an id that
/// is no account id.
#[tauri::command]
pub async fn profile_avatar(
    account_id: String,
    state: Active,
) -> Result<tauri::ipc::Response, CommandError> {
    let bytes = state.profile_avatar(account_id)?;
    // Only a clean re-encoding of the peer's photo reaches the webview.
    Ok(tauri::ipc::Response::new(
        crate::state::clean_images::clean_photo_bytes(bytes).await,
    ))
}

#[tauri::command]
pub async fn approve_pairing(
    pairing_code: String,
    root_password: Option<String>,
    app: AppHandle,
    state: Active,
) -> Result<ApprovedPairingResponse, CommandError> {
    let result = state.approve_pairing(pairing_code, root_password).await;
    // `approve_pairing` ends any shown code first; its capture exclusion is gone either way.
    restore_pairing_code_capture(&app, &state);
    match result {
        Ok(response) => {
            emit_revision(&app, &state, response.revision());
            Ok(response)
        }
        Err(error) => {
            emit_failed(&app, &state);
            Err(error.into())
        }
    }
}

/// D3: keep the shown `hubjoin:` code out of screenshots and screen capture where the OS
/// allows it. macOS and iOS are best effort through the app's content protection.
fn set_pairing_code_capture(app: &AppHandle) {
    crate::secret_capture::set_shown(crate::secret_capture::Secret::PairingCode, true);
    crate::secret_capture::apply_desktop(app);
    #[cfg(any(target_os = "android", target_os = "ios"))]
    crate::mirror_privacy_cover(true);
}

/// L10: after the shown code is gone, restore the standing privacy cover. On a phone it is
/// the app-password setting (`mirror_privacy_cover(status.password_set())`); the desktop
/// capture exclusion stays only while the recovery words show (`secret_capture`).
pub(crate) fn restore_pairing_code_capture(app: &AppHandle, state: &DesktopState) {
    crate::secret_capture::set_shown(crate::secret_capture::Secret::PairingCode, false);
    crate::secret_capture::apply_desktop(app);
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let covered = state
            .app_lock_status()
            .is_ok_and(|status| status.password_set());
        crate::mirror_privacy_cover(covered);
    }
    let _ = state;
}
#[tauri::command]
pub async fn show_pairing_code(
    root_password: Option<String>,
    app: AppHandle,
    state: Active,
) -> Result<AppSnapshot, CommandError> {
    let (snapshot, handle, session_id, root_opened) = state
        .begin_pairing_invitation_with_password(root_password)
        .await
        .map_err(CommandError::from)?;
    set_pairing_code_capture(&app);
    let task_app = app.clone();
    let invitation_state = std::sync::Arc::clone(state.state());
    let (stop, stopped) = tokio::sync::oneshot::channel();
    state.runtime().spawn("pairing-invitation", async move {
        // Boxed as `dyn Send`: on Linux the spawn's `Send` proof otherwise walks
        // through the network start into iroh's netlink types and overflows.
        let drive: Pin<Box<dyn Future<Output = _> + Send + '_>> = Box::pin(
            invitation_state.drive_pairing_invitation(handle, session_id, |update| {
                emit_revision(&task_app, &invitation_state, update.revision());
                if matches!(update, crate::state::PairingInvitationUpdate::Claimed(_)) {
                    restore_pairing_code_capture(&task_app, &invitation_state);
                }
            }),
        );
        let result = tokio::select! {
            result = drive => Some(result),
            _ = stopped => None,
        };
        if root_opened {
            invitation_state.close_root_action();
        }
        if result.is_some() {
            restore_pairing_code_capture(&task_app, &invitation_state);
        }
    });
    state.set_pairing_invitation_task(stop);
    emit_revision(&app, &state, snapshot.revision());
    Ok(snapshot)
}

#[tauri::command]
pub async fn cancel_pairing_code(
    session_id: String,
    app: AppHandle,
    state: Active,
) -> Result<AppSnapshot, CommandError> {
    let session_id =
        crate::state::parse_pairing_session_id(&session_id).map_err(CommandError::from)?;
    let snapshot = state
        .cancel_pairing_invitation(session_id)
        .map_err(CommandError::from)?;
    restore_pairing_code_capture(&app, &state);
    emit_revision(&app, &state, snapshot.revision());
    Ok(snapshot)
}

#[tauri::command]
pub async fn start_device_pairing_from_code(
    pairing_code: String,
    app: AppHandle,
    state: Active,
) -> Result<AppSnapshot, CommandError> {
    let started = match state.start_device_pairing_from_code(pairing_code).await {
        Ok(started) => started,
        Err(error) => {
            emit_failed(&app, &state);
            return Err(error.into());
        }
    };
    Ok(spawn_joiner_pairing(app, state.runtime(), started))
}

#[tauri::command]
pub async fn answer_pairing_words(
    session_id: String,
    matches: bool,
    picked_words: Option<Vec<String>>,
    app: AppHandle,
    state: Active,
) -> Result<AppSnapshot, CommandError> {
    if picked_words
        .as_ref()
        .is_some_and(|words| words.len() > 4 || words.iter().any(|word| word.len() > 16))
    {
        return Err(DesktopStateError::PairingNotActive.into());
    }
    emit_snapshot_result(
        &app,
        &state,
        state.answer_pairing_words(session_id, matches, picked_words),
    )
}

/// UX-4: cancels this device's running pairing approval.
#[tauri::command]
pub async fn cancel_pairing_approval(
    app: AppHandle,
    state: Active,
) -> Result<AppSnapshot, CommandError> {
    emit_snapshot_result(&app, &state, state.cancel_pairing_approval())
}

#[tauri::command]
pub async fn prepare_friend_invite(
    app: AppHandle,
    state: Active,
) -> Result<AppSnapshot, CommandError> {
    emit_snapshot_result(&app, &state, state.prepare_friend_invite().await)
}

#[tauri::command]
pub async fn request_friend(
    friend_invite: String,
    display_name: String,
    app: AppHandle,
    state: Active,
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
    state: Active,
) -> Result<FriendControlResponse, CommandError> {
    emit_friend_result(&app, &state, state.accept_contact(request_id).await)
}

#[tauri::command]
pub async fn send_packet(
    peer_account_id: String,
    content_type: String,
    payload: Vec<u8>,
    app: AppHandle,
    state: Active,
) -> Result<PacketDeliveryResponse, CommandError> {
    let result = state
        .send_packet(peer_account_id, content_type, payload)
        .await;
    emit_dm_result(&app, &state, result)
}

#[tauri::command]
pub async fn get_recent_activity(state: Active) -> Result<RecentActivityResponse, CommandError> {
    state.recent_activity().await.map_err(Into::into)
}

#[tauri::command]
pub async fn get_message_deliveries(
    peer_account_id: String,
    delivery_ids: Vec<String>,
    state: Active,
) -> Result<Vec<MessageDeliverySnapshot>, CommandError> {
    state
        .message_deliveries(peer_account_id, delivery_ids)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn pick_space_attachments(
    space_id: String,
    channel_id: String,
    app: AppHandle,
    state: Active,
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
        state
            .register_space_attachment_selection(space_id, channel_id, paths)
            .map(Some)
            .map_err(Into::into)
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
    state: Active,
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
    state: Active,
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
    state: Active,
) -> Result<ConversationPageResponse, CommandError> {
    state
        .conversation_page(peer_account_id, before_seq)
        .await
        .map_err(Into::into)
}

/// One DM list row: a peer's newest page cut to what the row shows, or the code its read gave.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DmSummaryPageResponse {
    peer_account_id: String,
    page: Option<ConversationPageResponse>,
    error_code: Option<&'static str>,
}

/// The DM list's rows for `peer_account_ids` in one call, instead of a newest page per row
/// (`get_conversation_page`): each row keeps the newest DM and the unread incoming ones.
#[tauri::command]
pub async fn get_dm_summary_pages(
    peer_account_ids: Vec<String>,
    state: Active,
) -> Result<Vec<DmSummaryPageResponse>, CommandError> {
    match state.dm_summary_pages(peer_account_ids.clone()).await {
        Ok(rows) => Ok(rows
            .into_iter()
            .map(|(peer_account_id, page)| match page {
                Ok(page) => DmSummaryPageResponse {
                    peer_account_id,
                    page: Some(page),
                    error_code: None,
                },
                Err(error) => DmSummaryPageResponse {
                    peer_account_id,
                    page: None,
                    error_code: Some(CommandError::from(error).code),
                },
            })
            .collect()),
        // The list's one unlock failed: every row reads the same code, as each peer's own
        // failed unlock did before the list unlocked once.
        Err(error) => {
            let code = CommandError::from(error).code;
            Ok(peer_account_ids
                .into_iter()
                .map(|peer_account_id| DmSummaryPageResponse {
                    peer_account_id,
                    page: None,
                    error_code: Some(code),
                })
                .collect())
        }
    }
}

/// P-FORWARD-COMPAT slice 3: the DMs of a conversation this build parked,
/// which the timeline shows as rows needing a newer version.
#[tauri::command]
pub async fn get_conversation_placeholders(
    peer_account_id: String,
    state: Active,
) -> Result<Vec<ConversationPlaceholderSnapshot>, CommandError> {
    state
        .conversation_placeholders(peer_account_id)
        .await
        .map_err(Into::into)
}

/// Test round 1, T20: the page of a conversation that holds one DM, for
/// jumping to a replied-to DM that is not loaded yet.
#[tauri::command]
pub async fn get_conversation_page_around(
    peer_account_id: String,
    delivery_id: String,
    state: Active,
) -> Result<ConversationAroundResponse, CommandError> {
    state
        .conversation_page_around(peer_account_id, delivery_id)
        .await
        .map_err(Into::into)
}

/// Test round 1, T20: a DM saying `text`, answering the DM delivered as
/// `reply_to` when given; emits the new revision as `send_packet` does.
/// FE-02: keeps the send intent of `request_id` sealed on this device before
/// the composer clears; see `DesktopState::pending_sends_put`.
#[tauri::command]
pub async fn pending_sends_put(
    request_id: String,
    intent: String,
    state: Active,
) -> Result<(), CommandError> {
    state
        .pending_sends_put(request_id, intent)
        .await
        .map_err(Into::into)
}

/// FE-02: this device's unsent messages for the ready account, in order.
#[tauri::command]
pub async fn pending_sends_list(
    state: Active,
) -> Result<Vec<crate::state::PendingSendSnapshot>, CommandError> {
    state.pending_sends_list().await.map_err(Into::into)
}

/// FE-02: whether an unsent message waits or failed, and why.
#[tauri::command]
pub async fn pending_sends_mark(
    request_id: String,
    failed: bool,
    error_code: Option<String>,
    state: Active,
) -> Result<bool, CommandError> {
    state
        .pending_sends_mark(request_id, failed, error_code)
        .await
        .map_err(Into::into)
}

/// FE-02: drops an unsent message the user discarded.
#[tauri::command]
pub async fn pending_sends_discard(
    request_id: String,
    state: Active,
) -> Result<bool, CommandError> {
    state
        .pending_sends_discard(request_id)
        .await
        .map_err(Into::into)
}

/// FE-02: `request_id` names the send request whose unsent row the enqueue
/// drops; a request sent already answers with its delivery.
#[tauri::command]
pub async fn send_direct_message(
    peer_account_id: String,
    text: String,
    reply_to: Option<String>,
    request_id: Option<String>,
    app: AppHandle,
    state: Active,
) -> Result<PacketDeliveryResponse, CommandError> {
    let result = state
        .send_direct_message_for_request(peer_account_id, text, reply_to, request_id)
        .await;
    emit_dm_result(&app, &state, result)
}

/// Polls: sends a DM poll's fallback message and its definition, or only
/// the definition again when `target_delivery_id` names a sent fallback.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn send_direct_poll(
    peer_account_id: String,
    question: String,
    options: Vec<String>,
    multiple: bool,
    show_voters: bool,
    ends_at_ms: Option<u64>,
    target_delivery_id: Option<String>,
    app: AppHandle,
    state: Active,
) -> Result<crate::state::DirectPollResponse, CommandError> {
    match state
        .send_direct_poll(
            peer_account_id,
            question,
            options,
            multiple,
            show_voters,
            ends_at_ms,
            target_delivery_id,
        )
        .await
    {
        Ok(response) => {
            emit_revision(&app, &state, state.revision());
            Ok(response)
        }
        Err(error) => {
            emit_failed(&app, &state);
            Err(error.into())
        }
    }
}

/// Polls: one page of a DM poll option's voters.
#[tauri::command]
pub async fn direct_poll_voters(
    peer_account_id: String,
    delivery_id: String,
    option: u16,
    limit: usize,
    state: Active,
) -> Result<crate::state::ScopedPollVotersResponse, CommandError> {
    state
        .direct_poll_voters(peer_account_id, delivery_id, option, limit)
        .await
        .map_err(Into::into)
}

/// Polls: sets this account's whole current choice set on a DM poll.
#[tauri::command]
pub async fn set_direct_poll_vote(
    peer_account_id: String,
    delivery_id: String,
    choices: u16,
    app: AppHandle,
    state: Active,
) -> Result<PacketDeliveryResponse, CommandError> {
    let result = state
        .set_direct_poll_vote(peer_account_id, delivery_id, choices)
        .await;
    emit_dm_result(&app, &state, result)
}

/// Polls: ends the author's DM poll early.
#[tauri::command]
pub async fn end_direct_poll(
    peer_account_id: String,
    delivery_id: String,
    app: AppHandle,
    state: Active,
) -> Result<PacketDeliveryResponse, CommandError> {
    let result = state.end_direct_poll(peer_account_id, delivery_id).await;
    emit_dm_result(&app, &state, result)
}

/// Sends one GIPHY GIF reference as a DM, answering the DM delivered as
/// `reply_to` when given; emits the new revision as `send_direct_message`
/// does. `gif` is validated by the host before anything is signed.
#[tauri::command]
pub async fn dm_send_gif(
    peer_account_id: String,
    gif: GifInput,
    reply_to: Option<String>,
    app: AppHandle,
    state: Active,
) -> Result<PacketDeliveryResponse, CommandError> {
    let result = state.send_direct_gif(peer_account_id, gif, reply_to).await;
    emit_dm_result(&app, &state, result)
}

/// Sends one personal sticker as a DM (review M4), answering the DM
/// delivered as `reply_to` when given; emits the new revision as
/// `send_direct_message` does.
#[tauri::command]
pub async fn dm_send_sticker(
    peer_account_id: String,
    sticker_id: String,
    title: String,
    reply_to: Option<String>,
    pack_id: Option<String>,
    app: AppHandle,
    state: Active,
) -> Result<PacketDeliveryResponse, CommandError> {
    let result = state
        .dm_send_sticker(peer_account_id, sticker_id, title, reply_to, pack_id)
        .await;
    emit_dm_result(&app, &state, result)
}

/// One DM sticker's canonical WebP, checked against its id (review M4).
#[tauri::command]
pub async fn dm_sticker_bytes(
    peer_account_id: String,
    delivery_id: String,
    state: Active,
) -> Result<Vec<u8>, CommandError> {
    state
        .dm_sticker_bytes(peer_account_id, delivery_id)
        .await
        .map_err(Into::into)
}

/// P-MULTI-DEVICE-DM, D4: edits one of the local account's own DMs to say
/// `text`; emits the new revision as `send_packet` does.
#[tauri::command]
pub async fn edit_direct_message(
    peer_account_id: String,
    delivery_id: String,
    text: String,
    app: AppHandle,
    state: Active,
) -> Result<PacketDeliveryResponse, CommandError> {
    let result = state
        .edit_direct_message(peer_account_id, delivery_id, text)
        .await;
    emit_dm_result(&app, &state, result)
}

#[tauri::command]
pub async fn react_to_direct_message(
    peer_account_id: String,
    delivery_id: String,
    emoji: String,
    present: bool,
    app: AppHandle,
    state: Active,
) -> Result<PacketDeliveryResponse, CommandError> {
    let result = state
        .react_to_direct_message(peer_account_id, delivery_id, emoji, present)
        .await;
    emit_dm_result(&app, &state, result)
}

/// #142: pins or unpins one DM of the conversation.
#[tauri::command]
pub async fn pin_direct_message(
    peer_account_id: String,
    delivery_id: String,
    pinned: bool,
    state: Active,
) -> Result<(), CommandError> {
    state
        .pin_direct_message(peer_account_id, delivery_id, pinned)
        .await
        .map_err(Into::into)
}

/// #142: one page of the conversation's shared pinned list.
#[tauri::command]
pub async fn pinned_direct_messages(
    peer_account_id: String,
    before: Option<String>,
    state: Active,
) -> Result<DirectPinnedMessagesResponse, CommandError> {
    state
        .pinned_direct_messages(peer_account_id, before)
        .await
        .map_err(Into::into)
}

/// P-MULTI-DEVICE-DM, D4: deletes one of the local account's own DMs for
/// everyone; emits the new revision as `send_packet` does.
#[tauri::command]
pub async fn delete_direct_message(
    peer_account_id: String,
    delivery_id: String,
    app: AppHandle,
    state: Active,
) -> Result<PacketDeliveryResponse, CommandError> {
    let result = state
        .delete_direct_message(peer_account_id, delivery_id)
        .await;
    emit_dm_result(&app, &state, result)
}

#[tauri::command]
pub async fn mark_conversation_read(
    peer_account_id: String,
    archive_seq: String,
    app: AppHandle,
    state: Active,
) -> Result<MarkConversationReadResponse, CommandError> {
    let scopes = conversation_scope(&peer_account_id);
    let response = state
        .mark_conversation_read(peer_account_id, archive_seq)
        .await
        .map_err(CommandError::from)?;
    crate::invalidation::emit_command_scopes(&app, &state, response.revision(), scopes);
    Ok(response)
}

#[tauri::command]
pub async fn clear_conversation_history(
    peer_account_id: String,
    app: AppHandle,
    state: Active,
) -> Result<ClearConversationHistoryResponse, CommandError> {
    let scopes = conversation_scope(&peer_account_id);
    let response = state
        .clear_conversation_history(peer_account_id)
        .await
        .map_err(CommandError::from)?;
    crate::invalidation::emit_command_scopes(&app, &state, response.revision(), scopes);
    Ok(response)
}

/// A mark-read or a clear changed one conversation alone.
fn conversation_scope(peer_account_id: &str) -> Vec<InvalidationScope> {
    vec![InvalidationScope::Conversation {
        peer_account_id: peer_account_id.to_owned(),
    }]
}

#[tauri::command]
pub async fn get_content_resource_settings(
    state: Active,
) -> Result<ContentResourceSettingsResponse, CommandError> {
    state.content_resource_settings().await.map_err(Into::into)
}

#[tauri::command]
pub async fn remove_download(
    app: AppHandle,
    state: Active,
    binding: crate::state::LocalDeviceBinding,
    target: hub_app::downloads::DownloadTarget,
    expected: crate::state::attachment_safety::ReceivedAttachmentExpectedMetadata,
) -> Result<(), CommandError> {
    let result = state.remove_download(binding, target, expected).await;
    emit_revision(&app, &state, state.revision());
    result.map_err(CommandError::from_code)
}

/// What clearing the content cache would remove (see
/// `DesktopState::content_cache_usage`).
#[tauri::command]
pub async fn content_cache_usage(
    state: Active,
    binding: crate::state::LocalDeviceBinding,
) -> Result<crate::state::ContentCacheUsageResponse, CommandError> {
    state
        .content_cache_usage(binding)
        .await
        .map_err(CommandError::from_code)
}

/// Removes other people's Space files from this device (see
/// `DesktopState::clear_content_cache`); the revision moves either way, as
/// after `remove_download`.
#[tauri::command]
pub async fn clear_content_cache(
    app: AppHandle,
    state: Active,
    binding: crate::state::LocalDeviceBinding,
) -> Result<crate::state::ContentCacheClearedResponse, CommandError> {
    let result = state.clear_content_cache(binding).await;
    emit_revision(&app, &state, state.revision());
    result.map_err(CommandError::from_code)
}

#[tauri::command]
pub async fn preview_content_resource_settings(
    settings: ContentResourcePolicyInput,
    state: Active,
) -> Result<ContentResourcePreviewResponse, CommandError> {
    state
        .preview_content_resource_settings(settings)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn current_device_revocation(
    state: Active,
) -> Result<CurrentDeviceRevocationResponse, CommandError> {
    state.current_device_revocation().await.map_err(Into::into)
}

#[tauri::command]
pub async fn update_content_resource_settings(
    settings: ContentResourcePolicyInput,
    app: AppHandle,
    state: Active,
) -> Result<ContentResourceSettingsResponse, CommandError> {
    let result = state.replace_content_resource_settings(settings).await;
    match result {
        Ok(response) => {
            emit_revision(&app, &state, response.revision());
            Ok(response)
        }
        Err(error) => {
            emit_failed(&app, &state);
            Err(error.into())
        }
    }
}

#[tauri::command]
pub async fn revoke_device(
    device_id: String,
    device_generation: u32,
    root_password: Option<String>,
    app: AppHandle,
    state: Active,
) -> Result<DeviceRevokeResponse, CommandError> {
    let result = state
        .revoke_device(device_id, device_generation, root_password)
        .await;
    match result {
        Ok(response) => {
            emit_revision(&app, &state, response.revision());
            Ok(response)
        }
        Err(error) => {
            emit_failed(&app, &state);
            Err(error.into())
        }
    }
}

/// ADR 0062: how many messages a device of this account wrote in the last `window_ms` (one
/// hour, day or week), which removing it with the cleanup deletes.
#[tauri::command]
pub async fn count_device_messages(
    device_id: String,
    device_generation: u32,
    window_ms: u64,
    state: Active,
) -> Result<u32, CommandError> {
    state
        .count_device_messages(device_id, device_generation, window_ms)
        .await
        .map_err(Into::into)
}

/// ADR 0062: deletes for everyone what a removed device wrote in the last `window_ms`.
#[tauri::command]
pub async fn delete_device_messages(
    device_id: String,
    device_generation: u32,
    window_ms: u64,
    state: Active,
) -> Result<u32, CommandError> {
    state
        .delete_device_messages(device_id, device_generation, window_ms)
        .await
        .map_err(Into::into)
}

/// One device the restore step removes.
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeviceTargetInput {
    device_id: String,
    device_generation: u32,
}

/// #34: "Remove selected" in the restore step: one root unlock for all of them. #180: returns
/// once the signed removals are durable here (or, when friends must re-sync first, at once with
/// them pending); the network part runs in the background and the device list shows it.
#[tauri::command]
pub async fn remove_devices(
    devices: Vec<DeviceTargetInput>,
    root_password: Option<String>,
    app: AppHandle,
    state: Active,
) -> Result<crate::state::DevicesRemoveResponse, CommandError> {
    let targets = devices
        .into_iter()
        .map(|device| (device.device_id, device.device_generation))
        .collect();
    let result = state.remove_devices(targets, root_password).await;
    match result {
        Ok((response, follow_up)) => {
            emit_revision(&app, &state, response.revision());
            let background = app.clone();
            let removal_state = std::sync::Arc::clone(state.state());
            state.runtime().spawn("device-removal", async move {
                // Boxed as `dyn Send` for the same Linux `Send` proof depth as
                // the pairing invitation task.
                let finish: Pin<Box<dyn Future<Output = u64> + Send + '_>> =
                    Box::pin(removal_state.finish_device_removal(follow_up));
                let revision = finish.await;
                emit_revision(&background, &removal_state, revision);
            });
            Ok(response)
        }
        Err(error) => {
            emit_failed(&app, &state);
            Err(error.into())
        }
    }
}

/// #34: the restore step's device list.
#[tauri::command]
pub async fn restore_device_review(
    state: Active,
) -> Result<Vec<crate::state::OwnDeviceResponse>, CommandError> {
    // Code review P5 #5: on a runtime worker, never the UI thread; the store read hands the
    // worker's other tasks on.
    hub_app::run_store_work(|| state.restore_device_review()).map_err(Into::into)
}

/// #34: "I still use it".
#[tauri::command]
pub fn keep_unused_device(
    device_id: String,
    device_generation: u32,
    app: AppHandle,
    state: Active,
) -> Result<(), CommandError> {
    let revision = state.keep_unused_device(device_id, device_generation)?;
    emit_revision(&app, &state, revision);
    Ok(())
}

/// #32: the trusted-friend backup search's progress, and an installed copy's settings once.
#[tauri::command]
pub async fn restore_backup_search(
    state: Active,
) -> Result<crate::state::RestoreBackupSearchResponse, CommandError> {
    state.restore_backup_search().await.map_err(Into::into)
}

/// #32: the person's yes or no to a backup a friend offered after "continue without backup".
#[tauri::command]
pub async fn confirm_restore_backup(
    install: bool,
    root_password: Option<String>,
    app: AppHandle,
    state: Active,
) -> Result<crate::state::RestoreBackupSearchResponse, CommandError> {
    let result = state.confirm_restore_backup(install, root_password).await;
    emit_revision(&app, &state, state.revision());
    result.map_err(Into::into)
}

/// #59: asks a trusted friend (by friend code or known account) directly for the backup.
#[tauri::command]
pub async fn ask_friend_for_restore_backup(
    code: Option<String>,
    account_id: Option<String>,
    root_password: Option<String>,
    app: AppHandle,
    state: Active,
) -> Result<crate::state::RestoreBackupAskResponse, CommandError> {
    let result = state
        .ask_friend_for_restore_backup(code, account_id, root_password)
        .await;
    emit_revision(&app, &state, state.revision());
    result.map_err(Into::into)
}

/// Owner request 2026-11-06: merges the friend's copy the person reviewed.
#[tauri::command]
pub async fn merge_friend_backup(
    app: AppHandle,
    state: Active,
) -> Result<crate::state::BackupMergeResponse, CommandError> {
    let result = state.merge_friend_backup().await;
    emit_revision(&app, &state, state.revision());
    result.map_err(Into::into)
}

/// Owner request 2026-11-06: drops the friend's copy the person reviewed.
#[tauri::command]
pub fn decline_friend_backup(state: Active) -> Result<(), CommandError> {
    state.decline_friend_backup().map_err(Into::into)
}

/// #59: whether "Get your backup from a trusted friend" offers itself after a restore.
#[tauri::command]
pub async fn restore_backup_available(state: Active) -> Result<bool, CommandError> {
    state.restore_backup_available().map_err(Into::into)
}

/// #32: "Continue without backup".
#[tauri::command]
pub fn skip_restore_backup_search(state: Active) -> Result<(), CommandError> {
    state.skip_restore_backup_search().map_err(Into::into)
}

#[tauri::command]
pub async fn get_activity_page(
    after: Option<ActivityCursorSnapshot>,
    state: Active,
) -> Result<ActivityPageResponse, CommandError> {
    state.activity_page(after).await.map_err(Into::into)
}

#[tauri::command]
pub async fn retry_delivery(
    peer_account_id: String,
    delivery_id: String,
    app: AppHandle,
    state: Active,
) -> Result<DeliveryActionResponse, CommandError> {
    let scopes = delivery_scopes(&peer_account_id, &delivery_id);
    let result = state.retry_delivery(peer_account_id, delivery_id).await;
    emit_delivery_action_result(&app, &state, result, scopes)
}

#[tauri::command]
pub async fn cancel_delivery(
    peer_account_id: String,
    delivery_id: String,
    app: AppHandle,
    state: Active,
) -> Result<DeliveryActionResponse, CommandError> {
    let scopes = delivery_scopes(&peer_account_id, &delivery_id);
    let result = state.cancel_delivery(peer_account_id, delivery_id).await;
    emit_delivery_action_result(&app, &state, result, scopes)
}

fn emit_snapshot_result(
    app: &AppHandle,
    state: &DesktopState,
    result: Result<AppSnapshot, DesktopStateError>,
) -> Result<AppSnapshot, CommandError> {
    match result {
        Ok(snapshot) => {
            emit_revision(app, state, snapshot.revision());
            Ok(snapshot)
        }
        Err(error) => {
            emit_failed(app, state);
            Err(error.into())
        }
    }
}

pub(crate) fn emit_friend_result(
    app: &AppHandle,
    state: &DesktopState,
    result: Result<FriendControlResponse, DesktopStateError>,
) -> Result<FriendControlResponse, CommandError> {
    match result {
        Ok(response) => {
            emit_revision(app, state, response.revision());
            Ok(response)
        }
        Err(error) => {
            emit_failed(app, state);
            Err(error.into())
        }
    }
}

/// A retry or cancel changed its delivery and the conversation showing it, nothing else.
fn emit_delivery_action_result(
    app: &AppHandle,
    state: &DesktopState,
    result: Result<DeliveryActionResponse, DesktopStateError>,
    scopes: Vec<InvalidationScope>,
) -> Result<DeliveryActionResponse, CommandError> {
    match result {
        Ok(response) => {
            crate::invalidation::emit_command_scopes(app, state, response.revision(), scopes);
            Ok(response)
        }
        Err(error) => {
            emit_failed(app, state);
            Err(error.into())
        }
    }
}

/// The conversation with `peer_account_id` and its delivery `delivery_id`; a command that
/// succeeded parsed both, so they are the ids' own lowercase hex.
fn delivery_scopes(peer_account_id: &str, delivery_id: &str) -> Vec<InvalidationScope> {
    vec![
        InvalidationScope::Conversation {
            peer_account_id: peer_account_id.to_owned(),
        },
        InvalidationScope::Delivery {
            peer_account_id: peer_account_id.to_owned(),
            delivery_id: delivery_id.to_owned(),
        },
    ]
}

/// A DM command (a send, an edit, a reaction, a delete) changed its conversation and its new
/// delivery, never the rest of the account: it tells those scopes, not a full event.
pub(crate) fn emit_dm_result(
    app: &AppHandle,
    state: &DesktopState,
    result: Result<PacketDeliveryResponse, DesktopStateError>,
) -> Result<PacketDeliveryResponse, CommandError> {
    match result {
        Ok(response) => {
            let scopes = delivery_scopes(response.peer_account_id(), response.delivery_id());
            crate::invalidation::emit_command_scopes(app, state, response.revision(), scopes);
            Ok(response)
        }
        Err(error) => {
            emit_failed(app, state);
            Err(error.into())
        }
    }
}

/// A command that may change anything of the account tells a full event ([`FullCause::Command`]).
///
/// [`FullCause::Command`]: crate::invalidation::FullCause::Command
pub(crate) fn emit_revision(app: &AppHandle, state: &DesktopState, revision: u64) {
    crate::invalidation::emit_full(app, state, revision);
}

/// A failed command tells a full event only when it moved the revision anyway.
pub(crate) fn emit_failed(app: &AppHandle, state: &DesktopState) {
    crate::invalidation::emit_full_if_moved(app, state, state.revision());
}

/// The bytes a JSON invoke body carries as standard base64 in its string field `field`,
/// when the webview cannot send a raw body. `None` when the field is missing, is no
/// string, is longer than `max_bytes` allows, or is not base64.
pub(crate) fn json_body_bytes(
    body: &serde_json::Value,
    field: &str,
    max_bytes: usize,
) -> Option<Vec<u8>> {
    let text = body.get(field)?.as_str()?;
    if text.len() > max_bytes.div_ceil(3) * 4 {
        return None;
    }
    data_encoding::BASE64.decode(text.as_bytes()).ok()
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU16;

    use super::{
        CommandError, DesktopStateError, FriendPacketRejectionDiagnostic, NetworkDiagnostic,
        RecoveryConfirmLocale, delivery_retry_diagnostic, get_desktop_build_provenance,
        json_body_bytes, network_route_diagnostic,
    };

    #[test]
    fn recovery_confirmation_speaks_every_shipped_language() {
        for locale in [
            RecoveryConfirmLocale::En,
            RecoveryConfirmLocale::Tr,
            RecoveryConfirmLocale::De,
            RecoveryConfirmLocale::Es,
            RecoveryConfirmLocale::Fr,
            RecoveryConfirmLocale::PtBr,
        ] {
            assert!(!locale.presence_reason().is_empty());
            let (title, text, show, cancel) = locale.copy();
            for value in [title, text, show, cancel] {
                assert!(!value.trim().is_empty());
            }
        }
        assert!(matches!(
            serde_json::from_str::<RecoveryConfirmLocale>("\"pt-BR\""),
            Ok(RecoveryConfirmLocale::PtBr)
        ));
    }

    /// F1: a command that builds a snapshot must not run on the UI main thread.
    #[test]
    fn the_snapshot_commands_are_async() {
        let source = include_str!("commands.rs");
        for command in ["answer_pairing_words", "start_account_restore_empty"] {
            assert!(
                source.contains(&format!("pub async fn {command}(")),
                "{command} must be async so its snapshot leaves the main thread"
            );
        }
    }

    /// F8: a command that touches disk must not run on the UI main thread.
    #[test]
    fn the_disk_touching_commands_are_async() {
        for (source, commands) in [
            (
                include_str!("commands.rs"),
                &["recovery_words_available", "restore_backup_available"][..],
            ),
            (
                include_str!("salvage_commands.rs"),
                &["salvage_status", "list_old_data"][..],
            ),
            (
                include_str!("link_preview_commands.rs"),
                &["link_previews_set"][..],
            ),
        ] {
            for command in commands {
                assert!(
                    source.contains(&format!("pub async fn {command}(")),
                    "{command} touches disk and must be async"
                );
            }
        }
    }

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
        assert!(provenance.features.len() <= 5);
        // `swarm-hooks` appears only in a workspace build that also compiles the
        // test-only bot swarm (feature unification); the desktop release builds
        // `hub-desktop` alone.
        assert!(provenance.features.iter().all(|feature| matches!(
            *feature,
            "custom-protocol" | "webdriver" | "swarm-hooks" | "mimalloc" | "runtime-e2e"
        )));
        assert_eq!(
            provenance.features.contains(&"runtime-e2e"),
            cfg!(feature = "runtime-e2e"),
            "test-only capture must be explicit in the compiled build identity",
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
        ExactDeliveryRetryDiagnostics,
    };

    #[test]
    fn main_capability_keeps_minimal_runtime_permissions() {
        let capability: serde_json::Value =
            serde_json::from_str(include_str!("../capabilities/main.json")).unwrap();
        assert_eq!(
            capability["permissions"],
            serde_json::json!([
                // Every application command, generated from generate_handler!;
                // the overlay capability gets only the Stop command.
                "app-commands",
                // Signed updates: check, close the update resource, relaunch after install.
                "updater:allow-check",
                "core:resources:allow-close",
                "process:allow-restart",
                "core:event:allow-listen",
                "core:event:allow-unlisten",
                "core:image:allow-new",
                "core:window:allow-close",
                "core:window:allow-internal-toggle-maximize",
                "core:window:allow-is-maximized",
                "core:window:allow-is-visible",
                "core:window:allow-minimize",
                "core:window:allow-set-badge-count",
                "core:window:allow-set-overlay-icon",
                // A watched stream's full screen, in the window's own Space on macOS (T13).
                "core:window:allow-set-simple-fullscreen",
                "core:window:allow-start-dragging",
                "core:window:allow-toggle-maximize",
                "deep-link:allow-get-current",
                "global-shortcut:allow-register",
                "global-shortcut:allow-unregister",
                "notification:default",
                {
                    "identifier": "opener:allow-open-url",
                    "allow": [
                        { "url": "http://*" },
                        { "url": "https://*" },
                        // The desktop "Open settings" pages for a refused microphone and camera.
                        { "url": "ms-settings:privacy-microphone" },
                        { "url": "ms-settings:privacy-webcam" },
                        {
                            "url": "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"
                        },
                        {
                            "url": "x-apple.systempreferences:com.apple.preference.security?Privacy_Camera"
                        }
                    ]
                }
            ])
        );
    }

    #[test]
    fn every_main_window_capability_grants_app_commands() {
        for (name, source) in [
            ("main", include_str!("../capabilities/main.json")),
            ("mobile", include_str!("../capabilities/mobile.json")),
        ] {
            let capability: serde_json::Value = serde_json::from_str(source).unwrap();
            assert_eq!(capability["windows"], serde_json::json!(["main"]), "{name}");
            assert!(
                capability["permissions"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|entry| entry == "app-commands"),
                "{name} main window cannot invoke app commands"
            );
        }
    }

    #[test]
    fn the_opener_allow_list_holds_only_web_links_and_the_fixed_privacy_pages() {
        let capability: serde_json::Value =
            serde_json::from_str(include_str!("../capabilities/main.json")).unwrap();
        let opener = capability["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["identifier"] == "opener:allow-open-url")
            .expect("the opener permission is listed");
        assert_eq!(
            opener["allow"],
            serde_json::json!([
                { "url": "http://*" },
                { "url": "https://*" },
                { "url": "ms-settings:privacy-microphone" },
                { "url": "ms-settings:privacy-webcam" },
                { "url": "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone" },
                { "url": "x-apple.systempreferences:com.apple.preference.security?Privacy_Camera" }
            ])
        );
    }

    #[test]
    fn network_diagnostic_uses_closed_route_labels_and_redacts_ids() {
        let value = serde_json::to_value(NetworkDiagnostic {
            routes: Some(network_route_diagnostic(
                hub_app::AccountNetworkRouteReport {
                    delivery_routes: 1,
                    ..hub_app::AccountNetworkRouteReport::default()
                },
            )),
            delivery: None,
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
            friend_packet_rejections: vec![FriendPacketRejectionDiagnostic {
                failure_family: "sender_authority",
            }],
            attachment_transfers: vec![super::attachment_transfer_diagnostic(
                hub_app::AttachmentTransferStats {
                    bytes: 4_000_000,
                    elapsed_ms: 2_000,
                    ranges: 16,
                    holders: 1,
                    transport: hub_app::AttachmentTransferTransport::Relay,
                    rtt_ms: Some(40),
                    mean_range_ms: 125,
                    retries: 1,
                    stalls: 0,
                    complete: true,
                },
            )],
        })
        .unwrap();

        let mut fields = value
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        fields.sort_unstable();
        assert_eq!(
            fields,
            [
                "attachmentTransfers",
                "delivery",
                "friendPacketRejections",
                "lastRefreshFailure",
                "lifecycle",
                "networkFailure",
                "networkOwner",
                "networkState",
                "routes",
            ]
        );
        assert_eq!(value["networkState"], "ready");
        assert_eq!(value["networkOwner"], "full");
        assert_eq!(value["routes"]["deliveryRoutes"], 1);
        assert!(value["routes"].get("roomLiveContactRoutes").is_none());
        assert!(
            value["routes"]
                .get("roomJoinRequestReceiverRoutes")
                .is_none()
        );
        assert_eq!(value["lifecycle"]["events"][0]["operation"], "full_start");
        assert_eq!(
            value["friendPacketRejections"],
            serde_json::json!([{ "failureFamily": "sender_authority" }])
        );
        assert_eq!(
            value["attachmentTransfers"],
            serde_json::json!([{
                "bytes": 4_000_000,
                "elapsedMs": 2_000,
                "bytesPerSecond": 2_000_000,
                "ranges": 16,
                "holders": 1,
                "transport": "relay",
                "rttMs": 40,
                "meanRangeMs": 125,
                "retries": 1,
                "stalls": 0,
                "complete": true,
            }])
        );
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
                "network diagnostic exposed forbidden field {forbidden}"
            );
        }
    }

    #[test]
    fn delivery_retry_diagnostic_serializes_exact_delivery_contract() {
        let diagnostic = delivery_retry_diagnostic(DeliveryRetryRuntimeSnapshot {
            trigger: DeliveryRetryTrigger::RecoveryCoalesced,
            report: DeliveryRetryRuntimeReport {
                exact: ExactDeliveryRetryDiagnostics {
                    backoff_waiting: 1,
                    representative_backoff: Some(ExactDeliveryBackoff {
                        lane: ExactDeliveryLane::Generic,
                        attempt_count: 2,
                        deadline_bucket: ExactDeliveryDeadlineBucket::WithinTwoMinutes,
                    }),
                    representative_failure: Some(ExactDeliveryFailure {
                        lane: ExactDeliveryLane::Generic,
                        stage: ExactDeliveryFailureStage::Connect,
                        code: NonZeroU16::new(31).unwrap(),
                    }),
                },
                ..DeliveryRetryRuntimeReport::default()
            },
            retained_exact_failure: Some(ExactDeliveryFailure {
                lane: ExactDeliveryLane::Generic,
                stage: ExactDeliveryFailureStage::ReceiptSettlement,
                code: NonZeroU16::new(41).unwrap(),
            }),
        });

        let value = serde_json::to_value(diagnostic).unwrap();
        let expected = [
            ("trigger", serde_json::json!("recovery_coalesced")),
            ("exactBackoffWaiting", serde_json::json!(1)),
            ("representativeBackoffLane", serde_json::json!("generic")),
            ("representativeBackoffAttemptCount", serde_json::json!(2)),
            (
                "representativeBackoffDeadline",
                serde_json::json!("within_2_minutes"),
            ),
            ("representativeFailureLane", serde_json::json!("generic")),
            ("representativeFailureStage", serde_json::json!("connect")),
            ("representativeFailureCode", serde_json::json!(31)),
            ("retainedFailureLane", serde_json::json!("generic")),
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
                DesktopStateError::SpaceAuthorityUnavailable,
                "space_authority_unavailable",
            ),
            (
                DesktopStateError::SpaceAttachmentSelectionInvalid,
                "space_attachment_selection_invalid",
            ),
            (
                DesktopStateError::AttachmentMetadataUnremovable,
                "attachment_metadata_unremovable",
            ),
            (
                DesktopStateError::SpaceAttachmentSelectionExpired,
                "space_attachment_selection_expired",
            ),
            (
                DesktopStateError::SpaceAttachmentSelectionInUse,
                "space_attachment_selection_in_use",
            ),
            (
                DesktopStateError::SpaceAttachmentSelectionCapacity,
                "space_attachment_selection_capacity",
            ),
            (
                DesktopStateError::SpaceAttachmentSelectionEntropyUnavailable,
                "backend_unavailable",
            ),
            (
                DesktopStateError::SpaceAttachmentPickerUnavailable,
                "space_attachment_picker_unavailable",
            ),
            (
                DesktopStateError::SpaceAttachmentSourceUnavailable,
                "space_attachment_source_unavailable",
            ),
            (
                DesktopStateError::SpaceAttachmentSelectionFull,
                "space_attachment_selection_full",
            ),
            (
                DesktopStateError::SpaceAttachmentPasteTooLarge,
                "space_attachment_paste_too_large",
            ),
            (
                DesktopStateError::SpaceAttachmentPasteInvalid,
                "space_attachment_paste_invalid",
            ),
            (
                DesktopStateError::SpaceAttachmentStagingUnavailable,
                "space_attachment_staging_unavailable",
            ),
            (
                DesktopStateError::PlatformVaultUnavailable,
                "platform_vault_unavailable",
            ),
            (
                DesktopStateError::PlatformVaultAccessFailed,
                "platform_vault_access_failed",
            ),
            (
                DesktopStateError::DirectMessageReplyOutsideConversation,
                "direct_message_reply_outside_conversation",
            ),
            (
                DesktopStateError::DirectMessageChangeUnavailable,
                "direct_message_change_unavailable",
            ),
            (
                DesktopStateError::DirectMessageEditEmpty,
                "direct_message_edit_empty",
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
            ScopedErrorKind::ChannelCatchingUp.code(),
            ScopedErrorKind::NotFound.code(),
            ScopedErrorKind::Rejected.code(),
            ScopedErrorKind::NetworkUnavailable.code(),
            ScopedErrorKind::StorageUnavailable.code(),
            ScopedErrorKind::AudioUnavailable.code(),
            ScopedErrorKind::AttachmentNotDownloaded.code(),
            ScopedErrorKind::AttachmentPreviewTooLarge.code(),
            ScopedErrorKind::ReplyTargetOutsideChannel.code(),
            ScopedErrorKind::WordFilterBlocked.code(),
            ScopedErrorKind::ChangeTooLarge.code(),
            ScopedErrorKind::VoiceCallFull.code(),
            ScopedErrorKind::VoiceCallFullCapacity.code(),
            ScopedErrorKind::VoiceCallNeedsUpdate.code(),
            ScopedErrorKind::UpdateRequired.code(),
            ScopedErrorKind::SendPaced.code(),
            ScopedErrorKind::NewcomerProbation.code(),
            ScopedErrorKind::MirrorNotPermitted.code(),
            ScopedErrorKind::JoinRequestsFull.code(),
            ScopedErrorKind::OwnershipOfferNotOwner.code(),
            ScopedErrorKind::OwnershipOfferClosed.code(),
            ScopedErrorKind::OwnershipOfferSelf.code(),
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

    /// Plan slice N1: a refused relay list names the refused entry beside
    /// its code, and nothing else does.
    #[test]
    fn relay_url_refusals_name_their_entry() {
        use hub_net::CustomRelaysError;

        let cases = [
            (CustomRelaysError::Empty, "relay_urls_empty", None),
            (CustomRelaysError::TooMany, "relay_urls_too_many", None),
            (
                CustomRelaysError::Invalid { index: 0 },
                "relay_url_invalid",
                Some(0),
            ),
            (
                CustomRelaysError::Scheme { index: 1 },
                "relay_url_scheme",
                Some(1),
            ),
            (
                CustomRelaysError::TooLong { index: 2 },
                "relay_url_too_long",
                Some(2),
            ),
            (
                CustomRelaysError::Duplicate { index: 1 },
                "relay_url_duplicate",
                Some(1),
            ),
        ];
        for (error, code, entry) in cases {
            let expected = match entry {
                Some(entry) => serde_json::json!({ "code": code, "entry": entry }),
                None => serde_json::json!({ "code": code }),
            };
            assert_eq!(
                serde_json::to_value(CommandError::from(DesktopStateError::RelayUrlsInvalid(
                    error
                )))
                .unwrap(),
                expected
            );
        }
        assert_eq!(
            serde_json::to_value(CommandError::from(
                DesktopStateError::RelaySettingsUnavailable
            ))
            .unwrap(),
            serde_json::json!({ "code": "relay_settings_unavailable" })
        );
        assert_eq!(
            serde_json::to_value(CommandError::from(DesktopStateError::RelayUnreachable {
                index: 2
            }))
            .unwrap(),
            serde_json::json!({ "code": "relay_unreachable", "entry": 2 })
        );
    }

    #[test]
    fn json_body_bytes_reads_one_base64_string_and_refuses_anything_else() {
        let encoded = data_encoding::BASE64.encode(b"frame bytes");
        assert_eq!(
            json_body_bytes(&serde_json::json!({ "frame": encoded }), "frame", 64),
            Some(b"frame bytes".to_vec())
        );
        assert_eq!(
            json_body_bytes(&serde_json::json!({ "piece": encoded }), "frame", 64),
            None
        );
        assert_eq!(
            json_body_bytes(&serde_json::json!({ "frame": 7 }), "frame", 64),
            None
        );
        assert_eq!(
            json_body_bytes(&serde_json::json!({ "frame": "not base64!" }), "frame", 64),
            None
        );
        // One byte over the limit: the text length check refuses before decoding.
        let over = data_encoding::BASE64.encode(&[0_u8; 49]);
        assert_eq!(
            json_body_bytes(&serde_json::json!({ "frame": over }), "frame", 48),
            None
        );
    }
}

#[tauri::command]
pub async fn send_dm_typing(
    peer_account_id: String,
    active: bool,
    state: Active,
) -> Result<crate::state::DmTypingResponse, CommandError> {
    state
        .send_dm_typing(peer_account_id, active)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn dm_poke_state(
    peer_account_id: String,
    state: Active,
) -> Result<crate::state::DmPokeStateResponse, CommandError> {
    state
        .dm_poke_state(peer_account_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn send_dm_poke(
    peer_account_id: String,
    state: Active,
) -> Result<crate::state::DmPokeResponse, CommandError> {
    state
        .send_dm_poke(peer_account_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn dm_poke_settings(
    state: Active,
) -> Result<crate::state::PokeSettingsResponse, CommandError> {
    state.poke_settings().await.map_err(Into::into)
}

/// Sets the signed "Receive pokes" opt-in and republishes the profile card.
#[tauri::command]
pub async fn set_poke_receive(
    enabled: bool,
    app: AppHandle,
    state: Active,
) -> Result<AppSnapshot, CommandError> {
    let result = state.set_poke_receive(enabled).await;
    emit_snapshot_result(&app, &state, result)
}

#[tauri::command]
pub async fn set_dm_poke_muted(
    peer_account_id: String,
    muted: bool,
    state: Active,
) -> Result<crate::state::DmPokeStateResponse, CommandError> {
    state
        .set_dm_poke_muted(peer_account_id, muted)
        .await
        .map_err(Into::into)
}

/// Swarm hooks: a modified client sends one poke without the local gates.
#[tauri::command]
pub async fn swarm_poke_forced(
    peer_account_id: String,
    at_ms: u64,
    state: Active,
) -> Result<crate::state::DmPokeResponse, CommandError> {
    #[cfg(feature = "swarm-hooks")]
    {
        return state
            .poke_forced(peer_account_id, at_ms)
            .await
            .map_err(Into::into);
    }
    #[cfg(not(feature = "swarm-hooks"))]
    {
        let _ = (peer_account_id, at_ms, state);
        Err(CommandError::from_code("swarm_hooks_disabled"))
    }
}

/// Swarm hooks: a burst of fresh forced pokes.
#[tauri::command]
pub async fn swarm_poke_flood(
    peer_account_id: String,
    count: u32,
    state: Active,
) -> Result<u32, CommandError> {
    #[cfg(feature = "swarm-hooks")]
    {
        return state
            .poke_flood(peer_account_id, count)
            .await
            .map_err(Into::into);
    }
    #[cfg(not(feature = "swarm-hooks"))]
    {
        let _ = (peer_account_id, count, state);
        Err(CommandError::from_code("swarm_hooks_disabled"))
    }
}

/// Swarm hooks: the receiver's delivered/dropped counts and auto-mute.
#[tauri::command]
pub async fn swarm_poke_stats(
    peer_account_id: String,
    state: Active,
) -> Result<crate::state::DmPokeStatsResponse, CommandError> {
    #[cfg(feature = "swarm-hooks")]
    {
        return state.poke_stats(peer_account_id).await.map_err(Into::into);
    }
    #[cfg(not(feature = "swarm-hooks"))]
    {
        let _ = (peer_account_id, state);
        Err(CommandError::from_code("swarm_hooks_disabled"))
    }
}

/// #37: how far off this device's clock is against our servers, in ms (positive: behind),
/// when that is worth telling the user; `null` otherwise. The `messageClock` invalidation
/// scope says when it changed.
#[tauri::command]
pub fn message_clock_notice(state: Active) -> Option<i64> {
    state.message_clock_notice()
}
