//! Test round 2026-10-15 #32/#34: the restore step's backup search and its "Remove devices you
//! no longer use" list, and the Devices page's "I still use it".
//!
//! The backup search runs in the app (`hub_app::account_restore::backup_search`); this reads its
//! progress and, once it installed a copy, applies that copy's native settings and hands the
//! webview its documents, as an import from a file does (`account_state_import.rs`). The
//! webview then finishes the import with `finish_account_backup_import`.
use hub_app::{OwnDeviceReview, RestoreBackupSearchStatus};
use serde::Serialize;

use super::account_state_import::FrontendPreferencesResponse;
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
        until_ms: u64,
        foreground: bool,
    },
    Found {
        version: String,
    },
    NeedsUnlock,
    /// After "continue without backup": a friend's copy waits for `confirm_restore_backup`.
    ConfirmInstall {
        holder_account: Option<String>,
        holder_name: Option<String>,
        version: String,
        found_at_ms: u64,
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
            }) => RestoreBackupSearchResponse::Searching {
                until_ms,
                foreground,
            },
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
            }) => RestoreBackupSearchResponse::ConfirmInstall {
                holder_account: holder_account.map(|account| encode_id(account.as_bytes())),
                holder_name,
                version: version.to_string(),
                found_at_ms,
            },
            Some(RestoreBackupSearchStatus::Installed {
                version,
                contacts,
                contacts_waiting,
                contacts_failed,
                spaces,
                records_left,
            }) => {
                let (ciphertext_hash, preferences, settings_skipped) =
                    self.deliver_restore_preferences().await;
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
    ) -> (
        Option<[u8; 32]>,
        Option<FrontendPreferencesResponse>,
        Vec<String>,
    ) {
        // Held across the native setters, relay checks included, on purpose: a second read waits
        // and gets this read's result instead of applying the same settings again.
        let mut delivered = self.restore_preferences.lock().await;
        let Some(hash) = self
            .app
            .pending_account_backup_adoption()
            .ok()
            .flatten()
            .map(|pending| pending.ciphertext_hash)
        else {
            // No import waits for them: nothing to apply or to finish.
            *delivered = None;
            return (None, None, Vec::new());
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
        let preferences = match self.app.restore_backup_preferences() {
            Some(preferences) => Some(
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
    ) -> Result<RestoreBackupSearchResponse, DesktopStateError> {
        self.require_app_unlocked()?;
        if install {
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

    pub fn skip_restore_backup_search(&self) -> Result<(), DesktopStateError> {
        self.require_app_unlocked()?;
        self.app.skip_restore_backup_search();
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
