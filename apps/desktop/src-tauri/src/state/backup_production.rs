//! Backups to trusted friends (P-ACCOUNT-BACKUP): the "Protect my trusted friends: keep and
//! send backups" setting, on by default, and the background production of this account's
//! backup for its buddies.
//!
//! The setting lives in `backup-settings.json`; a missing file reads as on (the default), and
//! an unreadable one as off: a damaged file never turns backups to friends back on after the
//! user turned them off. Saving the setting again rewrites the file. The webview persists the
//! settings documents it owns to `backup-preferences.json` whenever they change, so a backup
//! can be produced without it. Production runs one at a time, only while the root is unlocked
//! (the app password's open root, or the platform key store), only for an account with a
//! trusted buddy, and only when the account evidence or those settings changed since the last
//! backup -- or a day passed. A locked root leaves the status "waiting for unlock".
use hub_core::sync::LockExt;
use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use tokio::sync::Notify;

use super::account_state_export::{AccountExportCommandError as Error, AccountExportInput};
use super::settings_file::{read_sealed_settings_file, write_sealed_settings_file};
use super::{DesktopState, StartupAccount, encode_id};

const SETTINGS_FILE: &str = "backup-settings.json";
const PREFERENCES_FILE: &str = "backup-preferences.json";
/// An unchanged account is backed up again after this long.
pub(crate) const PRODUCTION_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

fn error(code: &'static str) -> Error {
    Error { code }
}

/// Writes the one setting this module owns through its durable settings writer.
fn save_backup_settings(data_dir: &Path, enabled: bool) -> std::io::Result<()> {
    write_sealed_settings_file(
        &data_dir.join(SETTINGS_FILE),
        &BackupSettingsFile {
            protect_trusted_friends: enabled,
        },
    )
}

pub(super) fn load_backup_policy(app: &hub_app::HubApp) {
    let path = app.store().data_dir().join(SETTINGS_FILE);
    let enabled = match read_sealed_settings_file::<BackupSettingsFile>(&path) {
        Ok(Some(settings)) => settings.protect_trusted_friends,
        Ok(None) => true,
        Err(error) => {
            eprintln!("Hub desktop backup setting was not read, treated as off: {error}");
            false
        }
    };
    let _ = app.set_friend_backup_policy(enabled, || Ok(()));
}

/// Imports a salvaged backup setting through this owner's typed reader and writer.
pub(super) fn import_backup_settings(data_dir: &Path, from: &Path) -> bool {
    let Ok(Some(settings)) = read_sealed_settings_file::<BackupSettingsFile>(from) else {
        return false;
    };
    save_backup_settings(data_dir, settings.protect_trusted_friends).is_ok()
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BackupSettingsFile {
    protect_trusted_friends: bool,
}

/// What the last background backup was made from.
struct Produced {
    evidence_revision: u64,
    preferences: [u8; 32],
    at: Instant,
}

#[derive(Default)]
pub(crate) struct BackupProduction {
    wake: Arc<Notify>,
    last: Mutex<Option<Produced>>,
    waiting_for_unlock: AtomicBool,
    running: tokio::sync::Mutex<()>,
}

impl DesktopState {
    /// Wakes the production loop when the webview's settings change.
    pub(crate) fn backup_production_wake(&self) -> Arc<Notify> {
        Arc::clone(&self.backup_production.wake)
    }

    /// "Protect my trusted friends": on unless the user turned it off. An unreadable setting
    /// fails closed (off): it may hold the user's "off".
    pub(crate) fn backup_friends_enabled(&self) -> bool {
        self.app.friend_backup_exchange_enabled()
    }

    pub(crate) async fn set_backup_friends_enabled(&self, enabled: bool) -> Result<(), Error> {
        let _operation = self.operations.write().await;
        self.persist_backup_friends_policy(enabled)
    }

    pub(super) fn persist_backup_friends_policy(&self, enabled: bool) -> Result<(), Error> {
        self.app
            .set_friend_backup_policy(enabled, || {
                save_backup_settings(self.app.store().data_dir(), enabled)
            })
            .map_err(|_| error("backup_setting_unavailable"))?;
        self.backup_production.wake.notify_one();
        Ok(())
    }

    /// Imports the webview's salvaged export preferences through the typed reader, the same
    /// bounds and account binding the live writer uses; whether it did.
    pub(super) fn import_backup_preferences_salvaged(&self, from: &Path) -> bool {
        let Ok(Some(input)) = read_sealed_settings_file::<AccountExportInput>(from) else {
            return false;
        };
        let Ok(StartupAccount::Ready(identity)) = self.ready_account() else {
            return false;
        };
        if input.account_id() != encode_id(identity.account_id().as_bytes())
            || input.validate_bounds().is_err()
        {
            return false;
        }
        if write_sealed_settings_file(&self.app.store().data_dir().join(PREFERENCES_FILE), &input)
            .is_err()
        {
            return false;
        }
        self.backup_production.wake.notify_one();
        true
    }

    /// Keeps the webview's latest settings documents for background production.
    pub(crate) async fn persist_backup_preferences(
        &self,
        input: AccountExportInput,
    ) -> Result<(), Error> {
        let _operation = self.operations.write().await;
        let StartupAccount::Ready(identity) = self
            .ready_account()
            .map_err(|_| error("account_export_stale"))?
        else {
            return Err(error("account_export_stale"));
        };
        if input.account_id() != encode_id(identity.account_id().as_bytes()) {
            return Err(error("account_export_stale"));
        }
        input.validate_bounds()?;
        write_sealed_settings_file(&self.app.store().data_dir().join(PREFERENCES_FILE), &input)
            .map_err(|_| error("account_export_preferences_unavailable"))?;
        self.backup_production.wake.notify_one();
        Ok(())
    }

    /// The root could not be unlocked for the last due backup.
    pub(crate) fn backup_waiting_for_unlock(&self) -> bool {
        self.backup_production
            .waiting_for_unlock
            .load(Ordering::Acquire)
    }

    /// Produces this account's backup for its buddies when one is due (see the module doc).
    /// Returns whether a backup was produced.
    pub(crate) async fn produce_backup_for_buddies(&self) -> bool {
        let Ok(_running) = self.backup_production.running.try_lock() else {
            return false;
        };
        if !self.backup_friends_enabled() {
            return false;
        }
        let Ok(StartupAccount::Ready(identity)) = self.ready_account() else {
            return false;
        };
        let trusted = self.app.backup_buddies_status().is_ok_and(|status| {
            status
                .buddies
                .iter()
                .any(|buddy| buddy.eligible && buddy.trusted)
        });
        if !trusted {
            return false;
        }
        let path = self.app.store().data_dir().join(PREFERENCES_FILE);
        let Ok(Some(input)) = read_sealed_settings_file::<AccountExportInput>(&path) else {
            return false;
        };
        if input.account_id() != encode_id(identity.account_id().as_bytes()) {
            return false;
        }
        let Ok(evidence_revision) = self
            .app
            .store()
            .account_views()
            .evidence_revision(identity.account_id())
        else {
            return false;
        };
        let preferences = match serde_json::to_vec(&input) {
            Ok(bytes) => *blake3::hash(&bytes).as_bytes(),
            Err(_) => return false,
        };
        let due = self
            .backup_production
            .last
            .lock_unpoisoned()
            .as_ref()
            .is_none_or(|last| {
                last.evidence_revision != evidence_revision
                    || last.preferences != preferences
                    || last.at.elapsed() >= PRODUCTION_INTERVAL
            });
        if !due {
            return false;
        }
        let Ok(prepared) = self.prepare_desktop_account_export(input).await else {
            return false;
        };
        // No password: the app password's open root or the platform key store, never a prompt
        // for a password the user did not type.
        let produced = self.save_desktop_account_export(prepared, None, None).await;
        let waiting = matches!(
            produced.as_ref().err().map(|failure| failure.code),
            Some("account_export_waiting_unlock")
        );
        self.backup_production
            .waiting_for_unlock
            .store(waiting, Ordering::Release);
        if produced.is_err() {
            return false;
        }
        *self.backup_production.last.lock_unpoisoned() = Some(Produced {
            evidence_revision,
            preferences,
            at: Instant::now(),
        });
        true
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    fn input(account_id: String) -> AccountExportInput {
        serde_json::from_value(serde_json::json!({
            "accountId": account_id,
            "language": "tr",
            "theme": "system",
            "documents": [],
            "spaces": [],
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn protecting_friends_is_on_by_default_and_an_unreadable_setting_turns_it_off() {
        let dir = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(dir.path())).unwrap();
        assert!(state.backup_friends_enabled());
        drop(state);
        std::fs::write(dir.path().join(SETTINGS_FILE), b"{not json").unwrap();
        let state = DesktopState::open(Some(dir.path())).unwrap();
        assert!(!state.backup_friends_enabled());
        state.set_backup_friends_enabled(true).await.unwrap();
        assert!(state.backup_friends_enabled());
        state.set_backup_friends_enabled(false).await.unwrap();
        assert!(!state.backup_friends_enabled());
        drop(state);
        let reopened = DesktopState::open(Some(dir.path())).unwrap();
        assert!(!reopened.backup_friends_enabled());
    }

    #[tokio::test]
    async fn settings_snapshots_belong_to_the_open_account_and_no_buddy_means_no_backup() {
        let dir = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(dir.path())).unwrap();
        state.create_account().await.unwrap();
        let identity = state.app.store().local_identity().unwrap().unwrap();
        assert!(matches!(
            state
                .persist_backup_preferences(input("ff".repeat(32)))
                .await,
            Err(Error {
                code: "account_export_stale"
            })
        ));
        assert!(!dir.path().join(PREFERENCES_FILE).exists());
        state
            .persist_backup_preferences(input(encode_id(identity.account_id().as_bytes())))
            .await
            .unwrap();
        assert!(dir.path().join(PREFERENCES_FILE).exists());
        // Nobody is trusted yet: nothing is sealed and no version is reserved.
        let before = state
            .app
            .store()
            .own_account_backup_versions()
            .state(identity.account_id())
            .unwrap();
        assert!(!state.produce_backup_for_buddies().await);
        assert_eq!(
            state
                .app
                .store()
                .own_account_backup_versions()
                .state(identity.account_id())
                .unwrap(),
            before
        );
    }
}
