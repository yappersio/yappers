//! Receipt preference and terminal cleanup preserve exact independent obligations.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
mod batching_tests;
mod fair;
mod incoming_tests;
mod replay;
pub(crate) use crate::mailbox::test_support::tickets as signed;
use hub_core::{codec::CanonicalWireError, ids::DeviceId, mailbox::receipt::ReceiptState};

fn row(id: u8) -> ClientReceiptIntent {
    ClientReceiptIntent {
        account: AccountId::from_bytes([1; 32]),
        peer: AccountId::from_bytes([2; 32]),
        logical_id: DeliveryId::from_bytes([id; 16]),
        revision: 1,
        receipt_state: ReceiptState::DELIVERED,
        device: DeviceId::from_bytes([4; 32]),
        generation: 1,
        not_after: 0,
        source_not_after: 2_000_000,
        not_before_ms: 5000,
        state: ReceiptIntentState::OWED,
        batch_id: None,
        ext: Default::default(),
    }
}
fn queue(store: &crate::Store, row: &ClientReceiptIntent) -> bool {
    let database = store.database();
    let write = crate::durable_write(&database).unwrap();
    let result = queue_in_write(&write, row).unwrap();
    write.commit().unwrap();
    result
}

#[test]
fn disabling_receipts_suppresses_new_and_duplicate_outward_obligations() {
    let directory = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(directory.path())).unwrap();
    let row = row(3);
    store
        .mailbox()
        .set_receipt_preference(row.account, ReceiptPreference::Disabled)
        .unwrap();
    assert!(!queue(&store, &row));
    assert!(
        store
            .mailbox()
            .receipt_intent_page(row.account, None, 64)
            .unwrap()
            .entries
            .is_empty()
    );
    store
        .mailbox()
        .set_receipt_preference(row.account, ReceiptPreference::Enabled)
        .unwrap();
    assert!(queue(&store, &row));
    assert!(!queue(&store, &row));
    store
        .mailbox()
        .set_receipt_preference(row.account, ReceiptPreference::Disabled)
        .unwrap();
    assert!(!queue(&store, &row));
    let database = store.database();
    let write = crate::durable_write(&database).unwrap();
    assert!(matches!(
        mark_sending_in_write(&write, &[row], DeliveryId::from_bytes([5; 16]), 1_000_000),
        Err(MailboxError::StateChanged)
    ));
}

#[test]
fn receipt_even_fields_survive_sending_then_settlement_releases_the_work_row() {
    let directory = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(directory.path())).unwrap();
    let mut encoded = encode_canonical_body(&row(3)).unwrap();
    encoded.extend_from_slice(&[5, 2, 3, 7, 8, 9]);
    let row: ClientReceiptIntent = decode_canonical_body(&encoded).unwrap();
    assert!(queue(&store, &row));
    let batch = DeliveryId::from_bytes([5; 16]);
    let database = store.database();
    let write = crate::durable_write(&database).unwrap();
    mark_sending_in_write(&write, std::slice::from_ref(&row), batch, 1_000_000).unwrap();
    write.commit().unwrap();
    let sending = store
        .mailbox()
        .receipt_intent_page(row.account, None, 64)
        .unwrap();
    assert_eq!(sending.entries[0].ext, row.ext);
    assert_eq!(sending.entries[0].state, ReceiptIntentState::SENDING);
    store
        .mailbox()
        .settle_receipt_intents(std::slice::from_ref(&row), batch, true)
        .unwrap();
    let stored = store
        .mailbox()
        .receipt_intent_page(row.account, None, 64)
        .unwrap();
    assert!(stored.entries.is_empty());
    assert_eq!(
        store
            .mailbox()
            .cleanup_receipt_intents(row.account, 1_500_000, None)
            .unwrap()
            .removed,
        0
    );
    assert_eq!(
        store
            .mailbox()
            .cleanup_receipt_intents(row.account, 2_300_001, None)
            .unwrap()
            .removed,
        0
    );
}

#[test]
fn a_future_receipt_row_is_retained_and_does_not_hide_known_later_rows() {
    let directory = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(directory.path())).unwrap();
    let future = row(1);
    let mut bytes = encode_canonical_body(&future).unwrap();
    bytes.extend_from_slice(&[3, 3, 1, 42]);
    assert!(matches!(
        decode_canonical_body::<ClientReceiptIntent>(&bytes),
        Err(CanonicalWireError::Unknown(_))
    ));
    let database = store.database();
    let write = crate::durable_write(&database).unwrap();
    let key = receipt_key(&future);
    write
        .open_table(schema::MAILBOX_RECEIPT_INTENTS)
        .unwrap()
        .insert(key.as_slice(), bytes.as_slice())
        .unwrap();
    storage::charge(
        &write,
        storage::RECEIPTS,
        key.len(),
        None,
        Some(bytes.len()),
    )
    .unwrap();
    write.commit().unwrap();
    assert!(queue(&store, &row(2)));
    let first = store
        .mailbox()
        .receipt_intent_page(future.account, None, 1)
        .unwrap();
    assert!(first.entries.is_empty());
    assert!(first.after.is_some());
    let second = store
        .mailbox()
        .receipt_intent_page(future.account, first.after.as_ref(), 1)
        .unwrap();
    assert_eq!(second.entries.len(), 1);
    assert_eq!(second.entries[0].logical_id, row(2).logical_id);
    assert_eq!(
        store
            .mailbox()
            .cleanup_receipt_intents(future.account, u64::MAX, None)
            .unwrap()
            .removed,
        1
    );
}

#[test]
fn receipt_cleanup_commits_only_when_it_removes_a_row() {
    let directory = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(directory.path())).unwrap();
    let row = row(3);
    assert!(queue(&store, &row));
    let _ = crate::take_durable_commits_for_test();
    let kept = store
        .mailbox()
        .cleanup_receipt_intents(row.account, 1_500_000, None)
        .unwrap();
    assert_eq!(kept.removed, 0);
    assert_eq!(crate::take_durable_commits_for_test(), 0);
    let again = store
        .mailbox()
        .cleanup_receipt_intents(row.account, 1_500_000, None)
        .unwrap();
    assert_eq!(again.removed, 0);
    assert_eq!(crate::take_durable_commits_for_test(), 0);
    let removed = store
        .mailbox()
        .cleanup_receipt_intents(row.account, 2_300_001, None)
        .unwrap();
    assert_eq!(removed.removed, 1);
    assert_eq!(crate::take_durable_commits_for_test(), 1);
    drop(store);
    let reopened = crate::Store::open(Some(directory.path())).unwrap();
    let _ = crate::take_durable_commits_for_test();
    let after = reopened
        .mailbox()
        .cleanup_receipt_intents(row.account, 2_300_001, None)
        .unwrap();
    assert_eq!(after.scanned, 0);
    assert_eq!(after.removed, 0);
    assert_eq!(crate::take_durable_commits_for_test(), 0);
}
