use std::{net::SocketAddr, sync::Arc, time::Duration};

use hub_core::ids::{AccountId, DeviceId};
use hub_crypto::VaultPassword;
use hub_net::HubProtocol;
use iroh::{EndpointAddr, SecretKey};

use super::{PendingRoutes, connection_triggers_account_sync, initial_route_map};
use crate::{
    AccountSyncRoute, AccountSyncRuntime, AccountSyncRuntimeConfig, AccountSyncRuntimeError,
    HubApp, InitialVaultProtector, MAX_ACCOUNT_SYNC_ROUTES,
};

fn route(index: u8) -> AccountSyncRoute {
    AccountSyncRoute::new(
        AccountId::from_bytes([1; 32]),
        DeviceId::from_bytes([index; 32]),
        1,
        EndpointAddr::new(SecretKey::from_bytes(&[index; 32]).public()),
    )
}

#[test]
fn route_bounds_duplicates_and_batches_are_deterministic() {
    assert!(matches!(
        initial_route_map(vec![route(1), route(1)]),
        Err(AccountSyncRuntimeError::DuplicateInitialRoute)
    ));
    assert!(matches!(
        initial_route_map(
            (0..=MAX_ACCOUNT_SYNC_ROUTES)
                .map(|index| route(u8::try_from(index + 1).unwrap()))
                .collect()
        ),
        Err(AccountSyncRuntimeError::RouteCapacityExceeded)
    ));

    let routes = initial_route_map((1..=6).map(route).collect()).unwrap();
    let mut pending = PendingRoutes::default();
    pending.queue(routes.keys().copied());
    assert_eq!(
        pending.take(&routes),
        (1..=4).map(route).collect::<Vec<_>>()
    );
    assert_eq!(
        pending.take(&routes),
        (5..=6).map(route).collect::<Vec<_>>()
    );
}

#[test]
fn pending_routes_coalesce_and_skip_removed_routes() {
    let routes = initial_route_map(vec![route(1), route(2)]).unwrap();
    let first = route(1).key();
    let second = route(2).key();
    let missing = route(3).key();
    let mut pending = PendingRoutes::default();
    pending.queue([first, first, missing, second]);
    pending.remove(first);

    assert_eq!(pending.take(&routes), vec![route(2)]);
    assert!(pending.membership.is_empty());
}

#[test]
fn account_sync_connections_cannot_retrigger_account_sync() {
    assert!(connection_triggers_account_sync(
        HubProtocol::ManifestRefresh
    ));
    for protocol in [
        HubProtocol::DeviceCatalog,
        HubProtocol::DeviceSync,
        HubProtocol::PeerGovernance,
    ] {
        assert!(!connection_triggers_account_sync(protocol));
    }
}

#[tokio::test]
async fn shutdown_cancels_an_unreachable_in_flight_sync() {
    let directory = tempfile::tempdir().unwrap();
    let password = VaultPassword::new("account-sync-runtime-shutdown");
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    app.create_account(InitialVaultProtector::Password(&password))
        .unwrap();
    let node = app
        .unlock_local_device_password(&password, 1)
        .unwrap()
        .bind(hub_net::EndpointMode::LocalOnly)
        .await
        .unwrap();
    let identity = node.identity();
    let device = node.shared_signing_device();
    let endpoint = node.endpoint().clone();
    let unreachable = EndpointAddr::new(SecretKey::from_bytes(&[99; 32]).public())
        .with_ip_addr("127.0.0.1:9".parse::<SocketAddr>().unwrap());
    let connection_events = hub_net::HubConnectionEvents::new();
    let runtime = AccountSyncRuntime::spawn_with_connection_events(
        Arc::clone(&app),
        endpoint.clone(),
        identity,
        device,
        vec![AccountSyncRoute::new(
            identity.account_id(),
            DeviceId::from_bytes([99; 32]),
            1,
            unreachable,
        )],
        AccountSyncRuntimeConfig::new(Duration::from_secs(60), Duration::from_secs(60)).unwrap(),
        connection_events.clone(),
    )
    .unwrap();
    tokio::task::yield_now().await;

    tokio::time::timeout(Duration::from_secs(1), runtime.shutdown())
        .await
        .expect("shutdown must cancel active network work")
        .unwrap();
    endpoint.close().await;
}
