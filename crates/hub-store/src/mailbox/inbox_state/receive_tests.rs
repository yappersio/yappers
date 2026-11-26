//! Current-family packets commit history, replay, ACKs and optional signals atomically.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::mailbox::{
    MailboxError,
    receipt_intent::ReceiptPreference,
    test_support::{Entropy, Fixture, evidence},
};
use hub_core::{
    codec::{CanonicalBytes, encode_canonical_body},
    ids::DeliveryId,
    mailbox::{
        inbox::AckDisposition,
        receipt::ReceiptState,
        storage_types::client_receive::{ClientReceiptIntent, ReceiptIntentState},
    },
};
use hub_crypto::DeviceKeyBundle;
mod authority;
mod blocked;
mod capacity;
mod categories;
mod consent;
mod live;
mod placeholders;
mod reads;
mod replay;
mod retry;
mod support;
use support::*;

#[test]
fn ordinary_packet_commit_replay_and_other_store_ack_survive_reopen() {
    let f = Fixture::new();
    let case = PacketCase::new(
        &f,
        41,
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        &hub_core::direct_message::DirectMessage::encode_text(
            "received once",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
    );
    let prepared = f
        .store
        .mailbox()
        .prepare_receive(
            case.input(&f, ReceiveContent::DirectMessage),
            &f.local.device,
            &mut Entropy(121),
        )
        .unwrap();
    let first = f.store.mailbox().commit_receive(prepared).unwrap();
    assert!(first.new_delivery);
    assert!(first.receipt_queued);
    let prepared = f
        .store
        .mailbox()
        .prepare_receive(
            case.input(&f, ReceiveContent::DirectMessage),
            &f.local.device,
            &mut Entropy(122),
        )
        .unwrap();
    let duplicate = f.store.mailbox().commit_receive(prepared).unwrap();
    assert!(!duplicate.new_delivery);
    assert!(!duplicate.receipt_queued);
    for server in Fixture::stores() {
        assert_eq!(
            f.store
                .mailbox()
                .pending_acks(f.local.account(), server, 64)
                .unwrap()
                .len(),
            1
        );
    }
    assert_eq!(
        f.store
            .message_archive()
            .page_at(f.local.account(), f.peer.account(), None, 64, 2000)
            .unwrap()
            .messages
            .len(),
        1
    );
    assert_eq!(
        f.store
            .mailbox()
            .receipt_intent_page(f.local.account(), None, 64)
            .unwrap()
            .entries
            .len(),
        1
    );
    let account = f.local.account();
    let peer = f.peer.account();
    drop(f.store);
    let reopened = crate::Store::open(Some(f.directory.path())).unwrap();
    assert_eq!(
        reopened
            .message_archive()
            .page_at(account, peer, None, 64, 2000)
            .unwrap()
            .messages
            .len(),
        1
    );
    assert_eq!(
        reopened
            .mailbox()
            .pending_acks(account, Fixture::stores()[1], 64)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn disabled_receipts_keep_history_and_custody_without_outward_obligations() {
    let f = Fixture::new();
    f.store
        .mailbox()
        .set_receipt_preference(f.local.account(), ReceiptPreference::Disabled)
        .unwrap();
    let case = PacketCase::new(
        &f,
        42,
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        &hub_core::direct_message::DirectMessage::encode_text(
            "private delivery",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
    );
    for _ in 0..2 {
        let prepared = f
            .store
            .mailbox()
            .prepare_receive(
                case.input(&f, ReceiveContent::DirectMessage),
                &f.local.device,
                &mut Entropy(122),
            )
            .unwrap();
        assert!(
            !f.store
                .mailbox()
                .commit_receive(prepared)
                .unwrap()
                .receipt_queued
        );
    }
    assert!(
        f.store
            .mailbox()
            .receipt_intent_page(f.local.account(), None, 64)
            .unwrap()
            .entries
            .is_empty()
    );
    assert_eq!(
        f.store
            .mailbox()
            .held_disposition(f.local.account(), Fixture::stores()[0], case.header.copy_id)
            .unwrap(),
        Some(AckDisposition::STORED)
    );
    assert_eq!(
        f.store
            .message_archive()
            .page_at(f.local.account(), f.peer.account(), None, 64, 2000)
            .unwrap()
            .messages
            .len(),
        1
    );
}

#[test]
fn a_full_receipt_pool_preserves_history_replay_identity_and_acks_together() {
    let f = Fixture::new();
    let database = f.store.database();
    let write = crate::durable_write(&database).unwrap();
    for id in 1_u128..=u128::from(storage::RECEIPTS.rows) {
        crate::mailbox::receipt_intent::queue_in_write(
            &write,
            &ClientReceiptIntent {
                account: f.local.account(),
                peer: f.peer.account(),
                logical_id: DeliveryId::from_bytes(id.to_be_bytes()),
                revision: 1,
                receipt_state: ReceiptState::DELIVERED,
                device: f.local.device.device_id(),
                generation: 1,
                not_after: 0,
                source_not_after: 500_000,
                not_before_ms: 5000,
                state: ReceiptIntentState::OWED,
                batch_id: None,
                ext: Default::default(),
            },
        )
        .unwrap();
    }
    write.commit().unwrap();
    let case = PacketCase::new(
        &f,
        43,
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        &hub_core::direct_message::DirectMessage::encode_text(
            "must remain remote",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
    );
    let prepared = f
        .store
        .mailbox()
        .prepare_receive(
            case.input(&f, ReceiveContent::DirectMessage),
            &f.local.device,
            &mut Entropy(123),
        )
        .unwrap();
    let outcome = f.store.mailbox().commit_receive(prepared).unwrap();
    assert!(outcome.new_delivery);
    assert!(!outcome.receipt_queued);
    assert_eq!(
        f.store
            .message_archive()
            .page_at(f.local.account(), f.peer.account(), None, 64, 2000)
            .unwrap()
            .messages
            .len(),
        1
    );
    assert!(
        f.store
            .inbox()
            .lookup_receipt(case.packet.packet_id)
            .unwrap()
            .is_some()
    );
    for server in Fixture::stores() {
        assert_eq!(
            f.store
                .mailbox()
                .pending_acks(f.local.account(), server, 64)
                .unwrap()
                .len(),
            1
        );
    }
}

#[test]
fn absent_target_gets_not_addressed_but_present_unavailable_key_gets_no_ack() {
    let f = Fixture::new();
    let target = f
        .local
        .manifest()
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| entry.device_id == f.sibling.device_id())
        .unwrap();
    let packet = hub_crypto::encrypt_mailbox_packet_for_devices(
        &f.peer.device,
        f.peer.manifest(),
        f.local.manifest(),
        std::slice::from_ref(target),
        metadata(44, hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE),
        hub_core::wire::PacketNonce::from_bytes([4; 24]),
        &hub_core::direct_message::DirectMessage::encode_text(
            "sibling only",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
        &mut Entropy(124),
    )
    .unwrap();
    let absent = PacketCase::from_packet(&f, packet);
    let prepared = f
        .store
        .mailbox()
        .prepare_receive(
            absent.input(&f, ReceiveContent::DirectMessage),
            &f.local.device,
            &mut Entropy(125),
        )
        .unwrap();
    let result = f.store.mailbox().commit_receive(prepared).unwrap();
    assert!(result.catchup_pending);
    assert!(!result.receipt_queued);
    assert_eq!(
        f.store
            .mailbox()
            .held_disposition(
                f.local.account(),
                Fixture::stores()[0],
                absent.header.copy_id
            )
            .unwrap(),
        Some(AckDisposition::NOT_ADDRESSED)
    );
    let other = DeviceKeyBundle::generate(1, &mut Entropy(126)).unwrap();
    let mut manifest = f.local.manifest().clone();
    let mut active = manifest.id_body.active_devices.as_slice().to_vec();
    active
        .iter_mut()
        .find(|entry| entry.device_id == f.local.device.device_id())
        .unwrap()
        .encryption_public_key = other.encryption_key().public_key();
    manifest.id_body.active_devices = hub_core::manifest::ActiveDevices::new(active).unwrap();
    manifest.manifest_id = hub_core::manifest::derive_manifest_id(&manifest.id_body).unwrap();
    let packet = hub_crypto::encrypt_mailbox_packet(
        &f.peer.device,
        f.peer.manifest(),
        &manifest,
        metadata(45, hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE),
        &hub_core::direct_message::DirectMessage::encode_text(
            "retained key needed",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
        &mut Entropy(127),
    )
    .unwrap();
    let missing = PacketCase::from_packet(&f, packet);
    assert!(matches!(
        f.store.mailbox().prepare_receive(
            missing.input(&f, ReceiveContent::DirectMessage),
            &f.local.device,
            &mut Entropy(128)
        ),
        Err(MailboxError::Crypto(
            hub_crypto::CryptoError::RecipientSlotNotFound
        ))
    ));
    assert!(
        f.store
            .mailbox()
            .held_disposition(
                f.local.account(),
                Fixture::stores()[0],
                missing.header.copy_id
            )
            .unwrap()
            .is_none()
    );
}

#[test]
fn decrypted_future_content_parks_exact_packet_and_allows_a_stored_ack() {
    let f = Fixture::new();
    let case = PacketCase::new(
        &f,
        48,
        "application/vnd.hub.direct-message.future",
        b"opaque future plaintext",
    );
    let prepared = f
        .store
        .mailbox()
        .prepare_receive(
            case.input(&f, ReceiveContent::UnknownContent),
            &f.local.device,
            &mut Entropy(136),
        )
        .unwrap();
    let result = f.store.mailbox().commit_receive(prepared).unwrap();
    assert!(result.new_delivery);
    assert!(result.receipt_queued);
    let parked = f
        .store
        .parked_unknown(
            crate::ParkedUnknownCategory::MailboxContent,
            f.peer.account(),
        )
        .unwrap();
    assert_eq!(parked.len(), 1);
    let proof: hub_core::mailbox::storage_types::client_parked::ClientParkedMailbox =
        hub_core::codec::decode_canonical_body(&parked[0].bytes).unwrap();
    assert_eq!(proof.inner.as_slice(), case.inner.exact_bytes());
    assert_eq!(
        proof.header.as_bytes(),
        encode_canonical_body(&case.header).unwrap()
    );
    assert_eq!(
        f.store
            .mailbox()
            .held_disposition(f.local.account(), Fixture::stores()[0], case.header.copy_id)
            .unwrap(),
        Some(AckDisposition::STORED)
    );
}
