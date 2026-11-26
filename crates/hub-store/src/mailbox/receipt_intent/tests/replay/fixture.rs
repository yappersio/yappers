//! Real admitted receipt signatures and portable evidence model an earlier interpretation level.

use super::*;
use crate::mailbox::{
    inbox_state::{ReceiveContent, ReceiveInput},
    send_intent::{CompactSend, PacketSendOptions, SendKey},
    test_support::evidence,
};
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::CanonicalBytes,
    mailbox::{
        copy::{CopyHeader, Inner, InnerKind, SizeClass, Wake},
        ids::GrantId,
        inspect::inspect_inner,
        receipt::{DeviceReceipt, ReceiptEntry},
        storage_types::client_receive::ClientReceiptEvidence,
    },
    wire::{ContentType, Ed25519Signature, PacketKind, PayloadClass},
};
use hub_crypto::PacketMetadata;

pub(super) struct Case {
    pub(super) key: SendKey,
    pub(super) logical: DeliveryId,
    pub(super) evidence: ClientReceiptEvidence,
}
pub(super) fn accepted(f: &Fixture, future: bool) -> Case {
    let packet = hub_crypto::encrypt_mailbox_packet(
        &f.local.device,
        f.local.manifest(),
        f.peer.manifest(),
        PacketMetadata {
            delivery_id: DeliveryId::from_bytes([61; 16]),
            delivery_revision: 1,
            packet_seq: 61,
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
            "original outgoing body",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
        &mut Entropy(161),
    )
    .unwrap();
    let draft = CompactSend::packet(
        &packet,
        PacketSendOptions {
            intent_seed: [61; 32],
            receipts_allowed: true,
        },
    )
    .unwrap();
    let key = draft.key();
    f.store.mailbox().insert_compact_send(&draft).unwrap();
    let entry = ReceiptEntry {
        logical_id: key.logical_id,
        revision: 1,
        state: ReceiptState::READ,
        ext: Default::default(),
    };
    let mut entries = vec![CanonicalBytes::from_value(&entry).unwrap()];
    if future {
        let mut unknown = entry;
        unknown.logical_id = DeliveryId::from_bytes([62; 16]);
        let mut bytes = encode_canonical_body(&unknown).unwrap();
        bytes.extend_from_slice(&[3, 3, 1, 99]);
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
    let authority = CanonicalBytes::from_value(&proof).unwrap();
    let inner = inspect_inner(
        &encode_canonical_body(&Inner {
            kind: InnerKind::RECEIPT,
            not_after: header.not_after,
            authority: Some(authority.clone()),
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
    f.store.mailbox().commit_receipt_receive(prepared).unwrap();
    for source in Fixture::stores() {
        let acks = f
            .store
            .mailbox()
            .pending_acks(f.local.account(), source, 64)
            .unwrap();
        f.store
            .mailbox()
            .acknowledge_entries(f.local.account(), source, &acks)
            .unwrap();
    }
    Case {
        key,
        logical,
        evidence: ClientReceiptEvidence {
            account: f.local.account(),
            peer: f.peer.account(),
            receipt: CanonicalBytes::from_value(&receipt).unwrap(),
            authority,
            not_after: header.not_after,
            format_level: 0,
            ext: Default::default(),
        },
    }
}

pub(super) fn retain_old(f: &Fixture, case: &Case) {
    // The evidence was admitted above with real crypto. Retaining it as an older
    // reader would does not manufacture a new transport proof or a new identity.
    let key = [
        f.local.account().as_bytes().as_slice(),
        case.logical.as_bytes(),
    ]
    .concat();
    let mut bytes = encode_canonical_body(&case.evidence).unwrap();
    bytes.extend_from_slice(&[3, 2, 1, 77]);
    let tx = crate::durable_write(&f.store.database()).unwrap();
    let old = tx
        .open_table(schema::MAILBOX_RECEIPT_EVIDENCE)
        .unwrap()
        .get(key.as_slice())
        .unwrap()
        .map(|v| v.value().len());
    storage::charge(&tx, storage::RECEIVE, key.len(), old, Some(bytes.len())).unwrap();
    tx.open_table(schema::MAILBOX_RECEIPT_EVIDENCE)
        .unwrap()
        .insert(key.as_slice(), bytes.as_slice())
        .unwrap();
    tx.commit().unwrap();
}
pub(super) fn claim(f: &Fixture) -> ClaimedReceiptEvidence {
    f.store
        .mailbox()
        .claim_receipt_evidence(f.local.account(), None)
        .unwrap()
        .entries
        .remove(0)
}
pub(super) fn no_feedback(f: &Fixture) {
    for source in Fixture::stores() {
        assert!(
            f.store
                .mailbox()
                .pending_acks(f.local.account(), source, 64)
                .unwrap()
                .is_empty()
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
}
pub(super) fn evidence_bytes(f: &Fixture, case: &Case) -> Option<Vec<u8>> {
    let read = f.store.database().begin_read().unwrap();
    read.open_table(schema::MAILBOX_RECEIPT_EVIDENCE)
        .unwrap()
        .get(
            [
                f.local.account().as_bytes().as_slice(),
                case.logical.as_bytes(),
            ]
            .concat()
            .as_slice(),
        )
        .unwrap()
        .map(|v| v.value().to_vec())
}
