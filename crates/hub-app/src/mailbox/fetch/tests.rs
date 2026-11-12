//! Bounded opportunities, cross-store dedup, per-item failures and cancellation.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod fixture;
pub(crate) mod production;
mod push;
mod setup;
mod source;
use super::*;
use fixture::{Entropy, Receiver, Store};
use hub_core::mailbox::ids::CopyId;
use std::sync::atomic::Ordering;

pub(crate) fn admitted(account: hub_core::ids::AccountId) -> FetchOpportunity {
    FetchCoordinator::new(account).begin().unwrap()
}

fn coordinator() -> FetchCoordinator {
    FetchCoordinator::new(hub_core::ids::AccountId::from_bytes([1; 32]))
}

#[tokio::test(start_paused = true)]
async fn a_silent_first_store_leaves_time_for_a_healthy_second_within_a_push_wake() {
    let mut first = Store::new(1, &[10], false);
    first.slow = true;
    let second = Store::new(2, &[20], false);
    let mut receiver = Receiver::default();
    let started = tokio::time::Instant::now();
    let report = tokio::time::timeout(
        std::time::Duration::from_secs(8),
        coordinator().opportunity(&[first, second], &mut receiver, &mut Entropy(1)),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(receiver.received, vec![CopyId::from_bytes([20; 32])]);
    assert_eq!(report.acknowledged, 1);
    assert_eq!(tokio::time::Instant::now() - started, MAX_FETCH_TIME / 2);
    assert!(
        report
            .issues
            .iter()
            .any(|issue| issue.kind == FetchIssueKind::Unavailable)
    );
}

#[tokio::test]
async fn authenticated_cross_store_identity_fetches_one_body_and_acks_both() {
    let stores = [Store::new(1, &[10], false), Store::new(2, &[20], false)];
    let mut receiver = Receiver::default();
    let a = CopyId::from_bytes([10; 32]);
    let b = CopyId::from_bytes([20; 32]);
    receiver
        .pairs
        .insert(a, vec![(stores[0].id, a), (stores[1].id, b)]);
    let result = coordinator()
        .opportunity(&stores, &mut receiver, &mut Entropy(1))
        .await
        .unwrap();
    assert_eq!(result.bodies, 1);
    assert_eq!(result.acknowledged, 2);
    assert_eq!(stores[0].gets.load(Ordering::SeqCst), 1);
    assert_eq!(stores[1].gets.load(Ordering::SeqCst), 0);
    assert!(result.charged_bytes <= MAX_FETCH_BYTES);
}

#[tokio::test]
async fn unknown_malformed_and_locally_deferred_entries_do_not_hide_known_siblings() {
    let mut store = Store::new(1, &[10, 11, 12, 13], false);
    store.unknown.insert(CopyId::from_bytes([10; 32]));
    store.malformed.insert(CopyId::from_bytes([11; 32]));
    let mut receiver = Receiver {
        fail_copy: Some(CopyId::from_bytes([12; 32])),
        ..Default::default()
    };
    let result = coordinator()
        .opportunity(&[store], &mut receiver, &mut Entropy(2))
        .await
        .unwrap();
    assert_eq!(receiver.received, vec![CopyId::from_bytes([13; 32])]);
    assert_eq!(result.bodies, 1);
    assert_eq!(result.acknowledged, 1);
    assert_eq!(receiver.parked.len(), 1);
    assert!(
        result
            .issues
            .iter()
            .any(|issue| issue.kind == FetchIssueKind::Unsupported)
    );
    assert!(
        result
            .issues
            .iter()
            .any(|issue| issue.kind == FetchIssueKind::Invalid)
    );
}

#[tokio::test]
async fn a_failed_store_or_wrong_get_ordinal_does_not_block_the_other_store() {
    for bad_binding in [false, true] {
        let mut first = Store::new(1, &[10], false);
        first.failed = !bad_binding;
        first.wrong_index = bad_binding;
        let stores = [first, Store::new(2, &[20], false)];
        let mut receiver = Receiver::default();
        let result = coordinator()
            .opportunity(&stores, &mut receiver, &mut Entropy(3))
            .await
            .unwrap();
        assert_eq!(result.bodies, 1);
        assert_eq!(receiver.received, vec![CopyId::from_bytes([20; 32])]);
        assert_eq!(result.issues.len(), 1);
        assert_eq!(
            result.network_retry_after_ms,
            (!bad_binding).then_some(1000)
        );
    }
}

#[tokio::test]
async fn sixty_four_large_items_stay_within_the_complete_wire_budget() {
    let ids = (1..=64).collect::<Vec<_>>();
    let store = Store::new(1, &ids, true);
    let mut receiver = Receiver::default();
    let result = coordinator()
        .opportunity(&[store], &mut receiver, &mut Entropy(4))
        .await
        .unwrap();
    assert_eq!(result.items, 64);
    assert_eq!(result.bodies, 3);
    assert!(result.charged_bytes <= MAX_FETCH_BYTES);
    assert_eq!(result.acknowledged, 3);
}

#[tokio::test]
async fn quota_pause_leaves_remote_items_without_a_get_or_positive_ack() {
    let stores = [Store::new(1, &[10], false)];
    let mut receiver = Receiver {
        paused: true,
        ..Default::default()
    };
    let result = coordinator()
        .opportunity(&stores, &mut receiver, &mut Entropy(5))
        .await
        .unwrap();
    assert_eq!(stores[0].gets.load(Ordering::SeqCst), 0);
    assert_eq!(result.acknowledged, 0);
    assert_eq!(result.bodies, 0);
    assert!(
        result
            .issues
            .iter()
            .any(|issue| issue.kind == FetchIssueKind::Capacity)
    );
}

#[tokio::test(start_paused = true)]
async fn an_opportunity_ends_at_ten_seconds_without_a_polling_task() {
    let mut store = Store::new(1, &[10], false);
    store.slow = true;
    let started = tokio::time::Instant::now();
    let result = coordinator()
        .opportunity(&[store], &mut Receiver::default(), &mut Entropy(6))
        .await
        .unwrap();
    assert_eq!(result.stop, FetchStop::Deadline);
    assert_eq!(tokio::time::Instant::now() - started, MAX_FETCH_TIME);
    assert!(result.charged_bytes > 0);
}

#[test]
fn detached_blocking_work_keeps_the_shared_account_single_flight() {
    let coordinator = coordinator();
    let clone = coordinator.clone();
    let original = coordinator.enter().unwrap();
    let blocking = original.clone();
    assert!(matches!(clone.enter(), Err(FetchError::Busy)));
    drop(original);
    assert!(blocking.is_active());
    assert!(matches!(clone.enter(), Err(FetchError::Busy)));
    drop(blocking);
    assert!(clone.enter().is_ok());
}

#[tokio::test]
async fn whole_get_refusal_has_no_copy_ordinal_and_leaves_other_store_usable() {
    for ids in [&[10][..], &[10, 11][..]] {
        for critical in [false, true] {
            let mut first = Store::new(1, ids, false);
            first.whole_refusal = Some(critical);
            let stores = [first, Store::new(2, &[20], false)];
            let mut receiver = Receiver::default();
            let result = coordinator()
                .opportunity(&stores, &mut receiver, &mut Entropy(7))
                .await
                .unwrap();
            assert_eq!(result.bodies, 1);
            assert_eq!(result.acknowledged, 1);
            assert_eq!(receiver.received, vec![CopyId::from_bytes([20; 32])]);
            if critical {
                assert!(receiver.parked.contains(&(stores[0].id, None)));
                assert!(
                    !receiver
                        .parked
                        .iter()
                        .any(|(store, id)| *store == stores[0].id && id.is_some())
                );
            } else {
                assert!(receiver.parked.is_empty());
            }
        }
    }
}

#[tokio::test]
async fn an_unknown_pending_entry_is_parked_by_copy_and_the_page_continues() {
    let mut store = Store::new(1, &[10, 11], false);
    let unknown = CopyId::from_bytes([10; 32]);
    store.unknown_entries.insert(unknown);
    let stores = [store];
    let mut receiver = Receiver::default();
    let result = coordinator()
        .opportunity(&stores, &mut receiver, &mut Entropy(8))
        .await
        .unwrap();
    assert_eq!(receiver.received, vec![CopyId::from_bytes([11; 32])]);
    assert_eq!(result.acknowledged, 1);
    assert_eq!(
        receiver.parked,
        std::collections::BTreeSet::from([(stores[0].id, Some(unknown))])
    );
    assert!(result.issues.contains(&FetchIssue {
        store: stores[0].id,
        kind: FetchIssueKind::Unsupported,
    }));
    // The store itself stays usable and the parked entry is never downloaded.
    let again = coordinator()
        .opportunity(&stores, &mut receiver, &mut Entropy(9))
        .await
        .unwrap();
    assert_eq!(again.bodies, 0);
    assert_eq!(again.acknowledged, 1);
    assert_eq!(stores[0].gets.load(Ordering::SeqCst), 1);
    assert_eq!(receiver.parked.len(), 1);
}

#[tokio::test]
async fn an_unknown_refusal_code_with_a_retry_hint_is_retry_later_not_unsupported() {
    for (retry_after_ms, parked) in [(5000, false), (0, true)] {
        let mut first = Store::new(1, &[10], false);
        first.pending_refusal = Some((99, retry_after_ms));
        let stores = [first, Store::new(2, &[20], false)];
        let mut receiver = Receiver::default();
        let result = coordinator()
            .opportunity(&stores, &mut receiver, &mut Entropy(10))
            .await
            .unwrap();
        assert_eq!(receiver.received, vec![CopyId::from_bytes([20; 32])]);
        assert_eq!(receiver.parked.contains(&(stores[0].id, None)), parked);
        assert!(result.issues.contains(&FetchIssue {
            store: stores[0].id,
            kind: if parked {
                FetchIssueKind::Unsupported
            } else {
                FetchIssueKind::Unavailable
            },
        }));
        assert_eq!(result.network_retry_after_ms, (!parked).then_some(5000));
    }
}
