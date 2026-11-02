//! Known-kind future artifacts authenticate raw bytes against the grant contact.

#![allow(clippy::unwrap_used)]

use super::*;
use hub_core::bounded::BoundedBytes;
use hub_core::bounded::BoundedVec;
use hub_core::codec::CanonicalBytes;
use hub_core::codec::CanonicalWireError;
use hub_core::codec::UnknownPart;
use hub_core::codec::decode_canonical_body;
use hub_core::codec::encode_canonical_body;
use hub_core::ids::AccountId;
use hub_core::ids::DeliveryId;
use hub_core::ids::DeviceId;
use hub_core::ids::EncryptionKeyId;
use hub_core::ids::ManifestId;
use hub_core::ids::PacketId;
use hub_core::mailbox::copy::Inner;
use hub_core::mailbox::copy::InnerKind;
use hub_core::mailbox::receipt::DeviceReceipt;
use hub_core::mailbox::receipt::ReceiptEntry;
use hub_core::mailbox::receipt::ReceiptState;
use hub_core::packet::PacketEnvelope;
use hub_core::packet::RecipientKeySlot;
use hub_core::packet::derive_packet_id;
use hub_core::wire::ContentType;
use hub_core::wire::Ed25519Signature;
use hub_core::wire::HpkeEncapsulation;
use hub_core::wire::KeyWrapSuite;
use hub_core::wire::PacketKind;
use hub_core::wire::PacketNonce;
use hub_core::wire::PayloadClass;
use hub_core::wire::WireVersion;
use hub_core::wire::WrappedKeyCiphertext;

fn receipt(sender: AccountId, recipient: AccountId, device: DeviceId) -> DeviceReceipt {
    DeviceReceipt {
        sender,
        recipient,
        device,
        device_generation: 1,
        entries: BoundedVec::new(vec![
            CanonicalBytes::from_value(&ReceiptEntry {
                logical_id: DeliveryId::from_bytes([1; 16]),
                revision: 1,
                state: ReceiptState::DELIVERED,
                ext: Default::default(),
            })
            .unwrap(),
        ])
        .unwrap(),
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    }
}

fn packet(sender: AccountId, device: DeviceId, recipient: AccountId) -> PacketEnvelope {
    let mut packet = PacketEnvelope {
        version: WireVersion::new(),
        delivery_id: DeliveryId::from_bytes([1; 16]),
        delivery_revision: 1,
        from_account: sender,
        from_device: device,
        from_device_generation: 1,
        to_account: recipient,
        packet_seq: 1,
        nonce: PacketNonce::from_bytes([2; 24]),
        created_at_ms: 1000,
        expires_at_ms: Some(9000),
        sender_manifest_id: ManifestId::from_bytes([3; 32]),
        recipient_manifest_id: ManifestId::from_bytes([4; 32]),
        kind: PacketKind::GENERIC,
        content_type: ContentType::new("application/test".to_owned()).unwrap(),
        schema_version: 1,
        payload_class: PayloadClass::INLINE,
        key_wrap_suite: KeyWrapSuite::new(),
        aad_ext: Default::default(),
        recipient_key_slots: BoundedVec::new(vec![RecipientKeySlot {
            target_device: DeviceId::from_bytes([5; 32]),
            target_device_generation: 1,
            encryption_key_id: EncryptionKeyId::from_bytes([6; 32]),
            hpke_enc: HpkeEncapsulation::from_bytes([7; 32]),
            wrapped_key_ciphertext: WrappedKeyCiphertext::from_bytes([8; 48]),
        }])
        .unwrap(),
        ciphertext: BoundedBytes::new(vec![9; 16]).unwrap(),
        packet_id: PacketId::from_bytes([0; 32]),
        device_signature: Ed25519Signature::from_bytes([0; 64]),
    };
    packet.packet_id = derive_packet_id(&packet.packet_id_body()).unwrap();
    packet
}

fn unknown<T>(value: AuthenticatedArtifact<T>) -> AuthenticatedUnknownArtifact {
    match value {
        AuthenticatedArtifact::Known(_) => None,
        AuthenticatedArtifact::Unknown(value) => Some(value),
    }
    .unwrap()
}

#[test]
fn future_receipt_body_authenticates_before_returning_exact_bytes_for_parking() {
    let (root, device, certificate, activation) = super::verification_tests::fixture();
    let sender = AccountId::from_bytes([0x42; 32]);
    let mut body = receipt(sender, root.account_id(), device.device_id());
    body.ext = postcard::from_bytes(&[3, 3, 1, 42]).unwrap();
    let raw = encode_canonical_body(&body).unwrap();
    assert!(matches!(
        decode_canonical_body::<DeviceReceipt>(&raw),
        Err(CanonicalWireError::Unknown(_))
    ));
    let evidence =
        super::verification_tests::evidence(&root, &device, &certificate, Some(&activation), &raw);
    let verified = unknown(
        verify_receipt_artifact(&evidence, &raw, root.account_id(), sender, |_, _| false).unwrap(),
    );
    assert_eq!(verified.artifact(), raw);
    assert_eq!(verified.authority().account(), root.account_id());
    assert_eq!(verified.unknown(), UnknownPart::CriticalField(3));
    assert!(verify_receipt_artifact(&evidence, &raw, sender, sender, |_, _| false).is_err());
    assert!(
        verify_receipt_artifact(&evidence, &raw, root.account_id(), sender, |_, _| true).is_err()
    );
    let mut forged = evidence.clone();
    forged.signature = Ed25519Signature::from_bytes([0; 64]);
    assert!(
        verify_receipt_artifact(&forged, &raw, root.account_id(), sender, |_, _| false).is_err()
    );
    body.ext = postcard::from_bytes(&[3, 3, 1, 43]).unwrap();
    let changed = encode_canonical_body(&body).unwrap();
    assert!(
        verify_receipt_artifact(&evidence, &changed, root.account_id(), sender, |_, _| false)
            .is_err()
    );

    let inner = encode_canonical_body(&Inner {
        kind: InnerKind::RECEIPT,
        not_after: 9000,
        authority: Some(CanonicalBytes::from_value(&evidence).unwrap()),
        artifact: BoundedBytes::new(raw).unwrap(),
        ext: Default::default(),
    })
    .unwrap();
    verify_opaque_inner(
        root.account_id(),
        device.device_id(),
        device.generation(),
        &inner,
        |_, _| false,
    )
    .unwrap();
}

#[test]
fn future_packet_content_authenticates_against_grant_contact_for_packet_and_history() {
    let (root, device, certificate, activation) = super::verification_tests::fixture();
    let recipient = AccountId::from_bytes([0x42; 32]);
    let mut body = packet(root.account_id(), device.device_id(), recipient);
    body.aad_ext = postcard::from_bytes(&[3, 3, 1, 42]).unwrap();
    let raw = postcard::to_allocvec(&body).unwrap();
    assert!(matches!(
        decode_canonical_body::<PacketEnvelope>(&raw),
        Err(CanonicalWireError::Unknown(_))
    ));
    let evidence =
        super::verification_tests::evidence(&root, &device, &certificate, Some(&activation), &raw);
    let verified = unknown(
        verify_packet_artifact(&evidence, &raw, root.account_id(), recipient, |_, _| false)
            .unwrap(),
    );
    assert_eq!(verified.artifact(), raw);
    assert_eq!(verified.authority().account(), root.account_id());
    assert!(verify_packet_artifact(&evidence, &raw, recipient, recipient, |_, _| false).is_err());
    assert!(
        verify_packet_artifact(&evidence, &raw, root.account_id(), recipient, |_, _| true).is_err()
    );
    for kind in [InnerKind::PACKET, InnerKind::OWN_HISTORY] {
        let inner = encode_canonical_body(&Inner {
            kind,
            not_after: 9000,
            authority: Some(CanonicalBytes::from_value(&evidence).unwrap()),
            artifact: BoundedBytes::new(raw.clone()).unwrap(),
            ext: Default::default(),
        })
        .unwrap();
        verify_opaque_inner(
            root.account_id(),
            device.device_id(),
            device.generation(),
            &inner,
            |_, _| false,
        )
        .unwrap();
    }
}

#[test]
fn authenticated_malformed_body_is_not_parked_as_unknown() {
    let (root, device, certificate, activation) = super::verification_tests::fixture();
    let raw = [0xff];
    let evidence =
        super::verification_tests::evidence(&root, &device, &certificate, Some(&activation), &raw);
    assert!(matches!(
        verify_receipt_artifact(
            &evidence,
            &raw,
            root.account_id(),
            root.account_id(),
            |_, _| false
        ),
        Err(CryptoError::InvalidProtocolBody)
    ));
    assert!(matches!(
        verify_packet_artifact(
            &evidence,
            &raw,
            root.account_id(),
            root.account_id(),
            |_, _| false
        ),
        Err(CryptoError::InvalidProtocolBody)
    ));
}
