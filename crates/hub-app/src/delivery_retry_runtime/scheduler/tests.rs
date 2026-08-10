use hub_core::ids::AccountId;
use std::num::NonZeroU16;

use super::super::{
    DeliveryRetryRuntimeReport, DeliveryRetryRuntimeSnapshot, DeliveryRetryTrigger,
    ExactDeliveryRetryDiagnostics,
};
use super::{
    PendingTriggerSelection, PendingTriggers, RetryRouteKey, ensure_cursor,
    join_grant_cursor_should_reset, merge_report, merge_room_join_grant_report,
    merge_room_join_request_report, publish_snapshot, remove_cursor, reset_cursor,
};

use crate::{
    DeliveryRetryReport, ExactDeliveryBackoff, ExactDeliveryDeadlineBucket, ExactDeliveryFailure,
    ExactDeliveryFailureStage, ExactDeliveryLane, ExactDeliveryRetryOutcome,
};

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
fn pending_triggers_preserve_target_routes_and_interval_semantics() {
    let first = (
        AccountId::from_bytes([1; 32]),
        AccountId::from_bytes([2; 32]),
    );
    let second = (
        AccountId::from_bytes([3; 32]),
        AccountId::from_bytes([4; 32]),
    );
    let mut pending = PendingTriggers::default();
    pending.queue_recovery([first, second, first]);
    pending.queue_interval();
    pending.queue_interval();

    assert_eq!(pending.recovery_membership.len(), 2);
    let PendingTriggerSelection::Recovery(selected) = pending.take_next(8, |key| Some(*key)) else {
        panic!("recovery must be selected first");
    };
    assert_eq!(selected, vec![first, second]);
    assert!(matches!(
        pending.take_next::<RetryRouteKey>(8, |_| None),
        PendingTriggerSelection::Interval
    ));
    assert!(matches!(
        pending.take_next::<RetryRouteKey>(8, |_| None),
        PendingTriggerSelection::None
    ));
}

#[test]
fn continuously_requeued_recovery_cannot_starve_interval() {
    let keys = (0_u8..10)
        .map(|index| {
            (
                AccountId::from_bytes([index + 1; 32]),
                AccountId::from_bytes([index + 21; 32]),
            )
        })
        .collect::<Vec<_>>();
    let mut pending = PendingTriggers::default();
    pending.queue_recovery(keys.iter().copied());
    pending.queue_interval();

    let PendingTriggerSelection::Recovery(first) = pending.take_next(8, |key| Some(*key)) else {
        panic!("recovery must be selected first");
    };
    assert_eq!(first, keys[..8]);
    pending.queue_recovery([keys[0]]);
    assert!(matches!(
        pending.take_next::<RetryRouteKey>(8, |_| None),
        PendingTriggerSelection::Interval
    ));
    let PendingTriggerSelection::Recovery(second) = pending.take_next(8, |key| Some(*key)) else {
        panic!("recovery must resume after interval");
    };
    assert_eq!(second, vec![keys[8], keys[9], keys[0]]);
    assert!(pending.recovery_queue.is_empty());
}

#[test]
fn stale_recovery_prefix_cannot_hide_valid_tail() {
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
    let mut pending = PendingTriggers::default();
    pending.queue_recovery(keys);

    let PendingTriggerSelection::Recovery(selected) =
        pending.take_next(8, |key| valid.contains(key).then_some(*key))
    else {
        panic!("valid recovery tail must be selected");
    };
    assert_eq!(selected, valid.into_iter().collect::<Vec<_>>());
    assert!(pending.recovery_queue.is_empty());
}

#[test]
fn recovery_queue_is_bounded_and_removed_routes_are_purged() {
    let mut pending = PendingTriggers::default();
    let keys = (0..super::super::MAX_DELIVERY_RETRY_ROUTES + 32).map(|index| {
        let bytes = (index as u64).to_le_bytes();
        let mut local = [0_u8; 32];
        local[..8].copy_from_slice(&bytes);
        let mut peer = [1_u8; 32];
        peer[..8].copy_from_slice(&bytes);
        (AccountId::from_bytes(local), AccountId::from_bytes(peer))
    });
    pending.queue_recovery(keys);
    assert_eq!(
        pending.recovery_membership.len(),
        super::super::MAX_DELIVERY_RETRY_ROUTES
    );
    let removed = *pending.recovery_membership.iter().next().unwrap();
    pending.remove_recovery(&removed);
    assert!(!pending.recovery_membership.contains(&removed));
    assert!(!pending.recovery_queue.contains(&removed));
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
