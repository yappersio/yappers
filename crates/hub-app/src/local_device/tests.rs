use hub_crypto::VaultPassword;
use hub_net::EndpointMode;

use super::*;
use crate::{AccountInitializationOutcome, InitialVaultProtector};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

#[tokio::test]
async fn password_device_unlock_binds_the_persisted_endpoint_identity() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let password = VaultPassword::new("local-device-test");
    let initialized = app
        .import_account(MNEMONIC, InitialVaultProtector::Password(&password))
        .unwrap();
    assert!(matches!(
        initialized,
        AccountInitializationOutcome::Ready(_)
    ));
    let identity = initialized.account().identity();

    let unlocked = app.unlock_local_device_password(&password, 1).unwrap();
    assert_eq!(unlocked.identity(), identity);
    assert!(!format!("{unlocked:?}").contains(MNEMONIC));
    let node = unlocked.bind(EndpointMode::LocalOnly).await.unwrap();
    assert_eq!(node.identity(), identity);
    assert_eq!(
        node.endpoint().id().as_bytes(),
        identity.iroh_endpoint_id().as_bytes()
    );
    let binding = node.refresh_transport_binding(&app).unwrap();
    assert_eq!(binding.unsigned.addressing_generation, 2);
    assert!(!binding.unsigned.direct_addresses.is_empty());
    assert_eq!(
        node.refresh_transport_binding(&app)
            .unwrap()
            .unsigned
            .addressing_generation,
        2
    );
    node.shutdown().await;
}

#[cfg(windows)]
#[tokio::test]
async fn windows_device_unlock_reuses_endpoint_across_restart() {
    let directory = tempfile::tempdir().unwrap();
    let identity;
    {
        let app = HubApp::open(Some(directory.path())).unwrap();
        let initialized = app
            .import_account(MNEMONIC, InitialVaultProtector::WindowsUser)
            .unwrap();
        identity = initialized.account().identity();
    }
    let reopened = HubApp::open(Some(directory.path())).unwrap();
    let node = reopened
        .unlock_local_device_windows()
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    assert_eq!(
        node.endpoint().id().as_bytes(),
        identity.iroh_endpoint_id().as_bytes()
    );
    let binding = node.refresh_transport_binding(&reopened).unwrap();
    assert_eq!(binding.unsigned.addressing_generation, 2);
    node.shutdown().await;
}

#[cfg(windows)]
#[test]
fn windows_root_unlock_matches_the_durable_account_and_relocks_explicitly() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let initialized = app
        .import_account(MNEMONIC, InitialVaultProtector::WindowsUser)
        .unwrap();
    let identity = initialized.account().identity();

    let root = app.unlock_local_root_windows().unwrap();
    assert_eq!(root.root().account_id(), identity.account_id());
    root.lock();
}

#[test]
fn device_unlock_requires_initialized_account() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    assert!(matches!(
        app.unlock_local_device_windows(),
        Err(LocalDeviceUnlockError::AccountNotInitialized)
    ));
    assert!(matches!(
        app.unlock_local_root_windows(),
        Err(LocalRootUnlockError::AccountNotInitialized)
    ));
}
