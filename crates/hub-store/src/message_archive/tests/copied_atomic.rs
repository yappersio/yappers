//! Prepared sibling effects share a caller-owned transaction and preserve live dedup.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use super::super::{CopiedArchiveMessage, admission, sibling_changes};
use super::*;
use hub_core::{
    dm_history::{DmHistoryDelete, DmHistoryEdit, DmHistoryEditExt},
    wire::ActivityDirection,
};

fn copied(account: AccountId, peer: AccountId, body: &[u8]) -> CopiedArchiveMessage<'_> {
    let delivery_id = bound_id(account, 31);
    CopiedArchiveMessage {
        sibling_device_id: DeviceId::from_bytes([99; 32]),
        sibling_device_generation: 1,
        peer_account_id: peer,
        direction: LocalMessageDirection::Outgoing,
        delivery_id,
        packet_id: PacketId::from_bytes([31; 32]),
        created_at_ms: 1000,
        content_type: hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        body: Box::leak(
            salted(
                delivery_id,
                hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                body,
            )
            .into_boxed_slice(),
        ),
    }
}
fn edit(account: AccountId) -> DmHistoryEdit {
    DmHistoryEdit {
        target: bound_id(account, 31),
        edit_delivery_id: DeliveryId::from_bytes([32; 16]),
        edit_packet_id: PacketId::from_bytes([32; 32]),
        edited_at_ms: 2000,
        text: DirectMessageText::new("edited sibling body".to_owned()).unwrap(),
        ext: DmHistoryEditExt {
            direction: Some(ActivityDirection::SENT),
            ..Default::default()
        },
    }
}

#[test]
fn copied_message_rolls_back_with_caller_and_live_retry_deduplicates() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let device = test_device(31);
    let account = test_account(31);
    let peer = test_account(32);
    let body = text_body("atomic sibling body");
    let copied = copied(account, peer, &body);
    let prepared = admission::prepare_copied_message(
        &store,
        &device,
        account,
        copied,
        3000,
        crate::message_archive::model::ArchivedMessageOrigin::Delivered,
        &mut TestEntropy(31),
    )
    .unwrap();
    let db = store.database();
    let tx = crate::durable_write(&db).unwrap();
    assert!(matches!(
        admission::apply_copied_message_in_write(&tx, &prepared).unwrap(),
        MessageArchiveInsertOutcome::Inserted { .. }
    ));
    drop(tx);
    assert!(
        store
            .message_archive()
            .message(account, copied.delivery_id)
            .unwrap()
            .is_none()
    );
    let tx = crate::durable_write(&db).unwrap();
    admission::apply_copied_message_in_write(&tx, &prepared).unwrap();
    tx.commit().unwrap();
    assert!(matches!(
        store
            .message_archive()
            .admit_copied(&device, account, copied, 3001, &mut TestEntropy(32))
            .unwrap(),
        MessageArchiveInsertOutcome::AlreadyPresent { .. }
    ));
    assert_eq!(
        store
            .message_archive()
            .usage(account, peer)
            .unwrap()
            .conversation_messages,
        1
    );
}

/// C1: the same text arriving as an authoritative copy after a friend copy replaces the held
/// record under the new packet id and admission time, so the record still opens.
#[test]
fn a_same_text_delivery_replacing_a_friend_copy_keeps_the_record_openable() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let device = test_device(61);
    let account = test_account(61);
    let peer = test_account(62);
    let body = text_body("the same text");
    let friend = CopiedArchiveMessage {
        sibling_device_id: DeviceId::from_bytes([99; 32]),
        sibling_device_generation: 1,
        peer_account_id: peer,
        direction: LocalMessageDirection::Outgoing,
        delivery_id: bound_id(account, 41),
        packet_id: PacketId::from_bytes([41; 32]),
        created_at_ms: 1000,
        content_type: hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        body: &salted(
            bound_id(account, 41),
            hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
            &body,
        ),
    };
    store
        .message_archive()
        .admit_friend_copy(&device, account, friend, 3000, &mut TestEntropy(61))
        .unwrap();
    let real = CopiedArchiveMessage {
        packet_id: PacketId::from_bytes([42; 32]),
        ..friend
    };
    assert!(matches!(
        store
            .message_archive()
            .admit_copied(&device, account, real, 3001, &mut TestEntropy(62))
            .unwrap(),
        MessageArchiveInsertOutcome::Inserted { .. }
    ));
    let message = store
        .message_archive()
        .message(account, friend.delivery_id)
        .unwrap()
        .unwrap();
    assert_eq!(
        message.origin(),
        crate::message_archive::model::ArchivedMessageOrigin::Delivered
    );
    assert_eq!(open(&device, &message), "the same text");
}

/// A friend copy may name a different creation time for the same delivery. The authoritative
/// copy wins it instead of being parked as a conflict and leaving the friend's entry in place.
#[test]
fn an_authoritative_copy_replaces_a_friend_copy_with_another_creation_time() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let device = test_device(65);
    let account = test_account(65);
    let peer = test_account(66);
    let body = text_body("the real text");
    let friend = CopiedArchiveMessage {
        sibling_device_id: DeviceId::from_bytes([99; 32]),
        sibling_device_generation: 1,
        peer_account_id: peer,
        direction: LocalMessageDirection::Outgoing,
        delivery_id: bound_id(account, 45),
        packet_id: PacketId::from_bytes([45; 32]),
        created_at_ms: 1000,
        content_type: hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        body: &salted(
            bound_id(account, 45),
            hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
            &body,
        ),
    };
    store
        .message_archive()
        .admit_friend_copy(&device, account, friend, 3000, &mut TestEntropy(65))
        .unwrap();
    let real = CopiedArchiveMessage {
        packet_id: PacketId::from_bytes([46; 32]),
        created_at_ms: 2000,
        ..friend
    };
    assert!(matches!(
        store
            .message_archive()
            .admit_copied(&device, account, real, 3001, &mut TestEntropy(66))
            .unwrap(),
        MessageArchiveInsertOutcome::Inserted { .. }
    ));
    let message = store
        .message_archive()
        .message(account, friend.delivery_id)
        .unwrap()
        .unwrap();
    assert_eq!(
        message.origin(),
        crate::message_archive::model::ArchivedMessageOrigin::Delivered
    );
    assert_eq!(message.created_at_ms(), 2000);
    assert_eq!(open(&device, &message), "the real text");
    super::super::audit::audit(&store.database()).unwrap();
}

/// M1: a replacement that moves the newest admission forward raises the archive's
/// `last_admitted_at_ms`, so the full archive audit stays valid.
#[test]
fn a_replacement_that_moves_admission_forward_passes_the_archive_audit() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let device = test_device(63);
    let account = test_account(63);
    let peer = test_account(64);
    let friend_body = text_body("friend copy");
    let true_body = salted(
        bound_id(account, 43),
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        &text_body("the true text"),
    );
    let friend = CopiedArchiveMessage {
        sibling_device_id: DeviceId::from_bytes([99; 32]),
        sibling_device_generation: 1,
        peer_account_id: peer,
        direction: LocalMessageDirection::Outgoing,
        delivery_id: bound_id(account, 43),
        packet_id: PacketId::from_bytes([43; 32]),
        created_at_ms: 1000,
        content_type: hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        body: &salted(
            bound_id(account, 43),
            hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
            &friend_body,
        ),
    };
    store
        .message_archive()
        .admit_friend_copy(&device, account, friend, 3000, &mut TestEntropy(63))
        .unwrap();
    let real = CopiedArchiveMessage {
        packet_id: PacketId::from_bytes([44; 32]),
        body: &true_body,
        ..friend
    };
    store
        .message_archive()
        .admit_copied(&device, account, real, 3001, &mut TestEntropy(64))
        .unwrap();
    super::super::audit::audit(&store.database()).unwrap();
}

#[test]
fn copied_edit_compares_replay_rows_before_shared_writer_effect() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let device = test_device(41);
    let account = test_account(41);
    let peer = test_account(42);
    store
        .message_archive()
        .admit_copied(
            &device,
            account,
            copied(account, peer, &text_body("atomic sibling body")),
            3000,
            &mut TestEntropy(41),
        )
        .unwrap();
    let edit = edit(account);
    let prepared = sibling_changes::prepare_copied_edit(
        &store,
        &device,
        account,
        peer,
        &edit,
        3001,
        &mut TestEntropy(42),
    )
    .unwrap();
    assert!(
        store
            .message_archive()
            .admit_copied_edit(&device, account, peer, &edit, 3002, &mut TestEntropy(43))
            .unwrap()
    );
    let db = store.database();
    let tx = crate::durable_write(&db).unwrap();
    assert!(matches!(
        sibling_changes::apply_copied_edit_in_write(&tx, &prepared),
        Err(MessageArchiveStoreError::PreparedStateChanged)
    ));
    drop(tx);
    assert!(
        !store
            .message_archive()
            .admit_copied_edit(&device, account, peer, &edit, 3003, &mut TestEntropy(44))
            .unwrap()
    );
}

#[test]
fn copied_edit_of_deleted_original_keeps_the_existing_idempotent_result() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let device = test_device(51);
    let account = test_account(51);
    let peer = test_account(52);
    let delete = DmHistoryDelete {
        target: bound_id(account, 31),
        direction: hub_core::wire::ActivityDirection::SENT,
        deleted_at_ms: 3000,
        ext: Default::default(),
    };
    assert!(
        store
            .message_archive()
            .admit_copied_delete(account, peer, &delete, 4000)
            .unwrap()
    );
    let mut edit = edit(account);
    edit.ext.direction = None;
    assert!(
        !store
            .message_archive()
            .admit_copied_edit(&device, account, peer, &edit, 4001, &mut TestEntropy(51))
            .unwrap()
    );
    assert!(matches!(
        store.message_archive().admit_copied_edit(
            &device,
            account,
            test_account(53),
            &edit,
            4001,
            &mut TestEntropy(52)
        ),
        Err(MessageArchiveStoreError::DeliveryConflict)
    ));
}
