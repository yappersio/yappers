//! P-MULTI-DEVICE-DM MD2a: the schema-76 migration, the conversation timeline, the DM history
//! log, sibling cursors and copied-entry admission.

use redb::TableHandle;

use super::super::{
    CopiedArchiveMessage, MessageArchiveCursor, MessageArchiveHistoryEntry,
    history::{LogSubject, append_log_in_write},
    keys::{decode_log_row_key, is_log_row_key},
};
use super::*;

/// The sibling device every copied DM of these tests comes from.
const SIBLING_DEVICE: [u8; 32] = [0x5b; 32];

const SCHEMA_76_TABLES: [redb::TableDefinition<'static, &'static [u8], &'static [u8]>; 7] = [
    schema::MESSAGE_ARCHIVE_TIMELINE,
    schema::MESSAGE_ARCHIVE_LOG,
    schema::MESSAGE_ARCHIVE_LOG_META,
    schema::MESSAGE_ARCHIVE_CURSORS,
    schema::MESSAGE_ARCHIVE_EDITS,
    schema::MESSAGE_ARCHIVE_TOMBSTONES,
    schema::MESSAGE_ARCHIVE_PENDING,
];

/// Rewrites a store written by today's code into the schema-75 shape: none of the tables later
/// schemas added, and version 75.
fn rewind_to_schema_75(path: &std::path::Path) {
    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    crate::schema_init::rewind_in_write(&write, 75);
    write.commit().unwrap();
}

/// The stored schema version, and whether every schema-76 table exists.
fn version_and_new_tables(path: &std::path::Path) -> (u64, bool) {
    let database = redb::Database::open(path).unwrap();
    let read = database.begin_read().unwrap();
    let version = read
        .open_table(schema::META)
        .unwrap()
        .get(schema::SCHEMA_VERSION_KEY)
        .unwrap()
        .unwrap()
        .value();
    let names = read
        .list_tables()
        .unwrap()
        .map(|table| table.name().to_owned())
        .collect::<Vec<_>>();
    let all_present = SCHEMA_76_TABLES
        .iter()
        .all(|table| names.iter().any(|name| name == table.name()));
    (version, all_present)
}

/// The history log's rows, by sequence, with their encoded subjects.
fn log_rows(store: &Store) -> Vec<(u64, Vec<u8>)> {
    let read = store.database().begin_read().unwrap();
    let log = read.open_table(schema::MESSAGE_ARCHIVE_LOG).unwrap();
    log.iter()
        .unwrap()
        .map(Result::unwrap)
        .filter(|(key, _)| is_log_row_key(key.value()))
        .map(|(key, value)| {
            (
                decode_log_row_key(key.value()).unwrap(),
                value.value().to_vec(),
            )
        })
        .collect()
}

/// `(history_seq, archive_seq)` of every DM log entry about `account`.
fn logged(store: &Store, account: AccountId) -> Vec<(u64, u64)> {
    store
        .message_archive()
        .history_page(account, 0, 64, usize::MAX)
        .unwrap()
        .entries
        .into_iter()
        .filter_map(|entry| match entry {
            MessageArchiveHistoryEntry::Message {
                history_seq,
                message,
            } => Some((history_seq, message.archive_seq())),
            MessageArchiveHistoryEntry::Reaction { .. }
            | MessageArchiveHistoryEntry::Edit { .. }
            | MessageArchiveHistoryEntry::Delete { .. }
            | MessageArchiveHistoryEntry::Read { .. }
            | MessageArchiveHistoryEntry::Clear { .. } => None,
        })
        .collect()
}

fn copy_of<'a>(
    packet: &'a PacketEnvelope,
    peer: AccountId,
    direction: LocalMessageDirection,
    body: &'a [u8],
) -> CopiedArchiveMessage<'a> {
    CopiedArchiveMessage {
        sibling_device_id: DeviceId::from_bytes(SIBLING_DEVICE),
        sibling_device_generation: 1,
        peer_account_id: peer,
        direction,
        delivery_id: packet.delivery_id,
        packet_id: packet.packet_id,
        created_at_ms: packet.created_at_ms,
        content_type: packet.content_type.as_str(),
        body,
    }
}

/// Writes four DMs in two conversations with today's code: a plain outgoing and incoming DM, a
/// reply, and one that carries files.
fn seed_schema_75_records(
    store: &Store,
    device: &DeviceKeyBundle,
    account: AccountId,
    peer: AccountId,
    other_peer: AccountId,
) {
    let outgoing = envelope(device, account, peer, LocalMessageDirection::Outgoing, 1);
    insert(
        store,
        device,
        account,
        LocalMessageDirection::Outgoing,
        &outgoing,
        b"hello",
        1_000,
    )
    .unwrap();
    let incoming = envelope(
        device,
        account,
        other_peer,
        LocalMessageDirection::Incoming,
        2,
    );
    insert(
        store,
        device,
        account,
        LocalMessageDirection::Incoming,
        &incoming,
        b"elsewhere",
        1_001,
    )
    .unwrap();
    let reply = reply_envelope(device, account, peer, LocalMessageDirection::Incoming, 3);
    insert(
        store,
        device,
        account,
        LocalMessageDirection::Incoming,
        &reply,
        &reply_body(outgoing.delivery_id, "hi back"),
        1_002,
    )
    .unwrap();
    let files = attachments_envelope(device, account, peer, LocalMessageDirection::Outgoing, 4);
    insert(
        store,
        device,
        account,
        LocalMessageDirection::Outgoing,
        &files,
        &attachments_body(None, "a photo", 4),
        1_003,
    )
    .unwrap();
}

#[test]
fn schema_75_store_migrates_to_76_and_keeps_every_record() {
    let directory = tempfile::tempdir().unwrap();
    let device = test_device(130);
    let account = test_account(130);
    let peer = test_account(131);
    let other_peer = test_account(132);
    let store = Store::open(Some(directory.path())).unwrap();
    seed_schema_75_records(&store, &device, account, peer, other_peer);
    let pages_before = [peer, other_peer].map(|conversation| {
        store
            .message_archive()
            .page(account, conversation, None, 100)
            .unwrap()
    });
    let usage_before = store.message_archive().usage(account, peer).unwrap();
    let path = store.database_path();
    drop(store);
    rewind_to_schema_75(&path);
    assert_eq!(version_and_new_tables(&path), (75, false));

    let store = Store::open(Some(directory.path())).unwrap();
    assert_eq!(
        store.schema_version().unwrap(),
        crate::CURRENT_SCHEMA_VERSION
    );
    let pages_after = [peer, other_peer].map(|conversation| {
        store
            .message_archive()
            .page(account, conversation, None, 100)
            .unwrap()
    });
    assert_eq!(pages_after, pages_before);
    assert_eq!(
        store.message_archive().usage(account, peer).unwrap(),
        usage_before
    );
    for page in &pages_after {
        for message in &page.messages {
            assert_eq!(
                store
                    .message_archive()
                    .message(account, message.delivery_id())
                    .unwrap()
                    .as_ref(),
                Some(message)
            );
        }
    }
    assert_eq!(open(&device, &pages_after[0].messages[1]), "hi back");
    assert_eq!(open(&device, &pages_after[0].messages[2]), "hello");

    // The log was filled in archive sequence order, one row per record.
    assert_eq!(logged(&store, account), [(1, 1), (2, 2), (3, 3), (4, 4)]);
    let (log_id, head) = store.message_archive().history_log().unwrap();
    assert_ne!(log_id, [0; 16]);
    assert_eq!(head, 4);

    // The migrated store admits on, and reopens through the audit.
    let next = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 5);
    assert_eq!(
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &next,
            b"after",
            1_004,
        )
        .unwrap(),
        MessageArchiveInsertOutcome::Inserted { archive_seq: 5 }
    );
    assert_eq!(logged(&store, account).last(), Some(&(5, 5)));
    drop(store);
    let reopened = Store::open(Some(directory.path())).unwrap();
    assert_eq!(
        reopened.message_archive().history_log().unwrap(),
        (log_id, 5)
    );
}

#[test]
fn failed_migration_keeps_version_75_and_retries() {
    let directory = tempfile::tempdir().unwrap();
    let device = test_device(135);
    let account = test_account(135);
    let peer = test_account(136);
    let other_peer = test_account(137);
    let store = Store::open(Some(directory.path())).unwrap();
    seed_schema_75_records(&store, &device, account, peer, other_peer);
    let path = store.database_path();
    drop(store);
    rewind_to_schema_75(&path);

    crate::schema_init::fail_next_migration();
    assert!(matches!(
        Store::open(Some(directory.path())),
        Err(StoreError::Corrupt("injected migration fault"))
    ));
    assert_eq!(version_and_new_tables(&path), (75, false));

    let store = Store::open(Some(directory.path())).unwrap();
    assert_eq!(
        store.schema_version().unwrap(),
        crate::CURRENT_SCHEMA_VERSION
    );
    assert_eq!(logged(&store, account), [(1, 1), (2, 2), (3, 3), (4, 4)]);
    drop(store);
    assert!(version_and_new_tables(&path).1);
}

#[test]
fn copied_outgoing_record_admits_without_author_device() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(140);
    let sibling = test_device(141);
    let account = test_account(140);
    let peer = test_account(142);
    let sent_by_sibling = envelope(&sibling, account, peer, LocalMessageDirection::Outgoing, 40);

    // Packet admission keeps refusing an outgoing DM another device authored.
    assert!(matches!(
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &sent_by_sibling,
            b"from my phone",
            2_000,
        ),
        Err(MessageArchiveStoreError::WrongDevice)
    ));

    let outcome = store
        .message_archive()
        .admit_copied(
            &device,
            account,
            copy_of(
                &sent_by_sibling,
                peer,
                LocalMessageDirection::Outgoing,
                b"from my phone",
            ),
            2_001,
            &mut TestEntropy(150),
        )
        .unwrap();
    assert_eq!(
        outcome,
        MessageArchiveInsertOutcome::Inserted { archive_seq: 1 }
    );
    let page = store
        .message_archive()
        .page(account, peer, None, 10)
        .unwrap();
    assert_eq!(page.messages.len(), 1);
    let copied = &page.messages[0];
    assert_eq!(copied.direction(), LocalMessageDirection::Outgoing);
    assert_eq!(copied.device_id(), device.device_id());
    assert_eq!(copied.delivery_id(), sent_by_sibling.delivery_id);
    assert_eq!(copied.packet_id(), sent_by_sibling.packet_id);
    assert_eq!(copied.created_at_ms(), sent_by_sibling.created_at_ms);
    assert_eq!(open(&device, copied), "from my phone");
    assert_eq!(logged(&store, account), [(1, 1)]);

    // A copied body runs packet admission's body checks.
    let bad_reply = reply_envelope(&sibling, account, peer, LocalMessageDirection::Outgoing, 41);
    assert!(matches!(
        store.message_archive().admit_copied(
            &device,
            account,
            copy_of(
                &bad_reply,
                peer,
                LocalMessageDirection::Outgoing,
                &reply_body(bad_reply.delivery_id, "answers itself"),
            ),
            2_002,
            &mut TestEntropy(151),
        ),
        Err(MessageArchiveStoreError::InvalidPlaintext)
    ));
    drop(store);
    Store::open(Some(directory.path())).unwrap();
}

#[test]
fn copied_entry_is_idempotent_and_conflict_fails_closed() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(145);
    let account = test_account(145);
    let peer = test_account(146);
    let received = envelope(&device, account, peer, LocalMessageDirection::Incoming, 45);
    insert(
        &store,
        &device,
        account,
        LocalMessageDirection::Incoming,
        &received,
        b"hello",
        3_000,
    )
    .unwrap();
    let archive = store.message_archive();
    let copy = copy_of(&received, peer, LocalMessageDirection::Incoming, b"hello");

    // The sibling's copy of a DM this device took from its packet is the same message.
    for marker in [160, 161] {
        assert_eq!(
            archive
                .admit_copied(&device, account, copy, 3_001, &mut TestEntropy(marker))
                .unwrap(),
            MessageArchiveInsertOutcome::AlreadyPresent { archive_seq: 1 }
        );
    }
    assert_eq!(archive.history_log().unwrap().1, 1);

    let other_body = copy_of(&received, peer, LocalMessageDirection::Incoming, b"changed");
    let other_packet = CopiedArchiveMessage {
        packet_id: PacketId::from_bytes([0x99; 32]),
        ..copy
    };
    let other_direction = CopiedArchiveMessage {
        direction: LocalMessageDirection::Outgoing,
        ..copy
    };
    let other_time = CopiedArchiveMessage {
        created_at_ms: copy.created_at_ms + 1,
        ..copy
    };
    for conflicting in [other_body, other_packet, other_direction, other_time] {
        assert!(matches!(
            archive.admit_copied(&device, account, conflicting, 3_002, &mut TestEntropy(162)),
            Err(MessageArchiveStoreError::DeliveryConflict)
        ));
    }
    assert!(matches!(
        archive.admit_copied(
            &device,
            account,
            CopiedArchiveMessage {
                peer_account_id: account,
                ..copy
            },
            3_003,
            &mut TestEntropy(163),
        ),
        Err(MessageArchiveStoreError::InvalidConversation)
    ));
    assert_eq!(archive.history_log().unwrap().1, 1);
    assert_eq!(archive.usage(account, peer).unwrap().total_messages, 1);
    drop(store);
    Store::open(Some(directory.path())).unwrap();
}

#[test]
fn copied_history_message_writes_a_sibling_row() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(170);
    let sibling = test_device(171);
    let account = test_account(170);
    let peer = test_account(172);
    let sent_by_sibling = envelope(&sibling, account, peer, LocalMessageDirection::Outgoing, 70);
    let copy = copy_of(
        &sent_by_sibling,
        peer,
        LocalMessageDirection::Outgoing,
        b"from my phone",
    );
    for marker in [180, 181] {
        store
            .message_archive()
            .admit_copied(&device, account, copy, 2_001, &mut TestEntropy(marker))
            .unwrap();
    }

    let page = store.packet_activity().page(account, None, 10).unwrap();
    assert_eq!(page.records.len(), 1, "a copy admitted again adds no row");
    let row = &page.records[0];
    assert_eq!(row.direction, hub_core::wire::ActivityDirection::SENT);
    assert_eq!(row.author_device_id, DeviceId::from_bytes(SIBLING_DEVICE));
    assert_ne!(row.author_device_id, device.device_id());
    assert_eq!(row.peer_account, peer);
    assert_eq!(row.delivery_id, sent_by_sibling.delivery_id);
    assert_eq!(row.packet_id, sent_by_sibling.packet_id);
    assert_eq!(row.created_at_ms, sent_by_sibling.created_at_ms);
    assert_eq!(row.packet_kind, PacketKind::GENERIC);
    assert_eq!(store.packet_activity().count(account).unwrap(), 1);
}

#[test]
fn timeline_orders_backfill_by_created_at() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(150);
    let sibling = test_device(151);
    let account = test_account(150);
    let peer = test_account(151);
    let mut written = Vec::new();
    for (marker, created_at_ms) in [(10, 20_000), (20, 40_000)] {
        let mut packet = envelope(
            &device,
            account,
            peer,
            LocalMessageDirection::Outgoing,
            marker,
        );
        packet.created_at_ms = created_at_ms;
        refresh_packet_id(&mut packet);
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &packet,
            b"live",
            50_000 + u64::from(marker),
        )
        .unwrap();
        written.push(packet);
    }
    // A sibling backfills two older DMs after both arrived here.
    for (marker, created_at_ms) in [(30, 30_000), (40, 10_000)] {
        let mut packet = envelope(
            &sibling,
            account,
            peer,
            LocalMessageDirection::Outgoing,
            marker,
        );
        packet.created_at_ms = created_at_ms;
        refresh_packet_id(&mut packet);
        store
            .message_archive()
            .admit_copied(
                &device,
                account,
                copy_of(&packet, peer, LocalMessageDirection::Outgoing, b"backfill"),
                60_000 + u64::from(marker),
                &mut TestEntropy(marker),
            )
            .unwrap();
        written.push(packet);
    }
    let archive = store.message_archive();
    let created = |page: &super::super::MessageArchivePage| {
        page.messages
            .iter()
            .map(super::super::ArchivedMessage::created_at_ms)
            .collect::<Vec<_>>()
    };
    let newest = archive.page(account, peer, None, 2).unwrap();
    assert_eq!(created(&newest), [40_000, 30_000]);
    assert_eq!(
        newest.next_before,
        Some(MessageArchiveCursor {
            created_at_ms: 30_000,
            archive_seq: 3,
        })
    );
    let older = archive.page(account, peer, newest.next_before, 2).unwrap();
    assert_eq!(created(&older), [20_000, 10_000]);
    assert_eq!(older.next_before, None);

    // Jumping to a backfilled DM finds it in place.
    let (around, has_newer) = archive
        .page_around(account, peer, written[2].delivery_id, 2)
        .unwrap()
        .unwrap();
    assert_eq!(created(&around), [40_000, 30_000]);
    assert!(!has_newer);

    // Arrival order still names each record: the backfilled ones came last.
    assert_eq!(
        older
            .messages
            .iter()
            .map(super::super::ArchivedMessage::archive_seq)
            .collect::<Vec<_>>(),
        [1, 4]
    );
    drop(store);
    Store::open(Some(directory.path())).unwrap();
}

/// OR-12: a DM dated more than `ALLOWED_CLOCK_SKEW_MS` ahead of this device's clock is archived
/// but listed only once it is due, so it never sorts last for good meanwhile; one dated within
/// the skew lists at once.
#[test]
fn a_dm_dated_ahead_lists_only_once_it_is_due() {
    use hub_core::limits::ALLOWED_CLOCK_SKEW_MS;
    const NOW_MS: u64 = 20_000;
    const HOUR_MS: u64 = 3_600_000;
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(160);
    let account = test_account(160);
    let peer = test_account(161);
    for (marker, created_at_ms) in [
        (61, NOW_MS),
        (62, NOW_MS + HOUR_MS),
        (63, NOW_MS + ALLOWED_CLOCK_SKEW_MS),
    ] {
        let mut packet = envelope(
            &device,
            account,
            peer,
            LocalMessageDirection::Incoming,
            marker,
        );
        packet.created_at_ms = created_at_ms;
        refresh_packet_id(&mut packet);
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Incoming,
            &packet,
            b"dated",
            NOW_MS + u64::from(marker),
        )
        .unwrap();
    }
    let listed = |now_ms: u64| {
        store
            .message_archive()
            .page_at(account, peer, None, 10, now_ms)
            .unwrap()
            .messages
            .iter()
            .map(super::super::ArchivedMessage::created_at_ms)
            .collect::<Vec<_>>()
    };
    assert_eq!(listed(NOW_MS), [NOW_MS + ALLOWED_CLOCK_SKEW_MS, NOW_MS]);
    assert_eq!(
        listed(NOW_MS + HOUR_MS - ALLOWED_CLOCK_SKEW_MS),
        [NOW_MS + HOUR_MS, NOW_MS + ALLOWED_CLOCK_SKEW_MS, NOW_MS]
    );
}

/// LOW-1: this account's own DM dated ahead -- written by a sibling whose clock runs ahead, or
/// before this device's clock was set back -- lists at once, in its place as written, as a Space
/// shows the local account's own content (OR-3); the peer's stays held until it is due. Pages
/// cut inside the own rows dated ahead resume after their last one.
#[test]
fn an_own_dm_dated_ahead_lists_at_once() {
    const NOW_MS: u64 = 20_000;
    const HOUR_MS: u64 = 3_600_000;
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(162);
    let account = test_account(162);
    let peer = test_account(163);
    for (marker, direction, created_at_ms) in [
        (71, LocalMessageDirection::Incoming, NOW_MS),
        (72, LocalMessageDirection::Outgoing, NOW_MS + HOUR_MS),
        (73, LocalMessageDirection::Incoming, NOW_MS + 2 * HOUR_MS),
        (74, LocalMessageDirection::Outgoing, NOW_MS + 3 * HOUR_MS),
    ] {
        let mut packet = envelope(&device, account, peer, direction, marker);
        packet.created_at_ms = created_at_ms;
        refresh_packet_id(&mut packet);
        insert(
            &store,
            &device,
            account,
            direction,
            &packet,
            b"dated",
            NOW_MS + u64::from(marker),
        )
        .unwrap();
    }
    let page = |before, limit| {
        store
            .message_archive()
            .page_at(account, peer, before, limit, NOW_MS)
            .unwrap()
    };
    let created = |page: &super::super::MessageArchivePage| {
        page.messages
            .iter()
            .map(super::super::ArchivedMessage::created_at_ms)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        created(&page(None, 10)),
        [NOW_MS + 3 * HOUR_MS, NOW_MS + HOUR_MS, NOW_MS]
    );
    let mut before = None;
    let mut listed = Vec::new();
    loop {
        let one = page(before, 1);
        listed.extend(created(&one));
        before = one.next_before;
        if before.is_none() {
            break;
        }
    }
    assert_eq!(listed, [NOW_MS + 3 * HOUR_MS, NOW_MS + HOUR_MS, NOW_MS]);
}

#[test]
fn log_keeps_one_row_per_subject() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(155);
    let account = test_account(155);
    let peer = test_account(156);
    let other_peer = test_account(157);
    let mut packets = Vec::new();
    for (marker, conversation) in [(55, peer), (56, peer), (57, other_peer)] {
        let packet = envelope(
            &device,
            account,
            conversation,
            LocalMessageDirection::Outgoing,
            marker,
        );
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &packet,
            b"logged",
            4_000 + u64::from(marker),
        )
        .unwrap();
        packets.push(packet);
    }
    assert_eq!(logged(&store, account), [(1, 1), (2, 2), (3, 3)]);

    // A page cut by its entry bound resumes after its last entry.
    let first = store
        .message_archive()
        .history_page(account, 0, 1, usize::MAX)
        .unwrap();
    assert_eq!(first.entries.len(), 1);
    assert_eq!((first.next_seq, first.head_seq), (1, 3));
    // Past the first entry, the byte bound cuts the page too.
    let cut = store
        .message_archive()
        .history_page(account, 0, 64, 1)
        .unwrap();
    assert_eq!(cut.entries.len(), 1);
    assert_eq!(cut.next_seq, 1);

    // A newer event for the same subject replaces its older row.
    let subject = LogSubject::Message {
        account_id: account,
        peer_account_id: peer,
        delivery_id: packets[0].delivery_id,
    };
    let write = store.database().begin_write().unwrap();
    assert_eq!(append_log_in_write(&write, subject).unwrap(), 4);
    write.commit().unwrap();
    assert_eq!(logged(&store, account), [(2, 2), (3, 3), (4, 1)]);
    let rows = log_rows(&store);
    assert_eq!(
        rows.iter()
            .filter(|(_, encoded)| *encoded == subject.encode())
            .count(),
        1
    );

    // A clear removes each DM's row but keeps its durable conversation cutoff in the log.
    store
        .message_archive()
        .clear_conversation(account, peer)
        .unwrap();
    assert_eq!(logged(&store, account), [(3, 3)]);
    let drained = store
        .message_archive()
        .history_page(account, 3, 64, usize::MAX)
        .unwrap();
    let cutoff = packets[..2]
        .iter()
        .map(|packet| packet.created_at_ms)
        .max()
        .unwrap();
    assert!(
        matches!(drained.entries.as_slice(), [MessageArchiveHistoryEntry::Clear {
        history_seq: 5, peer_account_id, through_created_at_ms,
    }] if *peer_account_id == peer && *through_created_at_ms == cutoff)
    );
    assert_eq!((drained.next_seq, drained.head_seq), (5, 5));
    let suppressed = store
        .message_archive()
        .admit_copied(
            &device,
            account,
            copy_of(
                &packets[0],
                peer,
                LocalMessageDirection::Outgoing,
                b"logged",
            ),
            4_100,
            &mut TestEntropy(170),
        )
        .unwrap();
    assert_eq!(suppressed, MessageArchiveInsertOutcome::Deleted);
    assert_eq!(store.message_archive().history_log().unwrap().1, 5);
    assert_eq!(logged(&store, account), [(3, 3)]);
    let mut newer = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 58);
    newer.created_at_ms = cutoff + 1;
    refresh_packet_id(&mut newer);
    assert!(matches!(
        store
            .message_archive()
            .admit_copied(
                &device,
                account,
                copy_of(
                    &newer,
                    peer,
                    LocalMessageDirection::Outgoing,
                    b"new after clear"
                ),
                4_200,
                &mut TestEntropy(171),
            )
            .unwrap(),
        MessageArchiveInsertOutcome::Inserted { archive_seq: 4 }
    ));
    assert_eq!(logged(&store, account), [(3, 3), (6, 4)]);
    assert_eq!(log_rows(&store).len(), 3);

    // Another account's rows are skipped.
    assert!(
        store
            .message_archive()
            .history_page(test_account(158), 0, 64, usize::MAX)
            .unwrap()
            .entries
            .is_empty()
    );
    drop(store);
    Store::open(Some(directory.path())).unwrap();
}

#[test]
fn cursor_resets_on_new_log_id() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let account = test_account(160);
    let sibling = DeviceId::from_bytes([0x61; 32]);
    let first_log = [0x11; 16];
    let second_log = [0x22; 16];
    let archive = store.message_archive();

    assert_eq!(
        archive
            .history_cursor(account, sibling, 1, first_log)
            .unwrap(),
        0
    );
    assert_eq!(
        archive
            .record_history_cursor(account, sibling, 1, first_log, 10)
            .unwrap(),
        10
    );
    // A cursor never moves back within one log.
    assert_eq!(
        archive
            .record_history_cursor(account, sibling, 1, first_log, 4)
            .unwrap(),
        10
    );
    assert_eq!(
        archive
            .history_cursor(account, sibling, 1, first_log)
            .unwrap(),
        10
    );

    // The sibling's log has a new id: start over.
    assert_eq!(
        archive
            .history_cursor(account, sibling, 1, second_log)
            .unwrap(),
        0
    );
    assert_eq!(
        archive
            .record_history_cursor(account, sibling, 1, second_log, 3)
            .unwrap(),
        3
    );
    assert_eq!(
        archive
            .history_cursor(account, sibling, 1, first_log)
            .unwrap(),
        0
    );
    assert_eq!(
        archive
            .history_cursor(account, sibling, 1, second_log)
            .unwrap(),
        3
    );
    // So does a new device generation.
    assert_eq!(
        archive
            .history_cursor(account, sibling, 2, second_log)
            .unwrap(),
        0
    );
    // Other siblings keep their own cursors.
    assert_eq!(
        archive
            .history_cursor(account, DeviceId::from_bytes([0x62; 32]), 1, second_log)
            .unwrap(),
        0
    );
    assert!(matches!(
        archive.record_history_cursor(account, sibling, 1, [0; 16], 1),
        Err(MessageArchiveStoreError::InvalidHistoryRequest)
    ));
    drop(store);
    let reopened = Store::open(Some(directory.path())).unwrap();
    assert_eq!(
        reopened
            .message_archive()
            .history_cursor(account, sibling, 1, second_log)
            .unwrap(),
        3
    );
}
