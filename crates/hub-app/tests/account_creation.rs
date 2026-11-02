//! Public fresh-account creation retains the actual device and endpoint across restart.
#![deny(missing_docs, warnings)]
#![allow(clippy::unwrap_used)]
use hub_app::{HubApp, InitialVaultProtector};
use hub_crypto::{VaultPassword, VaultRecordKind};
use hub_store::VaultKey;

#[test]
fn password_account_creation_installs_exact_device_and_endpoint() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let password = VaultPassword::new("account-init-test");
    let outcome = app
        .create_account(InitialVaultProtector::Password(&password))
        .unwrap();
    assert!(outcome.is_ready());
    let account = outcome.account();
    assert!(!account.has_backup_words());

    let identity = account.identity();
    assert!(app.account_backup_pending(identity.account_id()).unwrap());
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
        device.iroh_endpoint_secret().endpoint_id(),
        identity.iroh_endpoint_id()
    );
    drop(root);
    drop(device);
    drop(outcome);
    drop(app);

    let reopened = HubApp::open(Some(directory.path())).unwrap();
    assert_eq!(reopened.activate_local_account().unwrap(), Some(identity));
}
