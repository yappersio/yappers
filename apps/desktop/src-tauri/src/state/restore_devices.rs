//! Test round 2026-10-15 #32/#34: the restore step's backup search and its "Remove devices you
//! no longer use" list, and the Devices page's "I still use it".
//!
//! The backup search runs in the app (`hub_app::account_restore::backup_search`); this reads its
//! progress and, once it installed a copy, applies that copy's native settings and hands the
//! webview its documents, as an import from a file does (`account_state_import.rs`). The
//! webview then finishes the import with `finish_account_backup_import`.
//!
//! Owner request 2026-11-06: asking a friend outside a restore, on any device, first shows what
//! the copy would add (`BackupMergeReviewResponse`); `merge_friend_backup` then merges it,
//! filling only the settings this device has not set, and `decline_friend_backup` drops it.
use hub_app::{
    BackupMergeReview, OwnDeviceReview, RestoreAskPhase, RestoreBackupAskOutcome,
    RestoreBackupPreview, RestoreBackupSearchStatus,
};
use hub_store::RestoreAttemptSource;
use serde::Serialize;

use super::account_state_import::{
    FrontendPreferenceDocumentResponse, FrontendPreferencesResponse, frontend_preferences,
    space_names,
};
use super::{DesktopState, DesktopStateError, encode_id};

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
    NeedsUnlock,
    /// After "continue without backup", or for a copy older than a known newer backup: a
    /// friend's copy waits for `confirm_restore_backup`.
    ConfirmInstall {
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
        version: String,
        contacts: usize,
        contacts_waiting: usize,
        contacts_failed: usize,
        spaces: usize,
        /// Signed records and lanes that stay out until a friend or device syncs them.
        records_left: usize,
        /// The installed copy's ciphertext hash, for `finish_account_backup_import`.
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
    /// Pre-selected for removal: not seen for 14 days, or not since this restore.
    unused: bool,
    inactive: bool,
}

impl From<OwnDeviceReview> for OwnDeviceResponse {
    fn from(device: OwnDeviceReview) -> Self {
        Self {
            device_id: encode_id(device.device_id.as_bytes()),
            device_generation: device.device_generation,
            name: device.name,
            platform: device.platform,
            last_seen_ms: device.last_seen_ms,
            unused: device.unused,
            inactive: device.inactive,
        }
    }
}

/// What [`DesktopState::restore_backup_search`] handed the webview for one installed copy.
pub(super) struct DeliveredRestorePreferences {
    ciphertext_hash: [u8; 32],
    preferences: Option<FrontendPreferencesResponse>,
    settings_skipped: Vec<String>,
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
        Ok(match self.app.restore_backup_search_status() {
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
            Some(RestoreBackupSearchStatus::Found { version }) => {
                RestoreBackupSearchResponse::Found {
                    version: version.to_string(),
                }
            }
            Some(RestoreBackupSearchStatus::NeedsUnlock) => {
                RestoreBackupSearchResponse::NeedsUnlock
            }
            Some(RestoreBackupSearchStatus::ConfirmInstall {
                holder_account,
                holder_name,
                version,
                found_at_ms,
                preview,
                newer_known,
            }) => RestoreBackupSearchResponse::ConfirmInstall {
                holder_account: holder_account.map(|account| encode_id(account.as_bytes())),
                holder_name,
                version: version.to_string(),
                found_at_ms,
                preview: preview.map(Into::into),
                newer_known: newer_known.map(|version| version.to_string()),
            },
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
                version,
                contacts,
                contacts_waiting,
                contacts_failed,
                spaces,
                records_left,
            }) => {
                let (ciphertext_hash, preferences, settings_skipped) =
                    self.deliver_restore_preferences(version).await;
                RestoreBackupSearchResponse::Installed {
                    version: version.to_string(),
                    contacts,
                    contacts_waiting,
                    contacts_failed,
                    spaces,
                    records_left,
                    ciphertext_hash: ciphertext_hash.map(|hash| encode_id(&hash)),
                    preferences,
                    settings_skipped,
                }
            }
            Some(RestoreBackupSearchStatus::Ended { installed }) => {
                RestoreBackupSearchResponse::Ended { installed }
            }
        })
    }

    /// The installed copy's settings for the webview, with the hash its import finishes under.
    /// Reads are serialized and the native settings apply once per copy; nothing is consumed,
    /// so every read until `finish_account_backup_import` carries the same documents (G1-01).
    async fn deliver_restore_preferences(
        &self,
        installed_version: u64,
    ) -> (
        Option<[u8; 32]>,
        Option<FrontendPreferencesResponse>,
        Vec<String>,
    ) {
        // Held across the native setters, relay checks included, on purpose: a second read waits
        // and gets this read's result instead of applying the same settings again.
        let mut delivered = self.restore_preferences.lock().await;
        let Some((pending_hash, pending_counter)) = self
            .app
            .pending_account_backup_adoption()
            .ok()
            .flatten()
            .map(|pending| (pending.ciphertext_hash, pending.backup_version.counter))
        else {
            // No import waits for them: nothing to apply or to finish.
            *delivered = None;
            return (None, None, Vec::new());
        };
        let installed = self.app.restore_backup_preferences();
        // Deliver with the hash of the copy whose settings these are: a newer offer can replace
        // the journal row meanwhile, and finishing that row would drop a copy never installed.
        // 0.0.3 review R4: a copy without settings (or whose settings were forgotten) has no
        // hash of its own here; the journal row stands in only while it is still the installed
        // copy. A newer row that replaced it gets no finish token from this read.
        let hash = match installed.as_ref() {
            Some((hash, _)) => *hash,
            None if pending_counter == installed_version => pending_hash,
            None => {
                *delivered = None;
                return (None, None, Vec::new());
            }
        };
        if let Some(held) = delivered.as_ref()
            && held.ciphertext_hash == hash
        {
            return (
                Some(hash),
                held.preferences.clone(),
                held.settings_skipped.clone(),
            );
        }
        let mut settings_skipped = Vec::new();
        let preferences = match installed {
            Some((_, preferences)) => Some(
                self.install_native_preferences(&preferences, &mut settings_skipped)
                    .await,
            ),
            None => None,
        };
        *delivered = Some(DeliveredRestorePreferences {
            ciphertext_hash: hash,
            preferences: preferences.clone(),
            settings_skipped: settings_skipped.clone(),
        });
        (Some(hash), preferences, settings_skipped)
    }

    /// The person's answer to a copy found after "continue without backup": yes unlocks the
    /// root (the person is here) and installs it; no ends the search.
    pub async fn confirm_restore_backup(
        &self,
        install: bool,
        root_password: Option<String>,
    ) -> Result<RestoreBackupSearchResponse, DesktopStateError> {
        self.require_app_unlocked()?;
        if install {
            let opened = self.open_root_for_action(root_password).await?;
            let _guard = opened.then(|| super::CloseRootOnDrop(&self.app));
            let root = self
                .app
                .unlock_local_root_platform_user()
                .await
                .map_err(super::device::map_root_unlock_error)?;
            let installed =
                hub_app::run_store_work(|| self.app.install_found_restore_backup(&root));
            root.lock();
            installed.map_err(|error| {
                tracing::warn!(?error, "restore: the confirmed backup was not installed");
                DesktopStateError::BackupProjection
            })?;
        } else {
            self.app.decline_restore_backup();
        }
        self.restore_backup_search().await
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
        let opened = self.open_root_for_action(root_password).await?;
        let _guard = opened.then(|| super::CloseRootOnDrop(&self.app));
        let client = self.short_code_client().await?;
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
            .map(OwnDeviceResponse::from)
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
        let export = state.app.export_account_state(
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
        ).unwrap();
        let body = root.open_account_backup(export.bytes()).unwrap();
        let seal = |author| root.seal_account_backup(
            AccountBackupVersion { counter: 10, author_device_id: DeviceId::from_bytes([author; 32]) },
            ACCOUNT_STATE_EXPORT_SCHEMA, &body, &mut hub_crypto::OsEntropy,
        ).unwrap();
        let (a, b) = (seal(1), seal(2));
        root.lock();
        let key = hub_store::RestoreCopyKey::verify(owner, &a).unwrap();
        let journal = store.account_backup_adoptions();
        let now = hub_core::time::unix_now_ms_saturating();
        store.write_restore_backup_search_window(hub_store::RestoreBackupSearchWindow {
            opened_ms: now, until_ms: now + 600_000, skipped: false, started_empty: false,
        }).unwrap();
        // Legacy begun imports keep local settings. Even without preferences A owns a delivery.
        journal.begin(owner, &a).unwrap();
        state.app.drive_restore_backup_for_test().await;
        assert!(state.app.restore_backup_preferences().is_none());
        let poll = state.restore_backup_search().await.unwrap();
        let wire = serde_json::to_value(poll).unwrap();
        assert_eq!(wire["key"]["ciphertextHash"], encode_id(&key.ciphertext_hash));
        assert!(wire["ciphertextHash"].is_null());
        assert!(state.restore_preferences.lock().await.is_none());
        let apply = RestoreBackupCommand::Apply { key: key.into() };
        let delivered = state.confirm_restore_backup(apply.clone(), None).await.unwrap();
        let wire = serde_json::to_value(delivered).unwrap();
        assert_eq!(wire["ciphertextHash"], encode_id(&key.ciphertext_hash));
        assert!(wire["preferences"].is_null());
        let account = encode_id(owner.as_bytes());
        state.finish_backup_import(account.clone(), encode_id(&key.ciphertext_hash)).await.unwrap();
        journal.offer(owner, &b).unwrap();
        let held = journal.pending(owner).unwrap().unwrap();
        let before = state.friend_request_sources().with_code;
        let status = state.restore_backup_search().await.unwrap();
        assert!(matches!(status, RestoreBackupSearchResponse::Installed {
            key: None, ciphertext_hash: None, preferences: None, ..
        }));
        assert!(matches!(state.confirm_restore_backup(apply, None).await.unwrap(),
            RestoreBackupSearchResponse::Changed));
        assert!(state.finish_backup_import(account, encode_id(&held.ciphertext_hash)).await.is_err());
        state.skip_restore_backup_search().unwrap();
        state.app.drive_restore_backup_for_test().await;
        let RestoreBackupSearchResponse::ConfirmInstall {
            action: RestoreBackupCommand::Install { key: current, token }, ..
        } = state.restore_backup_search().await.unwrap() else { panic!("expected review for B") };
        assert_ne!(current, RestoreCopyResponse::from(key));
        for action in [
            RestoreBackupCommand::Install { key: key.into(), token: token.clone() },
            RestoreBackupCommand::Install { key: current, token: "00".repeat(32) },
        ] {
            assert!(matches!(state.confirm_restore_backup(action, None).await.unwrap(),
                RestoreBackupSearchResponse::Changed));
        }
        assert_eq!(state.friend_request_sources().with_code, before);
        let pending = journal.pending(owner).unwrap().unwrap();
        assert_eq!(pending.ciphertext_hash, held.ciphertext_hash);
        assert!(!pending.begun());
        assert!(state.app.installed_restore_backup().is_none());
    }

    #[test]
    fn review_003_distinct_fetch_install_and_retry_inputs() {
        for input in [
            serde_json::json!(true),
            serde_json::json!({"kind":"install","token":"deadbeef"}),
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
