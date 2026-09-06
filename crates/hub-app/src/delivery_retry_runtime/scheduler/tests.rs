use hub_core::ids::AccountId;
use std::num::NonZeroU16;

use super::super::{
    DeliveryRetryRuntimeReport, DeliveryRetryRuntimeSnapshot, DeliveryRetryTrigger,
    ExactDeliveryRetryDiagnostics,
};
use super::{
    MAX_CANDIDATES_PER_CLASS_QUANTUM, PeerOwnerQueue, ensure_cursor,
    join_grant_cursor_should_reset, merge_report, merge_room_join_grant_report,
    merge_room_join_request_report, publish_snapshot, remove_cursor, reset_cursor,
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
fn cursor_upsert_preserves_existing_cursor_and_initializes_new_route() {
    let existing = (
        AccountId::from_bytes([1; 32]),
        AccountId::from_bytes([2; 32]),
    );
    let new = (
        AccountId::from_bytes([3; 32]),
        AccountId::from_bytes([4; 32]),
    );
    let mut cursors = std::collections::BTreeMap::from([(existing, Some(7_u8))]);

    ensure_cursor(&mut cursors, existing);
    ensure_cursor(&mut cursors, new);

    assert_eq!(cursors.get(&existing), Some(&Some(7)));
    assert_eq!(cursors.get(&new), Some(&None));

    remove_cursor(&mut cursors, &existing);
    assert!(!cursors.contains_key(&existing));
    assert_eq!(cursors.get(&new), Some(&None));
}

#[test]
fn exact_wake_resets_only_the_target_route_cursor() {
    let target = (
        AccountId::from_bytes([1; 32]),
        AccountId::from_bytes([2; 32]),
    );
    let other = (
        AccountId::from_bytes([3; 32]),
        AccountId::from_bytes([4; 32]),
    );
    let missing = (
        AccountId::from_bytes([5; 32]),
        AccountId::from_bytes([6; 32]),
    );
    let mut cursors = std::collections::BTreeMap::from([(target, Some(7_u8)), (other, Some(8_u8))]);

    reset_cursor(&mut cursors, &target);
    reset_cursor(&mut cursors, &missing);

    assert_eq!(cursors.get(&target), Some(&None));
    assert_eq!(cursors.get(&other), Some(&Some(8)));
    assert!(!cursors.contains_key(&missing));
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
            room_invites_planned: 3,
            room_invites_terminal: 2,
            room_invites_mailbox_acknowledged: 6,
            room_invites_mailbox_failed: 7,
            room_join_requests_planned: 8,
            room_join_requests_terminal: 9,
            room_join_requests_mailbox_acknowledged: 10,
            room_join_requests_mailbox_failed: 11,
            room_join_grants_planned: 12,
            room_join_grants_terminal: 13,
            room_join_grants_mailbox_acknowledged: 14,
            room_join_grants_mailbox_failed: 15,
            ..DeliveryRetryRuntimeReport::default()
        },
    );
    assert_eq!(total.routes_considered, 17);
    assert_eq!(total.attempted, u32::MAX);
    assert_eq!(total.failed_routes, 2);
    assert_eq!(total.mailbox_acknowledged, 4);
    assert_eq!(total.mailbox_failed, 5);
    assert_eq!(total.room_invites_planned, 3);
    assert_eq!(total.room_invites_terminal, 2);
    assert_eq!(total.room_invites_mailbox_acknowledged, 6);
    assert_eq!(total.room_invites_mailbox_failed, 7);
    assert_eq!(total.room_join_requests_planned, 8);
    assert_eq!(total.room_join_requests_terminal, 9);
    assert_eq!(total.room_join_requests_mailbox_acknowledged, 10);
    assert_eq!(total.room_join_requests_mailbox_failed, 11);
    assert_eq!(total.room_join_grants_planned, 12);
    assert_eq!(total.room_join_grants_terminal, 13);
    assert_eq!(total.room_join_grants_mailbox_acknowledged, 14);
    assert_eq!(total.room_join_grants_mailbox_failed, 15);
}

#[test]
fn join_grant_report_updates_generic_and_typed_totals() {
    let mut total = DeliveryRetryRuntimeReport::default();
    merge_room_join_grant_report(
        &mut total,
        super::super::room_join_grants::RoomJoinGrantSupervisorReport {
            planned: 1,
            ready: 2,
            terminal: 3,
            deferred: 4,
            attempted: 5,
            delivered: 6,
            failed: 7,
            mailbox_acknowledged: 8,
            mailbox_failed: 9,
            exact: Default::default(),
        },
    );

    assert_eq!(total.attempted, 5);
    assert_eq!(total.delivered, 6);
    assert_eq!(total.deferred, 4);
    assert_eq!(total.mailbox_acknowledged, 8);
    assert_eq!(total.mailbox_failed, 9);
    assert_eq!(total.room_join_grants_planned, 1);
    assert_eq!(total.room_join_grants_ready, 2);
    assert_eq!(total.room_join_grants_terminal, 3);
    assert_eq!(total.room_join_grants_deferred, 4);
    assert_eq!(total.room_join_grants_attempted, 5);
    assert_eq!(total.room_join_grants_delivered, 6);
    assert_eq!(total.room_join_grants_failed, 7);
    assert_eq!(total.room_join_grants_mailbox_acknowledged, 8);
    assert_eq!(total.room_join_grants_mailbox_failed, 9);
}

#[test]
fn stale_or_removed_join_grant_cursor_resets_but_scope_errors_do_not() {
    use crate::rooms::RoomJoinGrantPlanningError;

    assert!(join_grant_cursor_should_reset(
        &RoomJoinGrantPlanningError::Store(hub_store::RoomJoinGrantStoreError::StaleCursor)
    ));
    assert!(join_grant_cursor_should_reset(
        &RoomJoinGrantPlanningError::Store(hub_store::RoomJoinGrantStoreError::InvalidCursor)
    ));
    assert!(!join_grant_cursor_should_reset(
        &RoomJoinGrantPlanningError::Store(hub_store::RoomJoinGrantStoreError::CursorScopeMismatch)
    ));
}

#[test]
fn join_request_report_updates_generic_and_typed_totals() {
    let mut total = DeliveryRetryRuntimeReport::default();
    merge_room_join_request_report(
        &mut total,
        super::super::room_join_requests::RoomJoinRequestSupervisorReport {
            planned: 1,
            ready: 2,
            terminal: 3,
            deferred: 4,
            attempted: 5,
            delivered: 6,
            failed: 7,
            mailbox_acknowledged: 8,
            mailbox_failed: 9,
            exact: Default::default(),
        },
    );

    assert_eq!(total.attempted, 5);
    assert_eq!(total.delivered, 6);
    assert_eq!(total.deferred, 4);
    assert_eq!(total.mailbox_acknowledged, 8);
    assert_eq!(total.mailbox_failed, 9);
    assert_eq!(total.room_join_requests_planned, 1);
    assert_eq!(total.room_join_requests_ready, 2);
    assert_eq!(total.room_join_requests_terminal, 3);
    assert_eq!(total.room_join_requests_deferred, 4);
    assert_eq!(total.room_join_requests_attempted, 5);
    assert_eq!(total.room_join_requests_delivered, 6);
    assert_eq!(total.room_join_requests_failed, 7);
    assert_eq!(total.room_join_requests_mailbox_acknowledged, 8);
    assert_eq!(total.room_join_requests_mailbox_failed, 9);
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
        lane: ExactDeliveryLane::RoomJoinRequest,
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
                lane: ExactDeliveryLane::RoomJoinRequest,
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
        lane: ExactDeliveryLane::RoomJoinGrant,
        stage: ExactDeliveryFailureStage::Frame,
        code: NonZeroU16::new(30).unwrap(),
    };
    let second = ExactDeliveryFailure {
        lane: ExactDeliveryLane::RoomInvite,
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
fn backoff_representative_prefers_earliest_deadline_across_lanes() {
    let later = ExactDeliveryBackoff {
        lane: ExactDeliveryLane::Generic,
        attempt_count: 1,
        deadline_bucket: ExactDeliveryDeadlineBucket::Later,
    };
    let urgent = ExactDeliveryBackoff {
        lane: ExactDeliveryLane::RoomJoinGrant,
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
