use std::{net::SocketAddr, sync::Arc, time::Duration};

use hub_core::ids::{AccountId, DeviceId};
use hub_crypto::VaultPassword;
use iroh::{EndpointAddr, SecretKey};

use super::{
    AccountSyncFailureClass, PendingRoutes, classify_sync_failure, failure_detail,
    initial_route_map, run_with_attempt_timeout, runtime_task_failure_report,
};
use crate::{
    AccountSyncError, AccountSyncRoute, AccountSyncRuntime, AccountSyncRuntimeConfig,
    AccountSyncRuntimeError, HubApp, InitialVaultProtector, MAX_ACCOUNT_SYNC_ROUTES,
    sync::DeviceSyncNetworkError,
};

fn route(index: u8) -> AccountSyncRoute {
    AccountSyncRoute::new(
        AccountId::from_bytes([1; 32]),
        DeviceId::from_bytes([index; 32]),
        1,
        EndpointAddr::new(SecretKey::from_bytes(&[index; 32]).public()),
    )
}

#[tokio::test(start_paused = true)]
async fn healthy_idle_routes_wait_five_minutes_and_activity_resets_them() {
    let routes = initial_route_map(vec![route(1)]).unwrap();
    let key = route(1).key();
    let active = std::collections::BTreeSet::new();
    let mut pending = PendingRoutes::default();
    pending.completed(key, 0, true, Duration::from_secs(30));
    pending.queue([key]);
    assert!(pending.take_available(&routes, &active).is_empty());
    tokio::time::advance(Duration::from_secs(299)).await;
    assert!(pending.take_available(&routes, &active).is_empty());
    tokio::time::advance(Duration::from_secs(1)).await;
    assert_eq!(pending.take_available(&routes, &active), vec![route(1)]);
    let generation = pending.activity_generation(key);
    pending.completed(key, generation, true, Duration::from_secs(30));
    pending.queue([key]);
    pending.reset_idle(key);
    assert_eq!(
        pending.take_available(&routes, &active),
        vec![route(1)],
        "an account mutation must wake an idle route immediately"
    );
    let generation = pending.activity_generation(key);
    pending.completed(key, generation, true, Duration::from_secs(30));
    pending.queue([key]);
    pending.succeeded(key);
    assert_eq!(
        pending.take_available(&routes, &active),
        vec![route(1)],
        "a changed destination clears both idle and failed-attempt delays"
    );
}

#[tokio::test(start_paused = true)]
async fn old_idle_completion_does_not_delay_a_mutation_queued_in_flight() {
    let routes = initial_route_map(vec![route(1)]).unwrap();
    let key = route(1).key();
    let mut pending = PendingRoutes::default();
    pending.queue([key]);
    assert_eq!(
        pending.take_available(&routes, &std::collections::BTreeSet::new()),
        vec![route(1)]
    );
    let started_generation = pending.activity_generation(key);
    let active = std::collections::BTreeSet::from([key]);
    pending.reset_idle(key);
    pending.queue([key]);
    assert!(pending.take_available(&routes, &active).is_empty());
    pending.completed(key, started_generation, true, Duration::from_secs(30));
    assert_eq!(
        pending.take_available(&routes, &std::collections::BTreeSet::new()),
        vec![route(1)],
        "the newer mutation rerun must not wait for an older pass's five-minute idle timer"
    );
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
        pending.take_available(&routes, &std::collections::BTreeSet::new()),
        (1..=4).map(route).collect::<Vec<_>>()
    );
    assert_eq!(
        pending.take_available(&routes, &std::collections::BTreeSet::new()),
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

    assert_eq!(
        pending.take_available(&routes, &std::collections::BTreeSet::new()),
        vec![route(2)]
    );
    assert!(pending.membership.is_empty());
}

#[test]
fn pending_routes_retain_one_rerun_queued_during_an_active_attempt() {
    let routes = initial_route_map(vec![route(1)]).unwrap();
    let key = route(1).key();
    let mut pending = PendingRoutes::default();
    pending.queue([key]);

    assert_eq!(
        pending.take_available(&routes, &std::collections::BTreeSet::new()),
        vec![route(1)]
    );
    let active = std::collections::BTreeSet::from([key]);
    pending.queue([key, key]);
    assert!(pending.take_available(&routes, &active).is_empty());
    assert_eq!(
        pending.take_available(&routes, &std::collections::BTreeSet::new()),
        vec![route(1)]
    );
    assert!(
        pending
            .take_available(&routes, &std::collections::BTreeSet::new())
            .is_empty()
    );
}

#[test]
fn one_completed_owner_refills_one_slot_without_waiting_for_others() {
    let routes = initial_route_map((1..=6).map(route).collect()).unwrap();
    let mut pending = PendingRoutes::default();
    pending.queue(routes.keys().copied());
    let first = pending.take_available(&routes, &std::collections::BTreeSet::new());
    let mut active = first
        .iter()
        .map(AccountSyncRoute::key)
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(active.len(), 4);

    active.remove(&route(2).key());
    let refill = pending.take_available(&routes, &active);

    assert_eq!(refill, vec![route(5)]);
    assert!(active.contains(&route(1).key()));
}

#[tokio::test(start_paused = true)]
async fn failing_route_upserts_coalesce_without_bypassing_exponential_backoff() {
    let routes = initial_route_map(vec![route(1), route(2)]).unwrap();
    let key = route(1).key();
    let mut pending = PendingRoutes::default();
    pending.failed(key, Duration::from_secs(30));
    for _ in 0..100 {
        pending.queue([key]);
    }
    pending.queue([route(2).key()]);
    let active = std::collections::BTreeSet::new();
    assert_eq!(pending.take_available(&routes, &active), vec![route(2)]);
    tokio::time::advance(Duration::from_secs(29)).await;
    assert!(pending.take_available(&routes, &active).is_empty());
    tokio::time::advance(Duration::from_secs(1)).await;
    assert_eq!(pending.take_available(&routes, &active), vec![route(1)]);
    pending.failed(key, Duration::from_secs(30));
    pending.queue([key]);
    tokio::time::advance(Duration::from_secs(59)).await;
    assert!(pending.take_available(&routes, &active).is_empty());
    tokio::time::advance(Duration::from_secs(1)).await;
    assert_eq!(pending.take_available(&routes, &active), vec![route(1)]);
    pending.succeeded(key);
    pending.queue([key]);
    assert_eq!(pending.take_available(&routes, &active), vec![route(1)]);
}

#[tokio::test(start_paused = true)]
async fn failed_route_backoff_is_capped_and_a_changed_destination_can_retry() {
    let routes = initial_route_map(vec![route(1)]).unwrap();
    let key = route(1).key();
    let mut pending = PendingRoutes::default();
    for _ in 0..20 {
        pending.failed(key, Duration::from_secs(30));
    }
    pending.queue([key]);
    let active = std::collections::BTreeSet::new();
    tokio::time::advance(Duration::from_secs(299)).await;
    assert!(pending.take_available(&routes, &active).is_empty());
    pending.succeeded(key);
    assert_eq!(pending.take_available(&routes, &active), vec![route(1)]);
}

#[test]
fn sync_failures_have_fixed_redacted_classes() {
    assert_eq!(
        classify_sync_failure(&AccountSyncError::AccountNotInitialized),
        AccountSyncFailureClass::LocalState
    );
    assert_eq!(
        classify_sync_failure(&AccountSyncError::EndpointHint(
            hub_net::EndpointHintError::InvalidEndpointId,
        )),
        AccountSyncFailureClass::RouteUnavailable
    );
    assert_eq!(
        classify_sync_failure(&AccountSyncError::PeerNotActive),
        AccountSyncFailureClass::PeerAuthority
    );
    assert_eq!(
        classify_sync_failure(&AccountSyncError::InvalidCatalogEntry),
        AccountSyncFailureClass::Catalog
    );
    assert_eq!(
        classify_sync_failure(&AccountSyncError::PeerGovernanceRefreshFailed {
            detail: "target_mismatch",
        }),
        AccountSyncFailureClass::PeerGovernance
    );
    assert_eq!(
        classify_sync_failure(&AccountSyncError::DeviceSync(Box::new(
            DeviceSyncNetworkError::InvalidTarget,
        ))),
        AccountSyncFailureClass::DeviceSync
    );
}

#[test]
fn offline_sibling_pass_failures_name_their_exact_variant() {
    let refresh = AccountSyncError::PeerGovernanceRefreshFailed {
        detail: "target_mismatch",
    };
    assert_eq!(
        failure_detail(classify_sync_failure(&refresh), &refresh),
        "target_mismatch"
    );
    let peer =
        AccountSyncError::PeerGovernance(Box::new(crate::PeerGovernanceError::AuthorityChanged));
    assert_eq!(
        failure_detail(classify_sync_failure(&peer), &peer),
        "refresh_authority_changed"
    );
    let local = AccountSyncError::AcceptedCatalogAdoption(
        crate::AcceptedContactHubCardAdoptionError::Adoption(Box::new(
            hub_store::AcceptedContactManifestAdoptionError::Store(hub_store::StoreError::Corrupt(
                "fixture",
            )),
        )),
    );
    assert_eq!(
        classify_sync_failure(&local),
        AccountSyncFailureClass::LocalState,
        "only local store failures leave the per-contact adoption"
    );
    assert_eq!(
        failure_detail(AccountSyncFailureClass::LocalState, &local),
        "catalog_adoption_store"
    );
}

#[test]
fn runtime_task_failure_report_is_bounded_and_fully_classified() {
    let report = runtime_task_failure_report(MAX_ACCOUNT_SYNC_ROUTES);

    assert_eq!(report.routes_considered, MAX_ACCOUNT_SYNC_ROUTES as u32);
    assert_eq!(report.failed, MAX_ACCOUNT_SYNC_ROUTES as u32);
    assert_eq!(report.runtime_task_failures, MAX_ACCOUNT_SYNC_ROUTES as u32);
    assert_eq!(report.attempt_timeout_failures, 0);
    assert_eq!(report.local_state_failures, 0);
    assert_eq!(report.route_unavailable_failures, 0);
    assert_eq!(report.peer_authority_failures, 0);
    assert_eq!(report.catalog_failures, 0);
    assert_eq!(report.peer_governance_failures, 0);
    assert_eq!(report.device_sync_failures, 0);
    assert_eq!(report.manifest_refresh_failures, 0);
}

#[tokio::test]
async fn account_sync_attempt_timeout_releases_a_stalled_future() {
    let result =
        run_with_attempt_timeout(Duration::from_millis(1), std::future::pending::<()>()).await;

    assert!(result.is_none());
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
    let runtime = AccountSyncRuntime::spawn(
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
    )
    .unwrap();
    tokio::task::yield_now().await;

    tokio::time::timeout(Duration::from_secs(1), runtime.shutdown())
        .await
        .expect("shutdown must cancel active network work")
        .unwrap();
    endpoint.close().await;
}
