//! Canonical local shape fixtures; these do not claim verified packet signatures.

use super::*;
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    ids::{EncryptionKeyId, ManifestId, PacketId},
    mailbox::{
        authority::{AuthorityLocator, AuthorityRoute, OfflineAuthority},
        ids::GrantId,
        service::StoreIntroduction,
        ticket::DeviceCertificate,
    },
    packet::{PacketEnvelope, RecipientKeySlot, derive_packet_id},
    wire::{
        ContentType, Ed25519Signature, HpkeEncapsulation, KeyWrapSuite, PacketKind, PacketNonce,
        PayloadClass, WireVersion, WrappedKeyCiphertext,
    },
};

pub(crate) fn packet(own: bool) -> PacketEnvelope {
    let account = AccountId::from_bytes([1; 32]);
    let mut packet = PacketEnvelope {
        version: WireVersion::new(),
        delivery_id: DeliveryId::from_bytes([5; 16]),
        delivery_revision: 0,
        from_account: account,
        from_device: DeviceId::from_bytes([3; 32]),
        from_device_generation: 1,
        to_account: if own {
            account
        } else {
            AccountId::from_bytes([2; 32])
        },
        packet_seq: 1,
        nonce: PacketNonce::from_bytes([6; 24]),
        created_at_ms: 1000,
        expires_at_ms: None,
        sender_manifest_id: ManifestId::from_bytes([7; 32]),
        recipient_manifest_id: ManifestId::from_bytes([8; 32]),
        kind: PacketKind::GENERIC,
        content_type: ContentType::new(
            hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned(),
        )
        .unwrap(),
        schema_version: 1,
        payload_class: PayloadClass::INLINE,
        key_wrap_suite: KeyWrapSuite::default(),
        aad_ext: Default::default(),
        recipient_key_slots: BoundedVec::new(vec![RecipientKeySlot {
            target_device: DeviceId::from_bytes([4; 32]),
            target_device_generation: 1,
            encryption_key_id: EncryptionKeyId::from_bytes([9; 32]),
            hpke_enc: HpkeEncapsulation::from_bytes([10; 32]),
            wrapped_key_ciphertext: WrappedKeyCiphertext::from_bytes([11; 48]),
        }])
        .unwrap(),
        ciphertext: BoundedBytes::new(vec![12; 16]).unwrap(),
        packet_id: PacketId::from_bytes([13; 32]),
        device_signature: Ed25519Signature::from_bytes([0; 64]),
    };
    packet.packet_id = derive_packet_id(&packet.packet_id_body()).unwrap();
    packet
}

pub(crate) fn ticket(store: u8, own: bool, retention_seconds: u32) -> StoreTicket {
    let key = hub_crypto::mailbox::MailboxRecipientKey::from_ikm([store; 32].into());
    StoreTicket {
        store_id: StoreId::from_bytes([store; 16]),
        grant_id: GrantId::from_bytes([if own { 0 } else { store }; 16]),
        grant_revision: 1,
        write_seed: [3; 32],
        outer_key: key.public_key().into_bytes(),
        epoch: 1,
        copy_key: [4; 32],
        retention_seconds,
        ext: Default::default(),
    }
}

pub(crate) fn authority(artifact: &[u8]) -> CanonicalBytes<OfflineAuthority, 3896> {
    let intro = StoreIntroduction {
        store_id: StoreId::from_bytes([1; 16]),
        endpoint: [4; 32],
        service_key: [5; 32],
        relay_hint: BoundedBytes::new(vec![]).unwrap(),
        expires_at: 999999,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    let route = AuthorityRoute {
        store: CanonicalBytes::from_value(&intro).unwrap(),
        record_id: [6; 32],
        read_grant: GrantId::from_bytes([7; 16]),
        read_seed: [8; 32],
        ext: Default::default(),
    };
    let locator = AuthorityLocator {
        manifest_id: [7; 32],
        revision: 1,
        plaintext_hash: [9; 32],
        seal_key: [8; 32],
        routes: BoundedVec::new(vec![CanonicalBytes::from_value(&route).unwrap()]).unwrap(),
        ext: Default::default(),
    };
    let cert = DeviceCertificate {
        device_id: DeviceId::from_bytes([3; 32]),
        device_generation: 1,
        signing_key: [2; 32],
        encryption_key: [3; 32],
        pending: false,
        authorization_id: [4; 32],
        root_signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    CanonicalBytes::from_value(&OfflineAuthority {
        certificate: CanonicalBytes::from_value(&cert).unwrap(),
        account: CanonicalBytes::from_value(&locator).unwrap(),
        activation: None,
        artifact_hash: *blake3::hash(artifact).as_bytes(),
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    })
    .unwrap()
}

pub(crate) fn frozen(store: &crate::Store, own: bool) -> (SendKey, ClientSendRow, FrozenSend) {
    let packet = packet(own);
    let draft = if own {
        CompactSend::own_history(&packet, DeliveryId::from_bytes([15; 16]), 1, [16; 32]).unwrap()
    } else {
        CompactSend::packet(
            &packet,
            PacketSendOptions {
                intent_seed: [16; 32],
                receipts_allowed: true,
            },
        )
        .unwrap()
    };
    let first = store.mailbox().insert_compact_send(&draft).unwrap();
    let row = store
        .mailbox()
        .prepare_send(
            draft.key(),
            first.generation,
            &[ticket(1, own, 86_400), ticket(2, own, 3_600)],
        )
        .unwrap();
    let artifact = encode_canonical_body(&packet).unwrap();
    let frozen = materialize_send(
        &row,
        &artifact,
        Some(authority(&artifact)),
        172_800_000,
        hub_core::mailbox::copy::Wake::NONE,
    )
    .unwrap();
    (draft.key(), row, frozen)
}
