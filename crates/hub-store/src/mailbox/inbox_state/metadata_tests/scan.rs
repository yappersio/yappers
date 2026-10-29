//! Orphaned or damaged local ACK work cannot hide valid ACKs or unrelated Gets.

use super::*;
use hub_core::codec::CanonicalBytes;
use hub_core::mailbox::inbox::AckEntry;
use redb::{ReadableDatabase, ReadableTableMetadata};

fn setup(store: &crate::Store) -> (AccountId, StoreId, Vec<ClientAckRow>) {
    let write = crate::durable_write(&store.database()).unwrap();
    let mut rows = Vec::new();
    for id in 1..=3 {
        let item = held(id);
        let mut row = ack(&item, 4);
        row.copy_id = CopyId::from_bytes([id; 32]);
        row.disposition = AckDisposition::REJECTED;
        persist_ack(&write, &row).unwrap();
        rows.push(row);
    }
    let mut table = write.open_table(schema::MAILBOX_RECEIVE_ACKS).unwrap();
    table
        .remove(ack_key(rows[0].account, rows[0].store, rows[0].copy_id).as_slice())
        .unwrap();
    table
        .insert(
            ack_key(rows[1].account, rows[1].store, rows[1].copy_id).as_slice(),
            [0].as_slice(),
        )
        .unwrap();
    drop(table);
    write.commit().unwrap();
    (rows[0].account, rows[0].store, rows)
}

#[test]
fn orphan_and_malformed_ack_do_not_hide_a_later_ack_or_get_and_indexes_self_heal() {
    let (_directory, store) = fixture();
    let (account, server, rows) = setup(&store);
    let fresh = CopyId::from_bytes([9; 32]);
    let plan = store
        .mailbox()
        .plan_receive(account, server, &[fresh])
        .unwrap();
    assert_eq!(plan.missing, vec![fresh]);
    assert_eq!(plan.acknowledgements.len(), 1);
    assert_eq!(
        plan.acknowledgements[0].decode().unwrap().copy_id,
        rows[2].copy_id
    );
    assert!(plan.issues.contains(&ReceiveScanIssue::Orphan));
    assert!(plan.issues.contains(&ReceiveScanIssue::Invalid));
    let read = store.database().begin_read().unwrap();
    let due = read.open_table(schema::MAILBOX_RECEIVE_ACK_DUE).unwrap();
    assert_eq!(due.len().unwrap(), 1);
    assert_eq!(
        read.open_table(schema::MAILBOX_RECEIVE_ACKS)
            .unwrap()
            .get(ack_key(account, server, rows[1].copy_id).as_slice())
            .unwrap()
            .unwrap()
            .value(),
        [0]
    );
}

#[test]
fn confirmation_skips_missing_and_malformed_rows_but_commits_later_matching_entries() {
    let (_directory, store) = fixture();
    let (account, server, rows) = setup(&store);
    let entries = rows
        .iter()
        .map(|row| {
            CanonicalBytes::from_value(&AckEntry {
                copy_id: row.copy_id,
                disposition: row.disposition,
                ext: Default::default(),
            })
            .unwrap()
        })
        .collect::<Vec<_>>();
    let result = store
        .mailbox()
        .acknowledge_entries(account, server, &entries)
        .unwrap();
    assert_eq!(result.applied, 1);
    assert!(result.issues.contains(&ReceiveScanIssue::Orphan));
    assert!(result.issues.contains(&ReceiveScanIssue::Invalid));
    assert!(
        store
            .mailbox()
            .pending_acks(account, server, 64)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn cleanup_skips_bad_metadata_and_prunes_a_later_expired_row() {
    let (_directory, store) = fixture();
    let (account, server, rows) = setup(&store);
    let page = store
        .mailbox()
        .cleanup_receive(account, 301001, ReceiveCleanupCursor::default())
        .unwrap();
    assert_eq!(page.removed, 1);
    assert!(page.issues.contains(&ReceiveScanIssue::Invalid));
    assert!(
        store
            .mailbox()
            .held_disposition(account, server, rows[2].copy_id)
            .unwrap()
            .is_none()
    );
}

#[test]
fn unanswered_not_addressed_catchup_retires_without_a_sibling_completion_callback() {
    let (_directory, store) = fixture();
    let held = held(7);
    let mut row = ack(&held, 4);
    row.disposition = AckDisposition::NOT_ADDRESSED;
    row.catchup_pending = true;
    let history = store.message_archive().history_log().unwrap();
    let tx = crate::durable_write(&store.database()).unwrap();
    persist_ack(&tx, &row).unwrap();
    tx.commit().unwrap();
    let page = store
        .mailbox()
        .cleanup_receive(
            row.account,
            row.not_after + hub_core::limits::ALLOWED_CLOCK_SKEW_MS + 1,
            ReceiveCleanupCursor::default(),
        )
        .unwrap();
    assert_eq!(page.removed, 1);
    assert!(page.issues.is_empty());
    assert!(
        store
            .mailbox()
            .pending_acks(row.account, row.store, 64)
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .mailbox()
            .held_disposition(row.account, row.store, row.copy_id)
            .unwrap()
            .is_none()
    );
    assert_eq!(store.message_archive().history_log().unwrap(), history);
}
