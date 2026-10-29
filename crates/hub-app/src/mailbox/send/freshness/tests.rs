//! Store-image changes never erase positive evidence or reopen completed hard work.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use hub_store::mailbox::send_intent::{SendEvidence, reduce_evidence};

#[test]
fn changed_incarnation_rechecks_hard_custody_without_changing_frozen_bytes() {
    let store = StoreId::from_bytes([1; 16]);
    let original = super::super::tests::row(false);
    let committed = reduce_evidence(
        &original,
        SendEvidence::StoreCommitted {
            store,
            observed_at_ms: 1000,
        },
    )
    .unwrap();
    let baseline = observe_store_freshness(&committed, store, [1; 16], false, 1001).unwrap();
    assert_eq!(baseline.reconcile, None);
    assert!(
        !baseline.row.destinations.as_slice()[0]
            .decode()
            .unwrap()
            .uncertain
    );
    let changed = observe_store_freshness(&baseline.row, store, [2; 16], false, 2000).unwrap();
    assert_eq!(changed.reconcile, Some(Reconcile::Ticket));
    let before = committed.destinations.as_slice()[0].decode().unwrap();
    let after = changed.row.destinations.as_slice()[0].decode().unwrap();
    assert!(after.committed && after.ever_committed && after.uncertain);
    assert!(after.ticket == before.ticket && after.header == before.header);
    assert_eq!(changed.row.inner_hash, committed.inner_hash);
    assert_eq!(changed.row.not_after, committed.not_after);
    assert_eq!(changed.row.intent_seed, committed.intent_seed);
    assert_eq!(changed.row.progress, DeliveryProgress::SENT);
    assert!(
        next_work(
            &changed.row,
            SendOpportunity {
                now_ms: 2000,
                live_link: false,
                live_started_at_ms: Some(1000),
                authority_ready: 3,
            }
        )
        .unwrap()
        .contains(&SendWork::Status(store))
    );
}

#[test]
fn changed_control_keeps_completed_work_closed_and_scopes_owner_reconciliation() {
    let store = StoreId::from_bytes([1; 16]);
    let mut original = super::super::tests::row(true);
    original.hard_complete = true;
    original.soft_pending = 0;
    let changed = observe_store_freshness(&original, store, [1; 16], true, 2000).unwrap();
    assert_eq!(changed.reconcile, Some(Reconcile::OwnerControl));
    assert!(changed.row.hard_complete);
    assert!(
        !changed.row.destinations.as_slice()[0]
            .decode()
            .unwrap()
            .uncertain
    );
    assert_eq!(changed.row.soft_pending, 0);
    assert!(matches!(
        observe_store_freshness(&original, StoreId::from_bytes([9; 16]), [1; 16], true, 2000),
        Err(MailboxError::InvalidInput(_))
    ));
}
