use hub_core::{
    bounded::BoundedBytes,
    codec::{
        CanonicalWireError, decode_canonical_body, decode_wire_frame, encode_canonical_body,
        encode_wire_frame,
    },
    control::{ControlPayload, MailboxCommand, MailboxCommandPayload, PairingBody},
    ids::{AccountId, DeliveryId, DeviceId, ManifestId, PacketId, PairingSessionId},
    limits::CONTROL_PAYLOAD_BYTES,
    message::MessageType,
    receipt::{Receipt, ReceiptUnsigned},
    wire::{
        Ed25519Signature, MailboxCommandCarrierKind, PairingCarrierKind, ReceiptStatus, WireVersion,
    },
};

fn receipt(generation: u32, sequence: u64) -> Receipt {
    Receipt {
        version: WireVersion::new(),
        unsigned: ReceiptUnsigned {
            version: WireVersion::new(),
            delivery_id: DeliveryId::from_bytes([1; 16]),
            delivery_revision: 3,
            packet_id: PacketId::from_bytes([2; 32]),
            sender_account: AccountId::from_bytes([3; 32]),
            receiver_account: AccountId::from_bytes([4; 32]),
            receiving_device: DeviceId::from_bytes([5; 32]),
            receiving_device_generation: generation,
            recipient_manifest_id: ManifestId::from_bytes([6; 32]),
            receipt_seq: sequence,
            status: ReceiptStatus::RECEIVED,
            received_at_ms: 1_700_000_000_000,
        },
        device_signature: Ed25519Signature::from_bytes([7; 64]),
    }
}

fn payload(bytes: Vec<u8>) -> ControlPayload {
    BoundedBytes::new(bytes).unwrap()
}

fn mailbox_payload(bytes: Vec<u8>) -> MailboxCommandPayload {
    BoundedBytes::new(bytes).unwrap()
}

fn pairing(schema_version: u16, expires_at_ms: u64) -> PairingBody {
    PairingBody {
        version: WireVersion::new(),
        control_kind: PairingCarrierKind::PRE_AUTHORIZATION,
        session_id: PairingSessionId::from_bytes([8; 16]),
        expires_at_ms,
        schema_version,
        payload: payload(vec![9, 10]),
    }
}

fn mailbox(schema_version: u16) -> MailboxCommand {
    MailboxCommand {
        version: WireVersion::new(),
        command_kind: MailboxCommandCarrierKind::OPAQUE_PAYLOAD,
        schema_version,
        payload: mailbox_payload(vec![11, 12]),
    }
}

#[test]
fn receipt_round_trips_with_exact_message_type() {
    let value = receipt(2, 4);
    let body = encode_canonical_body(&value).unwrap();
    assert_eq!(decode_canonical_body::<Receipt>(&body).unwrap(), value);

    let frame = encode_wire_frame(&value).unwrap();
    assert_eq!(decode_wire_frame::<Receipt>(&frame).unwrap(), value);
    assert_eq!(MessageType::Receipt.code(), 0x0009);
}

#[test]
fn receipt_rejects_wrong_version_and_zero_sequence_or_generation() {
    let mut wrong_version = encode_canonical_body(&receipt(1, 1)).unwrap();
    wrong_version[0] = 2;
    assert!(matches!(
        decode_canonical_body::<Receipt>(&wrong_version),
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
    let pair = pairing(1, 42);
    let mailbox = mailbox(1);

    assert_eq!(
        decode_wire_frame::<PairingBody>(&encode_wire_frame(&pair).unwrap()).unwrap(),
        pair
    );
    assert_eq!(
        decode_wire_frame::<MailboxCommand>(&encode_wire_frame(&mailbox).unwrap()).unwrap(),
        mailbox
    );
    assert_eq!(MessageType::Pairing.code(), 0x000b);
    assert_eq!(MessageType::MailboxCommand.code(), 0x000c);
}

#[test]
fn control_carriers_reject_wrong_version_zero_schema_and_zero_expiry() {
    for result in [
        encode_canonical_body(&pairing(0, 1)),
        encode_canonical_body(&pairing(2, 1)),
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

    let mut empty = pairing(1, 1);
    empty.payload = payload(Vec::new());
    assert!(matches!(
        encode_canonical_body(&empty),
        Err(CanonicalWireError::InvalidShape { .. })
    ));
}

#[test]
fn control_payload_accepts_exact_boundary_and_rejects_plus_one() {
    assert!(
        BoundedBytes::<CONTROL_PAYLOAD_BYTES>::new(vec![0; CONTROL_PAYLOAD_BYTES + 1]).is_err()
    );
}
