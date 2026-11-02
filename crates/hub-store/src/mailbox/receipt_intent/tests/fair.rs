//! Receipt reads, claims and cleanup isolate damaged values under the same bounded cursor.

use super::*;

#[test]
fn obligation_scan_and_cleanup_continue_past_damage_without_copying_oversized_rows() {
    let directory = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(directory.path())).unwrap();
    let mut rows = Vec::new();
    for id in 1..=5 {
        let mut value = row(id);
        value.state = ReceiptIntentState::SETTLED;
        queue(&store, &value);
        rows.push(value);
    }
    let account = rows[0].account;
    let tx = crate::durable_write(&store.database()).unwrap();
    {
        let mut table = tx.open_table(schema::MAILBOX_RECEIPT_INTENTS).unwrap();
        table
            .insert(receipt_key(&rows[0]).as_slice(), &[255][..])
            .unwrap();
        table
            .insert(
                receipt_key(&rows[1]).as_slice(),
                encode_canonical_body(&rows[2]).unwrap().as_slice(),
            )
            .unwrap();
        table
            .insert(
                receipt_key(&rows[3]).as_slice(),
                vec![0; MAX_RECEIPT_SCAN_BYTES + 1].as_slice(),
            )
            .unwrap();
    }
    tx.commit().unwrap();
    let page = store
        .mailbox()
        .receipt_intent_page(account, None, 64)
        .unwrap();
    assert_eq!(page.scanned, 5);
    assert_eq!(page.entries.len(), 2);
    assert_eq!(page.issues.len(), 3);
    assert!(page.bytes <= MAX_RECEIPT_SCAN_BYTES);
    assert!(page.issues.contains(&ReceiptScanIssue::Invalid));
    assert!(page.issues.contains(&ReceiptScanIssue::TooLarge));
    let cleanup = store
        .mailbox()
        .cleanup_receipt_intents(account, u64::MAX, None)
        .unwrap();
    assert_eq!(cleanup.scanned, 5);
    assert_eq!(cleanup.removed, 2);
    assert_eq!(cleanup.issues.len(), 3);
    assert!(cleanup.bytes <= MAX_RECEIPT_SCAN_BYTES);
    let retained = store
        .mailbox()
        .receipt_intent_page(account, None, 64)
        .unwrap();
    assert_eq!(retained.scanned, 3);
    assert!(retained.entries.is_empty());
}

#[test]
fn malformed_key_subtree_advances_inclusively_to_a_valid_receipt_sibling() {
    let directory = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(directory.path())).unwrap();
    let first = row(3);
    let mut next = first.clone();
    next.generation += 1;
    queue(&store, &first);
    queue(&store, &next);
    let mut bad = receipt_key(&first);
    bad.extend_from_slice(&[0; 1000]);
    let tx = crate::durable_write(&store.database()).unwrap();
    tx.open_table(schema::MAILBOX_RECEIPT_INTENTS)
        .unwrap()
        .insert(bad.as_slice(), &[0][..])
        .unwrap();
    tx.commit().unwrap();
    let page = store
        .mailbox()
        .receipt_intent_page(first.account, None, 1)
        .unwrap();
    assert_eq!(page.entries.len(), 1);
    let bad = store
        .mailbox()
        .receipt_intent_page(first.account, page.after.as_ref(), 64)
        .unwrap();
    assert_eq!(bad.scanned, 1);
    assert_eq!(bad.issues, [ReceiptScanIssue::Invalid]);
    let last = store
        .mailbox()
        .receipt_intent_page(first.account, bad.after.as_ref(), 64)
        .unwrap();
    assert_eq!(last.entries.len(), 1);
    assert_eq!(last.entries[0].generation, next.generation);
    assert!(last.after.is_none());
}

#[test]
fn evidence_claim_is_fair_and_counts_malformed_and_oversized_rows() {
    let directory = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(directory.path())).unwrap();
    let account = AccountId::from_bytes([1; 32]);
    let tx = crate::durable_write(&store.database()).unwrap();
    {
        let mut table = tx.open_table(schema::MAILBOX_RECEIPT_EVIDENCE).unwrap();
        for id in 1..=65 {
            let key = [account.as_bytes().as_slice(), &[id; 16]].concat();
            table.insert(key.as_slice(), &[255][..]).unwrap();
        }
        let key = [account.as_bytes().as_slice(), &[66; 16]].concat();
        table
            .insert(
                key.as_slice(),
                vec![0; MAX_RECEIPT_SCAN_BYTES + 1].as_slice(),
            )
            .unwrap();
    }
    tx.commit().unwrap();
    let first = store
        .mailbox()
        .claim_receipt_evidence(account, None)
        .unwrap();
    assert_eq!(first.scanned, 64);
    assert_eq!(first.issues.len(), 64);
    assert!(
        first
            .issues
            .iter()
            .all(|issue| *issue == ReceiptScanIssue::Invalid)
    );
    assert!(first.entries.is_empty());
    let last = store
        .mailbox()
        .claim_receipt_evidence(account, first.after.as_ref())
        .unwrap();
    assert_eq!(last.scanned, 2);
    assert_eq!(last.issues.len(), 2);
    assert!(last.issues.contains(&ReceiptScanIssue::Invalid));
    assert!(last.issues.contains(&ReceiptScanIssue::TooLarge));
    assert!(last.after.is_none());
}
