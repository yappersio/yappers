//! Unknown metadata remains counted, byte-exact and incapable of starving later due work.

use super::*;

#[test]
fn future_even_metadata_survives_a_known_evidence_transition() {
    let temp = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(temp.path())).unwrap();
    let (key, row, frozen) = fixtures::frozen(&store, false);
    let row = store
        .mailbox()
        .freeze_send(key, row.generation, &frozen)
        .unwrap();
    let mut bytes = encode_canonical_body(&row).unwrap();
    bytes.extend_from_slice(&[3, 4, 1, 9]);
    let tx = crate::durable_write(&store.database()).unwrap();
    tx.open_table(schema::MAILBOX_SEND_META)
        .unwrap()
        .insert(key.encode().as_slice(), bytes.as_slice())
        .unwrap();
    tx.commit().unwrap();
    let changed = store
        .mailbox()
        .apply_send_evidence(
            key,
            SendEvidence::StoreCommitted {
                store: StoreId::from_bytes([1; 16]),
                observed_at_ms: 172_800_001,
            },
        )
        .unwrap();
    assert!(
        encode_canonical_body(&changed)
            .unwrap()
            .ends_with(&[3, 4, 1, 9])
    );
}

#[test]
fn future_critical_row_is_retained_and_bounded_scan_cursor_passes_it() {
    let temp = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(temp.path())).unwrap();
    let account = AccountId::from_bytes([1; 32]);
    let make = |n| {
        CompactSend::new(
            SendKey {
                account,
                logical_id: DeliveryId::from_bytes([n; 16]),
                revision: 0,
                kind: InnerKind::TICKET_EXCHANGE,
            },
            AccountId::from_bytes([2; 32]),
            DeliveryId::from_bytes([n; 16]),
            1000,
            [4; 32],
        )
        .unwrap()
    };
    let first = make(1);
    let second = make(2);
    let row = store.mailbox().insert_compact_send(&first).unwrap();
    store.mailbox().insert_compact_send(&second).unwrap();
    let mut opaque = encode_canonical_body(&row).unwrap();
    opaque.extend_from_slice(&[3, 3, 1, 9]);
    let tx = crate::durable_write(&store.database()).unwrap();
    tx.open_table(schema::MAILBOX_SEND_META)
        .unwrap()
        .insert(first.key().encode().as_slice(), opaque.as_slice())
        .unwrap();
    tx.commit().unwrap();
    let page = store.mailbox().due_sends(account, 1000, None, 1).unwrap();
    assert_eq!(page.unsupported, [first.key()]);
    assert!(page.rows.is_empty());
    assert!(page.more);
    let next = store
        .mailbox()
        .due_sends(account, 1000, page.next.as_ref(), 1)
        .unwrap();
    assert_eq!(SendKey::of(&next.rows[0]), second.key());
    assert!(matches!(
        store.mailbox().load_send(first.key()),
        Err(MailboxError::Unsupported(_))
    ));
    let read = store.database().begin_read().unwrap();
    assert_eq!(
        read.open_table(schema::MAILBOX_SEND_META)
            .unwrap()
            .get(first.key().encode().as_slice())
            .unwrap()
            .unwrap()
            .value(),
        opaque
    );
    assert_eq!(store.mailbox().send_pool_usage().unwrap().metadata_items, 2);
}
