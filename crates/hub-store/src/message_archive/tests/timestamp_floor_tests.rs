use super::super::{CopiedArchiveMessage, MessageArchiveHistoryEntry, keys::conversation_key};
use super::*;
use hub_core::{dm_history::DmHistoryDelete, limits::ALLOWED_CLOCK_SKEW_MS};

#[expect(
    clippy::too_many_arguments,
    reason = "The copied-history fixture independently selects author, direction, marker, creation and admission time."
)]
fn copied(
    store: &Store,
    device: &DeviceKeyBundle,
    account: AccountId,
    peer: AccountId,
    marker: u8,
    created: u64,
    admitted: u64,
    direction: LocalMessageDirection,
) -> MessageArchiveInsertOutcome {
    store
        .message_archive()
        .admit_copied(
            device,
            account,
            CopiedArchiveMessage {
                sibling_device_id: DeviceId::from_bytes([94; 32]),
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
                created_at_ms: created,
                content_type: hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                body: &salted(
                    bound_id(
                        if direction == LocalMessageDirection::Outgoing {
                            account
                        } else {
                            peer
                        },
                        marker,
                    ),
                    hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                    &text_body("clock bounded"),
                ),
            },
            admitted,
            &mut TestEntropy(marker),
        )
        .unwrap()
}

#[test]
fn future_message_cannot_poison_local_clear_or_drop_fresh_own_sends() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(181);
    let (account, peer) = (test_account(181), test_account(182));
    copied(
        &store,
        &device,
        account,
        peer,
        1,
        u64::MAX,
        1_000,
        LocalMessageDirection::Incoming,
    );
    store
        .message_archive()
        .mark_read_through_with_outcome_at(account, peer, 1, 1_000, false)
        .unwrap();
    assert_eq!(
        store
            .message_archive()
            .page_at(account, peer, None, 10, 1_000)
            .unwrap()
            .read_through_created_at_ms,
        Some(1_000 + ALLOWED_CLOCK_SKEW_MS)
    );
    assert_eq!(
        store
            .message_archive()
            .clear_conversation_with_outcome_at(account, peer, 1_000,)
            .unwrap(),
        (1, true)
    );
    let entries = store
        .message_archive()
        .history_page_at(account, 0, 64, usize::MAX, 1_000)
        .unwrap()
        .entries;
    assert!(
        entries
            .iter()
            .all(|entry| matches!(entry, MessageArchiveHistoryEntry::Read { .. }))
    );
    for (marker, created) in [(2, 1_000), (3, 999)] {
        let mut outgoing = envelope(
            &device,
            account,
            peer,
            LocalMessageDirection::Outgoing,
            marker,
        );
        outgoing.created_at_ms = created;
        refresh_packet_id(&mut outgoing);
        assert!(matches!(
            insert(
                &store,
                &device,
                account,
                LocalMessageDirection::Outgoing,
                &outgoing,
                &text_body("new own send"),
                1_001 + u64::from(marker)
            )
            .unwrap(),
            MessageArchiveInsertOutcome::Inserted { .. }
        ));
    }
    assert_eq!(
        copied(
            &store,
            &device,
            account,
            peer,
            4,
            999,
            1_010,
            LocalMessageDirection::Outgoing
        ),
        MessageArchiveInsertOutcome::Deleted
    );
    let target = bound_id(account, 5);
    store
        .message_archive()
        .admit_copied_delete(
            account,
            peer,
            &DmHistoryDelete {
                target,
                direction: hub_core::wire::ActivityDirection::SENT,
                deleted_at_ms: 1_020,
                ext: Default::default(),
            },
            1_020,
        )
        .unwrap();
    let mut outgoing = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 5);
    outgoing.created_at_ms = 999;
    refresh_packet_id(&mut outgoing);
    assert_eq!(
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &outgoing,
            &text_body("explicitly tombstoned"),
            1_021
        )
        .unwrap(),
        MessageArchiveInsertOutcome::Deleted
    );
}

#[test]
fn imported_clock_bounds_and_floors_past_a_clock_rollback_are_tolerated() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(183);
    let (account, peer) = (test_account(183), test_account(184));
    let archive = store.message_archive();
    archive
        .apply_copied_read_at(account, peer, u64::MAX, 1_000)
        .unwrap();

    assert_eq!(
        archive
            .page_at(account, peer, None, 10, 1_000)
            .unwrap()
            .read_through_created_at_ms,
        Some(1_000 + ALLOWED_CLOCK_SKEW_MS)
    );
    // Floors imported while this device's clock read far ahead stay past it once the
    // clock is set back.
    let ahead = 1_000_000_000;
    archive
        .apply_copied_read_at(account, peer, u64::MAX, ahead)
        .unwrap();
    // A persisted device-local floor written before the clock correction.
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::MESSAGE_ARCHIVE_CLEAR_THROUGH_MS)
        .unwrap()
        .insert(
            conversation_key(account, peer).as_slice(),
            ahead + ALLOWED_CLOCK_SKEW_MS,
        )
        .unwrap();
    write.commit().unwrap();
    let key = conversation_key(account, peer);
    let read = store.database().begin_read().unwrap();
    for table in [
        schema::MESSAGE_ARCHIVE_READ_THROUGH_MS,
        schema::MESSAGE_ARCHIVE_CLEAR_THROUGH_MS,
    ] {
        assert_eq!(
            read.open_table(table)
                .unwrap()
                .get(key.as_slice())
                .unwrap()
                .map(|value| value.value()),
            Some(ahead + ALLOWED_CLOCK_SKEW_MS)
        );
    }
    drop(read);
    super::super::audit::audit(&store.database()).unwrap();
    assert_eq!(
        archive
            .page_at(account, peer, None, 10, 1_000)
            .unwrap()
            .read_through_created_at_ms,
        None
    );
    // DH-3: the read marker past this clock still goes to the siblings, clamped to it,
    // instead of being skipped by a cursor that then never returns to it.
    let entries = archive
        .history_page_at(account, 0, 64, usize::MAX, 1_000)
        .unwrap()
        .entries;
    assert!(entries.iter().all(|entry| matches!(
        entry,
        crate::MessageArchiveHistoryEntry::Read {
            through_created_at_ms,
            ..
        } if *through_created_at_ms == 1_000 + ALLOWED_CLOCK_SKEW_MS
    )));
    assert!(!entries.is_empty());
    assert!(matches!(
        copied(
            &store,
            &device,
            account,
            peer,
            1,
            1_100,
            1_100,
            LocalMessageDirection::Outgoing
        ),
        MessageArchiveInsertOutcome::Inserted { .. }
    ));
    archive
        .apply_copied_read_at(account, peer, 900, 1_100)
        .unwrap();
    assert_eq!(
        archive
            .page_at(account, peer, None, 10, 1_100)
            .unwrap()
            .read_through_created_at_ms,
        Some(900)
    );
    let floor = store
        .database()
        .begin_read()
        .unwrap()
        .open_table(schema::MESSAGE_ARCHIVE_CLEAR_THROUGH_MS)
        .unwrap()
        .get(key.as_slice())
        .unwrap()
        .map(|value| value.value());
    assert_eq!(floor, None);
    super::super::audit::audit(&store.database()).unwrap();
}
