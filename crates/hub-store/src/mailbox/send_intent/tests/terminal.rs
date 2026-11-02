//! Expired/cancelled sends cannot reopen uncertainty or strand retired material.

use super::*;

#[test]
fn cancelling_a_terminal_or_expired_uncertain_send_retires_bytes_without_reopening_work() {
    for terminal in [
        Some(SendPhase::EXPIRED),
        Some(SendPhase::PROTECTION_INCOMPLETE),
        None,
    ] {
        let temp = tempfile::tempdir().unwrap();
        let store = crate::Store::open(Some(temp.path())).unwrap();
        let (key, row, frozen) = fixtures::frozen(&store, false);
        store
            .mailbox()
            .freeze_send(key, row.generation, &frozen)
            .unwrap();
        if terminal == Some(SendPhase::PROTECTION_INCOMPLETE) {
            store
                .mailbox()
                .apply_send_evidence(
                    key,
                    SendEvidence::StoreCommitted {
                        store: StoreId::from_bytes([1; 16]),
                        observed_at_ms: 172_800_001,
                    },
                )
                .unwrap();
        }
        let mut row = store
            .mailbox()
            .apply_send_evidence(
                key,
                SendEvidence::Uncertain {
                    store: StoreId::from_bytes([2; 16]),
                    retry_at_ms: 172_800_002,
                },
            )
            .unwrap();
        if let Some(phase) = terminal {
            let mut next = row.clone();
            next.phase = phase;
            row = store
                .mailbox()
                .transition_send(key, row.generation, &next)
                .unwrap();
        }
        let tx = crate::durable_write(&store.database()).unwrap();
        assert!(cancel_revision_in_write(&tx, key, row.not_after.unwrap()).unwrap());
        tx.commit().unwrap();
        let next = store.mailbox().load_send(key).unwrap().unwrap();
        assert_eq!(next.row.phase, SendPhase::CANCELED);
        assert_eq!(next.row.progress, row.progress);
        assert_eq!(next.row.soft_pending, 0);
        assert!(next.inner.is_none());
        assert_eq!(store.mailbox().send_pool_usage().unwrap().frozen_items, 0);
    }
}

#[test]
fn repeating_cancel_cleans_already_cancelled_own_staging_without_new_state() {
    let temp = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(temp.path())).unwrap();
    let (key, row, _) = fixtures::frozen(&store, true);
    let mut canceled = row.clone();
    canceled.phase = SendPhase::CANCELED;
    canceled.soft_pending = 0;
    let canceled = store
        .mailbox()
        .transition_send(key, row.generation, &canceled)
        .unwrap();
    assert!(
        store
            .mailbox()
            .load_send(key)
            .unwrap()
            .unwrap()
            .artifact
            .is_none()
    );
    let tx = crate::durable_write(&store.database()).unwrap();
    assert!(!cancel_revision_in_write(&tx, key, 2000).unwrap());
    tx.commit().unwrap();
    let next = store.mailbox().load_send(key).unwrap().unwrap();
    assert_eq!(next.row.generation, canceled.generation);
    assert!(next.artifact.is_none());
    assert_eq!(store.mailbox().send_pool_usage().unwrap().frozen_items, 0);
}
