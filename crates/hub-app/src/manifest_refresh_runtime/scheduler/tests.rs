use hub_core::ids::{AccountId, DeviceId};
use iroh::{EndpointAddr, SecretKey};

use super::{AccountBackoffs, select_due_routes};
use super::{RefreshCompletion, finish_completion, initial_route_map, select_routes};
use crate::{
    MAX_MANIFEST_REFRESH_RETRY_ROUTES, ManifestRefreshRetryReport, ManifestRefreshRetryRoute,
    ManifestRefreshRetryRuntimeError, ManifestRefreshRetryTrigger,
};

fn route(index: u16) -> ManifestRefreshRetryRoute {
    let mut key = [0_u8; 32];
    key[..2].copy_from_slice(&index.to_be_bytes());
    ManifestRefreshRetryRoute::new(
        AccountId::from_bytes([1; 32]),
        DeviceId::from_bytes(key),
        1,
        EndpointAddr::new(SecretKey::from_bytes(&key).public()),
    )
}

#[test]
fn route_bounds_duplicates_and_round_robin_are_deterministic() {
    assert!(matches!(
        initial_route_map(vec![route(1), route(1)]),
        Err(ManifestRefreshRetryRuntimeError::DuplicateInitialRoute)
    ));
    assert!(matches!(
        initial_route_map(
            (0..=MAX_MANIFEST_REFRESH_RETRY_ROUTES)
                .map(|index| route(u16::try_from(index + 1).unwrap()))
                .collect()
        ),
        Err(ManifestRefreshRetryRuntimeError::RouteCapacityExceeded)
    ));

    let routes = initial_route_map((1..=6).map(route).collect()).unwrap();
    let mut cursor = 0;
    let first = select_routes(&routes, &mut cursor);
    let second = select_routes(&routes, &mut cursor);
    assert_eq!(first.len(), 4);
    assert_eq!(second.len(), 4);
    assert_eq!(first[0], second[2]);
    assert_eq!(first[1], second[3]);
}

#[test]
fn success_retires_every_pending_route_for_the_refreshed_account() {
    let mut routes = initial_route_map(vec![route(1), route(2)]).unwrap();
    let other = ManifestRefreshRetryRoute::new(
        AccountId::from_bytes([9; 32]),
        DeviceId::from_bytes([3; 32]),
        1,
        EndpointAddr::new(SecretKey::from_bytes(&[3; 32]).public()),
    );
    routes.insert(other.key(), other.clone());
    let account = AccountId::from_bytes([1; 32]);
    let mut revisions = [(account, 1_u64), (other.account_id, 1_u64)]
        .into_iter()
        .collect();
    let (snapshots, _) = tokio::sync::watch::channel(None);

    finish_completion(
        &mut routes,
        &mut revisions,
        &mut AccountBackoffs::default(),
        std::time::Duration::from_secs(60),
        &snapshots,
        RefreshCompletion {
            trigger: ManifestRefreshRetryTrigger::Interval,
            report: ManifestRefreshRetryReport {
                succeeded: 1,
                ..ManifestRefreshRetryReport::default()
            },
            successful_account: Some((account, 1)),
            failed_routes: Vec::new(),
            terminal_routes: Vec::new(),
            reply: None,
        },
    );

    assert_eq!(routes.len(), 1);
    assert_eq!(routes.get(&other.key()), Some(&other));
    assert_eq!(revisions.len(), 1);
    assert_eq!(revisions.get(&other.account_id), Some(&1));
}

#[test]
fn in_flight_success_cannot_retire_a_newer_upsert() {
    let mut routes = initial_route_map(vec![route(1)]).unwrap();
    let account = AccountId::from_bytes([1; 32]);
    let mut revisions = [(account, 2_u64)].into_iter().collect();
    let (snapshots, _) = tokio::sync::watch::channel(None);

    finish_completion(
        &mut routes,
        &mut revisions,
        &mut AccountBackoffs::default(),
        std::time::Duration::from_secs(60),
        &snapshots,
        RefreshCompletion {
            trigger: ManifestRefreshRetryTrigger::Interval,
            report: ManifestRefreshRetryReport {
                succeeded: 1,
                ..ManifestRefreshRetryReport::default()
            },
            successful_account: Some((account, 1)),
            failed_routes: Vec::new(),
            terminal_routes: Vec::new(),
            reply: None,
        },
    );

    assert_eq!(routes.len(), 1);
    assert_eq!(revisions.get(&account), Some(&2));
}

#[tokio::test(start_paused = true)]
async fn account_refresh_backoff_survives_equal_rearms_and_does_not_block_other_accounts() {
    let failed = route(1);
    let mut other = route(2);
    other.account_id = AccountId::from_bytes([9; 32]);
    other.local_account = other.account_id;
    let mut routes = initial_route_map(vec![failed.clone(), other.clone()]).unwrap();
    let mut revisions = [(failed.account_id, 2), (other.account_id, 1)]
        .into_iter()
        .collect();
    let (snapshots, _) = tokio::sync::watch::channel(None);
    let mut backoffs = AccountBackoffs::default();
    let failure = || RefreshCompletion {
        trigger: ManifestRefreshRetryTrigger::Interval,
        report: ManifestRefreshRetryReport {
            failed: 1,
            ..Default::default()
        },
        successful_account: None,
        failed_routes: vec![failed.clone()],
        terminal_routes: Vec::new(),
        reply: None,
    };
    finish_completion(
        &mut routes,
        &mut revisions,
        &mut backoffs,
        std::time::Duration::from_secs(60),
        &snapshots,
        failure(),
    );
    let mut cursor = 0;
    assert_eq!(
        select_due_routes(&routes, &mut cursor, &backoffs),
        vec![other.clone()]
    );
    // The first retry is jittered into [30 s, 60 s], the second into [60 s, 120 s].
    tokio::time::advance(std::time::Duration::from_secs(29)).await;
    assert_eq!(
        select_due_routes(&routes, &mut cursor, &backoffs),
        vec![other.clone()]
    );
    tokio::time::advance(std::time::Duration::from_secs(31)).await;
    assert!(select_due_routes(&routes, &mut cursor, &backoffs).contains(&failed));
    finish_completion(
        &mut routes,
        &mut revisions,
        &mut backoffs,
        std::time::Duration::from_secs(60),
        &snapshots,
        failure(),
    );
    tokio::time::advance(std::time::Duration::from_secs(59)).await;
    assert_eq!(
        select_due_routes(&routes, &mut cursor, &backoffs),
        vec![other]
    );
    tokio::time::advance(std::time::Duration::from_secs(61)).await;
    assert!(select_due_routes(&routes, &mut cursor, &backoffs).contains(&failed));
}

#[tokio::test(start_paused = true)]
async fn failure_of_an_old_locator_cannot_delay_a_changed_locator() {
    let old = route(1);
    let mut moved = old.clone();
    moved.destination = moved
        .destination
        .with_ip_addr("127.0.0.1:4488".parse::<std::net::SocketAddr>().unwrap());
    let mut routes = initial_route_map(vec![moved.clone()]).unwrap();
    let mut revisions = [(old.account_id, 2)].into_iter().collect();
    let (snapshots, _) = tokio::sync::watch::channel(None);
    let mut backoffs = AccountBackoffs::default();
    finish_completion(
        &mut routes,
        &mut revisions,
        &mut backoffs,
        std::time::Duration::from_secs(60),
        &snapshots,
        RefreshCompletion {
            trigger: ManifestRefreshRetryTrigger::Interval,
            report: ManifestRefreshRetryReport {
                failed: 1,
                ..Default::default()
            },
            successful_account: None,
            failed_routes: vec![old],
            terminal_routes: Vec::new(),
            reply: None,
        },
    );
    assert_eq!(select_due_routes(&routes, &mut 0, &backoffs), vec![moved]);
}

fn completion(
    failed: Vec<ManifestRefreshRetryRoute>,
    terminal: Vec<ManifestRefreshRetryRoute>,
) -> RefreshCompletion {
    RefreshCompletion {
        trigger: ManifestRefreshRetryTrigger::Interval,
        report: ManifestRefreshRetryReport::default(),
        successful_account: None,
        failed_routes: failed,
        terminal_routes: terminal,
        reply: None,
    }
}

/// Code review P1 #11: a route whose contact is gone ends at once; one that keeps failing
/// ends after its attempts; an idle runtime with no routes has nothing due.
#[tokio::test(start_paused = true)]
async fn refresh_routes_end_on_a_terminal_error_or_after_their_attempts() {
    use super::{MAX_REFRESH_ATTEMPTS, next_due};
    let (snapshots, _) = tokio::sync::watch::channel(None);
    let base = std::time::Duration::from_secs(60);

    let gone = route(1);
    let mut routes = initial_route_map(vec![gone.clone()]).unwrap();
    let mut revisions = [(gone.account_id, 1_u64)].into_iter().collect();
    let mut backoffs = AccountBackoffs::default();
    assert_eq!(
        next_due(&routes, &backoffs),
        Some(tokio::time::Instant::now())
    );
    finish_completion(
        &mut routes,
        &mut revisions,
        &mut backoffs,
        base,
        &snapshots,
        completion(Vec::new(), vec![gone]),
    );
    assert!(routes.is_empty());
    assert!(revisions.is_empty());
    assert_eq!(
        next_due(&routes, &backoffs),
        None,
        "nothing left, nothing wakes"
    );

    let failing = route(2);
    let mut routes = initial_route_map(vec![failing.clone()]).unwrap();
    let mut revisions = [(failing.account_id, 1_u64)].into_iter().collect();
    for attempt in 1..=MAX_REFRESH_ATTEMPTS {
        assert_eq!(routes.len(), 1, "attempt {attempt} still has its route");
        finish_completion(
            &mut routes,
            &mut revisions,
            &mut backoffs,
            base,
            &snapshots,
            completion(vec![failing.clone()], Vec::new()),
        );
        if attempt < MAX_REFRESH_ATTEMPTS {
            assert!(next_due(&routes, &backoffs).unwrap() > tokio::time::Instant::now());
        }
    }
    assert!(routes.is_empty());
    assert!(backoffs.0.is_empty());
    assert_eq!(next_due(&routes, &backoffs), None);
}
