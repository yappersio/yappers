//! The incoming tip's budget tests (schema 98, ADR 0056 rules 1 and 6): a read marker decodes a
//! constant number of rows however much sibling history the conversation holds, a mark of an
//! older message still computes the exact watermark, a clear keeps the tip exact, and an
//! upgrade to schema 98 decodes no record at open.

use super::super::{CopiedArchiveMessage, MessageArchiveInsertOutcome, keys::conversation_key};
use super::*;

/// Admits one copied incoming DM under a distinct delivery, and returns its archive sequence
/// and creation time.
fn import_one(
    store: &Store,
    device: &DeviceKeyBundle,
    account: AccountId,
    peer: AccountId,
    index: u64,
    created_at_ms: u64,
) -> (u64, u64) {
    let mut delivery = [0; 16];
    delivery[..8].copy_from_slice(&index.to_be_bytes());
    let mut packet = [0; 32];
    packet[..8].copy_from_slice(&index.to_be_bytes());
    let outcome = store
        .message_archive()
        .admit_copied(
            device,
            account,
            CopiedArchiveMessage {
                sibling_device_id: DeviceId::from_bytes([0x5c; 32]),
                sibling_device_generation: 1,
                peer_account_id: peer,
                direction: LocalMessageDirection::Incoming,
                delivery_id: DeliveryId::from_bytes(delivery),
                packet_id: PacketId::from_bytes(packet),
                created_at_ms,
                content_type: MESSAGE_ARCHIVE_CONTENT_TYPE,
                body: b"tip",
            },
            20_000 + index,
            &mut TestEntropy(index as u8),
        )
        .unwrap();
    match outcome {
        MessageArchiveInsertOutcome::Inserted { archive_seq } => (archive_seq, created_at_ms),
        _ => panic!("copied admission must insert"),
    }
}

fn decoded_rows_of<R>(run: impl FnOnce() -> R) -> (R, u64) {
    super::super::codec::take_records_decoded();
    let result = run();
    (result, super::super::codec::take_records_decoded())
}

fn tip_row(store: &Store, account: AccountId, peer: AccountId) -> Option<(u64, u64)> {
    let read = store.database().begin_read().unwrap();
    let table = read
        .open_table(schema::MESSAGE_ARCHIVE_INCOMING_TIPS)
        .unwrap();
    table
        .get(conversation_key(account, peer).as_slice())
        .unwrap()
        .map(|value| {
            let bytes = value.value();
            (
                u64::from_le_bytes(bytes[..8].try_into().unwrap()),
                u64::from_le_bytes(bytes[8..16].try_into().unwrap()),
            )
        })
}

#[test]
fn first_mark_after_sibling_import_decodes_constant_rows() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(160);
    let (account, small_peer, large_peer) =
        (test_account(160), test_account(161), test_account(162));
    let mut small_seq = 0;
    for index in 1..=200_u64 {
        small_seq = import_one(
            &store,
            &device,
            account,
            small_peer,
            index,
            5_000 + index * 7,
        )
        .0;
    }
    let mut large_seq = 0;
    for index in 10_001..=12_000_u64 {
        large_seq = import_one(
            &store,
            &device,
            account,
            large_peer,
            index,
            6_000 + index * 3,
        )
        .0;
    }
    let (_, small_rows) = decoded_rows_of(|| {
        store
            .message_archive()
            .mark_read_through(account, small_peer, small_seq)
            .unwrap()
    });
    let (_, large_rows) = decoded_rows_of(|| {
        store
            .message_archive()
            .mark_read_through(account, large_peer, large_seq)
            .unwrap()
    });
    assert_eq!(small_rows, large_rows);
    assert!(
        small_rows < 10,
        "a first mark decodes a constant number of rows, not one per history entry: {small_rows}"
    );
    super::super::audit::audit(store.database()).unwrap();
}

#[test]
fn mark_old_message_computes_the_exact_watermark() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(165);
    let (account, peer) = (test_account(165), test_account(166));
    let mut created = Vec::new();
    for index in 1..=60_u64 {
        // Creation times out of admission order, so the prefix maximum is not the newest entry.
        created.push(import_one(
            &store,
            &device,
            account,
            peer,
            index,
            3_000 + (index * 37) % 60,
        ));
    }
    let marked = 40_u64;
    let expected = created
        .iter()
        .filter(|(seq, _)| *seq <= marked)
        .map(|(_, created_at_ms)| *created_at_ms)
        .max()
        .unwrap();
    assert!(
        expected > created[usize::try_from(marked).unwrap() - 1].1,
        "the shuffled creation times must make the prefix maximum differ from the marked entry"
    );
    assert_eq!(
        store
            .message_archive()
            .mark_read_through(account, peer, marked)
            .unwrap(),
        marked
    );
    assert_eq!(
        store
            .message_archive()
            .page(account, peer, None, 10)
            .unwrap()
            .read_through_created_at_ms,
        Some(expected)
    );
    // The next mark above the tip answers from the tip alone.
    let (seq, _) = created.last().copied().unwrap();
    let (_, rows) = decoded_rows_of(|| {
        store
            .message_archive()
            .mark_read_through(account, peer, seq)
            .unwrap()
    });
    assert_eq!(rows, 1);
    assert_eq!(
        store
            .message_archive()
            .page(account, peer, None, 10)
            .unwrap()
            .read_through_created_at_ms,
        Some(created.iter().map(|(_, time)| *time).max().unwrap())
    );
    super::super::audit::audit(store.database()).unwrap();
}

#[test]
fn clear_resets_the_tip_and_the_next_mark_rebuilds_incrementally() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(170);
    let (account, peer) = (test_account(170), test_account(171));
    let archive = store.message_archive();
    for (index, created_at_ms) in [(1, 900), (2, 400), (3, 700), (4, 200), (5, 800), (6, 100)] {
        import_one(&store, &device, account, peer, index, created_at_ms);
    }
    let (_, rows) = decoded_rows_of(|| archive.mark_read_through(account, peer, 6).unwrap());
    assert_eq!(rows, 1, "a mark at the tip decodes only its target record");

    // A partial clear rebuilds the tip from the survivors in its own pass over the records.
    assert!(archive.apply_copied_clear(account, peer, 500).unwrap());
    assert_eq!(tip_row(&store, account, peer), Some((5, 900)));
    import_one(&store, &device, account, peer, 7, 600);
    let (_, rows) = decoded_rows_of(|| archive.mark_read_through(account, peer, 7).unwrap());
    assert_eq!(rows, 1, "the rebuilt tip answers without a scan");
    assert_eq!(
        archive
            .page(account, peer, None, 10)
            .unwrap()
            .read_through_created_at_ms,
        Some(900),
        "the exact watermark of the surviving incoming prefix"
    );

    // A full clear drops the tip with the conversation; the next admission starts it again.
    assert_eq!(archive.clear_conversation(account, peer).unwrap(), 4);
    assert_eq!(tip_row(&store, account, peer), None);
    import_one(&store, &device, account, peer, 8, 950);
    let (_, rows) = decoded_rows_of(|| archive.mark_read_through(account, peer, 8).unwrap());
    assert_eq!(rows, 1);
    assert_eq!(
        archive
            .page(account, peer, None, 10)
            .unwrap()
            .read_through_created_at_ms,
        Some(950),
        "the watermark stays monotone across the clear"
    );
    super::super::audit::audit(store.database()).unwrap();
}

#[test]
fn schema_upgrade_does_no_record_work_at_open() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(175);
    let (account, peer) = (test_account(175), test_account(176));
    let mut newest_created = 0;
    for index in 1..=25_u64 {
        let (_, created_at_ms) = import_one(
            &store,
            &device,
            account,
            peer,
            index,
            4_000 + (index * 11) % 25,
        );
        newest_created = newest_created.max(created_at_ms);
    }
    let path = store.database_path();
    drop(store);
    let database = redb::Database::open(&path).unwrap();
    let write = database.begin_write().unwrap();
    crate::schema_init::rewind_in_write(&write, 96);
    write.commit().unwrap();
    drop(database);

    let (_, open_rows) = decoded_rows_of(|| Store::open(Some(directory.path())).unwrap());
    assert_eq!(
        open_rows, 0,
        "an upgrade to schema 98 decodes no record at open"
    );
    let reopened = Store::open(Some(directory.path())).unwrap();
    // The conversation predates the tip table, so the first admission notes only the highest
    // incoming sequence: the first mark grounds the prefix maximum with one exact scan.
    let (grounded, _) = import_one(&reopened, &device, account, peer, 26, 5_000);
    assert_eq!(grounded, 26);
    let (_, first_rows) = decoded_rows_of(|| {
        reopened
            .message_archive()
            .mark_read_through(account, peer, grounded)
            .unwrap()
    });
    assert!(
        first_rows > 2,
        "the first mark after the upgrade scans the prefix once: {first_rows}"
    );
    assert_eq!(
        reopened
            .message_archive()
            .page(account, peer, None, 10)
            .unwrap()
            .read_through_created_at_ms,
        Some(newest_created.max(5_000))
    );
    // The second mark is O(1): the scan grounded the tip.
    let (above, _) = import_one(&reopened, &device, account, peer, 27, 5_100);
    let (marked, second_rows) = decoded_rows_of(|| {
        reopened
            .message_archive()
            .mark_read_through(account, peer, above)
            .unwrap()
    });
    assert_eq!(marked, above);
    assert_eq!(second_rows, 1);
    super::super::audit::audit(reopened.database()).unwrap();
}

#[test]
fn legacy_descending_imports_remain_ungrounded_until_an_exact_prefix_scan() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(177);
    let (account, peer) = (test_account(177), test_account(178));
    import_one(&store, &device, account, peer, 1, 3_000);
    import_one(&store, &device, account, peer, 2, 1_000);
    let path = store.database_path();
    drop(store);
    let database = redb::Database::open(&path).unwrap();
    let write = database.begin_write().unwrap();
    crate::schema_init::rewind_in_write(&write, 96);
    write
        .open_table(schema::MESSAGE_ARCHIVE_READ_CURSORS)
        .unwrap()
        .insert(conversation_key(account, peer).as_slice(), 2)
        .unwrap();
    write.commit().unwrap();
    drop(database);
    let store = Store::open(Some(directory.path())).unwrap();
    store
        .message_archive()
        .apply_copied_read_at(account, peer, 700, 25_000)
        .unwrap();
    import_one(&store, &device, account, peer, 3, 2_000);
    import_one(&store, &device, account, peer, 4, 1_500);
    store
        .message_archive()
        .mark_read_through_with_outcome_at(account, peer, 4, 25_000, false)
        .unwrap();
    assert_eq!(
        store
            .message_archive()
            .page_at(account, peer, None, 10, 25_000)
            .unwrap()
            .read_through_created_at_ms,
        Some(3_000)
    );
    assert_eq!(tip_row(&store, account, peer), Some((4, 3_000)));
    // Old schema-98 tip bytes are readable but never prove grounding. An imported watermark
    // above the real prefix must not become the derived cache's prefix maximum.
    let mut legacy = Vec::new();
    legacy.extend_from_slice(&4_u64.to_le_bytes());
    legacy.extend_from_slice(&1_500_u64.to_le_bytes());
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::MESSAGE_ARCHIVE_INCOMING_TIPS)
        .unwrap()
        .insert(
            conversation_key(account, peer).as_slice(),
            legacy.as_slice(),
        )
        .unwrap();
    write.commit().unwrap();
    store
        .message_archive()
        .apply_copied_read_at(account, peer, 5_000, 25_000)
        .unwrap();
    store
        .message_archive()
        .mark_read_through_with_outcome_at(account, peer, 4, 25_000, false)
        .unwrap();
    assert_eq!(tip_row(&store, account, peer), Some((4, 3_000)));
    assert_eq!(
        store
            .message_archive()
            .page_at(account, peer, None, 10, 25_000)
            .unwrap()
            .read_through_created_at_ms,
        Some(5_000)
    );
}

#[test]
fn deleting_highest_incoming_tip_rebuilds_exactly_once() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(179);
    let (account, peer) = (test_account(179), test_account(180));
    import_one(&store, &device, account, peer, 1, 1_000);
    import_one(&store, &device, account, peer, 2, 9_000);
    let mut target = [0; 16];
    target[..8].copy_from_slice(&2_u64.to_be_bytes());
    store
        .message_archive()
        .admit_copied_delete(
            account,
            peer,
            &hub_core::dm_history::DmHistoryDelete {
                target: DeliveryId::from_bytes(target),
                deleted_at_ms: 21_000,
                ext: Default::default(),
            },
            21_000,
        )
        .unwrap();
    let (_, first) = decoded_rows_of(|| {
        store
            .message_archive()
            .mark_read_through_with_outcome_at(account, peer, 1, 25_000, false)
            .unwrap()
    });
    assert_eq!(
        store
            .message_archive()
            .page_at(account, peer, None, 10, 25_000)
            .unwrap()
            .read_through_created_at_ms,
        Some(1_000)
    );
    assert_eq!(tip_row(&store, account, peer), Some((1, 1_000)));
    let (_, second) = decoded_rows_of(|| {
        store
            .message_archive()
            .mark_read_through_with_outcome_at(account, peer, 1, 25_000, false)
            .unwrap()
    });
    assert!(first > second);
    assert_eq!(second, 1);
}

/// Whether the conversation's stored tip row claims to be grounded.
fn tip_grounded(store: &Store, account: AccountId, peer: AccountId) -> Option<bool> {
    let read = store.database().begin_read().unwrap();
    let table = read
        .open_table(schema::MESSAGE_ARCHIVE_INCOMING_TIPS)
        .unwrap();
    table
        .get(conversation_key(account, peer).as_slice())
        .unwrap()
        .map(|value| value.value().get(16) == Some(&1))
}

#[test]
fn undecodable_tip_row_is_never_replaced_by_a_grounded_tip() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(181);
    let (account, peer) = (test_account(181), test_account(182));
    import_one(&store, &device, account, peer, 1, 9_000);
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::MESSAGE_ARCHIVE_INCOMING_TIPS)
        .unwrap()
        .insert(
            conversation_key(account, peer).as_slice(),
            &[0xff_u8; 3][..],
        )
        .unwrap();
    write.commit().unwrap();

    // The unreadable row may have summarized message 1, so the next admission keeps the tip
    // ungrounded instead of proving a prefix that holds only the new message.
    let (newest, _) = import_one(&store, &device, account, peer, 2, 1_000);
    assert_eq!(tip_row(&store, account, peer), Some((newest, 1_000)));
    assert_eq!(tip_grounded(&store, account, peer), Some(false));

    // The mark takes the exact scan, which sees message 1 and grounds the tip.
    store
        .message_archive()
        .mark_read_through_with_outcome_at(account, peer, newest, 25_000, false)
        .unwrap();
    assert_eq!(
        store
            .message_archive()
            .page_at(account, peer, None, 10, 25_000)
            .unwrap()
            .read_through_created_at_ms,
        Some(9_000)
    );
    assert_eq!(tip_row(&store, account, peer), Some((newest, 9_000)));
    assert_eq!(tip_grounded(&store, account, peer), Some(true));
    super::super::audit::audit(store.database()).unwrap();
}
