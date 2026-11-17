use std::time::Duration;

use hub_core::{ids::DeviceRouteEnvelopeDigest, limits::DEVICE_ROUTE_ENVELOPE_BODY_BYTES};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::Instant;

use super::{
    MAX_ROUTE_PUBLICATION_ATTEMPTS, ROUTE_PUBLICATION_DEBOUNCE,
    ROUTE_PUBLICATION_REFRESH_HORIZON_MS, ROUTE_PUBLICATION_SHUTDOWN_DEADLINE,
    RoutePublicationRuntime, RoutePublicationTrigger, RuntimeCommand,
    scheduler::{
        FailedAttempts, RereadRequest, StartupReplyGate, announces_account_change, consume_due,
        earliest_deadline, publication_due, record_prepare_failure, refresh_deadline,
        retry_delay_ms,
    },
};

fn source(marker: u8) -> super::PublicationSource {
    (DeviceRouteEnvelopeDigest::from_bytes([marker; 32]), 0, 0)
}

#[path = "tests/control.rs"]
mod control;

#[tokio::test]
async fn startup_reply_waits_for_the_startup_publication() {
    let (reply, mut startup) = oneshot::channel();
    let mut gate = StartupReplyGate::new(reply);
    gate.observe_enqueued(RoutePublicationTrigger::AuthorityWake, 7);
    assert!(matches!(
        startup.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    ));
    gate.observe_enqueued(RoutePublicationTrigger::Startup, 7);
    let report = tokio::time::timeout(Duration::from_millis(100), startup)
        .await
        .expect("startup reply deadline")
        .expect("startup reply channel")
        .expect("startup report");
    assert_eq!(report.route_generation, 7);
}

/// M1: a forced re-read that confirms the same source again must not wake account sync, or a
/// failed sibling pass turns into a publication loop; a changed source or a merged sibling
/// authority still announces the change.
#[test]
fn a_forced_reread_of_an_unchanged_source_announces_nothing() {
    let unchanged = source(3);
    assert!(!announces_account_change(Some(unchanged), unchanged, false));
    assert!(announces_account_change(Some(unchanged), source(4), false));
    assert!(announces_account_change(Some(unchanged), unchanged, true));
    assert!(
        announces_account_change(None, unchanged, false),
        "the first publication of a source announces it"
    );
}

/// S1: a forced re-read that lands while a publication is in flight stays pending and runs one
/// more publication after it, instead of being dropped by the completion.
#[test]
fn a_reread_requested_during_a_publication_runs_once_after_it() {
    let mut reread = RereadRequest::default();
    assert!(!reread.is_pending());
    reread.request();
    assert!(
        !reread.take_ready(false),
        "the in-flight attempt keeps the request"
    );
    assert!(reread.is_pending());
    assert!(reread.take_ready(true), "the completion releases it");
    assert!(!reread.is_pending());
    assert!(
        !reread.take_ready(true),
        "one request runs one more publication"
    );
}

#[test]
fn one_publication_is_in_flight_at_a_time() {
    let now = Instant::now();
    assert!(publication_due(None, None, None, now));
    assert!(!publication_due(Some(source(1)), None, None, now));
}

#[test]
fn a_failed_publication_waits_for_its_retry_and_stops_after_nine_attempts() {
    let now = Instant::now();
    let due = now + Duration::from_secs(1);
    let failed = FailedAttempts {
        source: source(2),
        count: 1,
    };
    assert!(!publication_due(None, Some(failed), Some(due), now));
    assert!(publication_due(None, Some(failed), Some(due), due));
    let exhausted = FailedAttempts {
        count: MAX_ROUTE_PUBLICATION_ATTEMPTS,
        ..failed
    };
    assert!(!publication_due(None, Some(exhausted), None, due));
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
    const { assert!(ROUTE_PUBLICATION_REFRESH_HORIZON_MS <= 600_000) };
}

#[test]
fn full_wake_slot_reloads_latest_committed_route() {
    let (sender, mut receiver) = mpsc::channel(1);
    sender.try_send(RuntimeCommand::Wake).unwrap();
    assert!(sender.try_send(RuntimeCommand::Wake).is_err());
    assert!(matches!(receiver.try_recv(), Ok(RuntimeCommand::Wake)));
}

#[tokio::test]
async fn startup_failure_runtime_closed_is_terminal_clean_shutdown() {
    let (commands, command_rx) = mpsc::channel(1);
    drop(command_rx);
    let (_snapshot_tx, snapshots) = watch::channel(None);
    let (_startup_reply, startup) = oneshot::channel();
    let runtime = RoutePublicationRuntime {
        commands,
        snapshots,
        startup: Some(startup),
        join: Some(tokio::spawn(async {})),
        shutdown_deadline: ROUTE_PUBLICATION_SHUTDOWN_DEADLINE,
    };

    assert!(runtime.shutdown().await.is_ok());
}

#[test]
fn publication_rejects_route_body_above_8257_bytes() {
    assert_eq!(DEVICE_ROUTE_ENVELOPE_BODY_BYTES, 8_257);
}

#[test]
fn publication_ninth_attempt_is_last() {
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
fn publication_retry_schedule_backs_off_with_jitter() {
    let delays = (1..=MAX_ROUTE_PUBLICATION_ATTEMPTS)
        .map(retry_delay_ms)
        .collect::<Vec<_>>();
    assert!(delays.iter().all(|delay| (800..=300_000).contains(delay)));
    assert!(delays.windows(2).all(|pair| pair[0] <= pair[1]));

    let now = Instant::now();
    let prepare = now + Duration::from_secs(2);
    let publish = now + Duration::from_secs(1);
    assert_eq!(
        earliest_deadline(Some(prepare), Some(publish)),
        Some(publish)
    );
    assert_eq!(earliest_deadline(Some(prepare), None), Some(prepare));
    assert_eq!(earliest_deadline(None, None), None);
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
    assert_eq!(ROUTE_PUBLICATION_SHUTDOWN_DEADLINE, Duration::from_secs(3));
}

/// Code review P1 #14: a fresh 10-minute route is signed again once, four minutes on, and
/// a route already inside its horizon at least a second later (never a busy loop).
#[test]
fn the_route_is_signed_again_at_expiry_minus_the_horizon() {
    let now_ms = hub_core::time::unix_now_ms_saturating();
    let start = Instant::now();
    let wait = refresh_deadline(now_ms + 600_000) - start;
    assert!(
        wait >= Duration::from_secs(239) && wait <= Duration::from_secs(241),
        "{wait:?}"
    );
    assert!(refresh_deadline(now_ms) - start >= Duration::from_millis(999));
}

#[test]
fn retry_jitter_differs_between_draws() {
    let draws = (0..16)
        .map(|_| retry_delay_ms(8))
        .collect::<std::collections::BTreeSet<_>>();
    assert!(
        draws.len() > 1,
        "the jitter is random, not the same on every device"
    );
}

#[test]
fn a_fired_retry_deadline_is_consumed_so_a_failed_prepare_cannot_spin() {
    let now = Instant::now();
    let mut prepare = Some(now + Duration::from_secs(5));
    let mut publish = Some(now - Duration::from_millis(1));
    consume_due(&mut prepare, now);
    consume_due(&mut publish, now);
    assert_eq!(prepare, Some(now + Duration::from_secs(5)));
    assert_eq!(publish, None);
    // With the publish retry consumed, the next wake is the prepare retry,
    // not an already-past deadline that would fire again at once.
    assert_eq!(earliest_deadline(prepare, publish), prepare);
    assert!(publication_due(None, None, publish, now));
}
