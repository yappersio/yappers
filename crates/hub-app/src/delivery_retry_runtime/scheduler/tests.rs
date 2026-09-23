use hub_core::ids::AccountId;
use std::num::NonZeroU16;

use super::super::{
    DeliveryRetryRuntimeReport, DeliveryRetryRuntimeSnapshot, DeliveryRetryTrigger,
    ExactDeliveryRetryDiagnostics,
};
use super::{
    MAX_CANDIDATES_PER_CLASS_QUANTUM, PeerOwnerQueue, merge_report, publish_snapshot,
    run_cancellable_peer_work,
};

use crate::{
    DeliveryRetryReport, ExactDeliveryBackoff, ExactDeliveryDeadlineBucket, ExactDeliveryFailure,
    ExactDeliveryFailureStage, ExactDeliveryLane, ExactDeliveryRetryOutcome,
};

#[test]
fn class_quantum_is_exactly_one_candidate() {
    assert_eq!(MAX_CANDIDATES_PER_CLASS_QUANTUM, 1);
}

#[test]
fn peer_owner_queue_deduplicates_pending_and_active_follow_up() {
    let first = (
        AccountId::from_bytes([1; 32]),
        AccountId::from_bytes([2; 32]),
    );
    let second = (
        AccountId::from_bytes([3; 32]),
        AccountId::from_bytes([4; 32]),
    );
    let mut owners = PeerOwnerQueue::default();
    owners.queue(
        [first, second, first],
        DeliveryRetryTrigger::RecoveryCoalesced,
    );
    let selected = owners.take_available(8, |key| Some(*key));
    assert_eq!(
        selected.iter().map(|(key, _, _)| *key).collect::<Vec<_>>(),
        vec![first, second]
    );
    owners.queue([first, first], DeliveryRetryTrigger::Interval);
    assert_eq!(owners.pending.len(), 1);
    assert_eq!(owners.queue, std::collections::VecDeque::from([first]));
    assert!(owners.take_available(8, |key| Some(*key)).is_empty());
    owners.complete(first);
    let follow_up = owners.take_available(8, |key| Some(*key));
    assert_eq!(follow_up.len(), 1);
    assert_eq!(follow_up[0].0, first);
    assert_eq!(follow_up[0].1, DeliveryRetryTrigger::Interval);
}

#[test]
fn completing_one_owner_refills_its_slot_without_waiting_for_others() {
    let keys = (0_u8..10)
        .map(|index| {
            (
                AccountId::from_bytes([index + 1; 32]),
                AccountId::from_bytes([index + 21; 32]),
            )
        })
        .collect::<Vec<_>>();
    let mut owners = PeerOwnerQueue::default();
    owners.queue(keys.iter().copied(), DeliveryRetryTrigger::Startup);
    let first = owners.take_available(8, |key| Some(*key));
    assert_eq!(first.len(), 8);
    assert_eq!(owners.active.len(), 8);
    owners.complete(keys[3]);
    let refill = owners.take_available(8, |key| Some(*key));
    assert_eq!(refill.len(), 1);
    assert_eq!(refill[0].0, keys[8]);
    assert_eq!(owners.active.len(), 8);
    assert!(owners.active.contains(&keys[0]));
}

#[tokio::test]
async fn cancelling_owned_peer_work_drops_parked_operation() {
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
    let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(run_cancellable_peer_work(
        async move {
            let _ = entered_tx.send(());
            let _ = release_rx.await;
            DeliveryRetryRuntimeReport {
                attempted: 1,
                ..DeliveryRetryRuntimeReport::default()
            }
        },
        cancel_rx,
    ));

    entered_rx.await.expect("parked work must start");
    cancel_tx.send(()).expect("owner must still receive cancel");
    let (report, cancelled) = task.await.expect("owned work must join cleanly");

    assert!(cancelled);
    assert_eq!(report, DeliveryRetryRuntimeReport::default());
    assert!(release_tx.send(()).is_err(), "parked work must be dropped");
}

#[test]
fn removed_active_owner_holds_slot_until_completion() {
    let first = (
        AccountId::from_bytes([1; 32]),
        AccountId::from_bytes([2; 32]),
    );
    let second = (
        AccountId::from_bytes([3; 32]),
        AccountId::from_bytes([4; 32]),
    );
    let mut owners = PeerOwnerQueue::default();
    owners.queue([first, second], DeliveryRetryTrigger::Startup);
    assert_eq!(owners.take_available(1, |key| Some(*key))[0].0, first);

    owners.remove(&first);
    assert!(owners.take_available(1, |key| Some(*key)).is_empty());
    owners.complete(first);

    assert_eq!(owners.take_available(1, |key| Some(*key))[0].0, second);
}

#[test]
fn stale_pending_prefix_cannot_hide_valid_tail() {
    let keys = (0_u8..10)
        .map(|index| {
            (
                AccountId::from_bytes([index + 1; 32]),
                AccountId::from_bytes([index + 21; 32]),
            )
        })
        .collect::<Vec<_>>();
    let valid = [keys[8], keys[9]]
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>();
    let mut owners = PeerOwnerQueue::default();
    owners.queue(keys, DeliveryRetryTrigger::RecoveryCoalesced);
    let selected = owners.take_available(8, |key| valid.contains(key).then_some(*key));
    assert_eq!(
        selected.iter().map(|(key, _, _)| *key).collect::<Vec<_>>(),
        valid.into_iter().collect::<Vec<_>>()
    );
    assert!(owners.queue.is_empty());
}

#[test]
fn peer_owner_queue_is_bounded_and_removed_routes_are_purged() {
    let mut owners = PeerOwnerQueue::default();
    let keys = (0..super::super::MAX_DELIVERY_RETRY_ROUTES + 32).map(|index| {
        let bytes = (index as u64).to_le_bytes();
        let mut local = [0_u8; 32];
        local[..8].copy_from_slice(&bytes);
        let mut peer = [1_u8; 32];
        peer[..8].copy_from_slice(&bytes);
        (AccountId::from_bytes(local), AccountId::from_bytes(peer))
    });
    owners.queue(keys, DeliveryRetryTrigger::RecoveryCoalesced);
    assert_eq!(
        owners.pending.len(),
        super::super::MAX_DELIVERY_RETRY_ROUTES
    );
    let removed = *owners.pending.keys().next().unwrap();
    owners.remove(&removed);
    assert!(!owners.pending.contains_key(&removed));
    assert!(!owners.queue.contains(&removed));
}

#[test]
fn batched_reports_saturatingly_accumulate_every_route() {
    let mut total = DeliveryRetryRuntimeReport {
        routes_considered: 8,
        attempted: u32::MAX,
        ..DeliveryRetryRuntimeReport::default()
    };
    merge_report(
        &mut total,
        DeliveryRetryRuntimeReport {
            routes_considered: 9,
            attempted: 1,
            failed_routes: 2,
            mailbox_acknowledged: 4,
            mailbox_failed: 5,
            ..DeliveryRetryRuntimeReport::default()
        },
    );
    assert_eq!(total.routes_considered, 17);
    assert_eq!(total.attempted, u32::MAX);
    assert_eq!(total.failed_routes, 2);
    assert_eq!(total.mailbox_acknowledged, 4);
    assert_eq!(total.mailbox_failed, 5);
}

#[test]
fn interval_keeps_backoff_while_recovery_triggers_reset_it() {
    assert!(!DeliveryRetryTrigger::Interval.resets_backoff());
    for trigger in [
        DeliveryRetryTrigger::Startup,
        DeliveryRetryTrigger::EndpointAddressChanged,
        DeliveryRetryTrigger::RecoveryCoalesced,
        DeliveryRetryTrigger::Manual,
    ] {
        assert!(trigger.resets_backoff());
    }
}

fn runtime_report(outcome: ExactDeliveryRetryOutcome) -> DeliveryRetryRuntimeReport {
    let mut exact = ExactDeliveryRetryDiagnostics::default();
    exact.absorb_report(DeliveryRetryReport {
        exact_outcome: Some(outcome),
        ..DeliveryRetryReport::default()
    });
    DeliveryRetryRuntimeReport {
        exact,
        ..DeliveryRetryRuntimeReport::default()
    }
}

#[test]
fn failure_free_snapshots_preserve_historical_failure_representative() {
    let (snapshots, _) = tokio::sync::watch::channel::<Option<DeliveryRetryRuntimeSnapshot>>(None);
    let failure = ExactDeliveryFailure {
        lane: ExactDeliveryLane::Generic,
        stage: ExactDeliveryFailureStage::Timeout,
        code: NonZeroU16::new(41).unwrap(),
    };
    publish_snapshot(
        &snapshots,
        DeliveryRetryTrigger::RecoveryCoalesced,
        runtime_report(ExactDeliveryRetryOutcome::Failed(failure)),
    );
    publish_snapshot(
        &snapshots,
        DeliveryRetryTrigger::Interval,
        runtime_report(ExactDeliveryRetryOutcome::BackoffWaiting(
            ExactDeliveryBackoff {
                lane: ExactDeliveryLane::Generic,
                attempt_count: 3,
                deadline_bucket: ExactDeliveryDeadlineBucket::WithinFiveMinutes,
            },
        )),
    );
    assert_eq!(
        snapshots.borrow().as_ref().unwrap().retained_exact_failure,
        Some(failure)
    );
    publish_snapshot(
        &snapshots,
        DeliveryRetryTrigger::Interval,
        DeliveryRetryRuntimeReport::default(),
    );
    assert_eq!(
        snapshots.borrow().as_ref().unwrap().retained_exact_failure,
        Some(failure)
    );
    publish_snapshot(
        &snapshots,
        DeliveryRetryTrigger::RecoveryCoalesced,
        runtime_report(ExactDeliveryRetryOutcome::DeliveryChanged),
    );
    assert_eq!(
        snapshots.borrow().as_ref().unwrap().retained_exact_failure,
        Some(failure)
    );
    publish_snapshot(
        &snapshots,
        DeliveryRetryTrigger::RecoveryCoalesced,
        runtime_report(ExactDeliveryRetryOutcome::Attempted),
    );
    assert_eq!(
        snapshots.borrow().as_ref().unwrap().retained_exact_failure,
        Some(failure)
    );
}

#[test]
fn failure_representative_is_deterministic_and_new_sweep_replaces_retained_one() {
    let first = ExactDeliveryFailure {
        lane: ExactDeliveryLane::Generic,
        stage: ExactDeliveryFailureStage::Frame,
        code: NonZeroU16::new(30).unwrap(),
    };
    let second = ExactDeliveryFailure {
        lane: ExactDeliveryLane::Generic,
        stage: ExactDeliveryFailureStage::Connect,
        code: NonZeroU16::new(10).unwrap(),
    };
    let mut left = runtime_report(ExactDeliveryRetryOutcome::Failed(first));
    left.exact
        .merge(runtime_report(ExactDeliveryRetryOutcome::Failed(second)).exact);
    let mut right = runtime_report(ExactDeliveryRetryOutcome::Failed(second));
    right
        .exact
        .merge(runtime_report(ExactDeliveryRetryOutcome::Failed(first)).exact);
    assert_eq!(left.exact, right.exact);
    assert_eq!(left.exact.representative_failure, Some(second));

    let (snapshots, _) = tokio::sync::watch::channel::<Option<DeliveryRetryRuntimeSnapshot>>(None);
    publish_snapshot(&snapshots, DeliveryRetryTrigger::Startup, left);
    let replacement = ExactDeliveryFailure {
        lane: ExactDeliveryLane::Generic,
        stage: ExactDeliveryFailureStage::Resource,
        code: NonZeroU16::new(40).unwrap(),
    };
    publish_snapshot(
        &snapshots,
        DeliveryRetryTrigger::Interval,
        runtime_report(ExactDeliveryRetryOutcome::Failed(replacement)),
    );
    assert_eq!(
        snapshots.borrow().as_ref().unwrap().retained_exact_failure,
        Some(replacement)
    );
}

#[test]
fn backoff_representative_prefers_earliest_deadline() {
    let later = ExactDeliveryBackoff {
        lane: ExactDeliveryLane::Generic,
        attempt_count: 1,
        deadline_bucket: ExactDeliveryDeadlineBucket::Later,
    };
    let urgent = ExactDeliveryBackoff {
        lane: ExactDeliveryLane::Generic,
        attempt_count: 9,
        deadline_bucket: ExactDeliveryDeadlineBucket::WithinThirtySeconds,
    };
    let mut left = runtime_report(ExactDeliveryRetryOutcome::BackoffWaiting(later));
    left.exact
        .merge(runtime_report(ExactDeliveryRetryOutcome::BackoffWaiting(urgent)).exact);
    let mut right = runtime_report(ExactDeliveryRetryOutcome::BackoffWaiting(urgent));
    right
        .exact
        .merge(runtime_report(ExactDeliveryRetryOutcome::BackoffWaiting(later)).exact);

    assert_eq!(left.exact, right.exact);
    assert_eq!(left.exact.backoff_waiting, 2);
    assert_eq!(left.exact.representative_backoff, Some(urgent));
}
