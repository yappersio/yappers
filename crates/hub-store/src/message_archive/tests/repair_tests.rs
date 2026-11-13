//! R-STORE-7: the archive repair covers every table the audit checks, keeps the history log's
//! id, runs in batches that release the writer, is not repeated for a failure it did not fix,
//! and the audit holds one conversation at a time.

use std::{cell::Cell, rc::Rc};

use hub_core::ids::DeviceId;

use super::super::{
    audit::fail_audits, audit::peak_held_entries, repair, repair::set_test_batches,
};
use super::*;
use crate::StoreTableState;

fn seed(store: &Store, device: &DeviceKeyBundle, account: AccountId, peers: &[AccountId]) {
    let mut marker = 1;
    for peer in peers {
        for direction in [
            LocalMessageDirection::Outgoing,
            LocalMessageDirection::Incoming,
        ] {
            let packet = envelope(device, account, *peer, direction, marker);
            insert(
                store,
                device,
                account,
                direction,
                &packet,
                &text_body("kept"),
                60_000 + u64::from(marker),
            )
            .unwrap();
            marker += 1;
        }
    }
}

#[test]
fn corrupt_cursor_row_is_repaired_once_and_keeps_the_log_id() {
    let directory = tempfile::tempdir().unwrap();
    let device = test_device(200);
    let account = test_account(200);
    let store = Store::open(Some(directory.path())).unwrap();
    seed(&store, &device, account, &[test_account(201)]);
    let sibling = DeviceId::from_bytes([0x44; 32]);
    store
        .message_archive()
        .record_history_cursor(account, sibling, 1, [0x55; 16], 7)
        .unwrap();
    {
        let write = store.database().begin_write().unwrap();
        let mut cursors = write.open_table(schema::MESSAGE_ARCHIVE_CURSORS).unwrap();
        let key = cursors
            .iter()
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .0
            .value()
            .to_vec();
        cursors
            .insert(key.as_slice(), [9_u8; 3].as_slice())
            .unwrap();
        drop(cursors);
        write.commit().unwrap();
    }
    let (log_id, head) = store.message_archive().history_log().unwrap();
    drop(store);

    let store = Store::open(Some(directory.path())).unwrap();
    store.run_deferred_audits();
    assert_eq!(
        store.table_state("message_archive"),
        Some(StoreTableState::Repaired)
    );
    assert_eq!(
        store.message_archive().history_log().unwrap(),
        (log_id, head)
    );
    assert_eq!(
        store
            .message_archive()
            .history_cursor(account, sibling, 1, [0x55; 16])
            .unwrap(),
        0,
        "the next session pulls that sibling again"
    );
    drop(store);
    let store = Store::open(Some(directory.path())).unwrap();
    store.run_deferred_audits();
    assert_eq!(store.table_state("message_archive"), None);
    assert_eq!(store.message_archive().history_log().unwrap().0, log_id);
}

#[test]
fn repair_that_does_not_help_is_not_repeated_after_a_reopen() {
    let directory = tempfile::tempdir().unwrap();
    let device = test_device(205);
    let account = test_account(205);
    let store = Store::open(Some(directory.path())).unwrap();
    seed(&store, &device, account, &[test_account(206)]);
    drop(store);
    let batches = Rc::new(Cell::new(0));
    let counted = Rc::clone(&batches);
    set_test_batches(
        REPAIR_TEST_BATCH,
        Box::new(move |_: &Store| counted.set(counted.get() + 1)),
    );
    fail_audits(true);

    let store = Store::open(Some(directory.path())).unwrap();
    store.run_deferred_audits();
    assert_eq!(
        store.table_state("message_archive"),
        Some(StoreTableState::Degraded)
    );
    let first_run = batches.get();
    assert!(first_run > 0);
    drop(store);

    let store = Store::open(Some(directory.path())).unwrap();
    store.run_deferred_audits();
    assert_eq!(
        store.table_state("message_archive"),
        Some(StoreTableState::Degraded)
    );
    assert_eq!(
        batches.get(),
        first_run,
        "the same failure is not repaired again"
    );
    fail_audits(false);
}

const REPAIR_TEST_BATCH: usize = 2;

#[test]
fn batched_repair_releases_the_writer_between_batches() {
    let directory = tempfile::tempdir().unwrap();
    let device = test_device(210);
    let account = test_account(210);
    let peer = test_account(211);
    let store = Store::open(Some(directory.path())).unwrap();
    seed(
        &store,
        &device,
        account,
        &[peer, test_account(212), test_account(213)],
    );
    // A derived row goes missing.
    {
        let write = store.database().begin_write().unwrap();
        let mut timeline = write.open_table(schema::MESSAGE_ARCHIVE_TIMELINE).unwrap();
        let key = timeline
            .iter()
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .0
            .value()
            .to_vec();
        timeline.remove(key.as_slice()).unwrap();
        drop(timeline);
        write.commit().unwrap();
    }
    assert!(super::super::audit(&store.database()).is_err());
    let between = Rc::new(Cell::new(0_u32));
    let seen = Rc::clone(&between);
    set_test_batches(
        REPAIR_TEST_BATCH,
        Box::new(move |store: &Store| {
            seen.set(seen.get() + 1);
            // Another write commits while the repair is between two batches.
            if seen.get() == 2 {
                let device = test_device(210);
                let packet = envelope(
                    &device,
                    test_account(210),
                    test_account(211),
                    LocalMessageDirection::Outgoing,
                    99,
                );
                insert(
                    store,
                    &device,
                    test_account(210),
                    LocalMessageDirection::Outgoing,
                    &packet,
                    &text_body("between batches"),
                    61_000,
                )
                .unwrap();
            }
        }),
    );
    repair(&store).unwrap();
    assert!(between.get() > 2, "the repair ran in several transactions");
    super::super::audit(&store.database()).unwrap();
    let page = store
        .message_archive()
        .page(account, peer, None, 10)
        .unwrap();
    assert_eq!(page.messages.len(), 3);
    assert_eq!(
        store
            .message_archive()
            .usage(account, peer)
            .unwrap()
            .total_messages,
        7
    );
}

#[test]
fn audit_holds_one_conversation_at_a_time() {
    let directory = tempfile::tempdir().unwrap();
    let device = test_device(215);
    let account = test_account(215);
    let store = Store::open(Some(directory.path())).unwrap();
    seed(
        &store,
        &device,
        account,
        &[test_account(216), test_account(217), test_account(218)],
    );
    super::super::audit(&store.database()).unwrap();
    assert_eq!(peak_held_entries(), 1);
}
