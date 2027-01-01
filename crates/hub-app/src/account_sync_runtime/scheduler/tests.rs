use std::{
    collections::{BTreeMap, BTreeSet},
    net::SocketAddr,
    sync::Arc,
    time::Duration,
};

use hub_core::ids::{AccountId, DeviceId};
use hub_crypto::VaultPassword;
use iroh::{EndpointAddr, SecretKey};
use tokio::time::Instant;

use super::{
    AccountSyncFailureClass, FAILED_ROUTE_WAKE_SPACING, FAILURE_RETRY_BASE, FAILURE_RETRY_CAP,
    PendingRoutes, RouteKey, SIBLING_WAKE_SPACING, WAKE_DEBOUNCE, classify_sync_failure,
    failure_detail, initial_route_map, run_with_idle_timeout, runtime_task_failure_report,
};
use crate::{
    AccountSyncError, AccountSyncRoute, AccountSyncRuntime, AccountSyncRuntimeConfig,
    AccountSyncRuntimeError, AccountSyncTrigger, HubApp, InitialVaultProtector,
    MAX_ACCOUNT_SYNC_ROUTES, StateInvalidationScope, sync::DeviceSyncNetworkError,
};

fn route(index: u8) -> AccountSyncRoute {
    AccountSyncRoute::new(
        AccountId::from_bytes([1; 32]),
        DeviceId::from_bytes([index; 32]),
        1,
        EndpointAddr::new(SecretKey::from_bytes(&[index; 32]).public()),
    )
}

/// The routes `take_available` starts, without the wakes that started them.
fn take(
    pending: &mut PendingRoutes,
    routes: &BTreeMap<RouteKey, AccountSyncRoute>,
    active: &BTreeSet<RouteKey>,
) -> Vec<AccountSyncRoute> {
    pending
        .take_available(routes, active)
        .into_iter()
        .map(|(route, _)| route)
        .collect()
}

#[tokio::test(start_paused = true)]
async fn quiet_routes_resync_every_five_minutes_and_wakes_never_wait_for_it() {
    let routes = initial_route_map(vec![route(1)]).unwrap();
    let key = route(1).key();
    let active = BTreeSet::new();
    let mut pending = PendingRoutes::default();
    for _ in 0..3 {
        // However many quiet passes in a row, the anti-entropy delay stays five minutes.
        let generation = pending.activity_generation(key);
        pending.completed(key, generation, true, Duration::from_secs(30));
        pending.queue([key]);
        assert!(take(&mut pending, &routes, &active).is_empty());
        tokio::time::advance(Duration::from_secs(299)).await;
        assert!(take(&mut pending, &routes, &active).is_empty());
        tokio::time::advance(Duration::from_secs(1)).await;
        assert_eq!(take(&mut pending, &routes, &active), vec![route(1)]);
    }
    let generation = pending.activity_generation(key);
    pending.completed(key, generation, true, Duration::from_secs(30));
    pending.wake(key, Instant::now(), AccountSyncTrigger::AccountMutation);
    assert!(take(&mut pending, &routes, &active).is_empty());
    tokio::time::advance(WAKE_DEBOUNCE).await;
    assert_eq!(
        pending.take_available(&routes, &active),
        vec![(route(1), Some(AccountSyncTrigger::AccountMutation))],
        "an account change wakes a quiet route after the debounce"
    );
    let generation = pending.activity_generation(key);
    pending.completed(key, generation, true, Duration::from_secs(30));
    pending.queue([key]);
    pending.succeeded(key);
    assert_eq!(
        take(&mut pending, &routes, &active),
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
        take(&mut pending, &routes, &BTreeSet::new()),
        vec![route(1)]
    );
    let started_generation = pending.activity_generation(key);
    let active = BTreeSet::from([key]);
    pending.wake(key, Instant::now(), AccountSyncTrigger::AccountMutation);
    tokio::time::advance(WAKE_DEBOUNCE).await;
    assert!(take(&mut pending, &routes, &active).is_empty());
    pending.completed(key, started_generation, true, Duration::from_secs(30));
    assert_eq!(
        take(&mut pending, &routes, &BTreeSet::new()),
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
        take(&mut pending, &routes, &BTreeSet::new()),
        (1..=4).map(route).collect::<Vec<_>>()
    );
    assert_eq!(
        take(&mut pending, &routes, &BTreeSet::new()),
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
        take(&mut pending, &routes, &BTreeSet::new()),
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
        take(&mut pending, &routes, &BTreeSet::new()),
        vec![route(1)]
    );
    let active = BTreeSet::from([key]);
    pending.queue([key, key]);
    assert!(take(&mut pending, &routes, &active).is_empty());
    assert_eq!(
        take(&mut pending, &routes, &BTreeSet::new()),
        vec![route(1)]
    );
    assert!(take(&mut pending, &routes, &BTreeSet::new()).is_empty());
}

#[test]
fn one_completed_owner_refills_one_slot_without_waiting_for_others() {
    let routes = initial_route_map((1..=6).map(route).collect()).unwrap();
    let mut pending = PendingRoutes::default();
    pending.queue(routes.keys().copied());
    let first = take(&mut pending, &routes, &BTreeSet::new());
    let mut active = first
        .iter()
        .map(AccountSyncRoute::key)
        .collect::<BTreeSet<_>>();
    assert_eq!(active.len(), 4);

    active.remove(&route(2).key());
    let refill = take(&mut pending, &routes, &active);

    assert_eq!(refill, vec![route(5)]);
    assert!(active.contains(&route(1).key()));
}

#[tokio::test(start_paused = true)]
async fn failing_route_upserts_coalesce_without_bypassing_exponential_backoff() {
    let routes = initial_route_map(vec![route(1), route(2)]).unwrap();
    let key = route(1).key();
    let mut pending = PendingRoutes::default();
    pending.failed(key);
    for _ in 0..100 {
        pending.queue([key]);
    }
    pending.queue([route(2).key()]);
    let active = BTreeSet::new();
    assert_eq!(take(&mut pending, &routes, &active), vec![route(2)]);
    // The first retry comes after two seconds and a per-route spread of at most a quarter.
    tokio::time::advance(FAILURE_RETRY_BASE - Duration::from_millis(1)).await;
    assert!(take(&mut pending, &routes, &active).is_empty());
    tokio::time::advance(FAILURE_RETRY_BASE / 4 + Duration::from_millis(1)).await;
    assert_eq!(take(&mut pending, &routes, &active), vec![route(1)]);
    pending.failed(key);
    pending.queue([key]);
    tokio::time::advance(FAILURE_RETRY_BASE * 2 - Duration::from_millis(1)).await;
    assert!(take(&mut pending, &routes, &active).is_empty());
    tokio::time::advance(FAILURE_RETRY_BASE / 2 + Duration::from_millis(1)).await;
    assert_eq!(take(&mut pending, &routes, &active), vec![route(1)]);
    pending.succeeded(key);
    pending.queue([key]);
    assert_eq!(take(&mut pending, &routes, &active), vec![route(1)]);
}

#[tokio::test(start_paused = true)]
async fn failed_route_backoff_is_capped_and_a_changed_destination_can_retry() {
    let routes = initial_route_map(vec![route(1)]).unwrap();
    let key = route(1).key();
    let mut pending = PendingRoutes::default();
    for _ in 0..20 {
        pending.failed(key);
    }
    assert!(pending.ready_at(key).unwrap() <= Instant::now() + FAILURE_RETRY_CAP);
    pending.queue([key]);
    let active = BTreeSet::new();
    tokio::time::advance(Duration::from_secs(250)).await;
    assert!(take(&mut pending, &routes, &active).is_empty());
    pending.succeeded(key);
    assert_eq!(take(&mut pending, &routes, &active), vec![route(1)]);
}

#[tokio::test(start_paused = true)]
async fn a_pass_that_did_not_fail_resets_the_backoff_to_its_first_step() {
    let routes = initial_route_map(vec![route(1)]).unwrap();
    let key = route(1).key();
    let active = BTreeSet::new();
    let mut pending = PendingRoutes::default();
    for _ in 0..6 {
        pending.failed(key);
    }
    assert!(pending.ready_at(key).unwrap() >= Instant::now() + Duration::from_secs(64));
    // Changed and quiet passes both clear the failures.
    for idle in [false, true] {
        let generation = pending.activity_generation(key);
        pending.completed(key, generation, idle, Duration::from_secs(30));
        assert!(pending.failures.is_empty());
        pending.failed(key);
        pending.queue([key]);
        tokio::time::advance(FAILURE_RETRY_BASE + FAILURE_RETRY_BASE / 4).await;
        assert_eq!(
            take(&mut pending, &routes, &active),
            vec![route(1)],
            "the first failure after a good pass retries after the first step"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_wake_skips_a_long_backoff_but_spaces_dials_to_a_failing_sibling() {
    let routes = initial_route_map(vec![route(1)]).unwrap();
    let key = route(1).key();
    let active = BTreeSet::new();
    let mut pending = PendingRoutes::default();
    for _ in 0..8 {
        pending.queue([key]);
        let wait = pending
            .ready_at(key)
            .map_or(Duration::ZERO, |at| at - Instant::now());
        tokio::time::advance(wait).await;
        assert_eq!(take(&mut pending, &routes, &active), vec![route(1)]);
        pending.failed(key);
    }
    let started = Instant::now();
    assert!(pending.ready_at(key).unwrap() >= started + Duration::from_secs(128));
    tokio::time::advance(Duration::from_secs(1)).await;
    for _ in 0..100 {
        pending.wake(key, Instant::now(), AccountSyncTrigger::AccountMutation);
    }
    assert_eq!(
        pending.ready_at(key),
        Some(started + FAILED_ROUTE_WAKE_SPACING),
        "a burst of changes dials a failing sibling once, spaced from its last attempt"
    );
    tokio::time::advance(FAILED_ROUTE_WAKE_SPACING - Duration::from_secs(1)).await;
    assert_eq!(
        pending.take_available(&routes, &active),
        vec![(route(1), Some(AccountSyncTrigger::AccountMutation))]
    );
    assert!(take(&mut pending, &routes, &active).is_empty());
}

/// M1: one own device offline for ten simulated minutes. Each failed pass asks for an authority
/// re-read, but the wake's 5 s spacing bounds it: at most one forced publication per failed
/// pass and at most 12 a minute. The failure backoff allows only 8..=9 passes in ten minutes
/// (2, 4, 8, 16, 32, 64, 128 and 256 s, capped at 300 s), and the first two gaps may fall
/// inside the spacing, so at most nine publications and at least seven are the bound.
#[tokio::test(start_paused = true)]
async fn an_offline_sibling_wakes_the_authority_at_most_once_per_bounded_pass() {
    let routes = initial_route_map(vec![route(1)]).unwrap();
    let key = route(1).key();
    let mut pending = PendingRoutes::default();
    pending.queue([key]);
    let started = Instant::now();
    let deadline = started + Duration::from_secs(600);
    let mut dials = 0_u32;
    let mut authority_wakes = 0_u32;
    let mut last_authority_wake = None;

    loop {
        // A queued route with no delay starts now; after a failure, `ready_at` holds the
        // backoff's deadline.
        let at = pending.ready_at(key).unwrap_or_else(Instant::now);
        if at > deadline {
            break;
        }
        let now = Instant::now();
        if at > now {
            tokio::time::advance(at - now).await;
        }
        if take(&mut pending, &routes, &BTreeSet::new()).is_empty() {
            break;
        }
        dials += 1;
        let now = Instant::now();
        if crate::wake_spacing_elapsed(
            last_authority_wake,
            now,
            crate::AUTHORITY_REFRESH_WAKE_SPACING,
        ) {
            authority_wakes += 1;
            last_authority_wake = Some(now);
        }
        pending.failed(key);
        pending.queue([key]);
    }

    assert!(
        (8..=9).contains(&dials),
        "ten minutes of one offline sibling took {dials} dials, outside the backoff's 8..=9"
    );
    assert!(
        authority_wakes <= dials,
        "an offline sibling caused {authority_wakes} publications for {dials} failed passes"
    );
    assert!(
        authority_wakes + 2 >= dials,
        "the 5 s spacing suppressed more than the two short backoff gaps: {authority_wakes} wakes for {dials} passes"
    );
}

#[tokio::test(start_paused = true)]
async fn a_burst_of_changes_takes_one_pass_and_at_most_one_rerun_per_route() {
    let routes = initial_route_map((1..=4).map(route).collect()).unwrap();
    let mut pending = PendingRoutes::default();
    let mut passes = 0_usize;
    let mut active = BTreeSet::new();
    // A thousand changes, one a millisecond, while passes run and complete.
    for change in 0..1000_u32 {
        for key in routes.keys().copied() {
            pending.wake(key, Instant::now(), AccountSyncTrigger::AccountMutation);
        }
        tokio::time::advance(Duration::from_millis(1)).await;
        let started = take(&mut pending, &routes, &active);
        passes += started.len();
        active.extend(started.iter().map(AccountSyncRoute::key));
        if change == 600 {
            // The first passes complete mid-burst; later changes queue one rerun each.
            for key in std::mem::take(&mut active) {
                let generation = pending.activity_generation(key);
                pending.completed(key, generation, false, Duration::from_secs(30));
            }
        }
    }
    for key in std::mem::take(&mut active) {
        let generation = pending.activity_generation(key);
        pending.completed(key, generation, false, Duration::from_secs(30));
    }
    tokio::time::advance(WAKE_DEBOUNCE).await;
    loop {
        let started = take(&mut pending, &routes, &BTreeSet::new());
        if started.is_empty() {
            break;
        }
        passes += started.len();
    }
    assert!(
        passes <= routes.len() * 3,
        "a burst of a thousand changes took {passes} passes over {} routes",
        routes.len()
    );
}

#[tokio::test(start_paused = true)]
async fn an_upsert_starts_a_pass_at_once_covering_a_waiting_wake_but_not_a_backoff() {
    let routes = initial_route_map(vec![route(1)]).unwrap();
    let key = route(1).key();
    let active = BTreeSet::new();
    let mut pending = PendingRoutes::default();
    pending.wake(key, Instant::now(), AccountSyncTrigger::AccountMutation);
    pending.prompt(key);
    assert_eq!(
        pending.take_available(&routes, &active),
        vec![(route(1), None)],
        "the upsert's own pass starts now and covers the debounced wake"
    );
    assert!(take(&mut pending, &routes, &active).is_empty());
    pending.failed(key);
    pending.prompt(key);
    assert!(
        take(&mut pending, &routes, &active).is_empty(),
        "an unchanged upsert never skips a failure backoff"
    );
}

#[tokio::test(start_paused = true)]
async fn sibling_wakes_pull_at_once_spaced_per_route_and_never_lost() {
    let routes = initial_route_map(vec![route(1)]).unwrap();
    let key = route(1).key();
    let active = BTreeSet::new();
    let mut pending = PendingRoutes::default();
    // A quiet route pulls at once when a sibling shows it is ahead.
    let generation = pending.activity_generation(key);
    pending.completed(key, generation, true, Duration::from_secs(30));
    pending.wake(key, Instant::now(), AccountSyncTrigger::SiblingAhead);
    tokio::time::advance(WAKE_DEBOUNCE).await;
    assert_eq!(
        pending.take_available(&routes, &active),
        vec![(route(1), Some(AccountSyncTrigger::SiblingAhead))]
    );
    let started = Instant::now();
    // Wakes landing while the pull runs queue one rerun, spaced from the pull's start
    // however many arrive.
    for _ in 0..100 {
        pending.wake(key, Instant::now(), AccountSyncTrigger::SiblingAhead);
    }
    let generation = pending.activity_generation(key);
    pending.completed(key, generation, true, Duration::from_secs(30));
    assert_eq!(pending.ready_at(key), Some(started + SIBLING_WAKE_SPACING));
    tokio::time::advance(SIBLING_WAKE_SPACING - Duration::from_millis(1)).await;
    assert!(take(&mut pending, &routes, &active).is_empty());
    tokio::time::advance(Duration::from_millis(1)).await;
    assert_eq!(take(&mut pending, &routes, &active), vec![route(1)]);
    assert!(take(&mut pending, &routes, &active).is_empty());
    // A local change is not held to a sibling's spacing.
    let generation = pending.activity_generation(key);
    pending.completed(key, generation, true, Duration::from_secs(30));
    pending.wake(key, Instant::now(), AccountSyncTrigger::AccountMutation);
    tokio::time::advance(WAKE_DEBOUNCE).await;
    assert_eq!(take(&mut pending, &routes, &active), vec![route(1)]);
}

#[tokio::test(start_paused = true)]
async fn a_sibling_wake_right_after_an_own_pass_pulls_at_once_but_a_failed_route_waits() {
    let routes = initial_route_map(vec![route(1)]).unwrap();
    let key = route(1).key();
    let active = BTreeSet::new();
    let mut pending = PendingRoutes::default();
    // This device's own pass on the route has just run; the sibling then pushes what this
    // device can only take by pulling. The pull is not spaced from the own pass.
    pending.wake(key, Instant::now(), AccountSyncTrigger::AccountMutation);
    tokio::time::advance(WAKE_DEBOUNCE).await;
    assert_eq!(take(&mut pending, &routes, &active), vec![route(1)]);
    let generation = pending.activity_generation(key);
    pending.completed(key, generation, true, Duration::from_secs(30));
    pending.wake(key, Instant::now(), AccountSyncTrigger::SiblingAhead);
    tokio::time::advance(WAKE_DEBOUNCE).await;
    assert_eq!(take(&mut pending, &routes, &active), vec![route(1)]);
    // A route whose own pass failed, long after any sibling's, holds a sibling's wake to the
    // failure spacing (its own failure retry may still come sooner).
    let generation = pending.activity_generation(key);
    pending.completed(key, generation, true, Duration::from_secs(30));
    tokio::time::advance(SIBLING_WAKE_SPACING).await;
    pending.wake(key, Instant::now(), AccountSyncTrigger::AccountMutation);
    tokio::time::advance(WAKE_DEBOUNCE).await;
    assert_eq!(take(&mut pending, &routes, &active), vec![route(1)]);
    let started = Instant::now();
    pending.failed(key);
    pending.wake(key, Instant::now(), AccountSyncTrigger::SiblingAhead);
    assert_eq!(
        pending.woken.get(&key).map(|wake| wake.at),
        Some(started + FAILED_ROUTE_WAKE_SPACING)
    );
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
    let progress = crate::account_sync::PassProgress::default();
    let result = run_with_idle_timeout(
        Duration::from_millis(45_000),
        &progress,
        std::future::pending::<()>(),
    )
    .await;

    assert!(matches!(result, super::PassEnd::TimedOut));
}

#[tokio::test]
async fn a_pass_that_keeps_ticking_finishes_after_three_minutes() {
    tokio::time::pause();
    let progress = crate::account_sync::PassProgress::default();
    let ticking = progress.clone();
    let result = run_with_idle_timeout(Duration::from_secs(45), &progress, async move {
        for _ in 0..6 {
            tokio::time::sleep(Duration::from_secs(30)).await;
            ticking.tick();
        }
        7_u8
    })
    .await;

    assert!(matches!(result, super::PassEnd::Finished(7)));
}

#[tokio::test]
async fn a_pass_that_stalls_after_two_ticks_is_not_a_timeout() {
    tokio::time::pause();
    let progress = crate::account_sync::PassProgress::default();
    let ticking = progress.clone();
    let result = run_with_idle_timeout(Duration::from_secs(45), &progress, async move {
        ticking.tick();
        ticking.tick();
        std::future::pending::<()>().await;
    })
    .await;

    assert!(matches!(result, super::PassEnd::StalledAfterProgress));
}

#[tokio::test]
async fn a_pass_that_stalls_after_the_catalog_tick_is_a_timeout() {
    tokio::time::pause();
    let progress = crate::account_sync::PassProgress::default();
    let ticking = progress.clone();
    let result = run_with_idle_timeout(Duration::from_secs(45), &progress, async move {
        ticking.tick();
        std::future::pending::<()>().await;
    })
    .await;

    assert!(matches!(result, super::PassEnd::TimedOut));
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

/// Local recovery grants one probe without changing normal parked-route wake policy.
#[tokio::test(start_paused = true)]
async fn local_recovery_grants_one_probe_with_backoff_and_existing_concurrency() {
    let routes = initial_route_map((1..=6).map(route).collect()).unwrap();
    let mut pending = PendingRoutes::default();
    for key in routes.keys().copied() {
        pending.park(key);
    }
    pending.reprobe_parked(&BTreeSet::new());
    pending.reprobe_parked(&BTreeSet::new()); // A burst does not duplicate pending probes.
    assert!(take(&mut pending, &routes, &BTreeSet::new()).is_empty());
    tokio::time::advance(FAILURE_RETRY_CAP).await;
    let first = take(&mut pending, &routes, &BTreeSet::new());
    assert_eq!(first.len(), 4);
    let active = first.iter().map(AccountSyncRoute::key).collect();
    assert!(take(&mut pending, &routes, &active).is_empty());
    for route in &first {
        pending.park(route.key());
    }
    assert_eq!(take(&mut pending, &routes, &BTreeSet::new()).len(), 2);
    tokio::time::advance(FAILURE_RETRY_CAP).await;
    assert!(
        take(&mut pending, &routes, &BTreeSet::new()).is_empty(),
        "failed inactive probes stay parked"
    );
    pending.reprobe_parked(&BTreeSet::new());
    let key = first[0].key();
    assert_eq!(
        pending.failures[&key].0, 2,
        "local signals retain consecutive failures"
    );
    let generation = pending.activity_generation(key);
    pending.completed(key, generation, false, Duration::from_secs(30));
    assert!(!pending.parked_retry_at.contains_key(&key));
}

#[tokio::test(start_paused = true)]
async fn local_recovery_during_an_older_failed_attempt_is_not_lost_or_repeated() {
    let key = route(1).key();
    let routes = initial_route_map(vec![route(1)]).unwrap();
    let mut pending = PendingRoutes::default();
    pending.queue([key]);
    assert_eq!(
        take(&mut pending, &routes, &BTreeSet::new()),
        vec![route(1)]
    );
    pending.reprobe_parked(&BTreeSet::from([key]));
    pending.reprobe_parked(&BTreeSet::from([key]));
    pending.park(key); // The pre-recovery attempt finishes after the local signal.
    assert!(!pending.parked.contains(&key));
    assert!(take(&mut pending, &routes, &BTreeSet::new()).is_empty());
    tokio::time::advance(FAILURE_RETRY_CAP).await;
    assert_eq!(
        take(&mut pending, &routes, &BTreeSet::new()),
        vec![route(1)]
    );
    pending.park(key);
    tokio::time::advance(FAILURE_RETRY_CAP).await;
    assert!(pending.parked.contains(&key));
    assert!(take(&mut pending, &routes, &BTreeSet::new()).is_empty());
}

/// #34: a failed pass to an inactive sibling parks its route: no retry, wake, prompt or
/// anti-entropy queues it until the sibling is seen again.
#[test]
fn a_parked_route_waits_for_its_sibling_to_be_seen() {
    let routes = BTreeMap::from([(route(7).key(), route(7))]);
    let key = route(7).key();
    let mut pending = PendingRoutes::default();
    pending.queue([key]);
    pending.failed(key);
    pending.park(key);
    pending.wake(key, Instant::now(), AccountSyncTrigger::AccountMutation);
    pending.prompt(key);
    pending.queue([key]);
    assert!(pending.retry_deadline(&BTreeSet::new()).is_none());
    assert!(take(&mut pending, &routes, &BTreeSet::new()).is_empty());
    pending.unpark(|_| true);
    pending.queue([key]);
    assert!(
        take(&mut pending, &routes, &BTreeSet::new()).is_empty(),
        "still inactive"
    );
    pending.unpark(|_| false);
    pending.prompt(key);
    assert_eq!(
        take(&mut pending, &routes, &BTreeSet::new()),
        vec![route(7)]
    );
}

/// Code review P1 (unranked): with no ticker, a finished route stays queued behind its own
/// delay. A failing pass is retried by its failure backoff (seconds), not at a 60 s tick.
#[tokio::test]
async fn a_failed_route_is_retried_by_its_backoff_without_a_ticker() {
    let directory = tempfile::tempdir().unwrap();
    let password = VaultPassword::new("account-sync-runtime-retry");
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
    let endpoint = node.endpoint().clone();
    let unreachable = EndpointAddr::new(SecretKey::from_bytes(&[98; 32]).public())
        .with_ip_addr("127.0.0.1:9".parse::<SocketAddr>().unwrap());
    let runtime = AccountSyncRuntime::spawn(
        Arc::clone(&app),
        endpoint.clone(),
        identity,
        node.shared_signing_device(),
        vec![AccountSyncRoute::new(
            identity.account_id(),
            DeviceId::from_bytes([98; 32]),
            1,
            unreachable,
        )],
        AccountSyncRuntimeConfig::new(Duration::from_secs(60), Duration::from_millis(300)).unwrap(),
    )
    .unwrap();
    let mut snapshots = runtime.subscribe();
    let mut failed_passes = 0;
    tokio::time::timeout(Duration::from_secs(20), async {
        while failed_passes < 2 {
            snapshots.changed().await.unwrap();
            if snapshots
                .borrow_and_update()
                .is_some_and(|snapshot| snapshot.report.failed > 0)
            {
                failed_passes += 1;
            }
        }
    })
    .await
    .expect("the failed route is retried well before a 60 s interval");
    runtime.shutdown().await.unwrap();
    endpoint.close().await;
}

/// A route whose deadline passed is still waited for, at once; one that runs, or that finds
/// every slot taken, is not, so neither wakes the actor before a completion.
#[tokio::test(start_paused = true)]
async fn an_overdue_route_keeps_its_deadline_unless_it_cannot_start() {
    let routes = initial_route_map((1..=5).map(route).collect()).unwrap();
    let key = route(5).key();
    let mut pending = PendingRoutes::default();
    pending.failed(key);
    pending.queue([key]);
    let due = pending.ready_at(key).unwrap();
    tokio::time::advance(FAILURE_RETRY_CAP).await;
    assert!(due < Instant::now());
    assert_eq!(pending.retry_deadline(&BTreeSet::new()), Some(due));
    assert_eq!(pending.retry_deadline(&BTreeSet::from([key])), None);
    let full = (1..=4).map(|index| route(index).key()).collect();
    assert_eq!(pending.retry_deadline(&full), None);
    assert!(take(&mut pending, &routes, &full).is_empty());
    assert_eq!(take(&mut pending, &routes, &BTreeSet::new()), [route(5)]);
    assert_eq!(pending.retry_deadline(&BTreeSet::new()), None);
}

/// The actor starts a route whose deadline passed while an unrelated account change was what
/// it woke for, with nothing else to wake it.
#[tokio::test(start_paused = true)]
async fn an_unrelated_change_never_costs_a_route_its_retry() {
    let directory = tempfile::tempdir().unwrap();
    let password = VaultPassword::new("account-sync-runtime-overdue");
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
    let endpoint = node.endpoint().clone();
    let unreachable = EndpointAddr::new(SecretKey::from_bytes(&[97; 32]).public())
        .with_ip_addr("127.0.0.1:9".parse::<SocketAddr>().unwrap());
    let runtime = AccountSyncRuntime::spawn(
        Arc::clone(&app),
        endpoint.clone(),
        identity,
        node.shared_signing_device(),
        vec![AccountSyncRoute::new(
            identity.account_id(),
            DeviceId::from_bytes([97; 32]),
            1,
            unreachable,
        )],
        AccountSyncRuntimeConfig::new(Duration::from_secs(60), Duration::from_millis(300)).unwrap(),
    )
    .unwrap();
    let mut snapshots = runtime.subscribe();
    for _ in 0..4 {
        tokio::time::timeout(Duration::from_secs(30), snapshots.changed())
            .await
            .expect("the overdue route starts without another wake")
            .unwrap();
        assert_eq!(snapshots.borrow_and_update().unwrap().report.failed, 1);
        // Both are ready when the actor runs next: the change, and the retry's deadline.
        app.publish_state_invalidation(
            identity.account_id(),
            [StateInvalidationScope::MessageClock],
        )
        .unwrap();
        tokio::time::advance(FAILURE_RETRY_CAP).await;
    }
    runtime.shutdown().await.unwrap();
    endpoint.close().await;
}
