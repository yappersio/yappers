//! P-MULTI-DEVICE-DM, D4: edits and deletes of archived DMs, in order and out of order.

use hub_core::direct_message::{
    DIRECT_MESSAGE_DELETE_CONTENT_TYPE, DIRECT_MESSAGE_EDIT_CONTENT_TYPE, DirectMessageDelete,
    DirectMessageEdit,
};

use super::super::{
    ArchivedEdit, MessageArchiveHistoryEntry,
    admission::{apply_prepared_direct_message_in_write, prepare_direct_message},
    changes::{ChangeOutcome, MAX_PENDING_CHANGES_PER_CONVERSATION},
};
use super::*;

/// Runs one DM packet through the archive as packet admission does.
fn change(
    store: &Store,
    device: &DeviceKeyBundle,
    account_id: AccountId,
    direction: LocalMessageDirection,
    envelope: &PacketEnvelope,
    plaintext: &[u8],
    admitted_at_ms: u64,
) -> ChangeOutcome {
    let prepared = prepare_direct_message(
        store,
        device,
        account_id,
        direction,
        envelope,
        plaintext,
        admitted_at_ms,
        &mut TestEntropy(91),
    )
    .unwrap();
    let write = store.database().begin_write().unwrap();
    let outcome = apply_prepared_direct_message_in_write(&write, &prepared).unwrap();
    write.commit().unwrap();
    outcome
}

/// A packet of `content_type` delivered as `delivery` at `created_at_ms`.
fn change_envelope(
    device: &DeviceKeyBundle,
    account_id: AccountId,
    peer_account_id: AccountId,
    direction: LocalMessageDirection,
    content_type: &str,
    delivery: [u8; 16],
    created_at_ms: u64,
) -> PacketEnvelope {
    // The helper derives the packet sequence from its marker, which a packet needs nonzero.
    let marker = delivery
        .iter()
        .copied()
        .find(|byte| *byte != 0)
        .unwrap_or(1);
    let mut packet = envelope(device, account_id, peer_account_id, direction, marker);
    packet.content_type = ContentType::new(content_type.to_owned()).unwrap();
    packet.delivery_id = DeliveryId::from_bytes(delivery);
    packet.created_at_ms = created_at_ms;
    refresh_packet_id(&mut packet);
    packet
}

fn edit_body(target: DeliveryId, text: &str) -> Vec<u8> {
    encode_canonical_body(&DirectMessageEdit {
        version: WireVersion::new(),
        target,
        text: DirectMessageText::new(text.to_owned()).unwrap(),
        ext: Default::default(),
    })
    .unwrap()
}

fn delete_body(target: DeliveryId) -> Vec<u8> {
    encode_canonical_body(&DirectMessageDelete {
        version: WireVersion::new(),
        target,
        ext: Default::default(),
    })
    .unwrap()
}

fn open_edit(device: &DeviceKeyBundle, edit: &ArchivedEdit) -> String {
    open_local_message(device, &edit.binding(device).unwrap(), edit.sealed()).unwrap()
}

/// The text each message of the conversation shows, newest first: its newest edit's, else its
/// own.
fn shown(
    store: &Store,
    device: &DeviceKeyBundle,
    account: AccountId,
    peer: AccountId,
) -> Vec<String> {
    let page = store
        .message_archive()
        .page(account, peer, None, 50)
        .unwrap();
    page.messages
        .iter()
        .map(|message| {
            page.edits
                .iter()
                .find(|edit| edit.target() == message.delivery_id())
                .map_or_else(|| open(device, message), |edit| open_edit(device, edit))
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn incoming_edit(
    store: &Store,
    device: &DeviceKeyBundle,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
    delivery: [u8; 16],
    edited_at_ms: u64,
    text: &str,
) -> ChangeOutcome {
    let packet = change_envelope(
        device,
        account,
        peer,
        LocalMessageDirection::Incoming,
        DIRECT_MESSAGE_EDIT_CONTENT_TYPE,
        delivery,
        edited_at_ms,
    );
    change(
        store,
        device,
        account,
        LocalMessageDirection::Incoming,
        &packet,
        &edit_body(target, text),
        edited_at_ms + 1,
    )
}

fn incoming_delete(
    store: &Store,
    device: &DeviceKeyBundle,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
    delivery: [u8; 16],
    deleted_at_ms: u64,
) -> ChangeOutcome {
    let packet = change_envelope(
        device,
        account,
        peer,
        LocalMessageDirection::Incoming,
        DIRECT_MESSAGE_DELETE_CONTENT_TYPE,
        delivery,
        deleted_at_ms,
    );
    change(
        store,
        device,
        account,
        LocalMessageDirection::Incoming,
        &packet,
        &delete_body(target),
        deleted_at_ms + 1,
    )
}

fn receive(
    store: &Store,
    device: &DeviceKeyBundle,
    account: AccountId,
    peer: AccountId,
    marker: u8,
    text: &str,
) -> (MessageArchiveInsertOutcome, DeliveryId) {
    let packet = envelope(
        device,
        account,
        peer,
        LocalMessageDirection::Incoming,
        marker,
    );
    let outcome = insert(
        store,
        device,
        account,
        LocalMessageDirection::Incoming,
        &packet,
        text.as_bytes(),
        20_000 + u64::from(marker),
    )
    .unwrap();
    (outcome, packet.delivery_id)
}

#[test]
fn edit_newest_wins_with_delivery_tie_break() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(130);
    let account = test_account(130);
    let peer = test_account(131);
    let (_, target) = receive(&store, &device, account, peer, 1, "original");

    let edit = |delivery, at, text| {
        incoming_edit(&store, &device, account, peer, target, delivery, at, text)
    };
    assert_eq!(edit([40; 16], 30_000, "first"), ChangeOutcome::Applied);
    assert_eq!(edit([41; 16], 30_005, "second"), ChangeOutcome::Applied);
    assert_eq!(shown(&store, &device, account, peer), ["second"]);
    // An older edit, arriving late, changes nothing.
    assert_eq!(edit([42; 16], 30_001, "stale"), ChangeOutcome::Dropped);
    // At the same time, the greater edit delivery wins.
    assert_eq!(edit([39; 16], 30_005, "lower"), ChangeOutcome::Dropped);
    assert_eq!(edit([43; 16], 30_005, "higher"), ChangeOutcome::Applied);
    assert_eq!(shown(&store, &device, account, peer), ["higher"]);
    let kept = store
        .message_archive()
        .edit(account, target)
        .unwrap()
        .unwrap();
    assert_eq!(kept.edited_at_ms(), 30_005);
    assert_eq!(kept.edit_delivery_id(), DeliveryId::from_bytes([43; 16]));
    crate::message_archive::audit(store.database()).unwrap();
}

#[test]
fn edit_before_original_applies_on_arrival() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(132);
    let account = test_account(132);
    let peer = test_account(133);
    let target = DeliveryId::from_bytes([2; 16]);
    let edit = |delivery, at, text| {
        incoming_edit(&store, &device, account, peer, target, delivery, at, text)
    };
    assert_eq!(edit([50; 16], 30_000, "older"), ChangeOutcome::Pending);
    assert_eq!(edit([51; 16], 30_010, "newest"), ChangeOutcome::Pending);
    crate::message_archive::audit(store.database()).unwrap();

    let (outcome, delivered) = receive(&store, &device, account, peer, 2, "original");
    assert!(matches!(
        outcome,
        MessageArchiveInsertOutcome::Inserted { .. }
    ));
    assert_eq!(delivered, target);
    assert_eq!(shown(&store, &device, account, peer), ["newest"]);
    crate::message_archive::audit(store.database()).unwrap();
}

#[test]
fn edit_by_other_account_is_dropped() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(134);
    let account = test_account(134);
    let peer = test_account(135);
    let own = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 3);
    insert(
        &store,
        &device,
        account,
        LocalMessageDirection::Outgoing,
        &own,
        b"mine",
        20_003,
    )
    .unwrap();
    // The peer may not edit the local account's DM, archived or not yet.
    assert_eq!(
        incoming_edit(
            &store,
            &device,
            account,
            peer,
            own.delivery_id,
            [60; 16],
            30_000,
            "x"
        ),
        ChangeOutcome::Dropped
    );
    let later = DeliveryId::from_bytes([4; 16]);
    assert_eq!(
        incoming_edit(&store, &device, account, peer, later, [61; 16], 30_001, "y"),
        ChangeOutcome::Pending
    );
    let own_later = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 4);
    insert(
        &store,
        &device,
        account,
        LocalMessageDirection::Outgoing,
        &own_later,
        b"mine too",
        20_004,
    )
    .unwrap();
    assert_eq!(shown(&store, &device, account, peer), ["mine too", "mine"]);
    assert_eq!(store.message_archive().edit(account, later).unwrap(), None);
    crate::message_archive::audit(store.database()).unwrap();
}

#[test]
fn own_edit_applies_to_an_own_dm() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(136);
    let account = test_account(136);
    let peer = test_account(137);
    let own = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 5);
    insert(
        &store,
        &device,
        account,
        LocalMessageDirection::Outgoing,
        &own,
        b"tpyo",
        20_005,
    )
    .unwrap();
    let packet = change_envelope(
        &device,
        account,
        peer,
        LocalMessageDirection::Outgoing,
        DIRECT_MESSAGE_EDIT_CONTENT_TYPE,
        [70; 16],
        30_000,
    );
    let outcome = change(
        &store,
        &device,
        account,
        LocalMessageDirection::Outgoing,
        &packet,
        &edit_body(own.delivery_id, "typo"),
        30_001,
    );
    assert_eq!(outcome, ChangeOutcome::Applied);
    assert_eq!(shown(&store, &device, account, peer), ["typo"]);
}

#[test]
fn tombstone_blocks_late_original_and_edit() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(138);
    let account = test_account(138);
    let peer = test_account(139);
    let target = DeliveryId::from_bytes([6; 16]);
    assert_eq!(
        incoming_delete(&store, &device, account, peer, target, [80; 16], 30_000),
        ChangeOutcome::Pending
    );
    let (outcome, _) = receive(&store, &device, account, peer, 6, "gone");
    assert_eq!(outcome, MessageArchiveInsertOutcome::Deleted);
    assert!(shown(&store, &device, account, peer).is_empty());
    // A copy that comes again, and an edit after the delete, change nothing.
    let (again, _) = receive(&store, &device, account, peer, 6, "gone");
    assert_eq!(again, MessageArchiveInsertOutcome::Deleted);
    assert_eq!(
        incoming_edit(
            &store, &device, account, peer, target, [81; 16], 30_010, "back"
        ),
        ChangeOutcome::Dropped
    );
    assert!(shown(&store, &device, account, peer).is_empty());
    let deletes = store
        .message_archive()
        .history_page(account, 0, 64, usize::MAX)
        .unwrap()
        .entries
        .into_iter()
        .filter(|entry| matches!(entry, MessageArchiveHistoryEntry::Delete { .. }))
        .count();
    assert_eq!(deletes, 1);
    crate::message_archive::audit(store.database()).unwrap();
}

#[test]
fn delete_removes_the_dm_and_its_edit() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(140);
    let account = test_account(140);
    let peer = test_account(141);
    let (_, kept) = receive(&store, &device, account, peer, 7, "stays");
    let (_, target) = receive(&store, &device, account, peer, 8, "goes");
    assert_eq!(
        incoming_edit(
            &store, &device, account, peer, target, [90; 16], 30_000, "edited"
        ),
        ChangeOutcome::Applied
    );
    // Only the author deletes: the local account cannot delete the peer's DM.
    let own_delete = change_envelope(
        &device,
        account,
        peer,
        LocalMessageDirection::Outgoing,
        DIRECT_MESSAGE_DELETE_CONTENT_TYPE,
        [91; 16],
        30_005,
    );
    assert_eq!(
        change(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &own_delete,
            &delete_body(target),
            30_006,
        ),
        ChangeOutcome::Dropped
    );
    assert_eq!(
        incoming_delete(&store, &device, account, peer, target, [92; 16], 30_010),
        ChangeOutcome::Applied
    );
    assert_eq!(shown(&store, &device, account, peer), ["stays"]);
    assert_eq!(
        store.message_archive().message(account, target).unwrap(),
        None
    );
    assert_eq!(store.message_archive().edit(account, target).unwrap(), None);
    assert!(
        store
            .message_archive()
            .message(account, kept)
            .unwrap()
            .is_some()
    );
    let usage = store.message_archive().usage(account, peer).unwrap();
    assert_eq!(usage.conversation_messages, 1);
    assert_eq!(usage.total_messages, 1);
    let edits = store
        .message_archive()
        .history_page(account, 0, 64, usize::MAX)
        .unwrap()
        .entries
        .into_iter()
        .filter(|entry| matches!(entry, MessageArchiveHistoryEntry::Edit { .. }))
        .count();
    assert_eq!(edits, 0);
    crate::message_archive::audit(store.database()).unwrap();
}

#[test]
fn pending_changes_keep_the_newest_per_conversation() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(142);
    let account = test_account(142);
    let peer = test_account(143);
    let target = |index: usize| {
        let mut bytes = [0xA0; 16];
        bytes[..8].copy_from_slice(&(index as u64).to_be_bytes());
        DeliveryId::from_bytes(bytes)
    };
    for index in 0..=MAX_PENDING_CHANGES_PER_CONVERSATION {
        let mut delivery = [0xB0; 16];
        delivery[..8].copy_from_slice(&(index as u64).to_be_bytes());
        assert_eq!(
            incoming_delete(
                &store,
                &device,
                account,
                peer,
                target(index),
                delivery,
                30_000 + index as u64 * 2,
            ),
            ChangeOutcome::Pending
        );
    }
    crate::message_archive::audit(store.database()).unwrap();
    let arrive = |index: usize| {
        let mut packet = envelope(&device, account, peer, LocalMessageDirection::Incoming, 9);
        packet.delivery_id = target(index);
        refresh_packet_id(&mut packet);
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Incoming,
            &packet,
            b"late",
            40_000,
        )
        .unwrap()
    };
    // The oldest waiting delete went to keep the bound; the next one still waits.
    assert!(matches!(
        arrive(0),
        MessageArchiveInsertOutcome::Inserted { .. }
    ));
    assert_eq!(arrive(1), MessageArchiveInsertOutcome::Deleted);
}
