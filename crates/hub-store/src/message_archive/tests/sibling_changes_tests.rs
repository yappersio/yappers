use hub_core::{
    dm_history::{DmHistoryDelete, DmHistoryEdit, DmHistoryEditExt},
    wire::ActivityDirection,
};

use super::super::{
    CopiedArchiveMessage, MessageArchiveHistoryEntry, keys::conversation_key,
    sibling_changes::COPIED_TOMBSTONE_WINDOW,
};
use super::*;

fn copied(
    store: &Store,
    device: &DeviceKeyBundle,
    account: AccountId,
    peer: AccountId,
    marker: u8,
    created_at_ms: u64,
    direction: LocalMessageDirection,
) -> MessageArchiveInsertOutcome {
    store
        .message_archive()
        .admit_copied(
            device,
            account,
            CopiedArchiveMessage {
                sibling_device_id: DeviceId::from_bytes([0x5b; 32]),
                sibling_device_generation: 1,
                peer_account_id: peer,
                direction,
                delivery_id: DeliveryId::from_bytes([marker; 16]),
                packet_id: PacketId::from_bytes([marker; 32]),
                created_at_ms,
                content_type: MESSAGE_ARCHIVE_CONTENT_TYPE,
                body: b"copied text",
            },
            10_000 + u64::from(marker),
            &mut TestEntropy(marker),
        )
        .unwrap()
}

fn edit(target: u8, direction: Option<ActivityDirection>) -> DmHistoryEdit {
    DmHistoryEdit {
        target: DeliveryId::from_bytes([target; 16]),
        edit_delivery_id: DeliveryId::from_bytes([target + 10; 16]),
        edit_packet_id: PacketId::from_bytes([target + 10; 32]),
        edited_at_ms: 2_000,
        text: DirectMessageText::new("copied edit".to_owned()).unwrap(),
        ext: DmHistoryEditExt {
            direction,
            ..DmHistoryEditExt::default()
        },
    }
}

/// Admits a sibling delete of `target`, and returns whether it changed the store.
fn copied_delete(
    store: &Store,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
    deleted_at_ms: u64,
) -> bool {
    store
        .message_archive()
        .admit_copied_delete(
            account,
            peer,
            &DmHistoryDelete {
                target,
                deleted_at_ms,
                ext: Default::default(),
            },
            deleted_at_ms + 1_000,
        )
        .unwrap()
}

/// This account's copied tombstones: peer, target, deletion time.
fn copied_tombstones(store: &Store, account: AccountId) -> Vec<(AccountId, DeliveryId, u64)> {
    let read = store.database().begin_read().unwrap();
    let table = read
        .open_table(schema::MESSAGE_ARCHIVE_COPIED_TOMBSTONES)
        .unwrap();
    let mut rows = Vec::new();
    for row in table.iter().unwrap() {
        let (key, value) = row.unwrap();
        let (stored_account, target) =
            super::super::changes::decode_change_key(key.value()).unwrap();
        if stored_account != account {
            continue;
        }
        let tombstone =
            super::super::sibling_changes::decode_copied_tombstone(value.value()).unwrap();
        rows.push((tombstone.peer_account_id, target, tombstone.deleted_at_ms));
    }
    rows
}

#[test]
fn clear_floor_prunes_covered_copied_tombstones() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let (account, peer, other_peer) = (test_account(85), test_account(86), test_account(87));
    let covered = DeliveryId::from_bytes([1; 16]);
    let newer = DeliveryId::from_bytes([2; 16]);
    let elsewhere = DeliveryId::from_bytes([3; 16]);
    copied_delete(&store, account, peer, covered, 2_000);
    copied_delete(&store, account, peer, newer, 5_000);
    copied_delete(&store, account, other_peer, elsewhere, 2_500);
    assert!(
        store
            .message_archive()
            .apply_copied_clear(account, peer, 3_000)
            .unwrap()
    );
    let remaining = copied_tombstones(&store, account);
    assert_eq!(remaining.len(), 2, "the floor-covered tombstone was pruned");
    assert!(
        remaining
            .iter()
            .any(|(stored_peer, target, _)| *stored_peer == peer && *target == newer)
    );
    assert!(
        remaining
            .iter()
            .any(|(stored_peer, target, _)| *stored_peer == other_peer && *target == elsewhere)
    );
}

#[test]
fn copied_tombstones_stay_bounded_per_conversation() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let (account, peer) = (test_account(88), test_account(89));
    let total = COPIED_TOMBSTONE_WINDOW + 50;
    let mut newest = DeliveryId::from_bytes([0; 16]);
    for index in 1..=total as u64 {
        let mut delivery = [0; 16];
        delivery[..8].copy_from_slice(&index.to_be_bytes());
        newest = DeliveryId::from_bytes(delivery);
        copied_delete(&store, account, peer, newest, 1_000 + index);
    }
    super::super::audit::audit(&store.database()).unwrap();
    let remaining = copied_tombstones(&store, account);
    assert_eq!(remaining.len(), COPIED_TOMBSTONE_WINDOW);
    assert!(
        remaining
            .iter()
            .all(|(_, _, deleted_at_ms)| *deleted_at_ms > 1_050),
        "the oldest by deletion time, then target, were dropped"
    );
    assert!(remaining.iter().any(|(_, target, _)| *target == newest));
}

#[test]
fn schema_98_copied_index_backfills_in_durable_bounded_retry_batches() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let (account, peer) = (test_account(92), test_account(93));
    for index in 1..=1_800_u64 {
        let mut target = [0; 16];
        target[..8].copy_from_slice(&index.to_be_bytes());
        copied_delete(
            &store,
            account,
            test_account(93 + ((index - 1) / 600) as u8),
            DeliveryId::from_bytes(target),
            1_000 + index,
        );
    }
    let path = store.database_path();
    drop(store);
    let database = redb::Database::open(&path).unwrap();
    let write = database.begin_write().unwrap();
    crate::schema_init::rewind_in_write(&write, 98);
    write.commit().unwrap();
    drop(database);
    super::super::codec::take_records_decoded();
    let store = Store::open(Some(directory.path())).unwrap();
    assert_eq!(super::super::codec::take_records_decoded(), 0);
    assert!(super::super::copied_tombstones::pending(&store.database()).unwrap());
    let target = DeliveryId::from_bytes([99; 16]);
    let body = DmHistoryDelete {
        target,
        deleted_at_ms: 20_000,
        ext: Default::default(),
    };
    let mut retries = 0;
    loop {
        match store
            .message_archive()
            .admit_copied_delete(account, peer, &body, 21_000)
        {
            Err(MessageArchiveStoreError::CopiedTombstoneIndexPending) => {
                retries += 1;
                assert!(retries <= 3);
                let read = store.database().begin_read().unwrap();
                let indexed = read
                    .open_table(schema::MESSAGE_ARCHIVE_COPIED_ORDER)
                    .unwrap();
                use redb::ReadableTableMetadata;
                assert_eq!(
                    indexed.len().unwrap(),
                    retries * 512 + 1,
                    "progress survives the retry error"
                );
                assert!(
                    store
                        .message_archive()
                        .history_page(account, 0, 64, usize::MAX)
                        .is_ok()
                );
            }
            Ok(true) => break,
            other => panic!("unexpected backfill result: {other:?}"),
        }
    }
    assert_eq!(retries, 3);
    assert!(!super::super::copied_tombstones::pending(&store.database()).unwrap());
    super::super::audit::audit(&store.database()).unwrap();
    drop(store);
    let store = Store::open(Some(directory.path())).unwrap();
    assert_eq!(copied_tombstones(&store, account).len(), 1_801);
    assert!(
        !store
            .message_archive()
            .admit_copied_delete(account, peer, &body, 22_000)
            .unwrap()
    );
}

#[test]
fn healthy_legacy_index_is_completed_by_the_existing_deferred_repair_owner() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let (account, peer) = (test_account(96), test_account(97));
    for index in 1..=600_u64 {
        let mut target = [0; 16];
        target[..8].copy_from_slice(&index.to_be_bytes());
        copied_delete(
            &store,
            account,
            peer,
            DeliveryId::from_bytes(target),
            1_000 + index,
        );
    }
    let path = store.database_path();
    drop(store);
    let database = redb::Database::open(&path).unwrap();
    let write = database.begin_write().unwrap();
    crate::schema_init::rewind_in_write(&write, 98);
    write.commit().unwrap();
    drop(database);
    let store = Store::open(Some(directory.path())).unwrap();
    assert!(super::super::copied_tombstones::pending(&store.database()).unwrap());
    // The primary records and log are healthy. Only the legitimate upgrade marker owns work.
    super::super::repair::repair(&store).unwrap();
    assert!(!super::super::copied_tombstones::pending(&store.database()).unwrap());
    assert_eq!(copied_tombstones(&store, account).len(), 600);
    super::super::audit::audit(&store.database()).unwrap();
}

#[test]
fn pruned_store_behaves_like_unpruned_on_reimport() {
    for prune in [true, false] {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let device = test_device(90);
        let (account, peer) = (test_account(90), test_account(91));
        let target = DeliveryId::from_bytes([7; 16]);
        if !prune {
            store
                .message_archive()
                .apply_copied_clear_at(account, peer, 2_500, 4_000)
                .unwrap();
        }
        copied_delete(&store, account, peer, target, 2_000);
        if prune {
            assert!(
                store
                    .message_archive()
                    .apply_copied_clear_at(account, peer, 2_500, 4_000)
                    .unwrap()
            );
            assert_eq!(
                copied_tombstones(&store, account).len(),
                0,
                "the floor-covered tombstone was pruned"
            );
        }
        super::super::audit::audit(&store.database()).unwrap();
        // The sibling's page carries the delete and its target message. The message is newer
        // than the clear floor, so only the tombstone suppresses it.
        assert_eq!(
            copied_delete(&store, account, peer, target, 2_000),
            prune,
            "the pruned store re-imports the delete; the unpruned one replays it"
        );
        assert!(matches!(
            store
                .message_archive()
                .admit_copied(
                    &device,
                    account,
                    CopiedArchiveMessage {
                        sibling_device_id: DeviceId::from_bytes([0x5d; 32]),
                        sibling_device_generation: 1,
                        peer_account_id: peer,
                        direction: LocalMessageDirection::Incoming,
                        delivery_id: target,
                        packet_id: PacketId::from_bytes([7; 32]),
                        created_at_ms: 3_000,
                        content_type: MESSAGE_ARCHIVE_CONTENT_TYPE,
                        body: b"re-imported",
                    },
                    4_000,
                    &mut TestEntropy(7)
                )
                .unwrap(),
            MessageArchiveInsertOutcome::Deleted
        ));
        assert_eq!(
            store
                .message_archive()
                .usage(account, peer)
                .unwrap()
                .conversation_messages,
            0
        );
        assert!(
            store
                .message_archive()
                .message(account, target)
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn copied_read_and_clear_are_monotonic_and_apply_to_late_backfill_after_restart() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(71);
    let (account, peer) = (test_account(71), test_account(72));
    let archive = store.message_archive();
    assert!(archive.apply_copied_read(account, peer, 500).unwrap());
    let head = archive.history_log().unwrap();
    assert!(!archive.apply_copied_read(account, peer, 400).unwrap());
    assert!(!archive.apply_copied_read(account, peer, 500).unwrap());
    assert_eq!(archive.history_log().unwrap(), head);
    copied(
        &store,
        &device,
        account,
        peer,
        1,
        900,
        LocalMessageDirection::Incoming,
    );
    copied(
        &store,
        &device,
        account,
        peer,
        2,
        400,
        LocalMessageDirection::Incoming,
    );
    let page = archive.page(account, peer, None, 10).unwrap();
    assert_eq!(page.read_through_seq, None);
    assert_eq!(page.read_through_created_at_ms, Some(500));
    // The newer unread DM arrived before the older read backfill. Its sequence must not
    // become read just because a timestamp-covered message has a greater local sequence.
    assert_eq!(
        page.messages
            .iter()
            .filter(|message| {
                message.created_at_ms() > page.read_through_created_at_ms.unwrap()
            })
            .map(|message| message.delivery_id())
            .collect::<Vec<_>>(),
        vec![DeliveryId::from_bytes([1; 16])]
    );
    assert!(archive.apply_copied_read(account, peer, 600).unwrap());
    assert!(archive.apply_copied_clear(account, peer, 500).unwrap());
    assert_eq!(
        archive
            .page(account, peer, None, 10)
            .unwrap()
            .messages
            .len(),
        1
    );
    let head = archive.history_log().unwrap();
    assert!(!archive.apply_copied_clear(account, peer, 500).unwrap());
    assert!(!archive.apply_copied_clear(account, peer, 300).unwrap());
    assert_eq!(archive.history_log().unwrap(), head);
    drop(store);
    let reopened = Store::open(Some(directory.path())).unwrap();
    assert_eq!(
        copied(
            &reopened,
            &device,
            account,
            peer,
            3,
            400,
            LocalMessageDirection::Incoming
        ),
        MessageArchiveInsertOutcome::Deleted
    );
    assert!(matches!(
        copied(
            &reopened,
            &device,
            account,
            peer,
            4,
            800,
            LocalMessageDirection::Incoming
        ),
        MessageArchiveInsertOutcome::Inserted { .. }
    ));
    let page = reopened
        .message_archive()
        .history_page(account, 0, 64, usize::MAX)
        .unwrap();
    assert_eq!(
        page.entries
            .iter()
            .filter(|entry| matches!(entry, MessageArchiveHistoryEntry::Read { .. }))
            .count(),
        1
    );
    assert_eq!(
        page.entries
            .iter()
            .filter(|entry| matches!(entry, MessageArchiveHistoryEntry::Clear { .. }))
            .count(),
        1
    );
    super::super::audit::audit(&reopened.database()).unwrap();
}

#[test]
fn local_read_watermark_covers_the_actual_incoming_prefix_and_clear_keeps_a_floor() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(73);
    let (account, peer) = (test_account(73), test_account(74));
    copied(
        &store,
        &device,
        account,
        peer,
        1,
        900,
        LocalMessageDirection::Incoming,
    );
    copied(
        &store,
        &device,
        account,
        peer,
        2,
        200,
        LocalMessageDirection::Incoming,
    );
    let archive = store.message_archive();
    assert_eq!(
        archive
            .mark_read_through_with_outcome(account, peer, 2)
            .unwrap(),
        (2, true)
    );
    assert_eq!(
        archive
            .page(account, peer, None, 10)
            .unwrap()
            .read_through_created_at_ms,
        Some(900)
    );
    let head = archive.history_log().unwrap();
    assert_eq!(
        archive
            .mark_read_through_with_outcome(account, peer, 2)
            .unwrap(),
        (2, false)
    );
    assert_eq!(archive.history_log().unwrap(), head);
    assert_eq!(
        archive
            .clear_conversation_with_outcome(account, peer)
            .unwrap(),
        (2, true)
    );
    assert_eq!(
        archive
            .clear_conversation_with_outcome(account, peer)
            .unwrap(),
        (0, false)
    );
    assert_eq!(
        copied(
            &store,
            &device,
            account,
            peer,
            3,
            800,
            LocalMessageDirection::Outgoing
        ),
        MessageArchiveInsertOutcome::Deleted
    );
    assert!(matches!(
        copied(
            &store,
            &device,
            account,
            peer,
            4,
            1_000,
            LocalMessageDirection::Incoming
        ),
        MessageArchiveInsertOutcome::Inserted { .. }
    ));
    super::super::audit::audit(&store.database()).unwrap();
}

#[test]
fn copied_pending_edit_keeps_known_direction_and_replays_without_log_or_order_echo() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(75);
    let (account, peer) = (test_account(75), test_account(76));
    let archive = store.message_archive();
    let legacy = edit(1, None);
    assert!(matches!(
        archive.admit_copied_edit(&device, account, peer, &legacy, 3_000, &mut TestEntropy(1)),
        Err(MessageArchiveStoreError::CopiedEditNeedsOriginal)
    ));
    let incoming = edit(1, Some(ActivityDirection::RECEIVED));
    assert!(
        archive
            .admit_copied_edit(
                &device,
                account,
                peer,
                &incoming,
                3_000,
                &mut TestEntropy(2)
            )
            .unwrap()
    );
    let head = archive.history_log().unwrap();
    assert!(
        !archive
            .admit_copied_edit(
                &device,
                account,
                peer,
                &incoming,
                4_000,
                &mut TestEntropy(3)
            )
            .unwrap()
    );
    assert_eq!(archive.history_log().unwrap(), head);
    super::super::audit::audit(&store.database()).unwrap();
    drop(store);
    let reopened = Store::open(Some(directory.path())).unwrap();
    copied(
        &reopened,
        &device,
        account,
        peer,
        1,
        1_000,
        LocalMessageDirection::Incoming,
    );
    let kept = reopened
        .message_archive()
        .edit(account, incoming.target)
        .unwrap()
        .unwrap();
    assert_eq!(kept.direction(), LocalMessageDirection::Incoming);
    assert_eq!(
        open_local_message(&device, &kept.binding(&device).unwrap(), kept.sealed()).unwrap(),
        incoming.text.as_str()
    );
    let head = reopened.message_archive().history_log().unwrap();
    assert!(
        !reopened
            .message_archive()
            .admit_copied_edit(
                &device,
                account,
                peer,
                &incoming,
                5_000,
                &mut TestEntropy(4)
            )
            .unwrap()
    );
    assert_eq!(reopened.message_archive().history_log().unwrap(), head);
    let mismatch = edit(1, Some(ActivityDirection::SENT));
    assert!(matches!(
        reopened.message_archive().admit_copied_edit(
            &device,
            account,
            peer,
            &mismatch,
            5_000,
            &mut TestEntropy(5)
        ),
        Err(MessageArchiveStoreError::DeliveryConflict)
    ));
    super::super::audit::audit(&reopened.database()).unwrap();
}

#[test]
fn copied_delete_before_original_is_bound_to_its_peer_and_survives_replay_and_restart() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(77);
    let (account, peer, wrong_peer) = (test_account(77), test_account(78), test_account(79));
    let body = DmHistoryDelete {
        target: DeliveryId::from_bytes([1; 16]),
        deleted_at_ms: 2_000,
        ext: Default::default(),
    };
    assert!(
        store
            .message_archive()
            .admit_copied_delete(account, peer, &body, 3_000)
            .unwrap()
    );
    let head = store.message_archive().history_log().unwrap();
    assert!(
        !store
            .message_archive()
            .admit_copied_delete(account, peer, &body, 4_000)
            .unwrap()
    );
    assert_eq!(store.message_archive().history_log().unwrap(), head);
    assert!(matches!(
        store
            .message_archive()
            .admit_copied_delete(account, wrong_peer, &body, 4_000),
        Err(MessageArchiveStoreError::DeliveryConflict)
    ));
    super::super::audit::audit(&store.database()).unwrap();
    drop(store);
    let reopened = Store::open(Some(directory.path())).unwrap();
    assert_eq!(
        copied(
            &reopened,
            &device,
            account,
            peer,
            1,
            1_000,
            LocalMessageDirection::Outgoing
        ),
        MessageArchiveInsertOutcome::Deleted
    );
    assert!(
        !reopened
            .message_archive()
            .admit_copied_edit(
                &device,
                account,
                peer,
                &edit(1, Some(ActivityDirection::SENT)),
                5_000,
                &mut TestEntropy(5)
            )
            .unwrap()
    );
    assert_eq!(
        reopened
            .message_archive()
            .usage(account, peer)
            .unwrap()
            .conversation_messages,
        0
    );
    let page = reopened
        .message_archive()
        .history_page(account, 0, 64, usize::MAX)
        .unwrap();
    assert!(
        matches!(&page.entries[..], [MessageArchiveHistoryEntry::Delete { peer_account_id, target, .. }] if *peer_account_id == peer && *target == body.target)
    );
    super::super::audit::audit(&reopened.database()).unwrap();
}

#[test]
fn schema_96_upgrade_preserves_archive_bytes_and_derives_the_read_watermark_lazily() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(80);
    let (account, peer) = (test_account(80), test_account(81));
    copied(
        &store,
        &device,
        account,
        peer,
        1,
        900,
        LocalMessageDirection::Incoming,
    );
    copied(
        &store,
        &device,
        account,
        peer,
        2,
        200,
        LocalMessageDirection::Incoming,
    );
    let before = store
        .message_archive()
        .page(account, peer, None, 10)
        .unwrap()
        .messages;
    let log = store.message_archive().history_log().unwrap();
    let path = store.database_path();
    {
        let write = store.database().begin_write().unwrap();
        write
            .open_table(schema::MESSAGE_ARCHIVE_READ_CURSORS)
            .unwrap()
            .insert(conversation_key(account, peer).as_slice(), 2)
            .unwrap();
        write.commit().unwrap();
    }
    drop(store);
    let database = redb::Database::open(&path).unwrap();
    let write = database.begin_write().unwrap();
    crate::schema_init::rewind_in_write(&write, 96);
    write.commit().unwrap();
    drop(database);
    let reopened = Store::open(Some(directory.path())).unwrap();
    let page = reopened
        .message_archive()
        .page(account, peer, None, 10)
        .unwrap();
    assert_eq!(page.messages, before);
    assert_eq!(page.read_through_seq, Some(2));
    // The upgrade decodes no record: the watermark the legacy cursor implies is derived at the
    // first mark, which grounds the conversation's incoming tip for every later one.
    assert_eq!(page.read_through_created_at_ms, None);
    assert_eq!(reopened.message_archive().history_log().unwrap(), log);
    assert_eq!(
        reopened
            .message_archive()
            .mark_read_through_with_outcome(account, peer, 2)
            .unwrap(),
        (2, true)
    );
    assert_eq!(
        reopened
            .message_archive()
            .page(account, peer, None, 10)
            .unwrap()
            .read_through_created_at_ms,
        Some(900)
    );
    let entries = reopened
        .message_archive()
        .history_page(account, 0, 64, usize::MAX)
        .unwrap()
        .entries;
    assert_eq!(
        entries
            .iter()
            .filter(|entry| matches!(entry, MessageArchiveHistoryEntry::Message { .. }))
            .count(),
        2
    );
    assert!(matches!(
        entries.last(),
        Some(MessageArchiveHistoryEntry::Read {
            through_created_at_ms: 900,
            ..
        })
    ));
    super::super::audit::audit(&reopened.database()).unwrap();
}

#[test]
fn bounded_repair_restores_sibling_subject_indexes_without_losing_watermarks_or_tombstones() {
    use super::super::history::{LogSubject, remove_log_subject_in_write};

    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let (account, peer) = (test_account(82), test_account(83));
    let body = DmHistoryDelete {
        target: DeliveryId::from_bytes([1; 16]),
        deleted_at_ms: 2_000,
        ext: Default::default(),
    };
    assert!(
        store
            .message_archive()
            .apply_copied_read(account, peer, 900)
            .unwrap()
    );
    assert!(
        store
            .message_archive()
            .apply_copied_clear(account, peer, 800)
            .unwrap()
    );
    assert!(
        store
            .message_archive()
            .admit_copied_delete(account, peer, &body, 3_000)
            .unwrap()
    );
    let log_id = store.message_archive().history_log().unwrap().0;
    {
        // Corrupt only derived indexes inside this owned test database, retaining all subjects.
        let write = store.database().begin_write().unwrap();
        for subject in [
            LogSubject::Read {
                account_id: account,
                peer_account_id: peer,
            },
            LogSubject::Clear {
                account_id: account,
                peer_account_id: peer,
            },
            LogSubject::Delete {
                account_id: account,
                peer_account_id: peer,
                target: body.target,
            },
        ] {
            remove_log_subject_in_write(&write, subject).unwrap();
        }
        write.commit().unwrap();
    }
    assert!(super::super::audit::audit(&store.database()).is_err());
    super::super::repair::repair(&store).unwrap();
    super::super::audit::audit(&store.database()).unwrap();
    assert_eq!(store.message_archive().history_log().unwrap().0, log_id);
    let entries = store
        .message_archive()
        .history_page(account, 0, 64, usize::MAX)
        .unwrap()
        .entries;
    assert_eq!(entries.len(), 3);
    let device = test_device(82);
    assert_eq!(
        copied(
            &store,
            &device,
            account,
            peer,
            1,
            1_000,
            LocalMessageDirection::Outgoing
        ),
        MessageArchiveInsertOutcome::Deleted
    );
    assert_eq!(
        copied(
            &store,
            &device,
            account,
            peer,
            2,
            700,
            LocalMessageDirection::Incoming
        ),
        MessageArchiveInsertOutcome::Deleted
    );
    assert_eq!(
        store
            .message_archive()
            .page(account, peer, None, 10)
            .unwrap()
            .read_through_created_at_ms,
        Some(900)
    );
}

#[test]
fn deleting_an_unrelated_archived_dm_keeps_the_read_cursor() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(240);
    let (account, peer, other_peer) = (test_account(240), test_account(241), test_account(242));
    let mut sequences = Vec::new();
    for (marker, conversation_peer, created_at_ms) in [
        (1, peer, 1_000),
        (2, peer, 2_000),
        (3, peer, 3_000),
        (4, other_peer, 4_000),
    ] {
        match copied(
            &store,
            &device,
            account,
            conversation_peer,
            marker,
            created_at_ms,
            LocalMessageDirection::Incoming,
        ) {
            MessageArchiveInsertOutcome::Inserted { archive_seq } => sequences.push(archive_seq),
            _ => panic!("copied admission must insert"),
        }
    }
    let cursor = sequences[1];
    assert_eq!(
        store
            .message_archive()
            .mark_read_through(account, peer, cursor)
            .unwrap(),
        cursor
    );
    let read_through = |store: &Store| {
        store
            .message_archive()
            .page(account, peer, None, 10)
            .unwrap()
    };
    assert_eq!(read_through(&store).read_through_seq, Some(cursor));

    // Below the cursor, above it, and in another conversation: none is the record it names.
    for (marker, target_peer) in [(1, peer), (3, peer), (4, other_peer)] {
        assert!(copied_delete(
            &store,
            account,
            target_peer,
            DeliveryId::from_bytes([marker; 16]),
            5_000,
        ));
        assert_eq!(read_through(&store).read_through_seq, Some(cursor));
    }
    super::super::audit::audit(&store.database()).unwrap();
    drop(store);
    let reopened = Store::open(Some(directory.path())).unwrap();
    assert_eq!(read_through(&reopened).read_through_seq, Some(cursor));
    assert_eq!(read_through(&reopened).messages.len(), 1);

    // Deleting the exact record the cursor names is what drops it.
    assert!(copied_delete(
        &reopened,
        account,
        peer,
        DeliveryId::from_bytes([2; 16]),
        5_000,
    ));
    assert_eq!(read_through(&reopened).read_through_seq, None);
    super::super::audit::audit(&reopened.database()).unwrap();
}

/// PM-16: what the peer wrote while this account blocked it -- its signed time in
/// `[block, unblock)` -- is never shown when a sibling's DM history copies it either: a DM, an
/// edit, a reaction and a delete for everyone, as the packet ingress drops them. A sibling's
/// delete whose target this device learns only later is the peer's once the target arrives
/// incoming, and is ignored then. The account's own DM written meanwhile, and the peer's edit
/// written after the unblock, apply.
#[test]
fn copied_peer_items_written_during_a_block_are_never_shown() {
    use std::collections::BTreeMap;

    use hub_core::{
        channel_reaction::ChannelReactionEmoji, dm_history::DmHistoryReaction, ids::OperationId,
    };
    use hub_viewbase::BlockInterval;

    const BLOCKED_AT: u64 = 1_000_000;
    const UNBLOCKED_AT: u64 = 1_600_000;
    const DURING: u64 = 1_300_000;
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(170);
    let account = test_account(170);
    let peer = test_account(171);
    let write = store.database().begin_write().unwrap();
    crate::account_blocks::record_intervals_in_write(
        &write,
        account,
        &BTreeMap::from([(
            peer,
            vec![BlockInterval {
                block_operation_id: OperationId::from_bytes([9; 32]),
                blocked_at_ms: BLOCKED_AT,
                unblocked_at_ms: Some(UNBLOCKED_AT),
            }],
        )]),
    )
    .unwrap();
    write.commit().unwrap();
    let archive = store.message_archive();
    let delivery = |marker: u8| DeliveryId::from_bytes([marker; 16]);
    let edit_at = |target: u8, edited_at_ms: u64| DmHistoryEdit {
        edited_at_ms,
        ..edit(target, Some(ActivityDirection::RECEIVED))
    };

    let before = copied(
        &store,
        &device,
        account,
        peer,
        71,
        900_000,
        LocalMessageDirection::Incoming,
    );
    assert!(matches!(
        before,
        MessageArchiveInsertOutcome::Inserted { .. }
    ));
    let during = copied(
        &store,
        &device,
        account,
        peer,
        72,
        DURING,
        LocalMessageDirection::Incoming,
    );
    assert!(
        !matches!(during, MessageArchiveInsertOutcome::Inserted { .. }),
        "a DM the peer wrote during the block is not shown: {during:?}"
    );
    let own = copied(
        &store,
        &device,
        account,
        peer,
        73,
        DURING,
        LocalMessageDirection::Outgoing,
    );
    assert!(matches!(own, MessageArchiveInsertOutcome::Inserted { .. }));

    assert!(
        !archive
            .admit_copied_edit(
                &device,
                account,
                peer,
                &edit_at(71, DURING),
                20_000,
                &mut TestEntropy(1)
            )
            .unwrap(),
        "the peer's edit written during the block"
    );
    let reaction = DmHistoryReaction {
        target: delivery(71),
        reaction_delivery_id: delivery(91),
        reactor: peer,
        emoji: ChannelReactionEmoji::new("👍".to_owned()).unwrap(),
        present: true,
        reacted_at_ms: DURING,
        ext: Default::default(),
    };
    assert!(
        !archive
            .admit_copied_reaction(
                &device,
                account,
                peer,
                &reaction,
                20_000,
                &mut TestEntropy(2)
            )
            .unwrap(),
        "the peer's reaction written during the block"
    );
    assert!(
        !copied_delete(&store, account, peer, delivery(71), DURING),
        "the peer's delete written during the block"
    );
    // A delete of a DM this device does not hold yet: whose it is shows once the DM arrives.
    copied_delete(&store, account, peer, delivery(74), DURING);
    let late = copied(
        &store,
        &device,
        account,
        peer,
        74,
        800_000,
        LocalMessageDirection::Incoming,
    );
    assert!(
        matches!(late, MessageArchiveInsertOutcome::Inserted { .. }),
        "the peer's delete written during the block keeps no DM out: {late:?}"
    );

    let shown = |now_ms: u64| {
        let page = archive.page_at(account, peer, None, 10, now_ms).unwrap();
        let mut texts: Vec<(u64, Option<String>)> = page
            .messages
            .iter()
            .map(|message| {
                let edit = page
                    .edits
                    .iter()
                    .find(|edit| edit.target == message.delivery_id)
                    .map(|_| "edited".to_owned());
                (message.created_at_ms(), edit)
            })
            .collect();
        texts.reverse();
        texts
    };
    assert_eq!(
        shown(2_000_000),
        [(800_000, None), (900_000, None), (DURING, None)]
    );
    assert!(
        archive
            .admit_copied_edit(
                &device,
                account,
                peer,
                &edit_at(71, UNBLOCKED_AT + 1_000),
                20_000,
                &mut TestEntropy(3)
            )
            .unwrap(),
        "the peer's edit written after the unblock applies"
    );
    assert_eq!(
        shown(2_000_000),
        [
            (800_000, None),
            (900_000, Some("edited".to_owned())),
            (DURING, None)
        ]
    );
}
