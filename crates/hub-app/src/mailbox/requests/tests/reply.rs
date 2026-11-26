//! A real offline packet uses the receiver-installed reply ticket and exact current manifests.

use super::*;
use hub_core::{
    bounded::BoundedVec,
    codec::{CanonicalBytes, encode_canonical_body},
    ids::DeliveryId,
    mailbox::{
        authority::{AuthorityLocator, OfflineAuthority},
        copy::{Copy, Wake},
        ticket::DeviceCertificate,
    },
    wire::{ContentType, PacketKind, PayloadClass},
};
use hub_crypto::{DeviceKeyBundle, PacketMetadata};
use hub_store::mailbox::send_intent::{CompactSend, PacketSendOptions, materialize_send};

pub(super) const MESSAGE: &str = "A real encrypted reply, delivered while every peer is offline";
pub(super) fn compose(
    store: &hub_store::Store,
    recipient: hub_core::ids::AccountId,
    device: &DeviceKeyBundle,
    certificate: &DeviceCertificate,
    own: &hub_core::manifest::DeviceManifest,
    mut pinned: AuthorityLocator,
    source: &crate::mailbox::acquisition::tests::fixture::Source,
) -> (DeliveryId, CanonicalBytes<Copy, 278762>) {
    let sender = own.id_body.account_id;
    let current = store
        .mailbox()
        .load_control_authority(sender, recipient)
        .unwrap()
        .unwrap();
    let ticket = store
        .mailbox()
        .load_ticket(sender, recipient)
        .unwrap()
        .unwrap();
    let delivery = hub_core::direct_message::dm_delivery_id(sender, &[121; 16]);
    let packet = hub_crypto::encrypt_mailbox_packet(
        device,
        own,
        current.manifest().unwrap(),
        PacketMetadata {
            delivery_id: delivery,
            delivery_revision: 0,
            packet_seq: 121,
            created_at_ms: 3000,
            expires_at_ms: Some(500_000),
            kind: PacketKind::GENERIC,
            content_type: ContentType::new(
                hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned(),
            )
            .unwrap(),
            schema_version: 1,
            payload_class: PayloadClass::INLINE,
        },
        &hub_core::direct_message::DirectMessage::encode_text(MESSAGE, None, [121; 16]).unwrap(),
        &mut Entropy(121),
    )
    .unwrap();
    let artifact = encode_canonical_body(&packet).unwrap();
    let head = source.head.decode().unwrap();
    pinned.manifest_id = own.manifest_id.into_bytes();
    pinned.revision = u64::from(own.id_body.generation);
    pinned.plaintext_hash = head.plaintext_hash;
    pinned.routes = BoundedVec::new(
        pinned
            .routes
            .as_slice()
            .iter()
            .filter(|bytes| bytes.decode().unwrap().store.decode().unwrap().store_id == source.id)
            .map(|bytes| {
                let mut route = bytes.decode().unwrap();
                route.record_id = head.record_id;
                CanonicalBytes::from_value(&route).unwrap()
            })
            .collect(),
    )
    .unwrap();
    let proof = device
        .sign_mailbox_offline_authority(
            sender,
            OfflineAuthority {
                certificate: CanonicalBytes::from_value(certificate).unwrap(),
                account: CanonicalBytes::from_value(&pinned).unwrap(),
                activation: None,
                artifact_hash: *blake3::hash(&artifact).as_bytes(),
                signature: hub_core::wire::Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            },
            &artifact,
        )
        .unwrap();
    let compact = CompactSend::packet(
        &packet,
        PacketSendOptions {
            intent_seed: [122; 32],
            receipts_allowed: true,
        },
    )
    .unwrap();
    let row = store.mailbox().insert_compact_send(&compact).unwrap();
    let row = store
        .mailbox()
        .prepare_send(compact.key(), row.generation, &ticket.stores().unwrap())
        .unwrap();
    let frozen = materialize_send(
        &row,
        &artifact,
        Some(CanonicalBytes::from_value(&proof).unwrap()),
        3000,
        Wake::MESSAGE,
    )
    .unwrap();
    store
        .mailbox()
        .freeze_send(compact.key(), row.generation, &frozen)
        .unwrap();
    let copy = store
        .mailbox()
        .sealed_send_copy(compact.key(), Fixture::stores()[0])
        .unwrap();
    assert_eq!(copy.ciphertext.len(), 4096);
    let encoded = CanonicalBytes::from_value(&copy).unwrap();
    // The returned bytes came from the durable frozen intent, not a second seal.
    assert_eq!(
        encoded.as_bytes(),
        CanonicalBytes::<Copy, 278762>::from_value(
            &store
                .mailbox()
                .sealed_send_copy(compact.key(), Fixture::stores()[0])
                .unwrap()
        )
        .unwrap()
        .as_bytes()
    );
    (delivery, encoded)
}
