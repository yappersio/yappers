use hub_core::ids::AccountId;

use super::super::DeliveryRetryRuntimeReport;
use super::{PendingTriggers, merge_report};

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
    assert_eq!(
        pending.take_recovery_batch(8, |key| Some(*key)),
        vec![first, second]
    );
    assert!(pending.take_interval());
    assert!(!pending.take_interval());
}

#[test]
fn recovery_requeue_moves_to_tail_and_cannot_starve_interval() {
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

    assert_eq!(pending.take_recovery_batch(8, |key| Some(*key)), keys[..8]);
    pending.queue_recovery([keys[0]]);
    assert_eq!(
        pending.take_recovery_batch(8, |key| Some(*key)),
        vec![keys[8], keys[9], keys[0]]
    );
    assert!(pending.recovery_queue.is_empty());
    assert!(pending.take_interval());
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

    assert_eq!(
        pending.take_recovery_batch(8, |key| valid.contains(key).then_some(*key)),
        valid.into_iter().collect::<Vec<_>>()
    );
    assert!(pending.recovery_queue.is_empty());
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
            ..DeliveryRetryRuntimeReport::default()
        },
    );
    assert_eq!(total.routes_considered, 17);
    assert_eq!(total.attempted, u32::MAX);
    assert_eq!(total.failed_routes, 2);
}
