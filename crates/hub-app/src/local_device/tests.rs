use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
    mpsc::{RecvTimeoutError, sync_channel},
};
use std::time::Duration;

use hub_core::{
    limits::ROOM_LIVE_PROVIDER_HINT_TTL_MS,
    room::{RoomJoinPolicy, RoomLimitProfile, RoomVisibility},
};
use hub_crypto::VaultPassword;
use hub_net::{EndpointConfig, EndpointMode, IrohSecretKey};

use super::*;
use crate::account_initialization::set_after_relationship_publication_preflight_hook;
use crate::{
    AccountInitializationOutcome, DefaultMailboxRoute, InitialVaultProtector,
    room_live_session_runtime::refresh_provider_hint_renewal_route, rooms::RoomCreate,
};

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
        vec!["127.0.0.1:6060", "127.0.0.1:7070"],
    ] {
        let addresses =
            bounded_addresses(addresses.into_iter().map(|value| value.parse().unwrap())).unwrap();
        assert!(matches!(
            local_ipv4_loopback_port(&addresses, &empty_relays),
            Err(LocalDeviceBindError::InvalidLocalTransportRoute)
        ));
    }

    let loopback = bounded_addresses(std::iter::once("127.0.0.1:6060".parse().unwrap())).unwrap();
    let relay = bounded_relays(std::iter::once("https://relay.example".to_owned())).unwrap();
    assert!(matches!(
        local_ipv4_loopback_port(&loopback, &relay),
        Err(LocalDeviceBindError::InvalidLocalTransportRoute)
    ));

    let eligible = bounded_addresses(std::iter::once("127.0.0.1:6060".parse().unwrap())).unwrap();
    assert_eq!(
        local_ipv4_loopback_port(&eligible, &empty_relays).unwrap(),
        NonZeroU16::new(6060)
    );

    let discovered = bounded_addresses(
        ["127.0.0.1:6060", "203.0.113.4:4040"]
            .into_iter()
            .map(|value| value.parse().unwrap()),
    )
    .unwrap();
    assert_eq!(
        local_ipv4_loopback_port(&discovered, &empty_relays).unwrap(),
        NonZeroU16::new(6060)
    );
}

#[tokio::test]
async fn local_endpoint_rebind_retries_past_a_lingering_endpoint_clone() {
    let secret = IrohSecretKey::from_bytes(&[0x9a; 32]);
    let endpoint = EndpointConfig::new(secret.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let port = NonZeroU16::new(
        endpoint
            .addr()
            .ip_addrs()
            .find_map(|address| match address {
                SocketAddr::V4(address) if address.ip().is_loopback() => Some(address.port()),
                _ => None,
            })
            .unwrap(),
    )
    .unwrap();

    // Per iroh 1.1.0's `Endpoint::close` documentation, the underlying UDP
    // socket is only released once every clone of the `Endpoint` is dropped.
    // Holding a second clone alive across `close()` reproduces the exact
    // race a lingering background-task clone would cause after a
    // supervisor restart that rebinds the same durable loopback port.
    let lingering = endpoint.clone();
    endpoint.close().await;
    drop(endpoint);

    let release = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(15)).await;
        drop(lingering);
    });

    let rebound = bind_local_endpoint(secret, EndpointMode::LocalOnly, Some(port))
        .await
        .expect("bounded retry should recover once the lingering clone drops");
    assert!(rebound.addr().ip_addrs().any(|address| {
        matches!(
            address,
            SocketAddr::V4(address)
                if address.ip() == &Ipv4Addr::LOCALHOST && address.port() == port.get()
        )
    }));

    rebound.close().await;
    release.await.unwrap();
}

#[tokio::test]
async fn local_endpoint_rebind_fails_typed_when_the_port_stays_occupied() {
    let occupied = std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = NonZeroU16::new(occupied.local_addr().unwrap().port()).unwrap();

    let error = bind_local_endpoint(
        IrohSecretKey::from_bytes(&[0x9b; 32]),
        EndpointMode::LocalOnly,
        Some(port),
    )
    .await
    .expect_err("a port held by an unrelated, still-open socket must not bind");
    assert!(matches!(error, LocalDeviceBindError::Bind(_)));
    drop(occupied);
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
    let observed_now_ms = unix_time_ms().unwrap();
    let route = node.refresh_device_route(&app, observed_now_ms).unwrap();
    assert_eq!(route.unsigned.route_generation, 1);
    assert!(!route.unsigned.direct_addresses.is_empty());
    assert_eq!(
        node.refresh_device_route(&app, observed_now_ms)
            .unwrap()
            .unsigned
            .route_generation,
        1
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
            .refresh_device_route(&app, unix_time_ms().unwrap())
            .unwrap()
            .unsigned
            .route_generation,
        1
    );
    restarted.shutdown().await;
}

#[tokio::test]
async fn route_horizon_reuses_sufficient_route_and_rotates_insufficient_route() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let password = VaultPassword::new("local-route-horizon");
    app.create_account(InitialVaultProtector::Password(&password))
        .unwrap();
    let node = app
        .unlock_local_device_password(&password, 1)
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let now_ms = unix_time_ms().unwrap();
    let first = app
        .refresh_local_device_route_through(
            node.identity(),
            node.endpoint(),
            node.signing_device(),
            now_ms,
            now_ms + ROOM_LIVE_PROVIDER_HINT_TTL_MS,
        )
        .unwrap();

    let reused = app
        .refresh_local_device_route_through(
            node.identity(),
            node.endpoint(),
            node.signing_device(),
            now_ms + 1,
            first.unsigned.expires_at_ms,
        )
        .unwrap();
    assert_eq!(reused, first);

    let rotated = app
        .refresh_local_device_route_through(
            node.identity(),
            node.endpoint(),
            node.signing_device(),
            now_ms + 1,
            first.unsigned.expires_at_ms + 1,
        )
        .unwrap();
    assert!(now_ms + 1 < first.unsigned.expires_at_ms);
    assert_eq!(rotated.unsigned.route_generation, 2);
    assert_eq!(rotated.unsigned.hint_mode, first.unsigned.hint_mode);
    assert_eq!(
        rotated.unsigned.direct_addresses,
        first.unsigned.direct_addresses
    );
    assert_eq!(rotated.unsigned.relay_urls, first.unsigned.relay_urls);
    assert!(rotated.unsigned.expires_at_ms > first.unsigned.expires_at_ms);
    node.shutdown().await;
}

#[tokio::test]
async fn refresh_and_hub_card_publication_serialize_route_generation_and_admission() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let password = VaultPassword::new("concurrent-route-refresh");
    let identity = app
        .create_account(InitialVaultProtector::Password(&password))
        .unwrap()
        .into_account()
        .identity();
    let node = app
        .unlock_local_device_password(&password, 1)
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let endpoint = node.endpoint().clone();
    let device = node.shared_signing_device();
    let mailbox_endpoint = EndpointConfig::new(
        IrohSecretKey::from_bytes(&[0x92; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let mailbox = DefaultMailboxRoute::from_endpoint_addr(mailbox_endpoint.addr()).unwrap();
    let app = Arc::new(app);
    let now_ms = unix_time_ms().unwrap();
    let (prepared_tx, prepared_rx) = sync_channel(0);
    let (release_tx, release_rx) = sync_channel(0);
    set_after_local_device_route_prepare_hook(
        identity.account_id(),
        Box::new(move || {
            prepared_tx.send(()).unwrap();
            release_rx.recv().unwrap();
        }),
    );

    let first_app = Arc::clone(&app);
    let first_endpoint = endpoint.clone();
    let first_device = Arc::clone(&device);
    let first = std::thread::spawn(move || {
        first_app.refresh_local_device_route_through(
            identity,
            &first_endpoint,
            &first_device,
            now_ms,
            now_ms + ROOM_LIVE_PROVIDER_HINT_TTL_MS,
        )
    });
    prepared_rx.recv().unwrap();

    let second_app = Arc::clone(&app);
    let second_endpoint = endpoint.clone();
    let second_device = Arc::clone(&device);
    let (attempted_tx, attempted_rx) = sync_channel(0);
    set_before_local_device_route_operation_hook(
        identity.account_id(),
        Box::new(move || attempted_tx.send(()).unwrap()),
    );
    let (second_done_tx, second_done_rx) = sync_channel(0);
    let second = std::thread::spawn(move || {
        let result = second_app.prepare_local_hub_card_for_active_device(
            identity,
            &second_endpoint,
            &second_device,
            &mailbox,
            now_ms + DEVICE_ROUTE_LIFETIME_MS,
            &mut OsEntropy,
        );
        second_done_tx.send(result).unwrap();
    });
    attempted_rx.recv().unwrap();
    assert!(matches!(
        second_done_rx.recv_timeout(Duration::from_millis(50)),
        Err(RecvTimeoutError::Timeout)
    ));

    release_tx.send(()).unwrap();
    let first = first.join().unwrap().unwrap();
    let second_card = second_done_rx.recv().unwrap().unwrap();
    second.join().unwrap();
    let second_route = second_card.card().unsigned.route.clone().unwrap();
    assert_eq!(first.unsigned.route_generation, 1);
    assert_eq!(second_route.unsigned.route_generation, 2);

    let selector = DeviceRouteSelector {
        account_id: identity.account_id(),
        device_id: identity.device_id(),
        device_generation: identity.device_generation(),
    };
    let state = app
        .store()
        .device_routes()
        .state(selector)
        .unwrap()
        .unwrap();
    assert_eq!(state.maximum_generation(), 2);
    assert!(state.conflict_digests().is_empty());
    let authority = app
        .current_manifest_authority(identity.account_id())
        .unwrap();
    let authority = authority.governance().authority_snapshot().unwrap();
    let selected = app
        .store()
        .device_routes()
        .selected_for_dial(&authority, selector, now_ms + DEVICE_ROUTE_LIFETIME_MS)
        .unwrap();
    assert_eq!(selected.route(), &second_route);
    mailbox_endpoint.close().await;
    node.shutdown().await;
}

#[tokio::test]
async fn provider_hint_renewal_embeds_route_valid_through_hint_expiry() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let password = VaultPassword::new("provider-route-horizon");
    app.create_account(InitialVaultProtector::Password(&password))
        .unwrap();
    let unlocked = app.unlock_local_device_password(&password, 1).unwrap();
    let now_ms = unix_time_ms().unwrap();
    let room = app
        .rooms()
        .create_room(
            unlocked.signing_device(),
            RoomCreate {
                idempotency_key: [0x91; 32],
                name: "Route horizon".to_owned(),
                visibility: RoomVisibility::UNLISTED,
                join_policy: RoomJoinPolicy::APPROVAL_REQUIRED,
                limits: RoomLimitProfile {
                    max_channels: 8,
                    max_categories: 8,
                    segment_max_operations: 128,
                    segment_max_bytes: RoomLimitProfile::MIN_SEGMENT_BYTES,
                },
            },
            now_ms,
        )
        .await
        .unwrap();
    let node = unlocked.bind(EndpointMode::LocalOnly).await.unwrap();
    let mailbox_endpoint = EndpointConfig::new(
        IrohSecretKey::from_bytes(&[0x94; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let mailbox = DefaultMailboxRoute::from_endpoint_addr(mailbox_endpoint.addr()).unwrap();
    let initial = app
        .prepare_local_hub_card_for_active_device_through(
            node.identity(),
            node.endpoint(),
            node.signing_device(),
            &mailbox,
            now_ms,
            now_ms + ROOM_LIVE_PROVIDER_HINT_TTL_MS,
            &mut OsEntropy,
        )
        .unwrap()
        .card()
        .unsigned
        .route
        .clone()
        .unwrap();
    let renewal_issued_at_ms = now_ms + ROOM_LIVE_PROVIDER_HINT_TTL_MS + 1;
    app.prepare_local_hub_card_for_active_device_through(
        node.identity(),
        node.endpoint(),
        node.signing_device(),
        &mailbox,
        renewal_issued_at_ms,
        renewal_issued_at_ms + ROOM_LIVE_PROVIDER_HINT_TTL_MS,
        &mut OsEntropy,
    )
    .unwrap();
    let renewed_route = refresh_provider_hint_renewal_route(
        &app,
        node.endpoint(),
        node.signing_device(),
        node.identity(),
        renewal_issued_at_ms,
    )
    .unwrap();
    assert!(renewal_issued_at_ms < initial.unsigned.expires_at_ms);
    assert_eq!(renewed_route.unsigned.route_generation, 2);

    let hint = app
        .author_room_provider_hint(
            node.signing_device(),
            room.room_id,
            true,
            renewal_issued_at_ms,
        )
        .unwrap();
    let embedded = hint
        .unsigned
        .route
        .expect("horizon refresh keeps local route selectable");
    assert_eq!(embedded, renewed_route);
    assert!(embedded.unsigned.expires_at_ms >= hint.unsigned.expires_at_ms);
    mailbox_endpoint.close().await;
    node.shutdown().await;
}

#[tokio::test]
async fn room_live_renewal_cannot_commit_route_without_matching_local_hub_card() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let password = VaultPassword::new("provider-route-card-atomicity");
    let identity = app
        .create_account(InitialVaultProtector::Password(&password))
        .unwrap()
        .into_account()
        .identity();
    let node = app
        .unlock_local_device_password(&password, 1)
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let mailbox_endpoint = EndpointConfig::new(
        IrohSecretKey::from_bytes(&[0x93; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let mailbox = DefaultMailboxRoute::from_endpoint_addr(mailbox_endpoint.addr()).unwrap();
    let now_ms = unix_time_ms().unwrap();
    let initial = app
        .prepare_local_hub_card_for_active_device(
            identity,
            node.endpoint(),
            node.signing_device(),
            &mailbox,
            now_ms,
            &mut OsEntropy,
        )
        .unwrap();
    let initial_route = initial.card().unsigned.route.clone().unwrap();
    let renewal_issued_at_ms = now_ms + ROOM_LIVE_PROVIDER_HINT_TTL_MS + 1;
    let prepared = app
        .prepare_local_hub_card_for_active_device_through(
            identity,
            node.endpoint(),
            node.signing_device(),
            &mailbox,
            renewal_issued_at_ms,
            renewal_issued_at_ms + ROOM_LIVE_PROVIDER_HINT_TTL_MS,
            &mut OsEntropy,
        )
        .unwrap();
    let renewed_route = refresh_provider_hint_renewal_route(
        &app,
        node.endpoint(),
        node.signing_device(),
        identity,
        renewal_issued_at_ms,
    )
    .unwrap();
    assert_eq!(renewed_route.unsigned.route_generation, 2);
    assert_ne!(renewed_route, initial_route);
    assert_eq!(
        prepared.card().unsigned.route.as_ref(),
        Some(&renewed_route)
    );

    let current = app
        .store()
        .hub_cards()
        .local_route_card(identity.account_id())
        .unwrap()
        .unwrap();
    assert_eq!(current.unsigned.route.as_ref(), Some(&renewed_route));

    mailbox_endpoint.close().await;
    node.shutdown().await;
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
    let route = node
        .refresh_device_route(&reopened, unix_time_ms().unwrap())
        .unwrap();
    assert_eq!(route.unsigned.route_generation, 1);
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
