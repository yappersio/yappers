//! Real accepted encrypted packets model an older content registry without any socket.

use super::*;
use hub_core::{
    bounded::BoundedBytes,
    codec::{CanonicalBytes, encode_canonical_body},
    ids::DeliveryId,
    mailbox::{
        copy::{CopyHeader, Inner, InnerKind, SizeClass, Wake},
        ids::GrantId,
        inspect::inspect_inner,
    },
    wire::{ContentType, PacketKind, PayloadClass},
};
use hub_crypto::PacketMetadata;
use hub_store::mailbox::{
    inbox_state::{ReceiveContent, ReceiveInput},
    test_support::{Entropy, Fixture, evidence, lower_parked_format},
};

pub(super) struct ParkedCase {
    pub(super) key: hub_store::ParkedUnknownKey,
    pub(super) body: Vec<u8>,
    pub(super) inner: Vec<u8>,
    pub(super) header: Vec<u8>,
    pub(super) delivery: DeliveryId,
}

pub(super) fn park(f: &Fixture, id: u8, content_type: &str) -> ParkedCase {
    const TEXT: &str = "accepted encrypted history survives a later decoder";
    let plaintext = if content_type == hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE {
        hub_core::direct_message::DirectMessage::encode_text(TEXT, None, [id; 16]).unwrap()
    } else {
        TEXT.as_bytes().to_vec()
    };
    let packet = hub_crypto::encrypt_mailbox_packet(
        &f.peer.device,
        f.peer.manifest(),
        f.local.manifest(),
        PacketMetadata {
            delivery_id: hub_store::dm_id_fixtures::fixture_delivery(
                f.peer.account(),
                content_type,
                [id; 16],
            ),
            delivery_revision: 1,
            packet_seq: u64::from(id),
            created_at_ms: 1000,
            expires_at_ms: Some(500_000),
            kind: PacketKind::GENERIC,
            content_type: ContentType::new(content_type.to_owned()).unwrap(),
            schema_version: 1,
            payload_class: PayloadClass::INLINE,
        },
        &plaintext,
        &mut Entropy(id),
    )
    .unwrap();
    let artifact = encode_canonical_body(&packet).unwrap();
    let proof = evidence(
        f.peer.account(),
        &f.peer.device,
        &f.peer.certificate,
        f.peer.manifest(),
        &artifact,
    );
    let header = CopyHeader {
        copy_id: hub_crypto::mailbox::copy_id(
            &[40; 32],
            Fixture::stores()[0],
            packet.delivery_id.as_bytes(),
            1,
            InnerKind::PACKET.code(),
        )
        .unwrap(),
        grant_id: GrantId::from_bytes([3; 16]),
        epoch: 1,
        not_after: 500_000,
        wake: Wake::NONE,
        size_class: SizeClass::KIB_4,
        ext: Default::default(),
    };
    let exact_inner = encode_canonical_body(&Inner {
        kind: InnerKind::PACKET,
        not_after: 500_000,
        authority: Some(CanonicalBytes::from_value(&proof).unwrap()),
        artifact: BoundedBytes::new(artifact).unwrap(),
        ext: Default::default(),
    })
    .unwrap();
    let inner = inspect_inner(&exact_inner).unwrap();
    let keys = Fixture::copy_keys(false);
    let prepared = f
        .store
        .mailbox()
        .prepare_receive(
            ReceiveInput {
                account: f.local.account(),
                peer: f.peer.account(),
                store: Fixture::stores()[0],
                header: &header,
                inner: &inner,
                copy_keys: &keys,
                now_ms: 2000 + u64::from(id),
                receipt_delay_ms: 5000,
                content: ReceiveContent::UnknownContent,
            },
            &f.local.device,
            &mut Entropy(id.wrapping_add(50)),
        )
        .unwrap();
    f.store.mailbox().commit_receive(prepared).unwrap();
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
    let original = f
        .store
        .parked_unknown(
            hub_store::ParkedUnknownCategory::MailboxContent,
            f.peer.account(),
        )
        .unwrap()
        .into_iter()
        .find(|row| row.key.item == packet.packet_id.into_bytes())
        .unwrap();
    lower_parked_format(&f.store, &original.key).unwrap();
    ParkedCase {
        key: original.key,
        body: original.bytes,
        inner: exact_inner,
        header: encode_canonical_body(&header).unwrap(),
        delivery: packet.delivery_id,
    }
}

pub(super) fn receipt_bytes(store: &hub_store::Store, account: AccountId) -> Vec<Vec<u8>> {
    store
        .mailbox()
        .receipt_intent_page(account, None, 64)
        .unwrap()
        .entries
        .iter()
        .map(|row| encode_canonical_body(row).unwrap())
        .collect()
}

pub(super) fn no_ack(app: &crate::HubApp, account: AccountId) {
    for source in Fixture::stores() {
        assert!(
            app.store()
                .mailbox()
                .pending_acks(account, source, 64)
                .unwrap()
                .is_empty()
        );
    }
}
