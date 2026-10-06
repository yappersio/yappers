use hub_core::{
    dm_history::{DmHistoryDelete, DmHistoryEdit, DmHistoryEditExt},
    wire::ActivityDirection,
};

use super::super::{CopiedArchiveMessage, MessageArchiveHistoryEntry, keys::conversation_key};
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
    super::super::audit::audit(reopened.database()).unwrap();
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
    super::super::audit::audit(store.database()).unwrap();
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
    super::super::audit::audit(store.database()).unwrap();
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
    super::super::audit::audit(reopened.database()).unwrap();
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
    super::super::audit::audit(store.database()).unwrap();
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
    super::super::audit::audit(reopened.database()).unwrap();
}

#[test]
fn schema_96_upgrade_preserves_archive_bytes_and_adds_legacy_read_watermark() {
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
    assert_eq!(page.read_through_created_at_ms, Some(900));
    assert_eq!(reopened.message_archive().history_log().unwrap().0, log.0);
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
    super::super::audit::audit(reopened.database()).unwrap();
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
    assert!(super::super::audit::audit(store.database()).is_err());
    super::super::repair::repair(&store).unwrap();
    super::super::audit::audit(store.database()).unwrap();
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
