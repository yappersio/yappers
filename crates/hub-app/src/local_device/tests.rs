use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use hub_crypto::VaultPassword;
use hub_net::EndpointMode;

use super::*;
use crate::account_initialization::set_after_relationship_publication_preflight_hook;
use crate::{AccountInitializationOutcome, InitialVaultProtector};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

#[test]
fn local_restart_port_uses_unique_canonical_loopback_route() {
    let empty_addresses = bounded_addresses(std::iter::empty()).unwrap();
    let empty_relays = bounded_relays(std::iter::empty()).unwrap();
    assert_eq!(
        local_ipv4_loopback_port(&empty_addresses, &empty_relays).unwrap(),
        None
    );

    for addresses in [
        vec!["203.0.113.4:4040"],
        vec!["[::1]:5050"],
        vec!["127.0.0.1:0"],
        vec!["127.0.0.1:06060"],
        vec!["not-a-socket"],
        vec!["127.0.0.1:6060", "127.0.0.1:7070"],
    ] {
        let addresses = bounded_addresses(addresses.into_iter().map(str::to_owned)).unwrap();
        assert!(matches!(
            local_ipv4_loopback_port(&addresses, &empty_relays),
            Err(LocalDeviceBindError::InvalidLocalTransportRoute)
        ));
    }

    let loopback = bounded_addresses(std::iter::once("127.0.0.1:6060".to_owned())).unwrap();
    let relay = bounded_relays(std::iter::once("https://relay.example".to_owned())).unwrap();
    assert!(matches!(
        local_ipv4_loopback_port(&loopback, &relay),
        Err(LocalDeviceBindError::InvalidLocalTransportRoute)
    ));

    let eligible = bounded_addresses(std::iter::once("127.0.0.1:6060".to_owned())).unwrap();
    assert_eq!(
        local_ipv4_loopback_port(&eligible, &empty_relays).unwrap(),
        NonZeroU16::new(6060)
    );

    let discovered = bounded_addresses(
        ["127.0.0.1:6060", "203.0.113.4:4040"]
            .into_iter()
            .map(str::to_owned),
    )
    .unwrap();
    assert_eq!(
        local_ipv4_loopback_port(&discovered, &empty_relays).unwrap(),
        NonZeroU16::new(6060)
    );

    for addresses in [
        vec!["127.0.0.1:6060", "not-a-socket"],
        vec!["127.0.0.1:6060", "203.0.113.4:04040"],
        vec!["127.0.0.1:6060", "203.0.113.4:0"],
    ] {
        let addresses = bounded_addresses(addresses.into_iter().map(str::to_owned)).unwrap();
        assert!(matches!(
            local_ipv4_loopback_port(&addresses, &empty_relays),
            Err(LocalDeviceBindError::InvalidLocalTransportRoute)
        ));
    }
}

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
    let local_port = node
        .endpoint()
        .addr()
        .ip_addrs()
        .find_map(|address| match address {
            std::net::SocketAddr::V4(address) if address.ip().is_loopback() => Some(address.port()),
            _ => None,
        })
        .unwrap();
    node.shutdown().await;

    let restarted = app
        .unlock_local_device_password(&password, 2)
        .unwrap()
        .bind_account_runtime(&app, EndpointMode::LocalOnly)
        .await
        .unwrap();
    assert!(restarted.endpoint().addr().ip_addrs().any(|address| {
        matches!(address, std::net::SocketAddr::V4(address) if address.ip().is_loopback() && address.port() == local_port)
    }));
    assert_eq!(
        restarted
            .refresh_transport_binding(&app)
            .unwrap()
            .unsigned
            .addressing_generation,
        2
    );
    restarted.shutdown().await;
}

#[test]
fn device_unlock_does_not_repeat_account_activation() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let password = VaultPassword::new("steady-state-device-unlock");
    let initialized = app
        .create_account(InitialVaultProtector::Password(&password))
        .unwrap();
    let identity = initialized.account().identity();
    let activation_count = Arc::new(AtomicUsize::new(0));
    let hook_count = Arc::clone(&activation_count);
    set_after_relationship_publication_preflight_hook(
        identity.account_id(),
        Box::new(move |_| {
            hook_count.fetch_add(1, Ordering::SeqCst);
        }),
    );

    let unlocked = app.unlock_local_device_password(&password, 1).unwrap();
    assert_eq!(unlocked.identity(), identity);
    unlocked.lock();
    assert_eq!(activation_count.load(Ordering::SeqCst), 0);

    assert_eq!(app.activate_local_account().unwrap(), Some(identity));
    assert_eq!(activation_count.load(Ordering::SeqCst), 1);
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

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "requires an unlocked desktop Secret Service collection"]
async fn linux_secret_service_device_vault_survives_store_restart() {
    let directory = tempfile::tempdir().unwrap();
    let mnemonic = AccountMnemonic::import(MNEMONIC).unwrap();
    let account_id = mnemonic.derive_root_signing_key().unwrap().account_id();
    let device = hub_crypto::DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    let endpoint_secret = hub_crypto::IrohEndpointSecret::generate(&mut OsEntropy).unwrap();
    let endpoint_id = endpoint_secret.endpoint_id();
    let pending = VaultRecord::seal_device_platform_user(
        account_id,
        &device,
        &endpoint_secret,
        &mut OsEntropy,
    )
    .await
    .unwrap();
    {
        let store = hub_store::Store::open(Some(directory.path())).unwrap();
        store
            .vault()
            .create(pending.record(), UnlockThrottle::default())
            .unwrap();
    }
    let reopened = hub_store::Store::open(Some(directory.path())).unwrap();
    let unlocked = reopened
        .vault()
        .unlock_device_platform_user(VaultKey::new(account_id, VaultRecordKind::Device))
        .await
        .unwrap();
    assert_eq!(unlocked.device().device_id(), device.device_id());
    assert_eq!(unlocked.iroh_endpoint_secret().endpoint_id(), endpoint_id);
    unlocked.lock();
    pending.discard().await.unwrap();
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
