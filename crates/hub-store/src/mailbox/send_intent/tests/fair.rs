//! Corrupt send rows are scoped issues; independent later intents remain schedulable.

use super::*;

#[test]
fn bad_metadata_orphan_misbinding_and_oversized_keys_preserve_fair_progress() {
    let temp = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(temp.path())).unwrap();
    let account = AccountId::from_bytes([1; 32]);
    let mut rows = Vec::new();
    for number in 1..=7 {
        let compact = CompactSend::new(
            SendKey {
                account,
                logical_id: DeliveryId::from_bytes([number; 16]),
                revision: 0,
                kind: InnerKind::TICKET_EXCHANGE,
            },
            AccountId::from_bytes([2; 32]),
            DeliveryId::from_bytes([number; 16]),
            1000,
            [number; 32],
        )
        .unwrap();
        rows.push(store.mailbox().insert_compact_send(&compact).unwrap());
    }
    let tx = crate::durable_write(&store.database()).unwrap();
    {
        let mut metadata = tx.open_table(schema::MAILBOX_SEND_META).unwrap();
        metadata
            .insert(SendKey::of(&rows[0]).encode().as_slice(), &[255][..])
            .unwrap();
        metadata
            .remove(SendKey::of(&rows[1]).encode().as_slice())
            .unwrap();
        metadata
            .insert(
                SendKey::of(&rows[2]).encode().as_slice(),
                encode_canonical_body(&rows[3]).unwrap().as_slice(),
            )
            .unwrap();
        metadata
            .insert(
                SendKey::of(&rows[4]).encode().as_slice(),
                vec![0; 1024 * 1024 + 1].as_slice(),
            )
            .unwrap();
        let mut index = tx.open_table(schema::MAILBOX_SEND_DUE).unwrap();
        let short = [account.as_bytes().as_slice(), &[0]].concat();
        index.insert(short.as_slice(), &[0][..]).unwrap();
        let mut long = persistence::index(1000, SendKey::of(&rows[3]));
        long.extend_from_slice(&[0; 1000]);
        index
            .insert(long.as_slice(), SendKey::of(&rows[3]).encode().as_slice())
            .unwrap();
    }
    tx.commit().unwrap();
    let first = store.mailbox().due_sends(account, 1000, None, 64).unwrap();
    assert!(first.more);
    assert_eq!(first.rows.len(), 1);
    assert_eq!(first.rows[0].logical_id, rows[3].logical_id);
    for kind in [
        SendScanIssueKind::Invalid,
        SendScanIssueKind::Orphan,
        SendScanIssueKind::Misbound,
    ] {
        assert!(first.issues.iter().any(|issue| issue.kind == kind));
    }
    let last = store
        .mailbox()
        .due_sends(account, 1000, first.next.as_ref(), 64)
        .unwrap();
    assert_eq!(last.rows.len(), 2);
    assert_eq!(last.rows[0].logical_id, rows[5].logical_id);
    assert!(
        last.issues
            .iter()
            .any(|issue| issue.kind == SendScanIssueKind::TooLarge)
    );
    assert!(!last.more);
    assert!(first.bytes <= 1024 * 1024 && last.bytes <= 1024 * 1024);
    assert_eq!(first.scanned + last.scanned, 9);
    let read = store.database().begin_read().unwrap();
    assert_eq!(
        read.open_table(schema::MAILBOX_SEND_META)
            .unwrap()
            .get(SendKey::of(&rows[0]).encode().as_slice())
            .unwrap()
            .unwrap()
            .value(),
        &[255]
    );
    assert!(matches!(
        store
            .mailbox()
            .oldest_sends(account, first.next.as_ref(), 64),
        Err(MailboxError::InvalidInput(_))
    ));
}

#[test]
fn selected_due_row_does_not_skip_its_neighbors_when_the_page_is_complete() {
    let temp = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(temp.path())).unwrap();
    let account = AccountId::from_bytes([1; 32]);
    for number in 1..=3 {
        let key = SendKey {
            account,
            logical_id: DeliveryId::from_bytes([number; 16]),
            revision: 0,
            kind: InnerKind::TICKET_EXCHANGE,
        };
        let compact = CompactSend::new(
            key,
            AccountId::from_bytes([2; 32]),
            key.logical_id,
            1000,
            [number; 32],
        )
        .unwrap();
        store.mailbox().insert_compact_send(&compact).unwrap();
    }
    let page = store.mailbox().due_sends(account, 1000, None, 16).unwrap();
    assert!(!page.more);
    let cursor = due_send_cursor(&page.rows[0]);
    let later = store
        .mailbox()
        .due_sends(account, 1000, Some(&cursor), 16)
        .unwrap();
    assert_eq!(
        later
            .rows
            .iter()
            .map(|row| row.logical_id)
            .collect::<Vec<_>>(),
        [
            DeliveryId::from_bytes([2; 16]),
            DeliveryId::from_bytes([3; 16])
        ]
    );
    assert_eq!(
        store
            .mailbox()
            .due_sends(account, 1000, None, 16)
            .unwrap()
            .rows
            .len(),
        3
    );
}
