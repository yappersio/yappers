use std::{
    fmt,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use hub_app::{
    AccountInitializationError, AccountInitializationOutcome, HubApp, InitialVaultProtector,
};
use hub_crypto::CryptoError;
use hub_store::{LocalIdentity, StoreError, StoreResult};
use serde::{Serialize, Serializer};
use zeroize::Zeroizing;

use crate::projection::{ReadyAccountSnapshot, ready_account_snapshot};

const MAX_SEED_INPUT_BYTES: usize = 512;

pub struct DesktopState {
    app: Arc<HubApp>,
    revision: AtomicU64,
    schema_version: u64,
    account: Mutex<StartupAccount>,
}

#[derive(Clone, Copy)]
enum StartupAccount {
    Uninitialized,
    Ready(LocalIdentity),
    RecoveryRequired(Option<LocalIdentity>),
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
}

#[derive(Debug, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum AccountSnapshot {
    Uninitialized,
    Ready(ReadyAccountSnapshot),
    RecoveryRequired {
        account_id: Option<String>,
        device_id: Option<String>,
        device_generation: Option<u32>,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatedAccountResponse {
    snapshot: AppSnapshot,
    #[serde(serialize_with = "serialize_secret")]
    backup_words: Zeroizing<String>,
}

impl CreatedAccountResponse {
    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.snapshot.revision()
    }
}

impl fmt::Debug for CreatedAccountResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CreatedAccountResponse")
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
    AccountInitialization,
    AccountProjection,
    ClockUnavailable,
}

impl DesktopState {
    pub fn open(data_dir: Option<&Path>) -> StoreResult<Self> {
        let app = Arc::new(HubApp::open(data_dir)?);
        let schema_version = app.store().schema_version()?;
        let account = match app.activate_local_account() {
            Ok(Some(identity)) => StartupAccount::Ready(identity),
            Ok(None) => StartupAccount::Uninitialized,
            Err(_) => StartupAccount::RecoveryRequired(app.store().local_identity()?),
        };
        Ok(Self {
            app,
            revision: AtomicU64::new(0),
            schema_version,
            account: Mutex::new(account),
        })
    }

    pub fn snapshot(&self) -> Result<AppSnapshot, DesktopStateError> {
        let account = *self
            .account
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        self.build_snapshot(account, self.revision.load(Ordering::Acquire))
    }

    pub fn create_account(&self) -> Result<CreatedAccountResponse, DesktopStateError> {
        let mut account = self
            .account
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        require_uninitialized(*account)?;
        let outcome = self
            .app
            .create_account(InitialVaultProtector::WindowsUser)
            .map_err(map_initialization_error)?;
        let backup_words = outcome
            .account()
            .backup_words()
            .map(str::to_owned)
            .map(Zeroizing::new)
            .ok_or(DesktopStateError::BackupUnavailable)?;
        *account = account_from_outcome(&outcome);
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        Ok(CreatedAccountResponse {
            snapshot: self.build_snapshot(*account, revision)?,
            backup_words,
        })
    }

    pub fn import_account(&self, words: String) -> Result<AppSnapshot, DesktopStateError> {
        if words.len() > MAX_SEED_INPUT_BYTES {
            return Err(DesktopStateError::SeedInputTooLong);
        }
        let words = Zeroizing::new(words);
        let mut account = self
            .account
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        require_uninitialized(*account)?;
        let outcome = self
            .app
            .import_account(words.as_str(), InitialVaultProtector::WindowsUser)
            .map_err(map_initialization_error)?;
        *account = account_from_outcome(&outcome);
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        self.build_snapshot(*account, revision)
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
            },
            account: account_snapshot(&self.app, account, now_ms()?)?,
        })
    }
}

fn require_uninitialized(account: StartupAccount) -> Result<(), DesktopStateError> {
    if matches!(account, StartupAccount::Uninitialized) {
        Ok(())
    } else {
        Err(DesktopStateError::AccountExists)
    }
}

fn account_from_outcome(outcome: &AccountInitializationOutcome) -> StartupAccount {
    let identity = outcome.account().identity();
    if outcome.is_ready() {
        StartupAccount::Ready(identity)
    } else {
        StartupAccount::RecoveryRequired(Some(identity))
    }
}

fn map_initialization_error(error: AccountInitializationError) -> DesktopStateError {
    match error {
        AccountInitializationError::Crypto(
            CryptoError::InvalidMnemonic | CryptoError::UnsupportedMnemonicWordCount { .. },
        ) => DesktopStateError::InvalidSeedPhrase,
        AccountInitializationError::Store(StoreError::IdentityInitConflict) => {
            DesktopStateError::AccountExists
        }
        _ => DesktopStateError::AccountInitialization,
    }
}

fn account_snapshot(
    app: &HubApp,
    account: StartupAccount,
    now_ms: u64,
) -> Result<AccountSnapshot, DesktopStateError> {
    Ok(match account {
        StartupAccount::Uninitialized => AccountSnapshot::Uninitialized,
        StartupAccount::Ready(identity) => {
            AccountSnapshot::Ready(ready_account_snapshot(app, identity, now_ms)?)
        }
        StartupAccount::RecoveryRequired(identity) => AccountSnapshot::RecoveryRequired {
            account_id: identity.map(|value| encode_id(value.account_id().as_bytes())),
            device_id: identity.map(|value| encode_id(value.device_id().as_bytes())),
            device_generation: identity.map(|value| value.device_generation()),
        },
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
mod tests {
    use super::*;

    const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    #[test]
    fn empty_store_reports_uninitialized_account() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        let snapshot = state.snapshot().unwrap();

        assert_eq!(snapshot.revision, 0);
        assert!(snapshot.backend.store_open);
        assert_eq!(
            snapshot.backend.schema_version,
            snapshot.backend.supported_schema_version
        );
        assert!(matches!(snapshot.account, AccountSnapshot::Uninitialized));
    }

    #[cfg(windows)]
    #[test]
    fn create_returns_seed_once_and_redacts_debug() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        let created = state.create_account().unwrap();

        assert_eq!(created.snapshot.revision, 1);
        let AccountSnapshot::Ready(ready) = &created.snapshot.account else {
            panic!("created account should be ready");
        };
        assert!(ready.profile.is_none());
        assert!(ready.friend_code.is_none());
        assert!(ready.contacts.is_empty());
        let serialized = serde_json::to_value(&created.snapshot.account).unwrap();
        assert_eq!(serialized["state"], "ready");
        assert_eq!(serialized["accountId"], ready.account_id);
        assert_eq!(serialized["profile"], serde_json::Value::Null);
        assert_eq!(serialized["contacts"], serde_json::json!([]));
        assert_eq!(created.backup_words.split_whitespace().count(), 12);
        assert!(!format!("{created:?}").contains(created.backup_words.as_str()));
        assert!(matches!(
            state.create_account(),
            Err(DesktopStateError::AccountExists)
        ));
    }

    #[cfg(windows)]
    #[test]
    fn import_validates_seed_and_advances_revision() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();

        assert!(matches!(
            state.import_account("not a seed phrase".to_owned()),
            Err(DesktopStateError::InvalidSeedPhrase)
        ));
        let imported = state.import_account(MNEMONIC.to_owned()).unwrap();
        assert_eq!(imported.revision, 1);
        assert!(matches!(imported.account, AccountSnapshot::Ready(_)));
    }

    #[test]
    fn import_rejects_oversized_input_before_parsing() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();

        assert!(matches!(
            state.import_account("x".repeat(MAX_SEED_INPUT_BYTES + 1)),
            Err(DesktopStateError::SeedInputTooLong)
        ));
    }

    #[cfg(windows)]
    #[test]
    fn serialized_create_response_contains_seed_but_not_debug_label() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        let created = state.create_account().unwrap();
        let encoded = serde_json::to_string(&created).unwrap();

        assert!(encoded.contains("backupWords"));
        assert!(encoded.contains(created.backup_words.as_str()));
        assert!(!encoded.contains("[REDACTED]"));
    }
}
