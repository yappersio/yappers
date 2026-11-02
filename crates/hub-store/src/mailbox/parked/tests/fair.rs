//! Damaged and future rows retain evidence while valid sibling rows keep progressing.

use super::*;
use redb::ReadableDatabase;

fn put(store: &crate::Store, key: &[u8], bytes: &[u8]) {
    let tx = crate::durable_write(&store.database()).unwrap();
    tx.open_table(crate::schema::PARKED_UNKNOWN)
        .unwrap()
        .insert(key, bytes)
        .unwrap();
    tx.commit().unwrap();
}

#[test]
fn malformed_values_keys_peer_bindings_and_oversized_rows_do_not_abort_a_page() {
    let temp = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(temp.path())).unwrap();
    let valid = row(6, 3);
    park(&store, std::slice::from_ref(&valid));
    put(&store, &[3], &[0]);
    put(&store, &row(1, 3).key.encode(), &[0]);
    put(
        &store,
        &row(2, 3).key.encode(),
        &crate::parked_unknown::encode_value(0, &[255]),
    );
    let mut misbound = row(3, 3);
    let mut body =
        hub_core::codec::decode_canonical_body::<ClientParkedMailbox>(&misbound.bytes).unwrap();
    body.peer = AccountId::from_bytes([99; 32]);
    misbound.bytes = encode_canonical_body(&body).unwrap();
    put(
        &store,
        &misbound.key.encode(),
        &crate::parked_unknown::encode_value(0, &misbound.bytes),
    );
    let large = vec![0; MAX_PARKED_MAILBOX_BYTES + 1];
    put(&store, &row(4, 3).key.encode(), &large);
    let page = store
        .mailbox()
        .parked_mailbox_page(
            AccountId::from_bytes([1; 32]),
            hub_core::FORMAT_LEVEL,
            None,
            64,
        )
        .unwrap();
    assert_eq!(page.rows.len(), 1);
    assert_eq!(page.rows[0].exact_bytes(), valid.bytes);
    assert_eq!(page.scanned, 6);
    assert_eq!(
        page.issues
            .iter()
            .filter(|issue| **issue == ParkedMailboxIssue::Invalid)
            .count(),
        4
    );
    assert!(page.issues.contains(&ParkedMailboxIssue::TooLarge));
    assert!(page.bytes <= MAX_PARKED_MAILBOX_BYTES);
    let read = store.database().begin_read().unwrap();
    assert_eq!(
        read.open_table(crate::schema::PARKED_UNKNOWN)
            .unwrap()
            .get(row(4, 3).key.encode().as_slice())
            .unwrap()
            .unwrap()
            .value(),
        large
    );
}

#[test]
fn oversized_key_cursor_escapes_its_subtree_and_includes_the_next_valid_key() {
    let temp = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(temp.path())).unwrap();
    let first = row(1, 3);
    let mut successor = first.clone();
    *successor.key.item.last_mut().unwrap() += 1;
    park(&store, &[first.clone(), successor.clone()]);
    let mut bad = first.key.encode().to_vec();
    bad.extend_from_slice(&[0; 1000]);
    put(&store, &bad, &[0]);
    let account = AccountId::from_bytes([1; 32]);
    let first = store
        .mailbox()
        .parked_mailbox_page(account, hub_core::FORMAT_LEVEL, None, 1)
        .unwrap();
    assert_eq!(first.rows.len(), 1);
    let bad = store
        .mailbox()
        .parked_mailbox_page(account, hub_core::FORMAT_LEVEL, first.next.as_ref(), 64)
        .unwrap();
    assert_eq!(bad.issues, [ParkedMailboxIssue::Invalid]);
    assert_eq!(bad.scanned, 1);
    assert!(bad.more);
    let last = store
        .mailbox()
        .parked_mailbox_page(account, hub_core::FORMAT_LEVEL, bad.next.as_ref(), 64)
        .unwrap();
    assert_eq!(last.rows.len(), 1);
    assert_eq!(last.rows[0].packet_id().into_bytes(), successor.key.item);
    assert!(!last.more);
}

#[test]
fn sixty_four_damaged_rows_use_the_same_scan_bound_as_known_rows() {
    let temp = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(temp.path())).unwrap();
    for index in 0..65 {
        put(&store, &[3, 0, index], &[0]);
    }
    park(&store, &[row(1, 3)]);
    let account = AccountId::from_bytes([1; 32]);
    let first = store
        .mailbox()
        .parked_mailbox_page(account, hub_core::FORMAT_LEVEL, None, 64)
        .unwrap();
    assert_eq!(first.scanned, 64);
    assert_eq!(first.issues.len(), 64);
    assert!(first.more);
    let last = store
        .mailbox()
        .parked_mailbox_page(account, hub_core::FORMAT_LEVEL, first.next.as_ref(), 64)
        .unwrap();
    assert_eq!(last.scanned, 2);
    assert_eq!(last.issues.len(), 1);
    assert_eq!(last.rows.len(), 1);
}
