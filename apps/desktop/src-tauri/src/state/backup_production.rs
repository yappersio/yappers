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
    collections::HashMap,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use tokio::sync::Notify;

use super::account_state_export::{AccountExportCommandError as Error, AccountExportInput};
use super::settings_file::{
    SETTINGS_FORMAT_VERSION, read_sealed_settings_file, write_sealed_settings_file,
};
use super::{DesktopState, StartupAccount, encode_id};

const SETTINGS_FILE: &str = "backup-settings.json";
const PREFERENCES_FILE: &str = "backup-preferences.json";
/// An unchanged account is backed up again after this long.
pub(crate) const PRODUCTION_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
const REFUSAL_RETRY: Duration = Duration::from_secs(5 * 60);

fn error(code: &'static str) -> Error {
    Error { code }
}

// One sealed boolean and its version envelope. Bound the ciphertext itself before opening it.
const MAX_POLICY_BYTES: u64 = 16 * 1024;

fn read_policy(path: &Path) -> io::Result<Option<bool>> {
    let file = match std::fs::File::open(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        other => other?,
    };
    let mut bytes = Vec::new();
    file.take(MAX_POLICY_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_POLICY_BYTES {
        return Err(io::Error::other("oversized backup policy"));
    }
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("missing settings directory"))?;
    let key = hub_store::data_key::for_data_dir(dir).map_err(io::Error::other)?;
    let opened = key
        .sealed_files(hub_crypto::DataPurpose::JsonDocs)
        .open(SETTINGS_FILE, &bytes)
        .map_err(io::Error::other)?;
    #[derive(Deserialize)]
    struct Envelope {
        version: u32,
        value: BackupSettingsFile,
    }
    let envelope: Envelope = serde_json::from_slice(&opened)?;
    if envelope.version != SETTINGS_FORMAT_VERSION {
        return Err(io::Error::other("unknown backup policy format"));
    }
    Ok(Some(envelope.value.protect_trusted_friends))
}

// Salvage supplies a directory. Keep only weak references to its live policy owner
// and producer, never a second cached policy or an account handle past shutdown.
struct LivePolicy {
    app: Weak<hub_app::HubApp>,
    wake: Weak<Notify>,
}
static LIVE: LazyLock<Mutex<HashMap<PathBuf, LivePolicy>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub(super) fn load_backup_policy(app: &Arc<hub_app::HubApp>) -> BackupProduction {
    let path = app.store().data_dir().join(SETTINGS_FILE);
    let enabled = match read_policy(&path) {
        Ok(Some(enabled)) => enabled,
        Ok(None) => true,
        Err(error) => {
            eprintln!("Hub desktop backup setting was not read, treated as off: {error}");
            false
        }
    };
    let _ = app.set_friend_backup_policy(enabled, || Ok(()));
    let production = BackupProduction::default();
    let mut live = LIVE.lock_unpoisoned();
    live.retain(|_, owner| owner.app.strong_count() > 0);
    live.insert(
        app.store().data_dir().to_path_buf(),
        LivePolicy {
            app: Arc::downgrade(app),
            wake: Arc::downgrade(&production.wake),
        },
    );
    production
}

/// Imports a salvaged backup setting through this owner's typed reader and writer.
pub(super) fn import_backup_settings(data_dir: &Path, from: &Path) -> bool {
    let Ok(Some(enabled)) = read_policy(from) else {
        return false;
    };
    let Some((app, wake)) = LIVE
        .lock_unpoisoned()
        .get(data_dir)
        .and_then(|owner| Some((owner.app.upgrade()?, owner.wake.upgrade()?)))
    else {
        return false;
    };
    persist_policy(&app, &wake, enabled).is_ok()
}

#[cfg(test)]
thread_local! {
    static FAIL_AFTER_SETTINGS_WRITE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn persist_policy(app: &hub_app::HubApp, wake: &Notify, enabled: bool) -> Result<(), Error> {
    let path = app.store().data_dir().join(SETTINGS_FILE);
    let result = app.set_friend_backup_policy(enabled, || {
        let setting = BackupSettingsFile {
            protect_trusted_friends: enabled,
        };
        match path.symlink_metadata() {
            Ok(meta) if !meta.is_file() => {
                return Err(io::Error::other("invalid backup policy file"));
            }
            Ok(meta) if meta.len() > MAX_POLICY_BYTES => {
                repair_oversized_policy(&path, meta.len(), &setting)?;
            }
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => write_sealed_settings_file(&path, &setting)?,
        }
        #[cfg(test)]
        if FAIL_AFTER_SETTINGS_WRITE.with(|fail| fail.replace(false)) {
            return Err(io::Error::other("injected directory sync failure"));
        }
        Ok(())
    });
    wake.notify_one();
    result.map_err(|_| error("backup_setting_unavailable"))
}

// Never move the only policy aside: a crash with the path absent would default to On.
// Stream the damaged bytes to an exclusive sibling, sync it, then atomically replace
// the active file without the generic writer's unbounded read of the old envelope.
fn repair_oversized_policy(
    path: &Path,
    length: u64,
    setting: &BackupSettingsFile,
) -> io::Result<()> {
    use hub_crypto::EntropySource;
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("missing settings directory"))?;
    let mut suffix = [0; 16];
    hub_crypto::OsEntropy
        .fill(&mut suffix)
        .map_err(io::Error::other)?;
    let archived = dir.join(format!(
        "{SETTINGS_FILE}.damaged-{:032x}",
        u128::from_le_bytes(suffix)
    ));
    let mut options = std::fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut source = std::fs::File::open(path)?.take(length.saturating_add(1));
    let mut saved = options.open(archived)?;
    if io::copy(&mut source, &mut saved)? != length {
        return Err(io::Error::other("backup policy changed during repair"));
    }
    saved.sync_all()?;
    drop(source);
    hub_store::sync_directory(dir)?;
    let bytes = serde_json::to_vec(
        &serde_json::json!({"version":SETTINGS_FORMAT_VERSION,"value":setting}),
    )?;
    let key = hub_store::data_key::for_data_dir(dir).map_err(io::Error::other)?;
    key.sealed_files(hub_crypto::DataPurpose::JsonDocs)
        .write(path, SETTINGS_FILE, &bytes)?;
    hub_store::sync_directory(dir)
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
    retry_after: Duration,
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
        persist_policy(&self.app, &self.backup_production.wake, enabled)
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
                    || last.at.elapsed() >= last.retry_after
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
        if waiting {
            return false;
        }
        let success = produced.is_ok();
        *self.backup_production.last.lock_unpoisoned() = Some(Produced {
            evidence_revision,
            preferences,
            at: Instant::now(),
            retry_after: if success {
                PRODUCTION_INTERVAL
            } else {
                REFUSAL_RETRY
            },
        });
        success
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
    async fn off_003_import_off_blocks_later_grant_from_publishing_a_copy() {
        // Use only the pre-policy desktop and store APIs so this exercises the
        // old behavior as well as the new final authorization.
        let dir = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(dir.path())).unwrap();
        state.create_account().await.unwrap();
        let identity = state.app.store().local_identity().unwrap().unwrap();
        let owner = identity.account_id();
        let root = state.unlock_backup_root(identity, None).await.unwrap();
        let preferences = hub_core::account_state_export::ExportPreferences {
            language: hub_core::bounded::BoundedString::new("en".into()).unwrap(),
            theme: hub_core::bounded::BoundedString::new("dark".into()).unwrap(),
            requests_with_code: None,
            requests_from_spaces: None,
            protect_trusted_friends: Some(false),
            nicknames: Default::default(),
            spaces: Default::default(),
            desktop_documents: Default::default(),
            ext: Default::default(),
        };
        let snapshot = state
            .app
            .export_account_state(Some(&root), preferences.clone(), &mut hub_crypto::OsEntropy)
            .unwrap();
        let mut skipped = Vec::new();
        state
            .install_native_preferences(&preferences, &mut skipped)
            .await;
        assert!(skipped.is_empty());
        let grant = root
            .root()
            .sign_backup_trust(hub_core::account_backup_buddy::BackupTrustUnsigned {
                version: hub_core::wire::WireVersion::new(),
                grantor: owner,
                grantee: hub_core::ids::AccountId::from_bytes([41; 32]),
                sequence: 1,
                granted: true,
                ext: Default::default(),
            })
            .unwrap();
        state
            .app
            .store()
            .backup_buddies()
            .record_trust(owner, &grant)
            .unwrap();
        assert!(!state.backup_friends_enabled());
        assert!(
            state
                .app
                .keep_own_backup_for_buddies(snapshot.bytes(), 10)
                .is_err()
        );
        assert!(
            state
                .app
                .store()
                .backup_buddies()
                .held_file(owner)
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn off_003_live_salvage_import_and_post_rename_failure() {
        let source = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let donor = DesktopState::open(Some(source.path())).unwrap();
        donor.set_backup_friends_enabled(false).await.unwrap();
        let state = DesktopState::open(Some(dir.path())).unwrap();
        state.create_account().await.unwrap();
        assert!(state.backup_friends_enabled());
        assert!(import_backup_settings(
            state.app.store().data_dir(),
            &source.path().join(SETTINGS_FILE)
        ));
        assert!(!state.backup_friends_enabled());
        state.set_backup_friends_enabled(true).await.unwrap();
        let preferences = hub_core::account_state_export::ExportPreferences {
            language: hub_core::bounded::BoundedString::new("en".into()).unwrap(),
            theme: hub_core::bounded::BoundedString::new("dark".into()).unwrap(),
            requests_with_code: None,
            requests_from_spaces: None,
            protect_trusted_friends: Some(false),
            nicknames: Default::default(),
            spaces: Default::default(),
            desktop_documents: Default::default(),
            ext: Default::default(),
        };
        let mut skipped = Vec::new();
        state
            .install_native_preferences(&preferences, &mut skipped)
            .await;
        assert!(skipped.is_empty());
        assert!(!state.app.friend_backup_exchange_enabled());
        state.set_backup_friends_enabled(true).await.unwrap();
        FAIL_AFTER_SETTINGS_WRITE.with(|fail| fail.set(true));
        assert!(state.set_backup_friends_enabled(false).await.is_err());
        assert!(!state.app.friend_backup_exchange_enabled());
        drop(state);
        assert!(
            !DesktopState::open(Some(dir.path()))
                .unwrap()
                .backup_friends_enabled()
        );
    }

    #[tokio::test]
    async fn off_003_oversize_policy_does_not_block_startup_or_destroy_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_FILE);
        let bytes = vec![17; 128 * 1024];
        std::fs::write(&path, &bytes).unwrap();
        let state = DesktopState::open(Some(dir.path())).unwrap();
        assert!(!state.backup_friends_enabled());
        state.set_backup_friends_enabled(true).await.unwrap();
        assert!(state.backup_friends_enabled());
        assert_eq!(read_policy(&path).unwrap(), Some(true));
        assert!(
            std::fs::read_dir(dir.path())
                .unwrap()
                .flatten()
                .any(|entry| entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("backup-settings.json.damaged-")
                    && std::fs::read(entry.path()).unwrap() == bytes)
        );
        drop(state);
        assert!(
            DesktopState::open(Some(dir.path()))
                .unwrap()
                .backup_friends_enabled()
        );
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
