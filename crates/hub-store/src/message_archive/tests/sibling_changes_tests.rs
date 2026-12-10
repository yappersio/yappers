use hub_core::{
    dm_history::{DmHistoryDelete, DmHistoryEdit, DmHistoryEditExt},
    wire::ActivityDirection,
};

use super::super::{
    CopiedArchiveMessage, MessageArchiveHistoryEntry, sibling_changes::COPIED_TOMBSTONE_WINDOW,
};
use super::*;
#[path = "learned_blocks_tests.rs"]
mod learned_blocks;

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
                delivery_id: bound_id(
                    if direction == LocalMessageDirection::Outgoing {
                        account
                    } else {
                        peer
                    },
                    marker,
                ),
                packet_id: PacketId::from_bytes([marker; 32]),
                created_at_ms,
                content_type: hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                body: &resalted(
                    hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                    &text_body("copied text"),
                    fixture_salt(marker),
                ),
            },
            10_000 + u64::from(marker),
            &mut TestEntropy(marker),
        )
        .unwrap()
}

fn edit(author: AccountId, target: u8, direction: Option<ActivityDirection>) -> DmHistoryEdit {
    DmHistoryEdit {
        target: bound_id(author, target),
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
                direction: fixture_side(peer, target),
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
fn copied_reads_are_monotonic_and_apply_to_late_backfill_after_restart() {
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
        vec![bound_id(peer, 1)]
    );
    assert!(archive.apply_copied_read(account, peer, 600).unwrap());
    drop(store);
    let reopened = Store::open(Some(directory.path())).unwrap();
    assert!(matches!(
        copied(
            &reopened,
            &device,
            account,
            peer,
            3,
            400,
            LocalMessageDirection::Incoming
        ),
        MessageArchiveInsertOutcome::Inserted { .. }
    ));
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
    let legacy = edit(peer, 1, None);
    assert!(matches!(
        archive.admit_copied_edit(&device, account, peer, &legacy, 3_000, &mut TestEntropy(1)),
        Err(MessageArchiveStoreError::CopiedEditNeedsOriginal)
    ));
    let incoming = edit(peer, 1, Some(ActivityDirection::RECEIVED));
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
    let mismatch = edit(peer, 1, Some(ActivityDirection::SENT));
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
        target: bound_id(account, 1),
        direction: hub_core::wire::ActivityDirection::SENT,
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
                &edit(account, 1, Some(ActivityDirection::SENT)),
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
fn bounded_repair_restores_sibling_subject_indexes_without_losing_watermarks_or_tombstones() {
    use super::super::history::{LogSubject, remove_log_subject_in_write};

    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let (account, peer) = (test_account(82), test_account(83));
    let body = DmHistoryDelete {
        target: bound_id(account, 1),
        direction: hub_core::wire::ActivityDirection::SENT,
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
    assert_eq!(entries.len(), 2);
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
    assert!(matches!(
        copied(
            &store,
            &device,
            account,
            peer,
            2,
            700,
            LocalMessageDirection::Incoming
        ),
        MessageArchiveInsertOutcome::Inserted { .. }
    ));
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
            bound_id(target_peer, marker),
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
        bound_id(peer, 2),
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
    let delivery = |marker: u8| bound_id(peer, marker);
    let edit_at = |target: u8, edited_at_ms: u64| DmHistoryEdit {
        edited_at_ms,
        ..edit(peer, target, Some(ActivityDirection::RECEIVED))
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
        emojis: vec![ChannelReactionEmoji::new("👍".to_owned()).unwrap()]
            .try_into()
            .unwrap(),
        revision: 1,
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
                // Copied once it was written: an edit dated past its admission is refused.
                2_000_000,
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

/// F1: a sibling's delete names the side that wrote the deleted message. One of the other
/// side never removes a held message, and its copied tombstone never suppresses the
/// account's own message arriving later; the own side's delete still removes it.
/// Yapp data cleanup: this account deleting its own Yapp DM on another device takes the Yapp's
/// local rows on this one.
#[test]
fn a_sibling_delete_of_an_own_yapp_dm_takes_every_local_yapp_row() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(93);
    let (account, peer) = (test_account(93), test_account(94));
    assert!(matches!(
        copied(
            &store,
            &device,
            account,
            peer,
            1,
            1_000,
            LocalMessageDirection::Outgoing
        ),
        MessageArchiveInsertOutcome::Inserted { .. }
    ));
    let own = bound_id(account, 1);
    let record = seeded_dm_yapp(&store, account, peer, account, own);
    assert!(copied_delete(&store, account, peer, own, 2_500));
    assert_no_yapp_rows(&store, &record);
}

#[test]
fn a_sibling_delete_of_the_other_side_never_removes_or_suppresses_the_own_message() {
    let device = test_device(91);
    let (account, peer) = (test_account(91), test_account(92));
    let own = bound_id(account, 1);
    let peer_side = DmHistoryDelete {
        target: own,
        direction: ActivityDirection::RECEIVED,
        deleted_at_ms: 2_000,
        ext: Default::default(),
    };

    let holding = tempfile::tempdir().unwrap();
    let store = Store::open(Some(holding.path())).unwrap();
    assert!(matches!(
        copied(
            &store,
            &device,
            account,
            peer,
            1,
            1_000,
            LocalMessageDirection::Outgoing
        ),
        MessageArchiveInsertOutcome::Inserted { .. }
    ));
    assert!(
        !store
            .message_archive()
            .admit_copied_delete(account, peer, &peer_side, 3_000)
            .unwrap()
    );
    assert!(
        store
            .message_archive()
            .message(account, own)
            .unwrap()
            .is_some()
    );
    assert!(copied_delete(&store, account, peer, own, 2_500));
    assert!(
        store
            .message_archive()
            .message(account, own)
            .unwrap()
            .is_none()
    );

    let catching_up = tempfile::tempdir().unwrap();
    let store = Store::open(Some(catching_up.path())).unwrap();
    assert!(
        store
            .message_archive()
            .admit_copied_delete(account, peer, &peer_side, 3_000)
            .unwrap()
    );
    let outcome = copied(
        &store,
        &device,
        account,
        peer,
        1,
        1_000,
        LocalMessageDirection::Outgoing,
    );
    assert!(
        matches!(outcome, MessageArchiveInsertOutcome::Inserted { .. }),
        "{outcome:?}"
    );
}
