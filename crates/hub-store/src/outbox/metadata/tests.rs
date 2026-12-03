//! Actual retry writes preserve future metadata; retired physical layouts never decode.
#![allow(clippy::unwrap_used)]
use super::*;
use hub_core::codec::UnknownPart;

fn pending() -> DeliveryMeta {
    DeliveryMeta {
        state: OutboxState::Pending,
        sender: SenderSelector {
            account_id: AccountId::from_bytes([1; 32]),
            device_id: DeviceId::from_bytes([2; 32]),
            device_generation: 1,
        },
        to_account: AccountId::from_bytes([3; 32]),
        active_revision: 0,
        created_at_ms: 1000,
        queued_at_ms: 1000,
        queue_seq: 1,
        attempt_count: 0,
        next_retry_at_ms: 1000,
        envelope_bytes: 1,
        last_attempt_at_ms: None,
        terminal_at_ms: None,
        ext: Default::default(),
    }
}
/// The house outbox metadata row is a baseline-1 local body.
#[test]
fn house_outbox_metadata_is_written_at_baseline_one() {
    let body: HouseOutboxMetadata =
        decode_canonical_body(&encode_meta(&pending()).unwrap()).unwrap();
    assert_eq!(body.version, 1);
}

#[test]
fn actual_retry_writer_preserves_unknown_even_extension_bytes() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let id = DeliveryId::from_bytes([4; 16]);
    let mut bytes = encode_meta(&pending()).unwrap();
    bytes.extend_from_slice(&[3, 2, 1, 9]);
    let original = decode_meta(&bytes).unwrap();
    assert_eq!(encode_meta(&original).unwrap(), bytes);
    let tx = crate::durable_write(&store.database()).unwrap();
    tx.open_table(schema::OUTBOX)
        .unwrap()
        .insert(id.as_bytes().as_slice(), bytes.as_slice())
        .unwrap();
    super::super::reindex_pending_in_write(&tx, id, &original).unwrap();
    tx.commit().unwrap();
    let status = store.outbox().record_attempt(id, 2000, 4000).unwrap();
    assert_eq!(status.attempt_count, 1);
    let read = store.database().begin_read().unwrap();
    let table = read.open_table(schema::OUTBOX).unwrap();
    let row = table.get(id.as_bytes().as_slice()).unwrap().unwrap();
    assert!(row.value().ends_with(&[3, 2, 1, 9]));
    let rewritten = decode_meta(row.value()).unwrap();
    assert_eq!(rewritten.last_attempt_at_ms, Some(2000));
    assert_eq!(rewritten.next_retry_at_ms, 4000);
}
#[test]
fn retired_fixed_metadata_is_rejected_with_zero_or_nonzero_copy_suffix() {
    for fill in [0, 9] {
        let mut retired = vec![fill; 270];
        *retired.first_mut().unwrap() = 0;
        *retired.get_mut(1).unwrap() = 1;
        assert!(decode_meta(&retired).is_err());
    }
    let mut body: HouseOutboxMetadata =
        decode_canonical_body(&encode_meta(&pending()).unwrap()).unwrap();
    body.version = OUTBOX_METADATA_VERSION + 1;
    assert!(encode_canonical_body(&body).is_err());
}
#[test]
fn critical_fields_and_unknown_states_are_typed_unknown_without_effects() {
    let mut bytes = encode_meta(&pending()).unwrap();
    bytes.extend_from_slice(&[3, 3, 1, 9]);
    assert!(matches!(
        decode_meta(&bytes),
        Err(OutboxStoreError::Canonical(CanonicalWireError::Unknown(
            UnknownPart::CriticalField(3)
        )))
    ));
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let id = DeliveryId::from_bytes([5; 16]);
    let tx = crate::durable_write(&store.database()).unwrap();
    tx.open_table(schema::OUTBOX)
        .unwrap()
        .insert(id.as_bytes().as_slice(), bytes.as_slice())
        .unwrap();
    tx.commit().unwrap();
    let before = store.persisted_rows_fingerprint().unwrap();
    super::super::audit_packet_allocators(&store.database()).unwrap();
    assert!(store.outbox().record_attempt(id, 2000, 4000).is_err());
    assert_eq!(store.persisted_rows_fingerprint().unwrap(), before);
    let mut body: HouseOutboxMetadata =
        decode_canonical_body(&encode_meta(&pending()).unwrap()).unwrap();
    body.state = 501;
    assert!(matches!(
        encode_canonical_body(&body),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(501)))
    ));
}
