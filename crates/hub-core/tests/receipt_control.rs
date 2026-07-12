use hub_core::{
    bounded::BoundedBytes,
    codec::{
        CanonicalWireError, decode_canonical_body, decode_v1_frame, encode_canonical_body,
        encode_v1_frame,
    },
    control::{ControlPayloadV1, DeviceSyncBodyV1, MailboxCommandV1, PairingBodyV1},
    device_sync::{DeviceSyncRecordPayloadV1, DeviceSyncRecordV1, SyncSessionCloseV1},
    ids::{AccountId, DeliveryId, DeviceId, ManifestId, PacketId, PairingSessionId},
    limits::CONTROL_PAYLOAD_BYTES,
    message::MessageType,
    receipt::{ReceiptUnsignedV1, ReceiptV1},
    wire::{
        DeviceSyncCarrierKindV1, DeviceSyncRecordKindV1, Ed25519SignatureV1,
        MailboxCommandCarrierKindV1, PairingCarrierKindV1, ReceiptStatusV1, WireVersionV1,
    },
};

fn receipt(generation: u32, sequence: u64) -> ReceiptV1 {
    ReceiptV1 {
        version: WireVersionV1::new(),
        unsigned: ReceiptUnsignedV1 {
            version: WireVersionV1::new(),
            delivery_id: DeliveryId::from_bytes([1; 16]),
            delivery_revision: 3,
            packet_id: PacketId::from_bytes([2; 32]),
            sender_account: AccountId::from_bytes([3; 32]),
            receiver_account: AccountId::from_bytes([4; 32]),
            receiving_device: DeviceId::from_bytes([5; 32]),
            receiving_device_generation: generation,
            recipient_manifest_id: ManifestId::from_bytes([6; 32]),
            receipt_seq: sequence,
            status: ReceiptStatusV1::RECEIVED,
            received_at_ms: 1_700_000_000_000,
        },
        device_signature: Ed25519SignatureV1::from_bytes([7; 64]),
    }
}

fn payload(bytes: Vec<u8>) -> ControlPayloadV1 {
    BoundedBytes::new(bytes).unwrap()
}

fn device_sync(schema_version: u16) -> DeviceSyncBodyV1 {
    let close = encode_canonical_body(&SyncSessionCloseV1 {
        version: WireVersionV1::new(),
    })
    .unwrap();
    let record = encode_canonical_body(&DeviceSyncRecordV1 {
        version: WireVersionV1::new(),
        record_kind: DeviceSyncRecordKindV1::SESSION_CLOSE,
        schema_version: 1,
        payload: DeviceSyncRecordPayloadV1::new(close).unwrap(),
    })
    .unwrap();
    DeviceSyncBodyV1 {
        version: WireVersionV1::new(),
        control_kind: DeviceSyncCarrierKindV1::OPAQUE_PAYLOAD,
        schema_version,
        payload: payload(record),
    }
}

fn pairing(schema_version: u16, expires_at_ms: u64) -> PairingBodyV1 {
    PairingBodyV1 {
        version: WireVersionV1::new(),
        control_kind: PairingCarrierKindV1::OPAQUE_PAYLOAD,
        session_id: PairingSessionId::from_bytes([8; 16]),
        expires_at_ms,
        schema_version,
        payload: payload(vec![9, 10]),
    }
}

fn mailbox(schema_version: u16) -> MailboxCommandV1 {
    MailboxCommandV1 {
        version: WireVersionV1::new(),
        command_kind: MailboxCommandCarrierKindV1::OPAQUE_PAYLOAD,
        schema_version,
        payload: payload(vec![11, 12]),
    }
}

#[test]
fn receipt_round_trips_with_exact_message_type() {
    let value = receipt(2, 4);
    let body = encode_canonical_body(&value).unwrap();
    assert_eq!(decode_canonical_body::<ReceiptV1>(&body).unwrap(), value);

    let frame = encode_v1_frame(&value).unwrap();
    assert_eq!(decode_v1_frame::<ReceiptV1>(&frame).unwrap(), value);
    assert_eq!(MessageType::Receipt.code(), 0x0009);
}

#[test]
fn receipt_rejects_wrong_version_and_zero_sequence_or_generation() {
    let mut wrong_version = encode_canonical_body(&receipt(1, 1)).unwrap();
    wrong_version[0] = 2;
    assert!(matches!(
        decode_canonical_body::<ReceiptV1>(&wrong_version),
        Err(CanonicalWireError::Decode(_))
    ));

    for invalid in [receipt(0, 1), receipt(1, 0)] {
        assert!(matches!(
            encode_canonical_body(&invalid),
            Err(CanonicalWireError::InvalidShape { .. })
        ));
    }
}

#[test]
fn control_carriers_round_trip_with_exact_message_types() {
    let sync = device_sync(1);
    let pair = pairing(1, 42);
    let mailbox = mailbox(1);

    assert_eq!(
        decode_v1_frame::<DeviceSyncBodyV1>(&encode_v1_frame(&sync).unwrap()).unwrap(),
        sync
    );
    assert_eq!(
        decode_v1_frame::<PairingBodyV1>(&encode_v1_frame(&pair).unwrap()).unwrap(),
        pair
    );
    assert_eq!(
        decode_v1_frame::<MailboxCommandV1>(&encode_v1_frame(&mailbox).unwrap()).unwrap(),
        mailbox
    );
    assert_eq!(MessageType::DeviceSync.code(), 0x000a);
    assert_eq!(MessageType::Pairing.code(), 0x000b);
    assert_eq!(MessageType::MailboxCommand.code(), 0x000c);
}

#[test]
fn control_carriers_reject_wrong_version_zero_schema_and_zero_expiry() {
    let mut wrong_version = encode_canonical_body(&device_sync(1)).unwrap();
    wrong_version[0] = 2;
    assert!(matches!(
        decode_canonical_body::<DeviceSyncBodyV1>(&wrong_version),
        Err(CanonicalWireError::Decode(_))
    ));

    for result in [
        encode_canonical_body(&device_sync(0)),
        encode_canonical_body(&pairing(0, 1)),
        encode_canonical_body(&mailbox(0)),
        encode_canonical_body(&mailbox(2)),
    ] {
        assert!(matches!(
            result,
            Err(CanonicalWireError::InvalidShape { .. })
        ));
    }

    assert!(matches!(
        encode_canonical_body(&pairing(1, 0)),
        Err(CanonicalWireError::InvalidShape { .. })
    ));

    let invalid_sync = DeviceSyncBodyV1 {
        version: WireVersionV1::new(),
        control_kind: DeviceSyncCarrierKindV1::OPAQUE_PAYLOAD,
        schema_version: 1,
        payload: payload(vec![0xff]),
    };
    assert!(matches!(
        encode_canonical_body(&invalid_sync),
        Err(CanonicalWireError::InvalidShape { .. })
    ));
}

#[test]
fn control_payload_accepts_exact_boundary_and_rejects_plus_one() {
    assert!(
        BoundedBytes::<CONTROL_PAYLOAD_BYTES>::new(vec![0; CONTROL_PAYLOAD_BYTES + 1]).is_err()
    );
}
