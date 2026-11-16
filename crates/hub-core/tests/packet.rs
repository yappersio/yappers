#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    bounded::{BoundedBytes, BoundedVec, LimitError},
    codec::{
        CanonicalWireError, UnknownPart, decode_canonical_body, decode_wire_frame,
        encode_wire_frame,
    },
    ids::{AccountId, DeliveryId, DeviceId, EncryptionKeyId, ManifestId, PacketId},
    limits::RECIPIENT_SLOTS,
    packet::{
        KeySlotAad, PacketAad, PacketEnvelope, PacketIdBody, PacketSignable, PayloadDescriptor,
        RecipientKeySlot, derive_packet_id,
    },
    wire::{
        ContentType, DescriptorCarrierKind, Ed25519Signature, HpkeEncapsulation, KeyWrapSuite,
        PacketKind, PacketNonce, PayloadClass, WireVersion, WrappedKeyCiphertext,
    },
};

fn bytes32(value: u8) -> [u8; 32] {
    [value; 32]
}

fn slot(device: u8, generation: u32, key: u8) -> RecipientKeySlot {
    RecipientKeySlot {
        target_device: DeviceId::from_bytes(bytes32(device)),
        target_device_generation: generation,
        encryption_key_id: EncryptionKeyId::from_bytes(bytes32(key)),
        hpke_enc: HpkeEncapsulation::from_bytes(bytes32(key.wrapping_add(1))),
        wrapped_key_ciphertext: WrappedKeyCiphertext::from_bytes([key.wrapping_add(2); 48]),
    }
}

fn aad() -> PacketAad {
    PacketAad {
        ext: Default::default(),
        version: WireVersion::new(),
        delivery_id: DeliveryId::from_bytes([1; 16]),
        delivery_revision: 2,
        from_account: AccountId::from_bytes(bytes32(3)),
        from_device: DeviceId::from_bytes(bytes32(4)),
        from_device_generation: 5,
        to_account: AccountId::from_bytes(bytes32(6)),
        packet_seq: 7,
        nonce: PacketNonce::from_bytes([8; 24]),
        created_at_ms: 9,
        expires_at_ms: Some(10),
        sender_manifest_id: ManifestId::from_bytes(bytes32(11)),
        recipient_manifest_id: ManifestId::from_bytes(bytes32(12)),
        kind: PacketKind::GENERIC,
        content_type: ContentType::new("application/octet-stream".to_owned()).unwrap(),
        schema_version: 1,
        payload_class: PayloadClass::INLINE,
        key_wrap_suite: KeyWrapSuite::new(),
    }
}

fn id_body() -> PacketIdBody {
    PacketIdBody {
        version: WireVersion::new(),
        packet_aad: aad(),
        recipient_key_slots: BoundedVec::new(vec![slot(20, 1, 30), slot(21, 1, 31)]).unwrap(),
        ciphertext: BoundedBytes::new(vec![40; 16]).unwrap(),
    }
}

fn envelope() -> PacketEnvelope {
    let body = id_body();
    let packet_id = derive_packet_id(&body).unwrap();
    let packet_aad = body.packet_aad;
    PacketEnvelope {
        aad_ext: Default::default(),
        version: packet_aad.version,
        delivery_id: packet_aad.delivery_id,
        delivery_revision: packet_aad.delivery_revision,
        from_account: packet_aad.from_account,
        from_device: packet_aad.from_device,
        from_device_generation: packet_aad.from_device_generation,
        to_account: packet_aad.to_account,
        packet_seq: packet_aad.packet_seq,
        nonce: packet_aad.nonce,
        created_at_ms: packet_aad.created_at_ms,
        expires_at_ms: packet_aad.expires_at_ms,
        sender_manifest_id: packet_aad.sender_manifest_id,
        recipient_manifest_id: packet_aad.recipient_manifest_id,
        kind: packet_aad.kind,
        content_type: packet_aad.content_type,
        schema_version: packet_aad.schema_version,
        payload_class: packet_aad.payload_class,
        key_wrap_suite: packet_aad.key_wrap_suite,
        recipient_key_slots: body.recipient_key_slots,
        ciphertext: body.ciphertext,
        packet_id,
        device_signature: Ed25519Signature::from_bytes([50; 64]),
    }
}

#[test]
fn flat_envelope_converts_losslessly_to_signature_bodies() {
    let value = envelope();
    let expected_aad = aad();
    let expected_body = id_body();
    let expected_signable = PacketSignable {
        version: WireVersion::new(),
        packet_id: value.packet_id,
        packet_id_body: expected_body.clone(),
    };

    assert_eq!(value.packet_aad(), expected_aad);
    assert_eq!(value.packet_id_body(), expected_body);
    assert_eq!(value.packet_signable(), expected_signable);
}

#[test]
fn packet_bodies_and_frame_round_trip() {
    let value = envelope();
    let body = value.packet_id_body();
    let slot_aad = KeySlotAad::from_packet_and_slot(
        value.packet_aad(),
        &value.recipient_key_slots.as_slice()[0],
    );
    let signable = value.packet_signable();
    let descriptor = PayloadDescriptor {
        ext: Default::default(),
        version: WireVersion::new(),
        descriptor_kind: DescriptorCarrierKind::OPAQUE_DESCRIPTOR,
        schema_version: 1,
        descriptor_bytes: BoundedBytes::new(vec![60, 61]).unwrap(),
    };

    assert_eq!(
        decode_canonical_body::<PacketAad>(&encode_canonical_body(&value.packet_aad()).unwrap())
            .unwrap(),
        value.packet_aad()
    );
    assert_eq!(
        decode_canonical_body::<KeySlotAad>(&encode_canonical_body(&slot_aad).unwrap()).unwrap(),
        slot_aad
    );
    assert_eq!(
        decode_canonical_body::<PacketIdBody>(&encode_canonical_body(&body).unwrap()).unwrap(),
        body
    );
    assert_eq!(
        decode_canonical_body::<PacketSignable>(&encode_canonical_body(&signable).unwrap())
            .unwrap(),
        signable
    );
    assert_eq!(
        decode_canonical_body::<PayloadDescriptor>(&encode_canonical_body(&descriptor).unwrap())
            .unwrap(),
        descriptor
    );

    let frame = encode_wire_frame(&value).unwrap();
    assert_eq!(decode_wire_frame::<PacketEnvelope>(&frame).unwrap(), value);
}

#[test]
fn decoder_rejects_wrong_packet_id() {
    let mut value = envelope();
    value.packet_id = PacketId::from_bytes(bytes32(99));
    let encoded = postcard::to_allocvec(&value).unwrap();

    assert!(matches!(
        decode_canonical_body::<PacketEnvelope>(&encoded),
        Err(CanonicalWireError::InvalidShape { .. })
    ));
}

#[test]
fn decoder_rejects_unsorted_and_duplicate_recipient_slots() {
    let mut unsorted = id_body();
    unsorted.recipient_key_slots = BoundedVec::new(vec![slot(21, 1, 31), slot(20, 1, 30)]).unwrap();
    let encoded = postcard::to_allocvec(&unsorted).unwrap();
    assert!(matches!(
        decode_canonical_body::<PacketIdBody>(&encoded),
        Err(CanonicalWireError::InvalidShape { .. })
    ));

    let mut second_duplicate = slot(20, 1, 30);
    second_duplicate.hpke_enc = HpkeEncapsulation::from_bytes(bytes32(99));
    let mut duplicate = id_body();
    duplicate.recipient_key_slots =
        BoundedVec::new(vec![slot(20, 1, 30), second_duplicate]).unwrap();
    let encoded = postcard::to_allocvec(&duplicate).unwrap();
    assert!(matches!(
        decode_canonical_body::<PacketIdBody>(&encoded),
        Err(CanonicalWireError::InvalidShape { .. })
    ));
}

#[test]
fn packet_shape_rejects_invalid_sequences_generations_and_expiry() {
    let mut body = id_body();
    body.packet_aad.packet_seq = 0;
    assert!(encode_canonical_body(&body).is_err());

    body.packet_aad.packet_seq = 1;
    body.packet_aad.from_device_generation = 0;
    assert!(encode_canonical_body(&body).is_err());

    body.packet_aad.from_device_generation = 1;
    body.packet_aad.expires_at_ms = Some(body.packet_aad.created_at_ms - 1);
    assert!(encode_canonical_body(&body).is_err());

    body.packet_aad.expires_at_ms = Some(body.packet_aad.created_at_ms);
    body.packet_aad.schema_version = 0;
    assert!(encode_canonical_body(&body).is_err());

    let mut empty_slots = id_body();
    empty_slots.recipient_key_slots = BoundedVec::new(Vec::new()).unwrap();
    assert!(encode_canonical_body(&empty_slots).is_err());

    let mut missing_tag = id_body();
    missing_tag.ciphertext = BoundedBytes::new(vec![0; 15]).unwrap();
    assert!(encode_canonical_body(&missing_tag).is_err());
}

#[test]
fn slot_limit_and_unknown_descriptor_kind_fail_closed() {
    let slots = vec![slot(1, 1, 2); RECIPIENT_SLOTS + 1];
    assert!(matches!(
        BoundedVec::<RecipientKeySlot, RECIPIENT_SLOTS>::new(slots),
        Err(LimitError::Items {
            actual,
            limit: RECIPIENT_SLOTS,
        }) if actual == RECIPIENT_SLOTS + 1
    ));

    // The descriptor kind registry is open: a later kind reads as unknown, never malformed.
    let unknown_descriptor_kind = [1_u8, 99, 1, 0];
    assert!(matches!(
        decode_canonical_body::<PayloadDescriptor>(&unknown_descriptor_kind),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(99)))
    ));
}
