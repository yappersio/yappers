//! Progress remains visible after Gone and does not read a damaged local body.
use super::*;
#[test]
fn compact_observation_keeps_positive_custody_without_loading_frozen_body() {
    let temp = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(temp.path())).unwrap();
    let (key, row, frozen) = fixtures::frozen(&store, false);
    store
        .mailbox()
        .freeze_send(key, row.generation, &frozen)
        .unwrap();
    let service = StoreId::from_bytes([1; 16]);
    assert!(
        !store
            .mailbox()
            .send_observation(key)
            .unwrap()
            .unwrap()
            .ever_committed
    );
    store
        .mailbox()
        .apply_send_evidence(
            key,
            SendEvidence::StoreCommitted {
                store: service,
                observed_at_ms: 172_800_001,
            },
        )
        .unwrap();
    store
        .mailbox()
        .apply_send_evidence(
            key,
            SendEvidence::StoreGone {
                store: service,
                observed_at_ms: 172_800_002,
            },
        )
        .unwrap();
    let before = store.mailbox().send_observation(key).unwrap().unwrap();
    assert_eq!(before.progress, DeliveryProgress::SENT);
    assert!(before.ever_committed);
    let tx = crate::durable_write(&store.database()).unwrap();
    tx.open_table(schema::MAILBOX_SEND_INNER)
        .unwrap()
        .insert(key.encode().as_slice(), [0].as_slice())
        .unwrap();
    tx.commit().unwrap();
    assert!(store.mailbox().load_send(key).is_err());
    let fingerprint = store.persisted_rows_fingerprint().unwrap();
    assert_eq!(store.mailbox().send_observation(key).unwrap(), Some(before));
    assert_eq!(store.persisted_rows_fingerprint().unwrap(), fingerprint);
}
