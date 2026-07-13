mod support;

use hub_store::{OutboxStoreError, Store};
use support::outbox::{TwoFillEntropy, build_envelope, recipient, sender};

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
            |allocation, entropy| Ok((build_envelope(allocation, entropy)?, oversized)),
        )
        .unwrap_err();
    assert!(matches!(error, OutboxStoreError::PayloadSourceTooLarge));
    assert!(store.outbox().pending_due(u64::MAX, 10).unwrap().is_empty());
}
