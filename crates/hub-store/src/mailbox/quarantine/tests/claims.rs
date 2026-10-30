//! Bounded claims remain fair through unusable prefixes and never finish unprocessed interpretation.
use super::*;

#[test]
fn malformed_and_future_local_rows_do_not_hide_the_next_known_retry() {
    let directory = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(directory.path())).unwrap();
    let account = AccountId::from_bytes([1; 32]);
    let server = StoreId::from_bytes([2; 16]);
    for id in 1..=3 {
        store
            .mailbox()
            .quarantine_copy(account, server, &copy(id), QuarantineState::PENDING_KEYS, 1)
            .unwrap();
    }
    let write = crate::durable_write(&store.database()).unwrap();
    let mut table = write.open_table(schema::MAILBOX_QUARANTINE).unwrap();
    for (id, critical) in [(1, false), (2, true)] {
        let id = copy(id).decode().unwrap().header.decode().unwrap().copy_id;
        let key = key(account, server, id);
        let old = table.get(key.as_slice()).unwrap().unwrap().value().to_vec();
        let mut bytes = if critical { old.clone() } else { vec![0] };
        if critical {
            let mut row: ClientQuarantineRow = decode_canonical_body(&old).unwrap();
            row.ext = Default::default();
            bytes = encode_canonical_body(&row).unwrap();
            bytes.extend_from_slice(&[3, 3, 1, 7]);
        }
        charge_quarantine_in_write(&write, key.len(), Some(old.len()), Some(bytes.len())).unwrap();
        table.insert(key.as_slice(), bytes.as_slice()).unwrap();
    }
    drop(table);
    write.commit().unwrap();
    let inspection = store
        .mailbox()
        .quarantine_due_page(account, 40000, None, 64)
        .unwrap();
    assert_eq!(inspection.scanned, 3);
    assert_eq!(inspection.rows.len(), 1);
    assert!(inspection.issues.contains(&QuarantineScanIssue::Invalid));
    assert!(
        inspection
            .issues
            .contains(&QuarantineScanIssue::Unsupported)
    );
    let page = store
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
    assert_eq!(page.scanned, 3);
    assert_eq!(page.rows.len(), 1);
    assert!(page.issues.contains(&QuarantineScanIssue::Invalid));
    assert!(page.issues.contains(&QuarantineScanIssue::Unsupported));
    assert!(
        store
            .mailbox()
            .pending_acks(account, server, 64)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn scans_count_non_due_rows_and_continue_to_later_pending_keys() {
    let directory = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(directory.path())).unwrap();
    let account = AccountId::from_bytes([1; 32]);
    let server = StoreId::from_bytes([2; 16]);
    for id in 1..=65 {
        store
            .mailbox()
            .quarantine_copy(
                account,
                server,
                &copy(id),
                if id == 65 {
                    QuarantineState::PENDING_KEYS
                } else {
                    QuarantineState::UNSUPPORTED_AUTHORITY
                },
                1,
            )
            .unwrap();
    }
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
    assert!(first.more);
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
    assert_eq!(second.scanned, 1);
    assert!(!second.more);
}

#[test]
fn page_bytes_stop_before_allocating_four_maximum_copies_and_resume_the_fourth() {
    let directory = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(directory.path())).unwrap();
    let account = AccountId::from_bytes([1; 32]);
    let server = StoreId::from_bytes([2; 16]);
    for id in 1..=4 {
        let mut body = copy(id).decode().unwrap();
        let mut header = body.header.decode().unwrap();
        header.size_class = SizeClass::KIB_272;
        body.header = CanonicalBytes::from_value(&header).unwrap();
        body.ciphertext =
            BoundedBytes::new(vec![5; ciphertext_size(SizeClass::KIB_272).unwrap()]).unwrap();
        store
            .mailbox()
            .quarantine_copy(
                account,
                server,
                &CanonicalBytes::from_value(&body).unwrap(),
                QuarantineState::PENDING_KEYS,
                1,
            )
            .unwrap();
    }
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
    assert_eq!(first.rows.len(), 3);
    assert!(first.bytes <= 1024 * 1024);
    assert!(first.more);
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
    assert!(!second.more);
}

#[test]
fn cancelled_format_claim_retries_later_until_real_interpretation_advances_marker() {
    let directory = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(directory.path())).unwrap();
    let account = AccountId::from_bytes([1; 32]);
    let server = StoreId::from_bytes([2; 16]);
    let copy = copy(1);
    store
        .mailbox()
        .quarantine_copy(
            account,
            server,
            &copy,
            QuarantineState::UNSUPPORTED_AUTHORITY,
            1,
        )
        .unwrap();
    let id = copy.decode().unwrap().header.decode().unwrap().copy_id;
    let key = key(account, server, id);
    let write = crate::durable_write(&store.database()).unwrap();
    let mut table = write.open_table(schema::MAILBOX_QUARANTINE).unwrap();
    let mut row: ClientQuarantineRow = {
        let value = table.get(key.as_slice()).unwrap().unwrap();
        decode_canonical_body(value.value()).unwrap()
    };
    row.format_level = 0;
    table
        .insert(
            key.as_slice(),
            encode_canonical_body(&row).unwrap().as_slice(),
        )
        .unwrap();
    drop(table);
    write.commit().unwrap();
    let first = store
        .mailbox()
        .claim_quarantine_page(
            account,
            10,
            None,
            QuarantineTrigger::FormatChanged,
            64,
            1024 * 1024,
        )
        .unwrap();
    assert_eq!(first.rows.len(), 1);
    assert_eq!(first.rows[0].format_level, 0);
    assert!(
        store
            .mailbox()
            .claim_quarantine_due(account, 10, 64)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store
            .mailbox()
            .claim_quarantine_due(account, 60010, 64)
            .unwrap()
            .len(),
        1
    );
    store
        .mailbox()
        .quarantine_copy(
            account,
            server,
            &copy,
            QuarantineState::UNSUPPORTED_AUTHORITY,
            60010,
        )
        .unwrap();
    assert!(
        store
            .mailbox()
            .claim_quarantine_due(account, 180010, 64)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn held_copies_wait_for_their_due_time_and_keep_the_claim_backoff_once_due() {
    let directory = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(directory.path())).unwrap();
    let account = AccountId::from_bytes([1; 32]);
    let server = StoreId::from_bytes([2; 16]);
    let mailbox = store.mailbox();
    // Held again on a later fetch, a copy keeps one row.
    for now in [1, 2] {
        mailbox
            .hold_copy_until_due(account, server, &copy(1), 50_000, now)
            .unwrap();
    }
    let claim = |now, trigger| {
        mailbox
            .claim_quarantine_page(account, now, None, trigger, 64, 1024 * 1024)
            .unwrap()
    };
    assert!(
        claim(49_999, QuarantineTrigger::KeysChanged)
            .rows
            .is_empty()
    );
    assert!(claim(49_999, QuarantineTrigger::Due).rows.is_empty());
    let due = claim(50_000, QuarantineTrigger::Due);
    assert_eq!((due.scanned, due.rows.len()), (1, 1));
    assert_eq!(due.rows[0].state, QuarantineState::NOT_DUE);
    // Refused again once due, it keeps the claim's backoff, not its due time now past.
    mailbox
        .hold_copy_until_due(account, server, &copy(1), 50_000, 50_000)
        .unwrap();
    assert!(claim(50_001, QuarantineTrigger::Due).rows.is_empty());
    let expired = 10_000_000 + hub_core::limits::ALLOWED_CLOCK_SKEW_MS + 1;
    assert!(claim(expired, QuarantineTrigger::Due).rows.is_empty());
    let cleaned = mailbox
        .cleanup_receive_evidence(account, EvidencePool::Contact, expired, None)
        .unwrap();
    assert_eq!(cleaned.removed, 1);
}
