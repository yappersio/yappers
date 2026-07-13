use hub_crypto::{EntropyError, EntropySource, VaultPassword, VaultRecordKind};
use hub_store::VaultKey;

use super::*;

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

#[test]
fn password_account_creation_installs_exact_device_and_endpoint() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let password = VaultPassword::new("account-init-test");
    let outcome = app
        .create_account_with_entropy(
            InitialVaultProtector::Password(&password),
            &mut PatternEntropy(1),
        )
        .unwrap();
    assert!(outcome.is_ready());
    let account = outcome.account();
    let words = account.backup_words().unwrap();
    assert_eq!(words.split_whitespace().count(), 12);
    assert!(!format!("{account:?}").contains(words));

    let identity = account.identity();
    let root = app
        .store()
        .vault()
        .unlock_root_password(
            VaultKey::new(identity.account_id(), VaultRecordKind::Root),
            &password,
            1,
        )
        .unwrap();
    assert_eq!(root.root().account_id(), identity.account_id());
    let device = app
        .store()
        .vault()
        .unlock_device_password(
            VaultKey::new(identity.account_id(), VaultRecordKind::Device),
            &password,
            1,
        )
        .unwrap();
    assert_eq!(device.device().device_id(), identity.device_id());
    assert_eq!(device.device().generation(), identity.device_generation());
    assert_eq!(
        endpoint_id(device.iroh_endpoint_secret()),
        identity.iroh_endpoint_id()
    );
    drop(root);
    drop(device);
    drop(outcome);
    drop(app);

    let reopened = HubApp::open(Some(directory.path())).unwrap();
    assert_eq!(reopened.activate_local_account().unwrap(), Some(identity));
}

#[cfg(windows)]
#[test]
fn mnemonic_import_uses_windows_vault_without_reexporting_words() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let expected = AccountMnemonic::import(MNEMONIC)
        .unwrap()
        .derive_root_signing_key()
        .unwrap()
        .account_id();
    let outcome = app
        .import_account_with_entropy(
            MNEMONIC,
            InitialVaultProtector::WindowsUser,
            &mut PatternEntropy(31),
        )
        .unwrap();
    assert!(outcome.is_ready());
    let identity = outcome.account().identity();
    assert_eq!(identity.account_id(), expected);
    assert!(!outcome.account().has_backup_words());

    let root = app
        .store()
        .vault()
        .unlock_root_windows(VaultKey::new(expected, VaultRecordKind::Root))
        .unwrap();
    assert_eq!(&*root.backup_words(), MNEMONIC);
    let device = app
        .store()
        .vault()
        .unlock_device_windows(VaultKey::new(expected, VaultRecordKind::Device))
        .unwrap();
    assert_eq!(
        endpoint_id(device.iroh_endpoint_secret()),
        identity.iroh_endpoint_id()
    );
}

#[test]
fn existing_identity_rejects_second_account_initialization() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let password = VaultPassword::new("account-init-conflict");
    app.import_account_with_entropy(
        MNEMONIC,
        InitialVaultProtector::Password(&password),
        &mut PatternEntropy(61),
    )
    .unwrap();
    let error = app
        .create_account_with_entropy(
            InitialVaultProtector::Password(&password),
            &mut PatternEntropy(81),
        )
        .unwrap_err();
    assert!(matches!(
        error,
        AccountInitializationError::Store(StoreError::IdentityInitConflict)
    ));
}
