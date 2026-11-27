//! A real recipient-device batch advances exact sends, retains future entries and never replies.
use super::*;
use crate::mailbox::{
    inbox_state::{ReceiveContent, ReceiveInput},
    send_intent::{CompactSend, PacketSendOptions, SendKey},
    test_support::{Entropy, Fixture, evidence},
};
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::CanonicalBytes,
    mailbox::{
        copy::{CopyHeader, Inner, InnerKind, SizeClass, Wake},
        ids::GrantId,
        inspect::inspect_inner,
        receipt::{DeviceReceipt, ReceiptEntry},
        storage_types::client_send::DeliveryProgress,
    },
    wire::{ContentType, Ed25519Signature, PacketKind, PayloadClass},
};
use hub_crypto::PacketMetadata;

#[test]
fn receipt_known_entries_progress_while_unknown_entries_are_durably_retained_without_feedback() {
    let f = Fixture::new();
    let mut keys = Vec::new();
    for id in [40, 42] {
        let packet = hub_crypto::encrypt_mailbox_packet(
            &f.local.device,
            f.local.manifest(),
            f.peer.manifest(),
            PacketMetadata {
                delivery_id: DeliveryId::from_bytes([id; 16]),
                delivery_revision: 1,
                packet_seq: u64::from(id),
                created_at_ms: 1000,
                expires_at_ms: None,
                kind: PacketKind::GENERIC,
                content_type: ContentType::new(
                    hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned(),
                )
                .unwrap(),
                schema_version: 1,
                payload_class: PayloadClass::INLINE,
            },
            &hub_core::direct_message::DirectMessage::encode_text(
                "sent",
                None,
                hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
            )
            .unwrap(),
            &mut Entropy(id),
        )
        .unwrap();
        let draft = CompactSend::packet(
            &packet,
            PacketSendOptions {
                intent_seed: [id; 32],
                receipts_allowed: true,
            },
        )
        .unwrap();
        keys.push(draft.key());
        let inserted = f.store.mailbox().insert_compact_send(&draft).unwrap();
        let row = f
            .store
            .mailbox()
            .prepare_send(
                draft.key(),
                inserted.generation,
                &[
                    crate::mailbox::send_intent::tests::fixtures::ticket(1, false, 86400),
                    crate::mailbox::send_intent::tests::fixtures::ticket(2, false, 86400),
                ],
            )
            .unwrap();
        let artifact = encode_canonical_body(&packet).unwrap();
        let proof = evidence(
            f.local.account(),
            &f.local.device,
            &f.local.certificate,
            f.local.manifest(),
            &artifact,
        );
        let frozen = crate::mailbox::send_intent::materialize_send(
            &row,
            &artifact,
            Some(CanonicalBytes::from_value(&proof).unwrap()),
            2000,
            Wake::NONE,
        )
        .unwrap();
        f.store
            .mailbox()
            .freeze_send(draft.key(), row.generation, &frozen)
            .unwrap();
    }
    let mut entries = Vec::new();
    for id in 40..=42 {
        let entry = ReceiptEntry {
            logical_id: DeliveryId::from_bytes([id; 16]),
            revision: 1,
            state: if id == 42 {
                ReceiptState::READ
            } else {
                ReceiptState::DELIVERED
            },
            ext: Default::default(),
        };
        let mut bytes = encode_canonical_body(&entry).unwrap();
        if id == 41 {
            bytes.extend_from_slice(&[3, 3, 1, 77]);
        }
        entries.push(CanonicalBytes::from_bytes_preserving_unknown(bytes).unwrap());
    }
    let receipt = f
        .peer
        .device
        .sign_mailbox_device_receipt(
            &f.peer.certificate,
            DeviceReceipt {
                sender: f.local.account(),
                recipient: f.peer.account(),
                device: f.peer.device.device_id(),
                device_generation: 1,
                entries: BoundedVec::new(entries).unwrap(),
                signature: Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            },
        )
        .unwrap();
    let artifact = encode_canonical_body(&receipt).unwrap();
    let proof = evidence(
        f.peer.account(),
        &f.peer.device,
        &f.peer.certificate,
        f.peer.manifest(),
        &artifact,
    );
    let logical = DeliveryId::from_bytes(
        hub_crypto::mailbox::receipt_logical_id(&receipt.unsigned_bytes().unwrap()).unwrap(),
    );
    let header = CopyHeader {
        copy_id: hub_crypto::mailbox::copy_id(
            &[40; 32],
            Fixture::stores()[0],
            logical.as_bytes(),
            0,
            InnerKind::RECEIPT.code(),
        )
        .unwrap(),
        grant_id: GrantId::from_bytes([3; 16]),
        epoch: 1,
        not_after: 500_000,
        wake: Wake::NONE,
        size_class: SizeClass::KIB_4,
        ext: Default::default(),
    };
    let inner = inspect_inner(
        &encode_canonical_body(&Inner {
            kind: InnerKind::RECEIPT,
            not_after: header.not_after,
            authority: Some(CanonicalBytes::from_value(&proof).unwrap()),
            artifact: BoundedBytes::new(artifact).unwrap(),
            ext: Default::default(),
        })
        .unwrap(),
    )
    .unwrap();
    let copies = Fixture::copy_keys(false);
    let prepared = f
        .store
        .mailbox()
        .prepare_receipt_receive(
            ReceiveInput {
                account: f.local.account(),
                peer: f.peer.account(),
                store: Fixture::stores()[0],
                header: &header,
                inner: &inner,
                copy_keys: &copies,
                now_ms: 2000,
                receipt_delay_ms: 5000,
                content: ReceiveContent::UnknownContent,
            },
            &f.local.device,
        )
        .unwrap();
    let outcome = f.store.mailbox().commit_receipt_receive(prepared).unwrap();
    assert_eq!(f.store.mailbox().send_pool_usage().unwrap().frozen_items, 0);
    for key in &keys {
        assert!(
            f.store
                .mailbox()
                .load_send(*key)
                .unwrap()
                .unwrap()
                .inner
                .is_none()
        );
    }
    assert_eq!(outcome.applied, 2);
    assert!(outcome.retained_unknown);
    assert_eq!(
        f.store
            .mailbox()
            .load_send(keys[0])
            .unwrap()
            .unwrap()
            .row
            .progress,
        DeliveryProgress::DELIVERED
    );
    assert_eq!(
        f.store
            .mailbox()
            .load_send(keys[1])
            .unwrap()
            .unwrap()
            .row
            .progress,
        DeliveryProgress::READ
    );
    assert!(
        f.store
            .mailbox()
            .receipt_intent_page(f.local.account(), None, 64)
            .unwrap()
            .entries
            .is_empty()
    );
    for store in Fixture::stores() {
        assert_eq!(
            f.store
                .mailbox()
                .pending_acks(f.local.account(), store, 64)
                .unwrap()
                .len(),
            1
        );
    }
    let read = f.store.database().begin_read().unwrap();
    let table = read.open_table(schema::MAILBOX_RECEIPT_EVIDENCE).unwrap();
    let key = [f.local.account().as_bytes().as_slice(), logical.as_bytes()].concat();
    let row = table.get(key.as_slice()).unwrap().unwrap();
    let retained: hub_core::mailbox::storage_types::client_receive::ClientReceiptEvidence =
        decode_canonical_body(row.value()).unwrap();
    assert_eq!(
        retained.receipt.as_bytes(),
        encode_canonical_body(&receipt).unwrap()
    );
    assert!(
        f.store
            .mailbox()
            .load_send(SendKey {
                account: f.local.account(),
                logical_id: logical,
                revision: 0,
                kind: InnerKind::RECEIPT
            })
            .unwrap()
            .is_none()
    );
    drop(row);
    drop(table);
    drop(read);
    assert!(
        f.store
            .mailbox()
            .claim_receipt_evidence(f.local.account(), None)
            .unwrap()
            .entries
            .is_empty()
    );
    let mut old = retained;
    old.format_level = 0;
    let database = f.store.database();
    let write = crate::durable_write(&database).unwrap();
    let key = [f.local.account().as_bytes().as_slice(), logical.as_bytes()].concat();
    let previous = write
        .open_table(schema::MAILBOX_RECEIPT_EVIDENCE)
        .unwrap()
        .get(key.as_slice())
        .unwrap()
        .unwrap()
        .value()
        .len();
    let bytes = encode_canonical_body(&old).unwrap();
    storage::charge(
        &write,
        storage::RECEIVE,
        key.len(),
        Some(previous),
        Some(bytes.len()),
    )
    .unwrap();
    write
        .open_table(schema::MAILBOX_RECEIPT_EVIDENCE)
        .unwrap()
        .insert(key.as_slice(), bytes.as_slice())
        .unwrap();
    write.commit().unwrap();
    let mut retry = f
        .store
        .mailbox()
        .claim_receipt_evidence(f.local.account(), None)
        .unwrap();
    assert_eq!(retry.entries.len(), 1);
    assert_eq!(
        retry.entries[0].row().receipt.as_bytes(),
        encode_canonical_body(&receipt).unwrap()
    );
    // Selecting evidence is not interpretation. Actual attempted Unknown replay
    // preserves every byte and suppresses the next same-format attempt.
    let prepared = f
        .store
        .mailbox()
        .prepare_receipt_replay(retry.entries.remove(0), &f.local.device)
        .unwrap();
    assert!(
        f.store
            .mailbox()
            .commit_receipt_replay(prepared)
            .unwrap()
            .retained_unknown
    );
    assert!(
        f.store
            .mailbox()
            .claim_receipt_evidence(f.local.account(), None)
            .unwrap()
            .entries
            .is_empty()
    );
    assert!(
        f.store
            .mailbox()
            .receipt_intent_page(f.local.account(), None, 64)
            .unwrap()
            .entries
            .is_empty()
    );
}
