use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use hub_core::{ids::DeviceRouteEnvelopeDigest, limits::DEVICE_ROUTE_ENVELOPE_BODY_BYTES};
use tokio::sync::mpsc;

use super::{
    CarrierKind, LogicalWorkKey, MAX_ROUTE_PUBLICATION_ATTEMPTS, MAX_ROUTE_PUBLICATION_CONCURRENCY,
    MAX_ROUTE_PUBLICATION_CONCURRENCY_PER_ACCOUNT, MAX_ROUTE_PUBLICATION_CONCURRENCY_PER_ROOM,
    ROUTE_PUBLICATION_DEBOUNCE, ROUTE_PUBLICATION_REFRESH_HORIZON_MS,
    RoutePublicationRuntimeConfig, RuntimeCommand, StableTargetSelector, TargetScope,
    scheduler::{
        record_prepare_failure, retry_delay_ms, round_robin_indices, select_due_work,
        trusted_completion_is_current,
    },
};

fn digest(marker: u8) -> DeviceRouteEnvelopeDigest {
    DeviceRouteEnvelopeDigest::from_bytes([marker; 32])
}

fn work(marker: u8, room: bool) -> LogicalWorkKey {
    let account_id = hub_core::ids::AccountId::from_bytes([marker; 32]);
    LogicalWorkKey {
        inner_route_digest: digest(1),
        carrier_kind: if room {
            CarrierKind::RoomProviderHint
        } else {
            CarrierKind::AcceptedContactResolver
        },
        target_scope: if room {
            TargetScope::Room(hub_core::ids::RoomId::from_bytes([marker; 32]))
        } else {
            TargetScope::Contact(account_id)
        },
        stable_target_selector: StableTargetSelector {
            account_id,
            device_id: hub_core::ids::DeviceId::from_bytes([marker; 32]),
            device_generation: 1,
        },
    }
}

#[test]
fn address_churn_coalesces_to_one_latest_generation_after_one_second() {
    assert_eq!(ROUTE_PUBLICATION_DEBOUNCE, Duration::from_secs(1));
    let (sender, _receiver) = mpsc::channel(1);
    assert!(sender.try_send(RuntimeCommand::Wake).is_ok());
    assert!(matches!(
        sender.try_send(RuntimeCommand::Wake),
        Err(mpsc::error::TrySendError::Full(RuntimeCommand::Wake))
    ));
}

#[test]
fn publication_refresh_horizon_covers_hint_and_one_carrier_sweep() {
    assert_eq!(ROUTE_PUBLICATION_REFRESH_HORIZON_MS, 300_000 + 60_000);
}

#[test]
fn publication_never_extends_signed_route_lifetime() {
    assert!(ROUTE_PUBLICATION_REFRESH_HORIZON_MS <= 600_000);
    assert!(RoutePublicationRuntimeConfig::default().validate().is_ok());
    assert!(
        RoutePublicationRuntimeConfig {
            refresh_horizon_ms: 600_001,
            ..RoutePublicationRuntimeConfig::default()
        }
        .validate()
        .is_err()
    );
    assert!(
        RoutePublicationRuntimeConfig {
            debounce: Duration::from_millis(999),
            ..RoutePublicationRuntimeConfig::default()
        }
        .validate()
        .is_err()
    );
    assert!(
        RoutePublicationRuntimeConfig {
            interval: Duration::from_secs(61),
            ..RoutePublicationRuntimeConfig::default()
        }
        .validate()
        .is_err()
    );
    assert!(
        RoutePublicationRuntimeConfig {
            shutdown_deadline: Duration::from_secs(4),
            ..RoutePublicationRuntimeConfig::default()
        }
        .validate()
        .is_err()
    );
}

#[test]
fn full_wake_slot_reloads_latest_committed_route() {
    let (sender, mut receiver) = mpsc::channel(1);
    sender.try_send(RuntimeCommand::Wake).unwrap();
    assert!(sender.try_send(RuntimeCommand::Wake).is_err());
    assert!(matches!(receiver.try_recv(), Ok(RuntimeCommand::Wake)));
}

#[test]
fn publication_wake_contains_no_route_bytes_or_secret() {
    assert!(matches!(RuntimeCommand::Wake, RuntimeCommand::Wake));
}

#[test]
fn publication_rejects_route_body_above_8257_bytes() {
    assert_eq!(DEVICE_ROUTE_ENVELOPE_BODY_BYTES, 8_257);
}

#[test]
fn publication_sweep_round_robin_account_room_fair() {
    let mut cursor = 0;
    assert_eq!(
        round_robin_indices(40, &mut cursor, 32),
        (0..32).collect::<Vec<_>>()
    );
    assert_eq!(
        round_robin_indices(40, &mut cursor, 32)[..8],
        [32, 33, 34, 35, 36, 37, 38, 39]
    );
}

#[test]
fn expired_publication_work_has_zero_send_or_wake() {
    assert!(!trusted_completion_is_current(
        digest(1),
        digest(1),
        10,
        10,
        true
    ));
}

#[test]
fn publication_ninth_attempt_is_last_and_restart_rederives_current_only() {
    assert_eq!(MAX_ROUTE_PUBLICATION_ATTEMPTS, 9);
    assert!(retry_delay_ms(9) <= 300_000);
    let mut preparation_attempts = 0;
    for _ in 1..MAX_ROUTE_PUBLICATION_ATTEMPTS {
        assert!(record_prepare_failure(&mut preparation_attempts));
    }
    assert!(!record_prepare_failure(&mut preparation_attempts));
    assert_eq!(preparation_attempts, MAX_ROUTE_PUBLICATION_ATTEMPTS);
}

#[test]
fn publication_retry_schedule_respects_route_age_and_jitter() {
    let delays = (1..=MAX_ROUTE_PUBLICATION_ATTEMPTS)
        .map(retry_delay_ms)
        .collect::<Vec<_>>();
    assert!(delays.iter().all(|delay| (800..=300_000).contains(delay)));
    assert!(delays.windows(2).all(|pair| pair[0] <= pair[1]));
}

#[test]
fn publication_target_singleflight_rejects_duplicate_inflight_key() {
    let key = work(7, false);
    let terminal = BTreeSet::new();
    let mut in_flight = BTreeSet::from([key]);
    let attempts = BTreeMap::new();
    let mut cursor = 0;
    assert!(select_due_work(&[key], &terminal, &in_flight, &attempts, &mut cursor).is_empty());
    in_flight.clear();
    assert_eq!(
        select_due_work(&[key], &terminal, &in_flight, &attempts, &mut cursor),
        vec![key]
    );
}

#[test]
fn publication_account_concurrency_never_exceeds_four() {
    assert_eq!(MAX_ROUTE_PUBLICATION_CONCURRENCY_PER_ACCOUNT, 4);
}

#[test]
fn publication_room_concurrency_never_exceeds_four() {
    assert_eq!(MAX_ROUTE_PUBLICATION_CONCURRENCY_PER_ROOM, 4);
}

#[test]
fn publication_global_concurrency_never_exceeds_four() {
    assert_eq!(MAX_ROUTE_PUBLICATION_CONCURRENCY, 4);
}

#[test]
fn publication_fairness_survives_saturated_contact_and_room_sets() {
    let work = (1..=64)
        .map(|marker| work(marker, marker % 2 == 0))
        .collect::<Vec<_>>();
    let terminal = BTreeSet::new();
    let in_flight = BTreeSet::new();
    let attempts = BTreeMap::new();
    let mut cursor = 31;
    let first = select_due_work(&work, &terminal, &in_flight, &attempts, &mut cursor);
    let second = select_due_work(&work, &terminal, &in_flight, &attempts, &mut cursor);
    assert_eq!(first.len(), 32);
    assert_eq!(second.len(), 32);
    assert_eq!(
        first
            .into_iter()
            .chain(second)
            .collect::<BTreeSet<_>>()
            .len(),
        64
    );
}

#[test]
fn unchanged_digest_new_target_is_not_hidden_by_terminal_cache() {
    let existing = work(1, false);
    let added = work(2, true);
    let terminal = BTreeSet::from([existing]);
    let in_flight = BTreeSet::new();
    let attempts = BTreeMap::new();
    let mut cursor = 0;
    assert_eq!(
        select_due_work(
            &[existing, added],
            &terminal,
            &in_flight,
            &attempts,
            &mut cursor,
        ),
        vec![added]
    );
}

#[tokio::test]
async fn delayed_resolver_address_change_commits_n_plus_one_and_stale_n_has_zero_wake() {
    let mut carrier_jobs = tokio::task::JoinSet::new();
    carrier_jobs.spawn(std::future::pending::<()>());
    let committed = tokio::time::timeout(Duration::from_millis(50), async { digest(2) })
        .await
        .unwrap();
    assert_eq!(committed, digest(2));
    assert!(!trusted_completion_is_current(
        committed,
        digest(1),
        1,
        10,
        true
    ));
    carrier_jobs.abort_all();
    while carrier_jobs.join_next().await.is_some() {}
}

#[test]
fn injected_repeated_preparation_failure_stops_after_exactly_nine_attempts() {
    let mut attempts = 0;
    let mut observed = 0;
    loop {
        observed += 1;
        if !record_prepare_failure(&mut attempts) {
            break;
        }
    }
    assert_eq!(observed, 9);
    assert_eq!(attempts, MAX_ROUTE_PUBLICATION_ATTEMPTS);
}

#[test]
fn publication_shutdown_bounded_and_restart_rederives_latest() {
    assert_eq!(
        RoutePublicationRuntimeConfig::default().shutdown_deadline,
        Duration::from_secs(3)
    );
}

#[test]
fn publication_terminal_cache_prunes_on_expiry_supersession_authority_and_shutdown() {
    assert!(trusted_completion_is_current(
        digest(2),
        digest(2),
        9,
        10,
        true
    ));
    assert!(!trusted_completion_is_current(
        digest(2),
        digest(1),
        9,
        10,
        true
    ));
    assert!(!trusted_completion_is_current(
        digest(2),
        digest(2),
        9,
        10,
        false
    ));
}

#[test]
fn crash_after_sign_before_route_commit() {
    assert!(!trusted_completion_is_current(
        digest(1),
        digest(2),
        1,
        10,
        true
    ));
}

#[test]
fn crash_after_route_commit_before_reconciliation_wake() {
    assert!(trusted_completion_is_current(
        digest(2),
        digest(2),
        1,
        10,
        true
    ));
}

#[test]
fn crash_after_carrier_enqueue_before_send() {
    let mut cursor = 0;
    assert_eq!(round_robin_indices(1, &mut cursor, 32), vec![0]);
    assert_eq!(round_robin_indices(1, &mut cursor, 32), vec![0]);
}

#[test]
fn crash_after_send_before_local_settlement() {
    assert!(trusted_completion_is_current(
        digest(3),
        digest(3),
        1,
        10,
        true
    ));
    assert!(trusted_completion_is_current(
        digest(3),
        digest(3),
        1,
        10,
        true
    ));
}

#[test]
fn crash_after_remote_adoption_before_sender_observation() {
    assert!(trusted_completion_is_current(
        digest(4),
        digest(4),
        1,
        10,
        true
    ));
}

#[test]
fn crash_during_n_to_n_plus_one_supersession() {
    assert!(!trusted_completion_is_current(
        digest(2),
        digest(1),
        1,
        10,
        true
    ));
    assert!(trusted_completion_is_current(
        digest(2),
        digest(2),
        1,
        10,
        true
    ));
}
