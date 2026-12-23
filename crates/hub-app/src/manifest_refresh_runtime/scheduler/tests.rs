use hub_core::ids::{AccountId, DeviceId};
use iroh::{EndpointAddr, SecretKey};

use super::{AccountBackoffs, HintedRoutes, Recovery, drop_ended_hints, select_due_routes};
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
        &mut Recovery::default(),
        RefreshCompletion {
            trigger: ManifestRefreshRetryTrigger::Interval,
            report: ManifestRefreshRetryReport {
                succeeded: 1,
                ..ManifestRefreshRetryReport::default()
            },
            successful_account: Some((account, 1)),
            failed_routes: Vec::new(),
            deferred_routes: Vec::new(),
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
        &mut Recovery::default(),
        RefreshCompletion {
            trigger: ManifestRefreshRetryTrigger::Interval,
            report: ManifestRefreshRetryReport {
                succeeded: 1,
                ..ManifestRefreshRetryReport::default()
            },
            successful_account: Some((account, 1)),
            failed_routes: Vec::new(),
            deferred_routes: Vec::new(),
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
        deferred_routes: Vec::new(),
        terminal_routes: Vec::new(),
        reply: None,
    };
    finish_completion(
        &mut routes,
        &mut revisions,
        &mut backoffs,
        std::time::Duration::from_secs(60),
        &snapshots,
        &mut Recovery::default(),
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
        &mut Recovery::default(),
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
        &mut Recovery::default(),
        RefreshCompletion {
            trigger: ManifestRefreshRetryTrigger::Interval,
            report: ManifestRefreshRetryReport {
                failed: 1,
                ..Default::default()
            },
            successful_account: None,
            failed_routes: vec![old],
            deferred_routes: Vec::new(),
            terminal_routes: Vec::new(),
            reply: None,
        },
    );
    assert_eq!(select_due_routes(&routes, &mut 0, &backoffs), vec![moved]);
}

#[tokio::test(start_paused = true)]
async fn a_manifest_prepare_race_defers_without_spending_peer_attempts() {
    use crate::manifest_refresh::SameAccountManifestRefreshError;
    let error =
        crate::ManifestRefreshNetworkError::Adoption(SameAccountManifestRefreshError::Durable(
            hub_store::SameAccountManifestAdoptionError::Manifest(
                hub_store::ManifestStoreError::PreparedStateChanged,
            ),
        ));
    assert!(error.concurrent_write());
    let mut pending = completion(vec![], vec![]);
    pending.deferred_routes.push(route(1));
    let mut routes = initial_route_map(vec![route(1)]).unwrap();
    let mut backoffs = AccountBackoffs::default();
    let (snapshots, _) = tokio::sync::watch::channel(None);
    finish_completion(
        &mut routes,
        &mut Default::default(),
        &mut backoffs,
        std::time::Duration::from_secs(30),
        &snapshots,
        &mut Recovery::default(),
        pending,
    );
    assert!(select_due_routes(&routes, &mut 0, &backoffs).is_empty());
    assert_eq!(
        backoffs.0.get(&route(1).account_id).map(|value| value.0),
        Some(0)
    );
    tokio::time::advance(std::time::Duration::from_secs(2)).await;
    assert_eq!(
        select_due_routes(&routes, &mut 0, &backoffs),
        vec![route(1)]
    );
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
        deferred_routes: Vec::new(),
        terminal_routes: terminal,
        reply: None,
    }
}

/// #181: a device hint pulls once. A hinted device the refreshed authority never lists -- its
/// attempt fails -- leaves no route, no backoff and no parked entry; a hint for a device whose
/// route reconcile owns leaves that route as it is; a reconcile upsert of a hinted device makes
/// it an ordinary route that its failure keeps.
#[test]
fn a_hint_pulls_once_and_never_touches_a_reconcile_route() {
    let (snapshots, _) = tokio::sync::watch::channel(None);
    let base = std::time::Duration::from_secs(60);
    let mut routes = initial_route_map(vec![route(1)]).unwrap();
    let mut revisions = [(AccountId::from_bytes([1; 32]), 1_u64)]
        .into_iter()
        .collect::<std::collections::BTreeMap<_, _>>();
    let mut backoffs = AccountBackoffs::default();
    let mut recovery = Recovery::default();
    let mut hinted = HintedRoutes::default();

    // Reconcile owns route(1): a hint for that device, even at another endpoint, changes nothing.
    let owned = route(1);
    let mut moved = route(1);
    moved.destination = EndpointAddr::new(SecretKey::from_bytes(&[77; 32]).public());
    assert!(
        !hinted
            .arm(
                &mut routes,
                &mut revisions,
                &mut backoffs,
                &mut recovery,
                moved
            )
            .unwrap()
    );
    assert_eq!(routes.get(&owned.key()), Some(&owned));

    // A hint for an unlisted device pulls once; its failure leaves nothing behind.
    let hint = route(2);
    assert!(
        hinted
            .arm(
                &mut routes,
                &mut revisions,
                &mut backoffs,
                &mut recovery,
                hint.clone()
            )
            .unwrap()
    );
    for _ in 0..super::MAX_REFRESH_ATTEMPTS {
        let mut failed = completion(vec![hint.clone()], Vec::new());
        let ended = hinted.take_ended(&mut failed, &routes);
        finish_completion(
            &mut routes,
            &mut revisions,
            &mut backoffs,
            base,
            &snapshots,
            &mut recovery,
            failed,
        );
        drop_ended_hints(
            ended,
            &mut routes,
            &mut revisions,
            &mut backoffs,
            &mut recovery,
        );
    }
    assert!(!routes.contains_key(&hint.key()));
    assert!(recovery.exhausted.is_empty());
    assert!(
        backoffs.0.is_empty(),
        "a hint's failure puts no backoff on the account"
    );
    assert_eq!(routes.get(&owned.key()), Some(&owned));

    // A hinted device that reconcile then arms is an ordinary route: its failure keeps it.
    let claimed = route(3);
    hinted
        .arm(
            &mut routes,
            &mut revisions,
            &mut backoffs,
            &mut recovery,
            claimed.clone(),
        )
        .unwrap();
    hinted.claim(claimed.key());
    let mut failed = completion(vec![claimed.clone()], Vec::new());
    let ended = hinted.take_ended(&mut failed, &routes);
    assert!(ended.is_empty());
    finish_completion(
        &mut routes,
        &mut revisions,
        &mut backoffs,
        base,
        &snapshots,
        &mut recovery,
        failed,
    );
    drop_ended_hints(
        ended,
        &mut routes,
        &mut revisions,
        &mut backoffs,
        &mut recovery,
    );
    assert_eq!(routes.get(&claimed.key()), Some(&claimed));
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
        &mut Recovery::default(),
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
            &mut Recovery::default(),
            completion(vec![failing.clone()], Vec::new()),
        );
        if attempt < MAX_REFRESH_ATTEMPTS {
            assert!(next_due(&routes, &backoffs).unwrap() > tokio::time::Instant::now());
        }
    }
    assert!(routes.is_empty());
    assert_eq!(backoffs.0[&failing.account_id].0, MAX_REFRESH_ATTEMPTS);
    assert_eq!(next_due(&routes, &backoffs), None);
}

#[tokio::test(start_paused = true)]
async fn recovery_rearms_only_exhaustion_once_and_keeps_the_account_backoff() {
    use super::{MAX_REFRESH_ATTEMPTS, next_due};
    use std::time::Duration;
    let first = route(1);
    let second = route(2);
    let account = first.account_id;
    let mut routes = initial_route_map(vec![first.clone(), second.clone()]).unwrap();
    let mut revisions = [(account, 1)].into_iter().collect();
    let mut backoffs = AccountBackoffs::default();
    let mut recovery = Recovery::default();
    let (snapshots, _) = tokio::sync::watch::channel(None);
    for _ in 0..MAX_REFRESH_ATTEMPTS {
        finish_completion(
            &mut routes,
            &mut revisions,
            &mut backoffs,
            Duration::from_secs(1),
            &snapshots,
            &mut recovery,
            completion(vec![first.clone()], Vec::new()),
        );
    }
    assert!(routes.is_empty());
    assert_eq!(recovery.exhausted.len(), 2);
    let budget = backoffs.0[&account];
    assert!(recovery.rearm(&mut routes));
    assert_eq!(routes.len(), 1, "one signal permits one manifest attempt");
    assert_eq!(backoffs.0[&account], budget);
    assert_eq!(next_due(&routes, &backoffs), Some(budget.1));
    let probe = routes.values().next().unwrap().clone();
    finish_completion(
        &mut routes,
        &mut revisions,
        &mut backoffs,
        Duration::from_secs(1),
        &snapshots,
        &mut recovery,
        completion(vec![probe], Vec::new()),
    );
    assert!(routes.is_empty());
    assert_eq!(recovery.exhausted.len(), 2);
    assert_eq!(backoffs.0[&account].0, MAX_REFRESH_ATTEMPTS + 1);
    assert_eq!(
        next_due(&routes, &backoffs),
        None,
        "no fresh twelve-attempt series"
    );
    assert!(recovery.rearm(&mut routes));
    assert!(
        routes.contains_key(&second.key()),
        "recovery rotates sibling candidates"
    );
    finish_completion(
        &mut routes,
        &mut revisions,
        &mut backoffs,
        Duration::from_secs(1),
        &snapshots,
        &mut recovery,
        RefreshCompletion {
            trigger: ManifestRefreshRetryTrigger::Interval,
            report: ManifestRefreshRetryReport {
                succeeded: 1,
                ..Default::default()
            },
            successful_account: Some((account, 1)),
            failed_routes: vec![],
            deferred_routes: Vec::new(),
            terminal_routes: vec![],
            reply: None,
        },
    );
    assert!(routes.is_empty());
    assert!(backoffs.0.is_empty());
    assert!(
        !recovery.rearm(&mut routes),
        "success is retired, never rearmed by recovery"
    );
}

#[tokio::test(start_paused = true)]
async fn recovery_preserves_contact_exhaustion_and_rearms_ticket_acquisition() {
    for ticket in [false, true] {
        let same = route(1);
        let contact = ManifestRefreshRetryRoute::new_for_contact(
            AccountId::from_bytes([9; 32]),
            same.account_id,
            same.responder_device_id,
            1,
            same.destination,
        );
        let contact = if ticket {
            contact.requiring_ticket()
        } else {
            contact
        };
        let mut routes = initial_route_map(vec![contact.clone()]).unwrap();
        let mut revisions = [(contact.account_id, 1)].into_iter().collect();
        let mut backoffs = AccountBackoffs::default();
        let mut recovery = Recovery::default();
        let (snapshots, _) = tokio::sync::watch::channel(None);
        for _ in 0..super::MAX_REFRESH_ATTEMPTS {
            finish_completion(
                &mut routes,
                &mut revisions,
                &mut backoffs,
                std::time::Duration::from_secs(1),
                &snapshots,
                &mut recovery,
                completion(vec![contact.clone()], vec![]),
            );
        }
        assert!(routes.is_empty());
        assert_eq!(backoffs.0.is_empty(), !ticket);
        assert_eq!(recovery.exhausted.is_empty(), !ticket);
        assert_eq!(recovery.rearm(&mut routes), ticket);
    }
}

/// review R3-B-01: shutdown cancels a refresh still dialing instead of waiting it out, and
/// keeps one that already finished.
#[tokio::test(start_paused = true)]
async fn shutdown_cancels_an_in_flight_refresh_instead_of_draining_it() {
    use super::cancel_refreshes;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let mut refreshes = tokio::task::JoinSet::new();
    refreshes.spawn(async { completion(vec![route(1)], Vec::new()) });
    tokio::task::yield_now().await;
    let dialed_on = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&dialed_on);
    refreshes.spawn(async move {
        // Three unreachable devices, one fifteen-second attempt each.
        tokio::time::sleep(std::time::Duration::from_secs(45)).await;
        flag.store(true, Ordering::SeqCst);
        completion(Vec::new(), Vec::new())
    });
    let started = tokio::time::Instant::now();
    let finished = cancel_refreshes(&mut refreshes).await;
    assert_eq!(
        started,
        tokio::time::Instant::now(),
        "no simulated time waited"
    );
    assert!(
        !dialed_on.load(Ordering::SeqCst),
        "the dialing refresh was cancelled"
    );
    assert_eq!(finished.len(), 1);
    assert_eq!(finished[0].failed_routes, vec![route(1)]);
    assert!(refreshes.is_empty());
}

/// Review of R3-B-01: an abort drops a refresh's `spawn_blocking` handle but not its job;
/// a store write in flight at shutdown has ended when shutdown returns.
#[tokio::test]
async fn shutdown_waits_out_a_blocking_store_write_in_flight() {
    use super::cancel_refreshes;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let written = Arc::new(AtomicBool::new(false));
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let mut refreshes = tokio::task::JoinSet::new();
    let flag = Arc::clone(&written);
    refreshes.spawn(async move {
        let permit = crate::manifest_refresh::acquire_manifest_refresh_blocking_permit()
            .await
            .unwrap();
        let _ = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let _ = started_tx.send(());
            std::thread::sleep(std::time::Duration::from_millis(200));
            flag.store(true, Ordering::SeqCst);
        })
        .await;
        completion(Vec::new(), Vec::new())
    });
    started_rx.await.unwrap();
    let finished = cancel_refreshes(&mut refreshes).await;
    assert!(finished.is_empty(), "the refresh itself was cancelled");
    assert!(
        written.load(Ordering::SeqCst),
        "its blocking write ended first"
    );
}
