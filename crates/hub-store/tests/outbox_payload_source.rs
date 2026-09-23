mod support;

use hub_store::{OutboxStoreError, Store};
use support::outbox::{
    TwoFillEntropy, build_friend_request_envelope as build_envelope, recipient, sender,
};

const SEALED_SOURCE: &[u8] = b"opaque-device-sealed-payload";

#[test]
fn payload_source_is_atomic_and_survives_restart() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let mut entropy = TwoFillEntropy::new(1, 2);
    let queued = store
        .outbox()
        .enqueue_new_with_payload_source(
            sender(),
            recipient(),
            &mut entropy,
            |allocation, entropy| {
                Ok((build_envelope(allocation, entropy)?, SEALED_SOURCE.to_vec()))
            },
        )
        .unwrap();
    let delivery_id = queued.envelope.delivery_id;
    assert_eq!(
        store.outbox().payload_source(delivery_id).unwrap(),
        Some(SEALED_SOURCE.to_vec())
    );
    drop(store);

    let reopened = Store::open(Some(directory.path())).unwrap();
    assert_eq!(
        reopened.outbox().payload_source(delivery_id).unwrap(),
        Some(SEALED_SOURCE.to_vec())
    );
    reopened.outbox().audit(sender()).unwrap();
}

#[test]
fn terminal_transition_removes_payload_source() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let mut entropy = TwoFillEntropy::new(3, 4);
    let queued = store
        .outbox()
        .enqueue_new_with_payload_source(
            sender(),
            recipient(),
            &mut entropy,
            |allocation, entropy| {
                Ok((build_envelope(allocation, entropy)?, SEALED_SOURCE.to_vec()))
            },
        )
        .unwrap();
    let delivery_id = queued.envelope.delivery_id;

    store.outbox().cancel(delivery_id, 10_000).unwrap();
    assert_eq!(store.outbox().payload_source(delivery_id).unwrap(), None);
    store.outbox().audit(sender()).unwrap();
    drop(store);

    Store::open(Some(directory.path())).unwrap();
}

#[test]
fn payload_source_size_is_bounded_without_leaving_delivery() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let mut entropy = TwoFillEntropy::new(5, 6);
    let oversized = vec![0_u8; hub_core::limits::INLINE_PLAINTEXT_PAYLOAD_BYTES + 257];

    let error = store
        .outbox()
        .enqueue_new_with_payload_source(
            sender(),
            recipient(),
            &mut entropy,
            |allocation, entropy| Ok((build_envelope(allocation, entropy)?, oversized.clone())),
        )
        .unwrap_err();
    assert!(matches!(error, OutboxStoreError::PayloadSourceTooLarge));
    assert!(store.outbox().pending_due(u64::MAX, 10).unwrap().is_empty());
}

#[test]
fn revision_and_replacement_payload_source_commit_atomically() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let mut entropy = TwoFillEntropy::new(7, 8);
    let queued = store
        .outbox()
        .enqueue_new_with_payload_source(
            sender(),
            recipient(),
            &mut entropy,
            |allocation, entropy| {
                Ok((build_envelope(allocation, entropy)?, SEALED_SOURCE.to_vec()))
            },
        )
        .unwrap();
    let delivery_id = queued.envelope.delivery_id;
    let replacement = b"fresh-device-sealed-payload".to_vec();
    let mut refresh_entropy = TwoFillEntropy::new(9, 10);
    let refreshed = store
        .outbox()
        .refresh_revision_with_payload_source_at_governance_frontier(
            delivery_id,
            &[],
            &mut refresh_entropy,
            |allocation, entropy| Ok((build_envelope(allocation, entropy)?, replacement.clone())),
        )
        .unwrap();
    assert_eq!(refreshed.envelope.delivery_revision, 1);
    assert_eq!(
        store.outbox().payload_source(delivery_id).unwrap(),
        Some(replacement.clone())
    );
    store.outbox().audit(sender()).unwrap();
    drop(store);

    let reopened = Store::open(Some(directory.path())).unwrap();
    assert_eq!(
        reopened.outbox().payload_source(delivery_id).unwrap(),
        Some(replacement)
    );
    assert_eq!(
        reopened
            .outbox()
            .get(delivery_id)
            .unwrap()
            .unwrap()
            .envelope
            .delivery_revision,
        1
    );
    reopened.outbox().audit(sender()).unwrap();
}

#[test]
fn failed_payload_source_replacement_rolls_back_revision() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let mut entropy = TwoFillEntropy::new(11, 12);
    let queued = store
        .outbox()
        .enqueue_new_with_payload_source(
            sender(),
            recipient(),
            &mut entropy,
            |allocation, entropy| {
                Ok((build_envelope(allocation, entropy)?, SEALED_SOURCE.to_vec()))
            },
        )
        .unwrap();
    let delivery_id = queued.envelope.delivery_id;
    let oversized = vec![0_u8; hub_core::limits::INLINE_PLAINTEXT_PAYLOAD_BYTES + 257];
    let mut refresh_entropy = TwoFillEntropy::new(13, 14);
    let error = store
        .outbox()
        .refresh_revision_with_payload_source_at_governance_frontier(
            delivery_id,
            &[],
            &mut refresh_entropy,
            |allocation, entropy| Ok((build_envelope(allocation, entropy)?, oversized)),
        )
        .unwrap_err();
    assert!(matches!(error, OutboxStoreError::PayloadSourceTooLarge));
    assert_eq!(
        store.outbox().get(delivery_id).unwrap().unwrap().envelope,
        queued.envelope
    );
    assert_eq!(
        store.outbox().payload_source(delivery_id).unwrap(),
        Some(SEALED_SOURCE.to_vec())
    );
    store.outbox().audit(sender()).unwrap();
}
