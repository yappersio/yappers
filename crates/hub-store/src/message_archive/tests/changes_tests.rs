//! P-MULTI-DEVICE-DM, D4: edits and deletes of archived DMs, in order and out of order.

use hub_core::{
    direct_message::{
        DIRECT_MESSAGE_DELETE_CONTENT_TYPE, DIRECT_MESSAGE_EDIT_CONTENT_TYPE, DirectMessageDelete,
        DirectMessageEdit,
    },
    limits::ALLOWED_CLOCK_SKEW_MS,
};

use super::super::{
    ArchivedEdit, MessageArchiveHistoryEntry,
    admission::{apply_prepared_direct_message_in_write, prepare_direct_message},
    changes::{
        ChangeOutcome, DeleteChange, MAX_PENDING_CHANGES_PER_CONVERSATION, apply_delete_in_write,
    },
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
        &salted_for(envelope, plaintext),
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
    packet.delivery_id = fixture_delivery(packet.from_account, content_type, delivery);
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

fn own_delete(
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
        LocalMessageDirection::Outgoing,
        DIRECT_MESSAGE_DELETE_CONTENT_TYPE,
        delivery,
        deleted_at_ms,
    );
    change(
        store,
        device,
        account,
        LocalMessageDirection::Outgoing,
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
        &text_body(text),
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
    crate::message_archive::audit(&store.database()).unwrap();
}

/// The body of an edit of `target` to `text` at `revision` (CLK-A17).
fn edit_body_at_revision(target: DeliveryId, text: &str, revision: u64) -> Vec<u8> {
    encode_canonical_body(&DirectMessageEdit {
        version: WireVersion::new(),
        target,
        text: DirectMessageText::new(text.to_owned()).unwrap(),
        ext: hub_core::direct_message::DirectMessageEditExt {
            revision: Some(revision),
            ..Default::default()
        },
    })
    .unwrap()
}

/// CLK-A17: edits rank by revision first. An own edit signed on a clock running a year ahead
/// loses to the next edit written once the clock is right, and a peer's later revision wins in
/// either arrival order, whatever the times say; signed time breaks ties within one revision.
#[test]
fn a_later_revision_wins_whatever_clock_either_edit_was_signed_on() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(150);
    let account = test_account(150);
    let peer = test_account(151);
    let own = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 9);
    insert(
        &store,
        &device,
        account,
        LocalMessageDirection::Outgoing,
        &own,
        &text_body("tpyo"),
        20_005,
    )
    .unwrap();
    let year_ahead = 30_000 + 365 * 24 * 60 * 60 * 1_000;
    let own_edit = |delivery, at, text, revision| {
        let packet = change_envelope(
            &device,
            account,
            peer,
            LocalMessageDirection::Outgoing,
            DIRECT_MESSAGE_EDIT_CONTENT_TYPE,
            delivery,
            at,
        );
        change(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &packet,
            &edit_body_at_revision(own.delivery_id, text, revision),
            at,
        )
    };
    assert_eq!(
        own_edit([80; 16], year_ahead, "ahead", 1),
        ChangeOutcome::Applied
    );
    assert_eq!(
        own_edit([81; 16], 30_000, "fixed", 2),
        ChangeOutcome::Applied
    );
    let winner = |target| {
        store
            .message_archive()
            .edit(account, target)
            .unwrap()
            .unwrap()
    };
    assert_eq!(open_edit(&device, &winner(own.delivery_id)), "fixed");
    assert_eq!(winner(own.delivery_id).revision(), 2);

    let (_, target) = receive(&store, &device, account, peer, 10, "original");
    let peer_edit = |delivery, at, text, revision| {
        let packet = change_envelope(
            &device,
            account,
            peer,
            LocalMessageDirection::Incoming,
            DIRECT_MESSAGE_EDIT_CONTENT_TYPE,
            delivery,
            at,
        );
        change(
            &store,
            &device,
            account,
            LocalMessageDirection::Incoming,
            &packet,
            &edit_body_at_revision(target, text, revision),
            40_000,
        )
    };
    assert_eq!(
        peer_edit([90; 16], 30_000, "second", 2),
        ChangeOutcome::Applied
    );
    assert_eq!(
        peer_edit([91; 16], 39_000, "first", 1),
        ChangeOutcome::Dropped
    );
    assert_eq!(open_edit(&device, &winner(target)), "second");
    crate::message_archive::audit(&store.database()).unwrap();
}

/// CLK-A17: a stored edit row always holds its revision as a fixed field, revision 0 or not,
/// and reads it back exactly. No row reads as revision 0 for lack of the field.
#[test]
fn an_edit_row_always_holds_its_revision() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(152);
    let account = test_account(152);
    let peer = test_account(153);
    let (_, target) = receive(&store, &device, account, peer, 11, "original");
    let stored = |delivery, at, body: Vec<u8>| {
        let packet = change_envelope(
            &device,
            account,
            peer,
            LocalMessageDirection::Incoming,
            DIRECT_MESSAGE_EDIT_CONTENT_TYPE,
            delivery,
            at,
        );
        assert_eq!(
            change(
                &store,
                &device,
                account,
                LocalMessageDirection::Incoming,
                &packet,
                &body,
                at + 1,
            ),
            ChangeOutcome::Applied
        );
        let edit = store
            .message_archive()
            .edit(account, target)
            .unwrap()
            .unwrap();
        let row = super::super::changes::encode_edit(&edit).unwrap();
        let decoded = super::super::changes::decode_edit(account, target, &row).unwrap();
        assert_eq!(decoded.revision(), edit.revision());
        row.len()
    };
    let without = stored([92; 16], 30_000, edit_body(target, "aaaa"));
    let with = stored([93; 16], 30_001, edit_body_at_revision(target, "bbbb", 7));
    assert_eq!(without, with, "the revision is a fixed field of every row");
}

/// CLK-A17 review: a revision above 2^32 is refused, so an edit pinned at `u64::MAX` never
/// outranks the next honest edit by saturation.
#[test]
fn an_edit_revision_past_its_bound_is_refused() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(154);
    let account = test_account(154);
    let peer = test_account(155);
    let (_, target) = receive(&store, &device, account, peer, 12, "original");
    let packet = |delivery, at| {
        change_envelope(
            &device,
            account,
            peer,
            LocalMessageDirection::Incoming,
            DIRECT_MESSAGE_EDIT_CONTENT_TYPE,
            delivery,
            at,
        )
    };
    let pinned = packet([94; 16], 30_000);
    assert!(matches!(
        prepare_direct_message(
            &store,
            &device,
            account,
            LocalMessageDirection::Incoming,
            &pinned,
            &salted_for(&pinned, &edit_body_at_revision(target, "pinned", u64::MAX)),
            30_001,
            &mut TestEntropy(93),
        ),
        Err(MessageArchiveStoreError::InvalidPlaintext)
    ));
    let honest = packet([95; 16], 30_002);
    assert_eq!(
        change(
            &store,
            &device,
            account,
            LocalMessageDirection::Incoming,
            &honest,
            &edit_body_at_revision(target, "honest", 1),
            30_003,
        ),
        ChangeOutcome::Applied
    );
}

#[test]
fn edit_before_original_applies_on_arrival() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(132);
    let account = test_account(132);
    let peer = test_account(133);
    let target = bound_id(peer, 2);
    let edit = |delivery, at, text| {
        incoming_edit(&store, &device, account, peer, target, delivery, at, text)
    };
    assert_eq!(edit([50; 16], 30_000, "older"), ChangeOutcome::Pending);
    assert_eq!(edit([51; 16], 30_010, "newest"), ChangeOutcome::Pending);
    crate::message_archive::audit(&store.database()).unwrap();

    let (outcome, delivered) = receive(&store, &device, account, peer, 2, "original");
    assert!(matches!(
        outcome,
        MessageArchiveInsertOutcome::Inserted { .. }
    ));
    assert_eq!(delivered, target);
    assert_eq!(shown(&store, &device, account, peer), ["newest"]);
    crate::message_archive::audit(&store.database()).unwrap();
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
        &text_body("mine"),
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
    let later = bound_id(account, 4);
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
        &text_body("mine too"),
        20_004,
    )
    .unwrap();
    assert_eq!(shown(&store, &device, account, peer), ["mine too", "mine"]);
    assert_eq!(store.message_archive().edit(account, later).unwrap(), None);
    crate::message_archive::audit(&store.database()).unwrap();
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
        &text_body("tpyo"),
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

/// A peer's edit dated past this device's clock skew is refused before it is sealed, with the time
/// it comes due: it would win every later edit, and its time would break the page the app decodes.
#[test]
fn edit_dated_past_the_clock_skew_is_refused_until_due() {
    const ADMITTED_AT_MS: u64 = 30_000;
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(138);
    let account = test_account(138);
    let peer = test_account(139);
    let (_, target) = receive(&store, &device, account, peer, 6, "original");
    let prepare = |delivery, edited_at_ms| {
        let packet = change_envelope(
            &device,
            account,
            peer,
            LocalMessageDirection::Incoming,
            DIRECT_MESSAGE_EDIT_CONTENT_TYPE,
            delivery,
            edited_at_ms,
        );
        prepare_direct_message(
            &store,
            &device,
            account,
            LocalMessageDirection::Incoming,
            &packet,
            &salted_for(&packet, &edit_body(target, "edited")),
            ADMITTED_AT_MS,
            &mut TestEntropy(92),
        )
    };
    for edited_at_ms in [ADMITTED_AT_MS + ALLOWED_CLOCK_SKEW_MS + 1, u64::MAX] {
        assert!(matches!(
            prepare([71; 16], edited_at_ms),
            Err(MessageArchiveStoreError::EditNotDue { due_at_ms })
                if due_at_ms == edited_at_ms - ALLOWED_CLOCK_SKEW_MS
        ));
    }
    let at_bound = prepare([72; 16], ADMITTED_AT_MS + ALLOWED_CLOCK_SKEW_MS).unwrap();
    let write = store.database().begin_write().unwrap();
    let outcome = apply_prepared_direct_message_in_write(&write, &at_bound).unwrap();
    write.commit().unwrap();
    assert_eq!(outcome, ChangeOutcome::Applied);
    assert_eq!(shown(&store, &device, account, peer), ["edited"]);
}

#[test]
fn tombstone_blocks_late_original_and_edit() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(138);
    let account = test_account(138);
    let peer = test_account(139);
    let target = bound_id(peer, 6);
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
    crate::message_archive::audit(&store.database()).unwrap();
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
    crate::message_archive::audit(&store.database()).unwrap();
}

/// Yapp data cleanup: a DM that starts a Yapp takes every local row of that Yapp when it goes,
/// whether its author deletes it or this device clears the conversation.
#[test]
fn a_deleted_or_cleared_yapp_dm_takes_every_local_yapp_row() {
    for clear in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let device = test_device(150);
        let account = test_account(150);
        let peer = test_account(151);
        let (_, target) = receive(&store, &device, account, peer, 7, "a Yapp");
        let record = seeded_dm_yapp(&store, account, peer, peer, target);
        assert!(
            store
                .webxdc_state()
                .local_bytes(account, &record)
                .unwrap()
                .total()
                > 0
        );
        if clear {
            store
                .message_archive()
                .clear_conversation(account, peer)
                .unwrap();
        } else {
            assert_eq!(
                incoming_delete(&store, &device, account, peer, target, [93; 16], 30_010),
                ChangeOutcome::Applied
            );
        }
        assert_eq!(
            store.message_archive().message(account, target).unwrap(),
            None
        );
        assert_no_yapp_rows(&store, &record);
    }
}

/// A peer-authored pending delete that leaves the bound must never become this account's own
/// tombstone: the peer cannot delete the account's message, and the account's own devices sync
/// a native `Delete` row as their own delete.
#[test]
fn an_evicted_peer_delete_never_becomes_the_accounts_own_tombstone() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(162);
    let account = test_account(162);
    let peer = test_account(163);
    let own = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 9);
    let target = own.delivery_id;
    // The peer's delete for the account's own message arrives before the message does.
    assert_eq!(
        incoming_delete(&store, &device, account, peer, target, [0xF0; 16], 30_000),
        ChangeOutcome::Pending
    );
    for index in 0..MAX_PENDING_CHANGES_PER_CONVERSATION {
        let mut delivery = [0xF1; 16];
        delivery[..8].copy_from_slice(&(index as u64).to_be_bytes());
        let mut absent = [0xE1; 16];
        absent[..8].copy_from_slice(&(index as u64).to_be_bytes());
        assert_eq!(
            incoming_delete(
                &store,
                &device,
                account,
                peer,
                DeliveryId::from_bytes(absent),
                delivery,
                30_001 + index as u64,
            ),
            ChangeOutcome::Pending
        );
    }
    // The oldest delete, the peer's delete of the account's message, left the bound.
    let deletes = store
        .message_archive()
        .history_page(account, 0, 64, usize::MAX)
        .unwrap()
        .entries
        .into_iter()
        .filter(|entry| matches!(entry, MessageArchiveHistoryEntry::Delete { .. }))
        .count();
    assert_eq!(
        deletes, 0,
        "a peer's delete was written as the account's own history delete"
    );
    let mut packet = own;
    packet.delivery_id = target;
    refresh_packet_id(&mut packet);
    assert_eq!(
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &packet,
            &text_body("the account's own message"),
            40_000,
        )
        .unwrap(),
        MessageArchiveInsertOutcome::Inserted { archive_seq: 1 }
    );
    assert_eq!(
        shown(&store, &device, account, peer),
        ["the account's own message"]
    );
    crate::message_archive::audit(&store.database()).unwrap();
}

/// The pending bound keeps a conversation's newest rows; a delete it drops is never lost.
#[test]
fn pending_changes_keep_the_newest_per_conversation_and_never_lose_a_delete() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(142);
    let account = test_account(142);
    let peer = test_account(143);
    let target = |index: usize| {
        let mut bytes = [0xA0; 16];
        bytes[..8].copy_from_slice(&(index as u64).to_be_bytes());
        bound_id_with_salt(account, bytes)
    };
    for index in 0..=MAX_PENDING_CHANGES_PER_CONVERSATION {
        let mut delivery = [0xB0; 16];
        delivery[..8].copy_from_slice(&(index as u64).to_be_bytes());
        assert_eq!(
            own_delete(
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
    crate::message_archive::audit(&store.database()).unwrap();
    let arrive = |index: usize| {
        let mut packet = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 9);
        packet.delivery_id = target(index);
        refresh_packet_id(&mut packet);
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &packet,
            &text_body("late"),
            40_000,
        )
        .unwrap()
    };
    // HUNT-sync: the oldest waiting delete left the bound as its tombstone, so its DM never
    // shows; the next one still waits as a pending row.
    assert_eq!(arrive(0), MessageArchiveInsertOutcome::Deleted);
    assert_eq!(arrive(1), MessageArchiveInsertOutcome::Deleted);
    crate::message_archive::audit(&store.database()).unwrap();
}

fn table_rows(
    store: &Store,
    table: redb::TableDefinition<'static, &'static [u8], &'static [u8]>,
) -> Vec<crate::OwnedRow> {
    let read = store.database().begin_read().unwrap();
    read.open_table(table)
        .unwrap()
        .iter()
        .unwrap()
        .map(|row| {
            let (key, value) = row.unwrap();
            (key.value().to_vec(), value.value().to_vec())
        })
        .collect()
}

#[test]
fn a_malformed_pending_row_is_quarantined_instead_of_blocking_its_dm() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(152);
    let account = test_account(152);
    let peer = test_account(153);
    let packet = envelope(&device, account, peer, LocalMessageDirection::Incoming, 9);
    let target = packet.delivery_id;
    let edits = [([0xC1; 16], 30_000, "kept"), ([0xC2; 16], 30_002, "lost")];
    for (delivery, edited_at_ms, text) in edits {
        assert_eq!(
            incoming_edit(
                &store,
                &device,
                account,
                peer,
                target,
                delivery,
                edited_at_ms,
                text
            ),
            ChangeOutcome::Pending
        );
    }
    // The second edit's row no longer decodes; its order twin still names the target.
    let damaged = [
        &[1_u8][..],
        account.as_bytes().as_slice(),
        target.as_bytes().as_slice(),
        [0xC2_u8; 16].as_slice(),
    ]
    .concat();
    let write = store.database().begin_write().unwrap();
    {
        let mut pending = write.open_table(schema::MESSAGE_ARCHIVE_PENDING).unwrap();
        let mut value = pending
            .get(damaged.as_slice())
            .unwrap()
            .unwrap()
            .value()
            .to_vec();
        *value.last_mut().unwrap() ^= 1;
        pending
            .insert(damaged.as_slice(), value.as_slice())
            .unwrap();
    }
    write.commit().unwrap();
    let quarantined = table_rows(&store, schema::MESSAGE_ARCHIVE_QUARANTINE).len();
    let outcome = insert(
        &store,
        &device,
        account,
        LocalMessageDirection::Incoming,
        &packet,
        &text_body("original"),
        40_000,
    )
    .unwrap();
    assert!(matches!(
        outcome,
        MessageArchiveInsertOutcome::Inserted { .. }
    ));
    assert_eq!(
        shown(&store, &device, account, peer),
        vec!["kept".to_owned()]
    );
    // The damaged row and its order twin moved to the quarantine, original bytes and all.
    let quarantine = table_rows(&store, schema::MESSAGE_ARCHIVE_QUARANTINE);
    assert_eq!(quarantine.len(), quarantined + 2);
    assert!(quarantine.iter().any(|(_, original)| {
        original
            .windows(damaged.len())
            .any(|window| window == damaged.as_slice())
    }));
    assert!(table_rows(&store, schema::MESSAGE_ARCHIVE_PENDING).is_empty());
    crate::message_archive::audit(&store.database()).unwrap();
}

#[test]
fn a_target_crowded_by_other_conversations_reads_this_conversations_rows() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(154);
    let account = test_account(154);
    let peer = test_account(155);
    let packet = envelope(&device, account, peer, LocalMessageDirection::Incoming, 9);
    let target = packet.delivery_id;
    let delete = |author: AccountId, source: [u8; 16], admitted_at_ms: u64| DeleteChange {
        account_id: account,
        author_account_id: author,
        peer_account_id: author,
        target,
        delete_delivery_id: DeliveryId::from_bytes(source),
        deleted_at_ms: 100,
        admitted_at_ms,
    };
    // Two other conversations put more rows under the target than one conversation may hold.
    let write = store.database().begin_write().unwrap();
    for (other, count) in [
        (
            test_account(156),
            MAX_PENDING_CHANGES_PER_CONVERSATION as u64,
        ),
        (test_account(157), 8),
    ] {
        for index in 1..=count {
            let mut source = [other.as_bytes()[0]; 16];
            source[8..].copy_from_slice(&index.to_be_bytes());
            assert_eq!(
                apply_delete_in_write(&write, &delete(other, source, 10_000 + index)).unwrap(),
                ChangeOutcome::Pending
            );
        }
    }
    assert_eq!(
        apply_delete_in_write(&write, &delete(peer, [0xE0; 16], 20_000)).unwrap(),
        ChangeOutcome::Pending
    );
    write.commit().unwrap();
    let foreign = 2 * (MAX_PENDING_CHANGES_PER_CONVERSATION + 8);
    assert_eq!(
        table_rows(&store, schema::MESSAGE_ARCHIVE_PENDING).len(),
        foreign + 2
    );
    let outcome = insert(
        &store,
        &device,
        account,
        LocalMessageDirection::Incoming,
        &packet,
        &text_body("late"),
        40_000,
    )
    .unwrap();
    assert_eq!(outcome, MessageArchiveInsertOutcome::Deleted);
    // Only this conversation's pair went; the others wait for the pending cleanup.
    assert_eq!(
        table_rows(&store, schema::MESSAGE_ARCHIVE_PENDING).len(),
        foreign
    );
}

/// A1 / F1: a peer that reuses the account's own delivery id is refused, even with the very
/// salt of the account's message, so its delete of that id never reaches the account's
/// message when it arrives.
#[test]
fn a_peer_cannot_take_the_accounts_delivery_id_and_its_delete_never_reaches_the_own_message() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(150);
    let account = test_account(150);
    let peer = test_account(151);
    let own = bound_id(account, 1);
    let mut forged = envelope(&device, account, peer, LocalMessageDirection::Incoming, 1);
    forged.delivery_id = own;
    refresh_packet_id(&mut forged);
    assert!(matches!(
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Incoming,
            &forged,
            &text_body("the peer's message"),
            20_000,
        ),
        Err(MessageArchiveStoreError::DeliveryIdNotBound)
    ));
    assert_eq!(
        incoming_delete(&store, &device, account, peer, own, [90; 16], 30_000),
        ChangeOutcome::Pending
    );
    let real = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 1);
    assert_eq!(real.delivery_id, own);
    assert!(matches!(
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &real,
            &text_body("the account's own message"),
            20_001,
        )
        .unwrap(),
        MessageArchiveInsertOutcome::Inserted { .. }
    ));
    assert_eq!(
        shown(&store, &device, account, peer),
        ["the account's own message"]
    );
    crate::message_archive::audit(&store.database()).unwrap();
}

/// A1: the live packet, the mailbox, a sibling's history and a friend's share all refuse a
/// message whose delivery id is not the one its author's salt commits to, in both directions.
#[test]
fn every_admission_path_refuses_a_delivery_id_its_author_did_not_bind() {
    use super::super::CopiedArchiveMessage;
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(152);
    let account = test_account(152);
    let peer = test_account(153);
    let unbound = DeliveryId::from_bytes([9; 16]);
    for direction in [
        LocalMessageDirection::Outgoing,
        LocalMessageDirection::Incoming,
    ] {
        let mut packet = envelope(&device, account, peer, direction, 9);
        packet.delivery_id = unbound;
        refresh_packet_id(&mut packet);
        let body = text_body("unbound");
        assert!(matches!(
            insert(&store, &device, account, direction, &packet, &body, 20_000),
            Err(MessageArchiveStoreError::DeliveryIdNotBound)
        ));
        assert!(matches!(
            prepare_direct_message(
                &store,
                &device,
                account,
                direction,
                &packet,
                &body,
                20_000,
                &mut TestEntropy(152),
            ),
            Err(MessageArchiveStoreError::DeliveryIdNotBound)
        ));
        let copy = CopiedArchiveMessage {
            sibling_device_id: DeviceId::from_bytes([0x5b; 32]),
            sibling_device_generation: 1,
            peer_account_id: peer,
            direction,
            delivery_id: unbound,
            packet_id: PacketId::from_bytes([9; 32]),
            created_at_ms: 1_000,
            content_type: DIRECT_MESSAGE_CONTENT_TYPE,
            body: &body,
        };
        assert!(matches!(
            store.message_archive().admit_copied(
                &device,
                account,
                copy,
                20_000,
                &mut TestEntropy(153)
            ),
            Err(MessageArchiveStoreError::DeliveryIdNotBound)
        ));
        assert!(matches!(
            store.message_archive().admit_friend_copy(
                &device,
                account,
                copy,
                20_000,
                &mut TestEntropy(154)
            ),
            Err(MessageArchiveStoreError::DeliveryIdNotBound)
        ));
    }
    assert!(
        store
            .message_archive()
            .page(account, peer, None, 10)
            .unwrap()
            .messages
            .is_empty()
    );
}
