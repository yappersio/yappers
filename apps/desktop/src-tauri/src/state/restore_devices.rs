//! Test round 2026-10-15 #32/#34: the restore step's backup search and its "Remove devices you
//! no longer use" list, and the Devices page's "I still use it".
//!
//! The backup search runs in the app (`hub_app::account_restore::backup_search`); this reads its
//! progress without applying anything. An explicit action for the installed copy replays its
//! history, applies its native settings and hands the webview its documents. The
//! webview then finishes the import with `finish_account_backup_import`.
//!
//! Owner request 2026-11-06: asking a friend outside a restore, on any device, first shows what
//! the copy would add (`BackupMergeReviewResponse`); `merge_friend_backup` then merges it,
//! filling only the settings this device has not set, and `decline_friend_backup` drops it.
use hub_app::{
    BackupMergeReview, OwnDeviceReview, RestoreAskPhase, RestoreBackupAction,
    RestoreBackupAskOutcome, RestoreBackupPreview, RestoreBackupSearchStatus,
};
use hub_store::{
    InstalledRestoreBackup, RestoreAttemptSource, RestoreCopyKey, ReviewedBackupDecision,
};
use serde::{Deserialize, Serialize};

use super::account_state_import::{
    FrontendPreferenceDocumentResponse, FrontendPreferencesResponse, HistoryResponse,
    PreparedAccountBackupAction, frontend_preferences, space_names,
};
use super::{DesktopState, DesktopStateError, encode_id};

/// Local IPC only. Compare the entire supplied representation with a verified native
/// key. The webview never constructs an adoption decision or chooses its disposition.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RestoreCopyResponse {
    owner: String,
    version: String,
    author_device_id: String,
    #[serde(deserialize_with = "Option::<u32>::deserialize")]
    author_generation: Option<u32>,
    ciphertext_hash: String,
}

impl From<RestoreCopyKey> for RestoreCopyResponse {
    fn from(key: RestoreCopyKey) -> Self {
        Self {
            owner: encode_id(key.owner.as_bytes()),
            version: key.version.counter.to_string(),
            author_device_id: encode_id(key.version.author_device_id.as_bytes()),
            author_generation: key.author_generation,
            ciphertext_hash: encode_id(&key.ciphertext_hash),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum RestoreBackupCommand {
    Fetch {
        target: String,
    },
    Install {
        key: RestoreCopyResponse,
        token: String,
    },
    Defer {
        key: RestoreCopyResponse,
        token: String,
    },
    Apply {
        key: RestoreCopyResponse,
    },
    Retry {},
}

impl RestoreBackupCommand {
    fn install(key: RestoreCopyKey, token: [u8; 32]) -> Self {
        Self::Install {
            key: key.into(),
            token: encode_id(&token),
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum RestoreBackupSearchResponse {
    None,
    Searching {
        device_name: Option<String>,
        device_synced: bool,
        until_ms: u64,
        foreground: bool,
        /// #65: the source noted for this restore ("device", "friend", "file", "empty").
        source: Option<&'static str>,
    },
    Found {
        version: String,
    },
    NeedsUnlock {
        action: RestoreBackupCommand,
    },
    Changed,
    Failed,
    /// After "continue without backup", or for a copy older than a known newer backup: a
    /// friend's copy waits for `confirm_restore_backup`.
    ConfirmInstall {
        action: RestoreBackupCommand,
        holder_account: Option<String>,
        holder_name: Option<String>,
        version: String,
        found_at_ms: u64,
        /// #64: when the copy was made and what it holds; `null` when unreadable here.
        preview: Option<RestoreBackupPreviewResponse>,
        /// RT-12: the version of a newer backup of this account the restore learned of; this
        /// copy is older.
        newer_known: Option<String>,
    },
    /// #59: the person asked a friend directly; `phase` is connecting, found or restoring.
    Asking {
        holder_name: Option<String>,
        phase: &'static str,
    },
    Installed {
        key: Option<RestoreCopyResponse>,
        history: Option<HistoryResponse>,
        version: String,
        contacts: usize,
        contacts_waiting: usize,
        contacts_failed: usize,
        spaces: usize,
        /// Signed records and lanes that stay out until a friend or device syncs them.
        records_left: usize,
        /// Only after a completed apply, for `finish_account_backup_import`.
        ciphertext_hash: Option<String>,
        /// The webview's documents and the settings that did not apply, once.
        preferences: Option<FrontendPreferencesResponse>,
        settings_skipped: Vec<String>,
    },
    Ended {
        installed: bool,
    },
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreBackupPreviewResponse {
    created_at_ms: Option<u64>,
    contacts: usize,
    spaces: usize,
}

impl From<RestoreBackupPreview> for RestoreBackupPreviewResponse {
    fn from(preview: RestoreBackupPreview) -> Self {
        Self {
            created_at_ms: preview.created_at_ms,
            contacts: preview.contacts,
            spaces: preview.spaces,
        }
    }
}

/// RT-2 (fix 3): one holder that answered the restore as a friend, for the person to keep.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreAnsweredFriendResponse {
    account_id: String,
    /// The friend's verified profile name, when it is a contact here.
    name: Option<String>,
}

/// #59: what a direct ask of a friend for the backup ended with, and the search after it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreBackupAskResponse {
    /// installed, needs_confirm, review, no_copy, unreachable, needs_unlock or invalid_code.
    outcome: &'static str,
    status: RestoreBackupSearchResponse,
    /// With `review`: what the friend's copy would add here.
    review: Option<BackupMergeReviewResponse>,
}

/// Owner request 2026-11-06: what a friend's copy would add to this device, before anything
/// merges. Names only, never ids.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupMergeReviewResponse {
    holder_name: Option<String>,
    /// When the copy was made; `null` for a copy without the date.
    created_at_ms: Option<u64>,
    /// The friends it brings back, by name; `null` for one this device knows no name of.
    friends: Vec<Option<String>>,
    /// The Spaces it brings back, by the copy's name for each; `null` without one.
    spaces: Vec<Option<String>>,
    /// The native settings it fills: set in the copy, never set here.
    settings: usize,
    /// The copy's webview documents: the webview counts and fills the ones it has not set.
    documents: Vec<FrontendPreferenceDocumentResponse>,
}

/// What `merge_friend_backup` added: the friends back (and waiting or not verified yet), the
/// Spaces back, and the native settings it filled; the webview fills its own documents.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupMergeResponse {
    contacts: usize,
    contacts_waiting: usize,
    contacts_failed: usize,
    spaces: usize,
    settings: usize,
    preferences: FrontendPreferencesResponse,
    settings_skipped: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnDeviceResponse {
    device_id: String,
    device_generation: u32,
    name: Option<String>,
    platform: Option<String>,
    last_seen_ms: Option<u64>,
    /// Pre-selected for removal: not seen for 14 days.
    unused: bool,
    /// On a restored device, not seen since this restore: the restore step pre-selects it too.
    unseen_since_restore: bool,
    inactive: bool,
}

impl OwnDeviceResponse {
    fn from_review(mut device: OwnDeviceReview, kept: bool) -> Self {
        if kept {
            device.unused = false;
            device.unseen_since_restore = false;
        }
        Self {
            device_id: encode_id(device.device_id.as_bytes()),
            device_generation: device.device_generation,
            name: device.name,
            platform: device.platform,
            last_seen_ms: device.last_seen_ms,
            unused: device.unused,
            unseen_since_restore: device.unseen_since_restore,
            inactive: device.inactive,
        }
    }
}

/// Overlapping applies wait for one result without holding a mutex through the
/// platform prompt or file replay. Dropping the sole sender also wakes waiters on error.
pub(super) enum RestorePreferences {
    Applying {
        key: RestoreCopyKey,
        done: tokio::sync::watch::Receiver<()>,
    },
    Delivered(Box<DeliveredRestorePreferences>),
}

/// Only an explicit apply may authorize a subsequent acknowledgement. The same signed
/// copy can be selected again with a different attempt, history or settings decision.
pub(super) struct DeliveredRestorePreferences {
    key: RestoreCopyKey,
    decision: Option<ReviewedBackupDecision>,
    preferences: Option<FrontendPreferencesResponse>,
    settings_skipped: Vec<String>,
    history: Option<hub_app::AccountHistoryImport>,
}

impl RestorePreferences {
    pub(super) fn matches(
        &self,
        key: RestoreCopyKey,
        review: Option<&ReviewedBackupDecision>,
    ) -> bool {
        matches!(self, Self::Delivered(d) if d.key == key && d.decision.as_ref() == review)
    }
}

impl RestoreBackupSearchResponse {
    fn installed(
        installed: InstalledRestoreBackup,
        pending: bool,
        delivered: Option<&DeliveredRestorePreferences>,
    ) -> Self {
        Self::Installed {
            key: pending.then(|| installed.key.into()),
            version: installed.key.version.counter.to_string(),
            contacts: installed.contacts,
            contacts_waiting: installed.contacts_waiting,
            contacts_failed: installed.contacts_failed,
            spaces: installed.spaces,
            records_left: installed.records_left,
            ciphertext_hash: delivered.map(|d| encode_id(&d.key.ciphertext_hash)),
            preferences: delivered.and_then(|d| d.preferences.clone()),
            settings_skipped: delivered
                .map(|d| d.settings_skipped.clone())
                .unwrap_or_default(),
            history: delivered.and_then(|d| d.history.clone()).map(Into::into),
        }
    }
}

/// #65: the webview's name of a restore source.
fn restore_source_name(source: RestoreAttemptSource) -> &'static str {
    match source {
        RestoreAttemptSource::Device => "device",
        RestoreAttemptSource::Friend => "friend",
        RestoreAttemptSource::File => "file",
        RestoreAttemptSource::Empty => "empty",
    }
}

/// #65: a restore source from the webview; any other name is none.
fn restore_source(name: &str) -> Option<RestoreAttemptSource> {
    [
        RestoreAttemptSource::Device,
        RestoreAttemptSource::Friend,
        RestoreAttemptSource::File,
        RestoreAttemptSource::Empty,
    ]
    .into_iter()
    .find(|source| restore_source_name(*source) == name)
}

/// How long "I still use it" silences a device's unused flag.
const KEEP_SILENCE_MS: u64 = 30 * 24 * 60 * 60 * 1_000;

impl DesktopState {
    pub async fn restore_backup_search(
        &self,
    ) -> Result<RestoreBackupSearchResponse, DesktopStateError> {
        self.require_app_unlocked()?;
        use RestoreBackupSearchResponse as Response;
        let status = self.app.restore_backup_search_status();
        let action = self.app.restore_backup_action();
        // A failed secondary fetch can outlive the pass that published an
        // installation. The outstanding delivery still needs its acknowledgement.
        if let Some(RestoreBackupSearchStatus::Installed { key, .. }) = &status
            && let Some(done) = self.app.installed_restore_backup()
            && done.key == *key
        {
            return Ok(Response::installed(done, true, None));
        }
        match action {
            Some(RestoreBackupAction::Changed) => return Ok(Response::Changed),
            Some(RestoreBackupAction::Failed) => return Ok(Response::Failed),
            _ => {}
        }
        Ok(match status {
            None => RestoreBackupSearchResponse::None,
            Some(RestoreBackupSearchStatus::Searching {
                until_ms,
                foreground,
            }) => {
                let device = self.app.restore_backup_device();
                RestoreBackupSearchResponse::Searching {
                    device_synced: device.as_ref().is_some_and(|(_, _, synced)| *synced),
                    device_name: device.map(|(id, name, _)| {
                        name.unwrap_or_else(|| encode_id(id.as_bytes()).chars().take(8).collect())
                    }),
                    until_ms,
                    foreground,
                    source: self.app.restore_attempt_source().map(restore_source_name),
                }
            }
            // A skipped window can project a begun row as Found while the worker
            // needs the root to resume it. Do not strand that action behind Found.
            Some(RestoreBackupSearchStatus::Found { version })
                if !matches!(action, Some(RestoreBackupAction::NeedsInstallUnlock { .. })) =>
            {
                RestoreBackupSearchResponse::Found {
                    version: version.to_string(),
                }
            }
            Some(
                RestoreBackupSearchStatus::NeedsUnlock | RestoreBackupSearchStatus::Found { .. },
            ) => {
                let action = match action {
                    Some(RestoreBackupAction::NeedsFetchUnlock { target }) => {
                        RestoreBackupCommand::Fetch {
                            target: encode_id(target.as_bytes()),
                        }
                    }
                    Some(RestoreBackupAction::NeedsInstallUnlock { key, token }) => {
                        RestoreBackupCommand::install(key, token)
                    }
                    _ => return Ok(Response::Changed),
                };
                Response::NeedsUnlock { action }
            }
            Some(RestoreBackupSearchStatus::ConfirmInstall {
                review_token,
                holder_account,
                holder_name,
                version,
                found_at_ms,
                preview,
                newer_known,
            }) => {
                let Some(RestoreBackupAction::Review { key, token }) = action else {
                    return Ok(Response::Changed);
                };
                // Action and preview are published separately. A replacement with an
                // identical counter must never inherit another copy's preview.
                if review_token != Some(token) || version != key.version.counter {
                    return Ok(Response::Changed);
                }
                Response::ConfirmInstall {
                    action: RestoreBackupCommand::install(key, token),
                    holder_account: holder_account.map(|account| encode_id(account.as_bytes())),
                    holder_name,
                    version: version.to_string(),
                    found_at_ms,
                    preview: preview.map(Into::into),
                    newer_known: newer_known.map(|version| version.to_string()),
                }
            }
            Some(RestoreBackupSearchStatus::Asking { holder_name, phase }) => {
                RestoreBackupSearchResponse::Asking {
                    holder_name,
                    phase: match phase {
                        RestoreAskPhase::Connecting => "connecting",
                        RestoreAskPhase::Found => "found",
                        RestoreAskPhase::Restoring => "restoring",
                    },
                }
            }
            Some(RestoreBackupSearchStatus::Installed {
                key,
                contacts,
                contacts_waiting,
                contacts_failed,
                spaces,
                records_left,
                ..
            }) => {
                let installed = InstalledRestoreBackup {
                    key,
                    contacts,
                    contacts_waiting,
                    contacts_failed,
                    spaces,
                    records_left,
                };
                Response::installed(installed, false, None)
            }
            Some(RestoreBackupSearchStatus::Ended { installed }) => Response::Ended { installed },
        })
    }

    async fn check_restore_session(
        &self,
        prepared: &PreparedAccountBackupAction,
    ) -> Result<(), DesktopStateError> {
        self.require_app_unlocked()?;
        self.require_account_backup_binding(prepared)
            .await
            .map_err(|_| DesktopStateError::BackupNotPending)
    }

    pub async fn confirm_restore_backup(
        &self,
        action: RestoreBackupCommand,
        root_password: Option<String>,
    ) -> Result<RestoreBackupSearchResponse, DesktopStateError> {
        use RestoreBackupSearchResponse as Response;
        self.require_app_unlocked()?;
        match action {
            RestoreBackupCommand::Retry {} => self.app.retry_restore_backup_search(),
            RestoreBackupCommand::Defer { key, token } => {
                let Some(RestoreBackupAction::Review {
                    key: native,
                    token: held,
                }) = self.app.restore_backup_action()
                else {
                    return Ok(Response::Changed);
                };
                if key != RestoreCopyResponse::from(native) || token != encode_id(&held) {
                    return Ok(Response::Changed);
                }
                match self.app.defer_restore_review(native, held).await {
                    Ok(()) => {}
                    Err(hub_app::AccountBackupImportError::Changed) => {
                        return Ok(Response::Changed);
                    }
                    Err(_) => return Ok(Response::Failed),
                }
            }
            RestoreBackupCommand::Fetch { target } => {
                let Some(expected @ RestoreBackupAction::NeedsFetchUnlock { target: holder }) =
                    self.app.restore_backup_action()
                else {
                    return Ok(Response::Changed);
                };
                if target != encode_id(holder.as_bytes()) {
                    return Ok(Response::Changed);
                }
                let binding = self
                    .capture_device_unlock_binding(DesktopStateError::BackupNotPending)
                    .await?;
                let opened = self.open_root_for_action(root_password).await?;
                let _guard = opened.then(|| super::CloseRootOnDrop(&self.app));
                self.require_app_unlocked()?;
                self.open_network_content().await;
                let endpoint = self
                    .network
                    .lock()
                    .await
                    .account_endpoint(std::sync::Arc::clone(&self.app))
                    .await
                    .map_err(|_| DesktopStateError::FriendNetworkUnavailable)?;
                {
                    let _operation = self.operations.read().await;
                    self.require_app_unlocked()?;
                    if !self.device_unlock_binding_is_current(&binding)
                        || self.app.restore_backup_action() != Some(expected)
                    {
                        return Ok(Response::Changed);
                    }
                }
                match self.app.retry_restore_backup_fetch(&endpoint, holder).await {
                    Err(hub_app::AccountBackupImportError::Changed) => {
                        return Ok(Response::Changed);
                    }
                    Err(_) | Ok(RestoreBackupAskOutcome::Unreachable) => {
                        return Ok(Response::Failed);
                    }
                    Ok(_) => {}
                }
            }
            RestoreBackupCommand::Install { key, token } => {
                let Some(
                    expected @ (RestoreBackupAction::Review {
                        key: native,
                        token: held,
                    }
                    | RestoreBackupAction::NeedsInstallUnlock {
                        key: native,
                        token: held,
                    }),
                ) = self.app.restore_backup_action()
                else {
                    return Ok(Response::Changed);
                };
                if key != RestoreCopyResponse::from(native) || token != encode_id(&held) {
                    return Ok(Response::Changed);
                }
                let prepared = self
                    .prepare_account_backup_action(key.owner)
                    .await
                    .map_err(|_| DesktopStateError::BackupNotPending)?;
                let current = || {
                    self.app.restore_backup_action() == Some(expected)
                        && hub_app::run_store_work(|| self.app.restore_backup_review_current(held))
                };
                if !current() {
                    return Ok(Response::Changed);
                }
                let opened = self.open_root_for_action(root_password).await?;
                let _guard = opened.then(|| super::CloseRootOnDrop(&self.app));
                self.check_restore_session(&prepared).await?;
                let root = self
                    .app
                    .unlock_local_root_platform_user()
                    .await
                    .map_err(super::device::map_root_unlock_error)?;
                let result = async {
                    self.check_restore_session(&prepared).await?;
                    if !current() {
                        return Ok(Response::Changed);
                    }
                    let _import = self
                        .claim_import()
                        .map_err(|_| DesktopStateError::BackupNotPending)?;
                    let result = hub_app::run_store_work(|| {
                        self.app.install_reviewed_restore_backup(&root, held)
                    });
                    self.check_restore_session(&prepared).await?;
                    match result {
                        Ok(true) => match self.app.installed_restore_backup() {
                            Some(done) if done.key == native => {
                                Ok(Response::installed(done, true, None))
                            }
                            _ => Ok(Response::Changed),
                        },
                        Ok(false) | Err(hub_app::AccountBackupImportError::Changed) => {
                            Ok(Response::Changed)
                        }
                        Err(_) => Ok(Response::Failed),
                    }
                }
                .await;
                root.lock();
                return result;
            }
            RestoreBackupCommand::Apply { key } => {
                return self.apply_restore_backup(key, root_password).await;
            }
        }
        self.restore_backup_search().await
    }

    /// Replay history under the same explicit action as settings. The acknowledgement
    /// later verifies the decision again and never has to prompt for the root.
    async fn apply_restore_backup(
        &self,
        requested: RestoreCopyResponse,
        root_password: Option<String>,
    ) -> Result<RestoreBackupSearchResponse, DesktopStateError> {
        use RestoreBackupSearchResponse as Response;
        let Some(installed) = self.app.installed_restore_backup() else {
            return Ok(Response::Changed);
        };
        let key = installed.key;
        if requested != RestoreCopyResponse::from(key) {
            return Ok(Response::Changed);
        }
        let prepared = self
            .prepare_account_backup_action(requested.owner)
            .await
            .map_err(|_| DesktopStateError::BackupNotPending)?;
        let mut delivered = self.restore_preferences.lock().await;
        let mut waited = false;
        if let Some(RestorePreferences::Applying { key: busy, done }) = delivered.as_ref()
            && *busy == key
            && done.has_changed().is_ok()
        {
            let mut done = done.clone();
            drop(delivered);
            let _ = done.changed().await;
            delivered = self.restore_preferences.lock().await;
            waited = true;
        }
        self.check_restore_session(&prepared).await?;
        if self.app.installed_restore_backup() != Some(installed) {
            return Ok(Response::Changed);
        }
        // Repeated apply after a lost response returns the very same documents.
        if let Some(RestorePreferences::Delivered(held)) = delivered.as_ref()
            && held.key == key
            && self
                .app
                .restore_delivery_matches(key, held.decision.as_ref())
        {
            return Ok(Response::installed(installed, true, Some(held)));
        }
        if waited {
            return Ok(Response::Failed);
        }
        let _import = self
            .claim_import()
            .map_err(|_| DesktopStateError::BackupNotPending)?;
        let (_complete, done) = tokio::sync::watch::channel(());
        *delivered = Some(RestorePreferences::Applying { key, done });
        drop(delivered);
        let saved = hub_app::run_store_work(|| {
            self.app
                .store()
                .account_backup_adoptions()
                .resume_decision(key.owner)
        })
        .map_err(|_| DesktopStateError::BackupProjection)?;
        let Some(saved) = saved else {
            return Ok(Response::Changed);
        };
        let decision = saved.review;
        let current = || self.app.restore_delivery_matches(key, decision.as_ref());
        if !current()
            || hub_app::run_store_work(|| RestoreCopyKey::verify(key.owner, saved.pending.blob()))
                .ok()
                != Some(key)
            || decision
                .as_ref()
                .is_some_and(|r| r.mode() == hub_store::BackupDecisionMode::Settings)
        {
            return Ok(Response::Changed);
        }
        let has_history = !saved.history.is_empty()
            || hub_app::run_store_work(|| {
                self.app
                    .has_matching_staged_backup_history(key.owner, saved.pending.blob())
            })
            .map_err(|_| DesktopStateError::BackupProjection)?;
        drop(saved.history);
        drop(saved.pending);

        let history = if has_history {
            self.check_restore_session(&prepared).await?;
            if !current() {
                return Ok(Response::Changed);
            }
            let opened = self.open_root_for_action(root_password).await?;
            let _guard = opened.then(|| super::CloseRootOnDrop(&self.app));
            let root = self
                .app
                .unlock_local_root_platform_user()
                .await
                .map_err(super::device::map_root_unlock_error)?;
            let result = async {
                self.check_restore_session(&prepared).await?;
                let device = self
                    .app
                    .unlock_local_device_platform_user()
                    .await
                    .map_err(|_| DesktopStateError::DeviceAdminUnavailable)?
                    .into_shared_signing_device();
                self.check_restore_session(&prepared).await?;
                if !current() {
                    return Err(DesktopStateError::BackupNotPending);
                }
                self.app
                    .restore_backup_history(
                        &root,
                        &device,
                        key.ciphertext_hash,
                        decision.as_ref(),
                        false,
                    )
                    .await
                    .map_err(|_| DesktopStateError::BackupProjection)
            }
            .await;
            root.lock();
            Some(result?)
        } else {
            None
        };
        self.check_restore_session(&prepared).await?;
        if !current() {
            return Ok(Response::Changed);
        }
        if history.as_ref().is_some_and(|h| h.incomplete) {
            // Settings owns the explicit discard decision. Nothing is acknowledged here.
            let mut response = Response::installed(installed, true, None);
            if let Response::Installed {
                history: counts, ..
            } = &mut response
            {
                *counts = history.map(Into::into);
            }
            return Ok(response);
        }

        let mut delivered = self.restore_preferences.lock().await;
        self.check_restore_session(&prepared).await?;
        if !current() {
            return Ok(Response::Changed);
        }
        let preferences = self.app.restore_backup_preferences();
        if !current()
            || preferences
                .as_ref()
                .is_some_and(|(hash, _)| *hash != key.ciphertext_hash)
        {
            return Ok(Response::Changed);
        }
        let mut settings_skipped = Vec::new();
        let preferences = match preferences {
            Some((_, preferences)) => Some(
                self.install_native_preferences(&preferences, &mut settings_skipped)
                    .await,
            ),
            None => None,
        };
        if !current() {
            return Ok(Response::Changed);
        }
        let result = DeliveredRestorePreferences {
            key,
            decision,
            preferences,
            settings_skipped,
            history,
        };
        let response = Response::installed(installed, true, Some(&result));
        *delivered = Some(RestorePreferences::Delivered(Box::new(result)));
        self.check_restore_session(&prepared).await?;
        Ok(response)
    }

    /// #59 "Get your backup from a trusted friend": asks the friend named by `code` (a short or
    /// permanent friend code) or the known friend `account_id` directly, and installs the copy.
    pub async fn ask_friend_for_restore_backup(
        &self,
        code: Option<String>,
        account_id: Option<String>,
        root_password: Option<String>,
    ) -> Result<RestoreBackupAskResponse, DesktopStateError> {
        self.require_app_unlocked()?;
        let binding = self
            .capture_device_unlock_binding(DesktopStateError::BackupNotPending)
            .await?;
        let opened = self.open_root_for_action(root_password).await?;
        let _guard = opened.then(|| super::CloseRootOnDrop(&self.app));
        let client = self.short_code_client().await?;
        {
            let _operation = self.operations.read().await;
            self.require_app_unlocked()?;
            if !self.device_unlock_binding_is_current(&binding) {
                return Err(DesktopStateError::BackupNotPending);
            }
        }
        let outcome = match (code, account_id) {
            (Some(code), _) => {
                match client
                    .ask_restore_backup_by_code(code.trim(), super::now_ms())
                    .await
                {
                    Ok(outcome) => Some(outcome),
                    Err(error) => {
                        tracing::info!(
                            ?error,
                            "restore: the friend code for the backup ask did not resolve"
                        );
                        None
                    }
                }
            }
            (None, Some(account_id)) => {
                let holder = super::scoped_spaces::decode_hex_32(&account_id)
                    .map(hub_core::ids::AccountId::from_bytes)
                    .ok_or(DesktopStateError::InvalidAccountId)?;
                Some(client.ask_restore_backup_from(holder, None).await)
            }
            (None, None) => return Err(DesktopStateError::InvalidAccountId),
        };
        let outcome = match outcome {
            None => "invalid_code",
            Some(RestoreBackupAskOutcome::Installed) => "installed",
            Some(RestoreBackupAskOutcome::Incomplete) => "incomplete",
            Some(RestoreBackupAskOutcome::NoCopy) => "no_copy",
            Some(RestoreBackupAskOutcome::Unreachable) => "unreachable",
            Some(RestoreBackupAskOutcome::NeedsUnlock) => "needs_unlock",
            Some(RestoreBackupAskOutcome::NeedsConfirm) => "needs_confirm",
            Some(RestoreBackupAskOutcome::Review) => "review",
        };
        let review = if outcome == "review" {
            self.app
                .backup_merge_review()
                .map(|review| self.merge_review_response(review))
        } else {
            None
        };
        Ok(RestoreBackupAskResponse {
            outcome,
            status: self.restore_backup_search().await?,
            review,
        })
    }

    fn merge_review_response(&self, review: BackupMergeReview) -> BackupMergeReviewResponse {
        let preview = review.preview;
        let names = space_names(&preview.preferences);
        BackupMergeReviewResponse {
            holder_name: review.holder_name,
            created_at_ms: preview.created_at_ms,
            friends: preview
                .friends
                .into_iter()
                .map(|friend| friend.name)
                .collect(),
            spaces: preview
                .spaces
                .iter()
                .map(|room| names.get(room).cloned())
                .collect(),
            settings: self.unset_native_settings(&preview.preferences).len(),
            documents: frontend_preferences(&preview.preferences).documents,
        }
    }

    /// The person's yes to the reviewed copy: it merges (keeping no journal row, so nothing waits
    /// to resume) and the native settings never set here apply. The webview then fills the
    /// documents it has not set.
    pub async fn merge_friend_backup(&self) -> Result<BackupMergeResponse, DesktopStateError> {
        self.require_app_unlocked()?;
        let review = self
            .app
            .backup_merge_review()
            .ok_or(DesktopStateError::BackupNotPending)?;
        let adoption = self
            .app
            .merge_reviewed_backup()
            .await
            .map_err(|error| {
                tracing::warn!(?error, "backup: the friend's copy was not merged");
                match error {
                    hub_app::AccountBackupImportError::WaitingForUnlock => {
                        DesktopStateError::DeviceAdminUnavailable
                    }
                    _ => DesktopStateError::BackupProjection,
                }
            })?
            .ok_or(DesktopStateError::BackupNotPending)?;
        let added = review.preview.spaces.iter().copied().collect();
        let mut settings_skipped = Vec::new();
        let (preferences, settings) = match &adoption.preferences {
            Some(preferences) => {
                self.fill_native_preferences(preferences, &added, &mut settings_skipped)
                    .await
            }
            None => (frontend_preferences(&review.preview.preferences), 0),
        };
        Ok(BackupMergeResponse {
            contacts: adoption.contacts,
            contacts_waiting: adoption.contacts_waiting,
            contacts_failed: adoption.contacts_failed,
            spaces: adoption.spaces,
            settings,
            preferences,
            settings_skipped,
        })
    }

    /// The person's no to the reviewed copy: it goes.
    pub fn decline_friend_backup(&self) -> Result<(), DesktopStateError> {
        self.require_app_unlocked()?;
        self.app.decline_backup_merge();
        Ok(())
    }

    /// Whether this account was restored from its recovery words on this device: "Get your
    /// backup from a trusted friend" offers itself only then (Settings shows it everywhere).
    pub fn restore_backup_available(&self) -> Result<bool, DesktopStateError> {
        self.require_app_unlocked()?;
        Ok(self
            .app
            .store()
            .local_identity()
            .ok()
            .flatten()
            .is_some_and(|identity| identity.kind() == hub_store::LocalIdentityKind::Restored))
    }

    /// #65: keeps the source chosen with the recovery words with this device's restore, and
    /// with `settle`, that the person went on from the restore step: no prompt of this
    /// restore offers itself again. Never a fresh start. Whether it was saved.
    pub fn note_restore_attempt(
        &self,
        source: Option<&str>,
        settle: bool,
    ) -> Result<bool, DesktopStateError> {
        self.require_app_unlocked()?;
        Ok(self
            .app
            .note_restore_attempt(source.and_then(restore_source), settle))
    }

    /// U1: a skip that could not be saved is an error, so the restore screen stays.
    pub fn skip_restore_backup_search(&self) -> Result<(), DesktopStateError> {
        self.require_app_unlocked()?;
        if self.app.skip_restore_backup_search() {
            Ok(())
        } else {
            Err(DesktopStateError::StateUnavailable)
        }
    }

    /// RT-2 (fix 3): the holders that answered the restore as friends and wait for the
    /// person's choice; none is sent a friend request until it is kept.
    pub fn restore_answered_friends(
        &self,
    ) -> Result<Vec<RestoreAnsweredFriendResponse>, DesktopStateError> {
        self.require_app_unlocked()?;
        Ok(self
            .app
            .restore_answered_friends()
            .into_iter()
            .map(|friend| RestoreAnsweredFriendResponse {
                account_id: encode_id(friend.account.as_bytes()),
                name: friend.name,
            })
            .collect())
    }

    /// RT-2 (fix 3): "Send friend requests": each of `keep` is re-linked, each of `skip` is
    /// never sent anything.
    pub fn decide_restore_answered_friends(
        &self,
        keep: &[String],
        skip: &[String],
    ) -> Result<(), DesktopStateError> {
        self.require_app_unlocked()?;
        let parse = |ids: &[String]| {
            ids.iter()
                .map(|id| super::parse_account_id(id))
                .collect::<Result<Vec<_>, _>>()
        };
        let (keep, skip) = (parse(keep)?, parse(skip)?);
        self.app.decide_restore_answered_friends(&keep, &skip);
        Ok(())
    }

    /// The restore step's list of the account's other devices.
    pub fn restore_device_review(&self) -> Result<Vec<OwnDeviceResponse>, DesktopStateError> {
        self.require_app_unlocked()?;
        let now_ms = hub_core::time::unix_now_ms_saturating();
        Ok(self
            .app
            .own_device_review(now_ms)
            .map_err(|_| DesktopStateError::DeviceProjection)?
            .into_iter()
            .map(|device| {
                let device_id = encode_id(device.device_id.as_bytes());
                let kept = self
                    .device_book
                    .kept(&device_id, device.device_generation, now_ms);
                OwnDeviceResponse::from_review(device, kept)
            })
            .collect())
    }

    /// "I still use it": no unused flag for this device for 30 days.
    pub fn keep_unused_device(
        &self,
        device_id: String,
        device_generation: u32,
    ) -> Result<u64, DesktopStateError> {
        self.require_app_unlocked()?;
        super::device::parse_device_id(&device_id)?;
        let until = hub_core::time::unix_now_ms_saturating().saturating_add(KEEP_SILENCE_MS);
        self.device_book.keep(&device_id, device_generation, until);
        Ok(self
            .revision
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel)
            + 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keep_silence_is_thirty_days() {
        assert_eq!(KEEP_SILENCE_MS, 30 * 24 * 60 * 60 * 1_000);
    }

    #[test]
    fn a_kept_device_is_not_preselected_in_the_restore_list() {
        let review = OwnDeviceReview {
            device_id: hub_core::ids::DeviceId::from_bytes([3; 32]),
            device_generation: 1,
            status: hub_app::DeviceAuthorityStatus::Active,
            name: Some("Old phone".to_owned()),
            platform: Some("android".to_owned()),
            last_seen_ms: Some(10),
            unused: true,
            unseen_since_restore: true,
            inactive: false,
        };
        let kept = OwnDeviceResponse::from_review(review.clone(), true);
        assert!(!kept.unused && !kept.unseen_since_restore);
        assert_eq!(kept.name.as_deref(), Some("Old phone"));
        let active = OwnDeviceResponse::from_review(review, false);
        assert!(active.unused && active.unseen_since_restore);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn review_003_same_counter_different_author() {
        use hub_core::{
            account_backup::AccountBackupVersion,
            account_state_export::{ACCOUNT_STATE_EXPORT_SCHEMA, ExportPreferences},
            bounded::{BoundedString, BoundedVec},
            ids::DeviceId,
        };
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        let store = state.app.store();
        let identity = store.local_identity().unwrap().unwrap();
        let owner = identity.account_id();
        let root = state.unlock_backup_root(identity, None).await.unwrap();
        let export = state
            .app
            .export_account_state(
                Some(&root),
                ExportPreferences {
                    language: BoundedString::new("en".to_owned()).unwrap(),
                    theme: BoundedString::new("dark".to_owned()).unwrap(),
                    requests_with_code: Some(false),
                    requests_from_spaces: None,
                    protect_trusted_friends: None,
                    nicknames: BoundedVec::new(vec![]).unwrap(),
                    spaces: BoundedVec::new(vec![]).unwrap(),
                    desktop_documents: BoundedVec::new(vec![]).unwrap(),
                    ext: Default::default(),
                },
                &mut hub_crypto::OsEntropy,
            )
            .unwrap();
        let body = root.open_account_backup(export.bytes()).unwrap();
        let seal = |author| {
            root.seal_account_backup(
                AccountBackupVersion {
                    counter: 10,
                    author_device_id: DeviceId::from_bytes([author; 32]),
                },
                ACCOUNT_STATE_EXPORT_SCHEMA,
                &body,
                &mut hub_crypto::OsEntropy,
            )
            .unwrap()
        };
        let (a, b) = (seal(1), seal(2));
        root.lock();
        let key = hub_store::RestoreCopyKey::verify(owner, &a).unwrap();
        let journal = store.account_backup_adoptions();
        let now = hub_core::time::unix_now_ms_saturating();
        store
            .write_restore_backup_search_window(hub_store::RestoreBackupSearchWindow {
                opened_ms: now,
                until_ms: now + 600_000,
                skipped: false,
                started_empty: false,
            })
            .unwrap();
        state.skip_restore_backup_search().unwrap();
        // The higher signed floor makes A a real review with no settings delivery.
        let higher = hub_crypto::account_backup::verify_account_backup(&b, owner).unwrap();
        store
            .own_account_backup_versions()
            .observe_signed_floor(owner, &higher)
            .unwrap();
        journal.offer(owner, &a).unwrap();
        state.app.drive_restore_backup_for_test().await;
        let RestoreBackupSearchResponse::ConfirmInstall {
            action: review_a, ..
        } = state.restore_backup_search().await.unwrap()
        else {
            panic!("A is below the signed floor")
        };
        assert!(matches!(
            state
                .confirm_restore_backup(review_a.clone(), None)
                .await
                .unwrap(),
            RestoreBackupSearchResponse::Installed {
                ciphertext_hash: None,
                ..
            }
        ));
        assert!(state.app.restore_backup_preferences().is_none());
        let poll = state.restore_backup_search().await.unwrap();
        let wire = serde_json::to_value(poll).unwrap();
        assert_eq!(
            wire["key"]["ciphertextHash"],
            encode_id(&key.ciphertext_hash)
        );
        assert!(wire["ciphertextHash"].is_null());
        assert!(state.restore_preferences.lock().await.is_none());
        let account = encode_id(owner.as_bytes());
        assert!(
            state
                .finish_backup_import(account.clone(), encode_id(&key.ciphertext_hash))
                .await
                .is_err(),
            "a poll is not an apply"
        );
        let apply = RestoreBackupCommand::Apply { key: key.into() };
        let delivered = state
            .confirm_restore_backup(apply.clone(), None)
            .await
            .unwrap();
        let wire = serde_json::to_value(delivered).unwrap();
        assert_eq!(wire["ciphertextHash"], encode_id(&key.ciphertext_hash));
        assert!(wire["preferences"].is_null());
        state
            .finish_backup_import(account.clone(), encode_id(&key.ciphertext_hash))
            .await
            .unwrap();
        journal.offer(owner, &b).unwrap();
        let held = journal.pending(owner).unwrap().unwrap();
        let before = state.friend_request_sources().with_code;
        let status = state.restore_backup_search().await.unwrap();
        assert!(matches!(
            status,
            RestoreBackupSearchResponse::Installed {
                key: None,
                ciphertext_hash: None,
                preferences: None,
                ..
            }
        ));
        assert!(matches!(
            state.confirm_restore_backup(apply, None).await.unwrap(),
            RestoreBackupSearchResponse::Changed
        ));
        assert!(
            state
                .finish_backup_import(account.clone(), encode_id(&held.ciphertext_hash))
                .await
                .is_err()
        );
        state.app.drive_restore_backup_for_test().await;
        let RestoreBackupSearchResponse::ConfirmInstall {
            action:
                RestoreBackupCommand::Install {
                    key: current,
                    token,
                },
            ..
        } = state.restore_backup_search().await.unwrap()
        else {
            panic!("expected review for B")
        };
        assert_ne!(current, RestoreCopyResponse::from(key));
        for action in [
            review_a,
            RestoreBackupCommand::Install {
                key: key.into(),
                token: token.clone(),
            },
            RestoreBackupCommand::Install {
                key: current.clone(),
                token: "00".repeat(32),
            },
        ] {
            assert!(matches!(
                state.confirm_restore_backup(action, None).await.unwrap(),
                RestoreBackupSearchResponse::Changed
            ));
        }
        assert_eq!(state.friend_request_sources().with_code, before);
        let pending = journal.pending(owner).unwrap().unwrap();
        assert_eq!(pending.ciphertext_hash, held.ciphertext_hash);
        assert!(!pending.begun());
        assert!(state.app.installed_restore_backup().is_none());

        let review_b = RestoreBackupCommand::Install {
            key: current.clone(),
            token,
        };
        let status = state.confirm_restore_backup(review_b, None).await.unwrap();
        assert!(matches!(
            status,
            RestoreBackupSearchResponse::Installed {
                preferences: None,
                ..
            }
        ));
        let mut sources = state.friend_request_sources();
        sources.with_code = true;
        state.set_friend_request_sources(sources).unwrap();
        let _ = state.restore_backup_search().await.unwrap();
        assert!(state.friend_request_sources().with_code);
        let apply_b = RestoreBackupCommand::Apply { key: current };
        let (first, overlapping) = tokio::join!(
            state.confirm_restore_backup(apply_b.clone(), None),
            state.confirm_restore_backup(apply_b.clone(), None),
        );
        let first = first.unwrap();
        assert_eq!(
            serde_json::to_value(&first).unwrap(),
            serde_json::to_value(overlapping.unwrap()).unwrap()
        );
        assert!(!state.friend_request_sources().with_code);
        // Retrying webview delivery cannot undo an edit made after native apply.
        state.set_friend_request_sources(sources).unwrap();
        let again = state.confirm_restore_backup(apply_b, None).await.unwrap();
        assert!(state.friend_request_sources().with_code);
        assert_eq!(
            serde_json::to_value(first).unwrap(),
            serde_json::to_value(again).unwrap()
        );
        assert!(
            state
                .finish_backup_import(account.clone(), encode_id(&key.ciphertext_hash))
                .await
                .is_err()
        );
        state
            .finish_backup_import(account, encode_id(&held.ciphertext_hash))
            .await
            .unwrap();
        assert!(journal.pending(owner).unwrap().is_none());
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn review_003_locked_account_rejects_status_and_actions() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        state
            .app_password_set(None, "restore-locked-test".to_owned())
            .await
            .unwrap();
        state.app_lock().unwrap();
        assert!(state.restore_backup_search().await.is_err());
        for action in [
            RestoreBackupCommand::Retry {},
            RestoreBackupCommand::Fetch {
                target: "a".repeat(64),
            },
        ] {
            assert!(
                state
                    .confirm_restore_backup(action, Some("restore-locked-test".to_owned()))
                    .await
                    .is_err()
            );
        }
    }

    #[test]
    fn review_003_distinct_fetch_install_and_retry_inputs() {
        for input in [
            serde_json::json!(true),
            serde_json::json!({"kind":"install","token":"deadbeef"}),
            serde_json::json!({"kind":"defer","token":"a".repeat(64)}),
            serde_json::json!({"kind":"fetch","target":"a".repeat(64),"token":"b".repeat(64)}),
            serde_json::json!({"kind":"retry","install":true}),
        ] {
            assert!(serde_json::from_value::<RestoreBackupCommand>(input).is_err());
        }
    }

    /// #65: the source noted with the words comes back with the search, and settling the
    /// restore lets go of its foreground without a fresh start.
    #[tokio::test]
    async fn a_noted_restore_source_and_settle_reach_the_search() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        let now = hub_core::time::unix_now_ms_saturating();
        assert!(
            !state.note_restore_attempt(Some("device"), false).unwrap(),
            "no restore"
        );
        state
            .app
            .store()
            .write_restore_backup_search_window(hub_store::RestoreBackupSearchWindow {
                opened_ms: now,
                until_ms: now + 7 * 24 * 60 * 60 * 1_000,
                skipped: false,
                started_empty: false,
            })
            .unwrap();
        assert!(matches!(
            state.restore_backup_search().await.unwrap(),
            RestoreBackupSearchResponse::Searching {
                foreground: true,
                source: None,
                ..
            }
        ));
        assert!(state.note_restore_attempt(Some("unknown"), false).unwrap());
        assert!(state.note_restore_attempt(Some("device"), false).unwrap());
        assert!(matches!(
            state.restore_backup_search().await.unwrap(),
            RestoreBackupSearchResponse::Searching {
                foreground: true,
                source: Some("device"),
                ..
            }
        ));
        assert!(state.note_restore_attempt(None, true).unwrap());
        assert!(matches!(
            state.restore_backup_search().await.unwrap(),
            RestoreBackupSearchResponse::Searching {
                foreground: false,
                source: Some("device"),
                ..
            }
        ));
        let window = state
            .app
            .store()
            .restore_backup_search_window()
            .unwrap()
            .unwrap();
        assert!(!window.skipped, "settling is no fresh start");
    }
}
