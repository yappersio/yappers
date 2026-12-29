//! Bounded cursors escape unusable key subtrees without retaining huge local values.

use super::*;

fn broken_prefix(store: &crate::Store, account: AccountId, server: StoreId) {
    store
        .mailbox()
        .quarantine_copy(account, server, &copy(2), QuarantineState::PENDING_KEYS, 1)
        .unwrap();
    let write = crate::durable_write(&store.database()).unwrap();
    let mut table = write.open_table(schema::MAILBOX_QUARANTINE).unwrap();
    let prefix = key(
        account,
        server,
        copy(1).decode().unwrap().header.decode().unwrap().copy_id,
    );
    for byte in 0..64_u8 {
        let mut malformed = prefix.clone();
        malformed.push(byte);
        table.insert(malformed.as_slice(), [0].as_slice()).unwrap();
    }
    drop(table);
    write.commit().unwrap();
}

#[test]
fn quarantine_claim_cursor_passes_a_full_page_of_bad_keys_and_reaches_the_later_copy() {
    let directory = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(directory.path())).unwrap();
    let account = AccountId::from_bytes([1; 32]);
    let server = StoreId::from_bytes([2; 16]);
    broken_prefix(&store, account, server);
    let first = store
        .mailbox()
        .claim_quarantine_page(
            account,
            40000,
            None,
            QuarantineTrigger::Due,
            64,
            1024 * 1024,
        )
        .unwrap();
    assert_eq!(first.scanned, 64);
    assert!(first.rows.is_empty());
    assert_eq!(first.issues.len(), 64);
    assert!(first.more);
    assert!(first.next.as_ref().unwrap().0.key().len() <= 80);
    let second = store
        .mailbox()
        .claim_quarantine_page(
            account,
            40000,
            first.next.as_ref(),
            QuarantineTrigger::Due,
            64,
            1024 * 1024,
        )
        .unwrap();
    assert_eq!(second.rows.len(), 1);
    assert!(second.rows[0].copy == copy(2));
}

#[test]
fn evidence_cleanup_cursor_skips_bad_keys_and_prunes_the_later_expired_copy() {
    let directory = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(directory.path())).unwrap();
    let account = AccountId::from_bytes([1; 32]);
    let server = StoreId::from_bytes([2; 16]);
    broken_prefix(&store, account, server);
    let now = 10_300_001;
    let first = store
        .mailbox()
        .cleanup_receive_evidence(account, EvidencePool::Contact, now, None)
        .unwrap();
    assert_eq!(first.scanned, 64);
    assert_eq!(first.issues, 64);
    assert_eq!(first.removed, 0);
    let second = store
        .mailbox()
        .cleanup_receive_evidence(account, EvidencePool::Contact, now, first.next.as_ref())
        .unwrap();
    assert_eq!(second.removed, 1);
    assert_eq!(second.issues, 0);
}

#[test]
fn evidence_cleanup_commits_only_when_it_prunes_a_row() {
    let directory = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(directory.path())).unwrap();
    let account = AccountId::from_bytes([1; 32]);
    let server = StoreId::from_bytes([2; 16]);
    let now = 10_300_001;
    let _ = crate::take_durable_commits_for_test();
    let empty = store
        .mailbox()
        .cleanup_receive_evidence(account, EvidencePool::Contact, now, None)
        .unwrap();
    assert_eq!(empty.removed, 0);
    assert_eq!(crate::take_durable_commits_for_test(), 0);
    assert_eq!(
        store
            .mailbox()
            .cleanup_receive_evidence(account, EvidencePool::Contact, now, None)
            .unwrap()
            .removed,
        0
    );
    assert_eq!(crate::take_durable_commits_for_test(), 0);
    broken_prefix(&store, account, server);
    let _ = crate::take_durable_commits_for_test();
    let first = store
        .mailbox()
        .cleanup_receive_evidence(account, EvidencePool::Contact, now, None)
        .unwrap();
    assert_eq!(first.removed, 0);
    assert_eq!(crate::take_durable_commits_for_test(), 0);
    let second = store
        .mailbox()
        .cleanup_receive_evidence(account, EvidencePool::Contact, now, first.next.as_ref())
        .unwrap();
    assert_eq!(second.removed, 1);
    assert_eq!(crate::take_durable_commits_for_test(), 1);
    drop(store);
    let reopened = crate::Store::open(Some(directory.path())).unwrap();
    let _ = crate::take_durable_commits_for_test();
    let after = reopened
        .mailbox()
        .cleanup_receive_evidence(account, EvidencePool::Contact, now, first.next.as_ref())
        .unwrap();
    assert_eq!(after.removed, 0);
    assert_eq!(crate::take_durable_commits_for_test(), 0);
}
