mod support;

use hub_core::{
    dm_history::DmHistoryDelete,
    ids::{AccountId, DeviceId, PacketId},
    packet::derive_packet_id,
    wire::ContentType,
};
use hub_crypto::{DeviceKeyBundle, LocalMessageDirection};
use hub_store::{
    CopiedArchiveMessage, MessageArchiveInsertOutcome, MessageArchiveStoreError, OutboxDelivery,
    OutboxState, OutboxStoreError, Store,
};
use support::outbox::{
    TwoFillEntropy, build_envelope, open_store_with_accepted_contact, recipient, sender,
};

fn pending(store: &Store, marker: u8) -> OutboxDelivery {
    store
        .outbox()
        .enqueue_new(
            sender(),
            recipient(),
            &mut TwoFillEntropy::new(marker, marker + 10),
            |allocation, entropy| {
                let mut envelope = build_envelope(allocation, entropy)?;
                envelope.content_type = ContentType::new(
                    hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned(),
                )
                .unwrap();
                envelope.packet_id = derive_packet_id(&envelope.packet_id_body()).unwrap();
                Ok(envelope)
            },
        )
        .unwrap()
}

fn device() -> DeviceKeyBundle {
    DeviceKeyBundle::generate(1, &mut TwoFillEntropy::new(71, 81)).unwrap()
}

fn archive_copy(
    store: &Store,
    queued: &OutboxDelivery,
    peer: AccountId,
    direction: LocalMessageDirection,
) -> MessageArchiveInsertOutcome {
    store
        .message_archive()
        .admit_copied(
            &device(),
            sender().account_id,
            CopiedArchiveMessage {
                sibling_device_id: DeviceId::from_bytes([91; 32]),
                sibling_device_generation: 1,
                peer_account_id: peer,
                direction,
                delivery_id: queued.envelope.delivery_id,
                packet_id: if direction == LocalMessageDirection::Incoming {
                    PacketId::from_bytes([93; 32])
                } else {
                    queued.envelope.packet_id
                },
                created_at_ms: queued.envelope.created_at_ms,
                content_type: hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                body: &hub_core::direct_message::DirectMessage::encode_text(
                    "original message",
                    None,
                )
                .unwrap(),
            },
            2_000,
            &mut TwoFillEntropy::new(72, 82),
        )
        .unwrap()
}

fn deletion(queued: &OutboxDelivery) -> DmHistoryDelete {
    DmHistoryDelete {
        target: queued.envelope.delivery_id,
        deleted_at_ms: 3_000,
        ext: Default::default(),
    }
}

#[test]
fn copied_delete_atomically_cancels_the_original_pending_delivery_and_survives_reopen() {
    let directory = tempfile::tempdir().unwrap();
    let store =
        open_store_with_accepted_contact(directory.path(), sender().account_id, recipient());
    let queued = pending(&store, 31);
    archive_copy(
        &store,
        &queued,
        recipient(),
        LocalMessageDirection::Outgoing,
    );
    let body = deletion(&queued);
    assert_eq!(
        store
            .message_archive()
            .admit_copied_delete_and_cancel_pending(sender().account_id, recipient(), &body, 3_100,)
            .unwrap(),
        (true, true)
    );
    let head = store.message_archive().history_log().unwrap();
    drop(store);
    let reopened = Store::open(Some(directory.path())).unwrap();
    assert_eq!(
        reopened
            .outbox()
            .status(body.target)
            .unwrap()
            .unwrap()
            .state,
        OutboxState::Cancelled
    );
    assert!(
        reopened
            .outbox()
            .pending_due(u64::MAX, 10)
            .unwrap()
            .is_empty()
    );
    assert!(
        reopened
            .message_archive()
            .message(sender().account_id, body.target)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        reopened
            .message_archive()
            .admit_copied_delete_and_cancel_pending(sender().account_id, recipient(), &body, 3_200,)
            .unwrap(),
        (false, false)
    );
    assert_eq!(reopened.message_archive().history_log().unwrap(), head);
    assert_eq!(
        archive_copy(
            &reopened,
            &queued,
            recipient(),
            LocalMessageDirection::Outgoing
        ),
        MessageArchiveInsertOutcome::Deleted
    );
}

#[test]
fn a_failed_archive_tuple_check_rolls_back_pending_cancellation() {
    let directory = tempfile::tempdir().unwrap();
    let store =
        open_store_with_accepted_contact(directory.path(), sender().account_id, recipient());
    let queued = pending(&store, 32);
    let other_peer = AccountId::from_bytes([55; 32]);
    archive_copy(&store, &queued, other_peer, LocalMessageDirection::Outgoing);
    let body = deletion(&queued);
    let head = store.message_archive().history_log().unwrap();
    // The route passes first, so cancellation is staged before the conflicting archived tuple
    // rejects admission. Dropping that write transaction must preserve both original states.
    assert!(matches!(
            store
                .message_archive()
                .admit_copied_delete_and_cancel_pending(
                    sender().account_id,
                    recipient(),
                    &body,
                    3_100,
                ),
            Err(MessageArchiveStoreError::DeliveryConflict)
        ));
    drop(store);
    let reopened = Store::open(Some(directory.path())).unwrap();
    assert_eq!(
        reopened
            .outbox()
            .status(body.target)
            .unwrap()
            .unwrap()
            .state,
        OutboxState::Pending
    );
    assert_eq!(
        reopened.outbox().pending_due(u64::MAX, 10).unwrap().len(),
        1
    );
    assert_eq!(reopened.message_archive().history_log().unwrap(), head);
    assert_eq!(
        reopened
            .message_archive()
            .message(sender().account_id, body.target)
            .unwrap()
            .unwrap()
            .peer_account_id(),
        other_peer
    );
}

#[test]
fn incoming_delete_and_its_replay_do_not_cancel_a_colliding_own_pending_delivery() {
    let directory = tempfile::tempdir().unwrap();
    let store =
        open_store_with_accepted_contact(directory.path(), sender().account_id, recipient());
    let queued = pending(&store, 33);
    archive_copy(
        &store,
        &queued,
        recipient(),
        LocalMessageDirection::Incoming,
    );
    let body = deletion(&queued);
    assert_eq!(
        store
            .message_archive()
            .admit_copied_delete_and_cancel_pending(sender().account_id, recipient(), &body, 3_100,)
            .unwrap(),
        (true, false)
    );
    let head = store.message_archive().history_log().unwrap();
    drop(store);
    let reopened = Store::open(Some(directory.path())).unwrap();
    assert_eq!(
        reopened
            .message_archive()
            .admit_copied_delete_and_cancel_pending(sender().account_id, recipient(), &body, 3_200,)
            .unwrap(),
        (false, false)
    );
    assert_eq!(reopened.message_archive().history_log().unwrap(), head);
    assert_eq!(
        reopened
            .outbox()
            .status(body.target)
            .unwrap()
            .unwrap()
            .state,
        OutboxState::Pending
    );
    assert_eq!(
        reopened.outbox().pending_due(u64::MAX, 10).unwrap().len(),
        1
    );
}

#[test]
fn terminal_and_wrong_route_deliveries_remain_unchanged_and_partial_old_deletes_can_replay() {
    let directory = tempfile::tempdir().unwrap();
    let store =
        open_store_with_accepted_contact(directory.path(), sender().account_id, recipient());
    let terminal = pending(&store, 34);
    archive_copy(
        &store,
        &terminal,
        recipient(),
        LocalMessageDirection::Outgoing,
    );
    store
        .outbox()
        .cancel(terminal.envelope.delivery_id, 2_100)
        .unwrap();
    let body = deletion(&terminal);
    let head = store.message_archive().history_log().unwrap();
    assert!(
        matches!(store.message_archive().admit_copied_delete_and_cancel_pending(
        sender().account_id, AccountId::from_bytes([56; 32]), &body, 3_100,
    ), Err(MessageArchiveStoreError::Outbox(error)) if matches!(*error, OutboxStoreError::EnvelopeMismatch))
    );
    assert_eq!(store.message_archive().history_log().unwrap(), head);
    assert!(
        store
            .message_archive()
            .message(sender().account_id, body.target)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        store
            .message_archive()
            .admit_copied_delete_and_cancel_pending(sender().account_id, recipient(), &body, 3_200,)
            .unwrap(),
        (true, false)
    );
    assert_eq!(
        store.outbox().status(body.target).unwrap().unwrap().state,
        OutboxState::Cancelled
    );

    let partial = pending(&store, 35);
    archive_copy(
        &store,
        &partial,
        recipient(),
        LocalMessageDirection::Outgoing,
    );
    let body = deletion(&partial);
    store
        .message_archive()
        .admit_copied_delete(sender().account_id, recipient(), &body, 3_300)
        .unwrap();
    let head = store.message_archive().history_log().unwrap();
    assert_eq!(
        store
            .message_archive()
            .admit_copied_delete_and_cancel_pending(sender().account_id, recipient(), &body, 3_400,)
            .unwrap(),
        (false, true)
    );
    assert_eq!(store.message_archive().history_log().unwrap(), head);
    assert_eq!(
        store.outbox().status(body.target).unwrap().unwrap().state,
        OutboxState::Cancelled
    );
}
