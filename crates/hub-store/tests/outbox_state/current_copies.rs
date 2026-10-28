//! Retained retirement/restart scenarios now use exact current intents and no recall RPC.
use super::*;
use hub_core::mailbox_next::{
    copy::{InnerKind, Wake},
    ids::{CopyId, StoreId},
    storage_types::client_send::{DeliveryProgress, SendPhase},
};
use hub_store::mailbox_next::send_intent::{SendEvidence, SendKey};
#[path = "current_copies/fixture.rs"]
mod fixture;
use fixture::*;

#[test]
fn cancellation_keeps_exact_uncertainty_until_status_resolves_it() {
    let temp = tempfile::tempdir().unwrap();
    let store = open_store_with_accepted_contact(temp.path(), sender().account_id, recipient());
    let (delivery, key, copy) = queued(&store);
    uncertain(&store, key);
    store
        .outbox()
        .cancel(delivery.envelope.delivery_id, 2500)
        .unwrap();
    let canceled = store.mailbox().load_send(key).unwrap().unwrap();
    assert_eq!(canceled.row.phase, SendPhase::CANCEL_PENDING);
    assert!(canceled.inner.is_some());
    assert!(store.mailbox().sealed_send_copy(key, primary()).is_err());
    let resolved = store
        .mailbox()
        .apply_copy_evidence(
            key,
            copy,
            SendEvidence::StoreGone {
                store: primary(),
                observed_at_ms: 3000,
            },
        )
        .unwrap();
    assert_eq!(resolved.phase, SendPhase::CANCELED);
    assert!(
        store
            .mailbox()
            .load_send(key)
            .unwrap()
            .unwrap()
            .inner
            .is_none()
    );
}
#[test]
fn mismatched_copy_results_leave_original_evidence_and_bytes_unchanged() {
    let temp = tempfile::tempdir().unwrap();
    let store = open_store_with_accepted_contact(temp.path(), sender().account_id, recipient());
    let (_, key, copy) = queued(&store);
    uncertain(&store, key);
    let before = store.mailbox().load_send(key).unwrap().unwrap();
    for (id, service) in [
        (CopyId::from_bytes([99; 32]), primary()),
        (copy, StoreId::from_bytes([2; 16])),
    ] {
        assert!(
            store
                .mailbox()
                .apply_copy_evidence(
                    key,
                    id,
                    SendEvidence::StoreGone {
                        store: service,
                        observed_at_ms: 3000
                    }
                )
                .is_err()
        );
        let after = store.mailbox().load_send(key).unwrap().unwrap();
        assert!(after.row == before.row);
        assert_eq!(after.inner, before.inner);
    }
}
#[test]
fn revision_refresh_atomically_retires_old_uncertainty_and_creates_new_compact_work() {
    let temp = tempfile::tempdir().unwrap();
    let store = open_store_with_accepted_contact(temp.path(), sender().account_id, recipient());
    let (delivery, old, copy) = queued(&store);
    uncertain(&store, old);
    let original = store.mailbox().load_send(old).unwrap().unwrap();
    let replacement = refresh(&store, &delivery);
    assert_eq!(replacement.envelope.delivery_revision, 1);
    let next = SendKey { revision: 1, ..old };
    let new = store.mailbox().load_send(next).unwrap().unwrap();
    assert_eq!(new.row.phase, SendPhase::WAITING_TICKET);
    assert_ne!(new.row.intent_seed, original.row.intent_seed);
    assert!(new.inner.is_none());
    let previous = store.mailbox().load_send(old).unwrap().unwrap();
    assert_eq!(previous.row.phase, SendPhase::CANCEL_PENDING);
    assert_eq!(previous.inner, original.inner);
    store
        .mailbox()
        .apply_copy_evidence(
            old,
            copy,
            SendEvidence::StoreCommitted {
                store: primary(),
                observed_at_ms: 3100,
            },
        )
        .unwrap();
    assert!(store.mailbox().load_send(next).unwrap().unwrap().row == new.row);
}
#[test]
fn copy_uncertainty_and_cancellation_survive_restart_without_ciphertext_recall() {
    let temp = tempfile::tempdir().unwrap();
    let store = open_store_with_accepted_contact(temp.path(), sender().account_id, recipient());
    let (delivery, key, copy) = queued(&store);
    uncertain(&store, key);
    let original = store.mailbox().load_send(key).unwrap().unwrap().inner;
    drop(store);
    let reopened = Store::open(Some(temp.path())).unwrap();
    let before = reopened.mailbox().load_send(key).unwrap().unwrap();
    assert_eq!(before.inner, original);
    assert!(
        before
            .row
            .destinations
            .as_slice()
            .first()
            .unwrap()
            .decode()
            .unwrap()
            .uncertain
    );
    reopened
        .outbox()
        .cancel(delivery.envelope.delivery_id, 2500)
        .unwrap();
    drop(reopened);
    let final_store = Store::open(Some(temp.path())).unwrap();
    assert_eq!(
        final_store
            .mailbox()
            .load_send(key)
            .unwrap()
            .unwrap()
            .row
            .phase,
        SendPhase::CANCEL_PENDING
    );
    let result = final_store
        .mailbox()
        .apply_copy_evidence(
            key,
            copy,
            SendEvidence::StoreCommitted {
                store: primary(),
                observed_at_ms: 3100,
            },
        )
        .unwrap();
    assert_eq!(result.phase, SendPhase::CANCELED);
    assert_eq!(result.progress, DeliveryProgress::SENT);
}
#[test]
fn authorized_revision_refresh_keeps_original_positive_evidence_without_a_delete() {
    let temp = tempfile::tempdir().unwrap();
    let store = open_store_with_accepted_contact(temp.path(), sender().account_id, recipient());
    let (delivery, key, copy) = queued(&store);
    store
        .mailbox()
        .apply_copy_evidence(
            key,
            copy,
            SendEvidence::StoreCommitted {
                store: primary(),
                observed_at_ms: 2100,
            },
        )
        .unwrap();
    let refreshed = refresh(&store, &delivery);
    assert_eq!(refreshed.envelope.delivery_revision, 1);
    let old = store.mailbox().load_send(key).unwrap().unwrap().row;
    assert_eq!(old.phase, SendPhase::CANCELED);
    assert_eq!(old.progress, DeliveryProgress::SENT);
    assert!(
        old.destinations
            .as_slice()
            .first()
            .unwrap()
            .decode()
            .unwrap()
            .committed
    );
}
