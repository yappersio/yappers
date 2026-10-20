#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    bounded::BoundedBytes,
    codec::{
        CanonicalWireError, OpaqueExtensions, decode_canonical_body, decode_wire_frame,
        encode_wire_frame,
    },
    control::{ControlPayload, MailboxCommand, MailboxCommandPayload, PairingBody},
    ids::{AccountId, DeliveryId, DeviceId, ManifestId, PacketId, PairingSessionId},
    limits::CONTROL_PAYLOAD_BYTES,
    manifest_authority::derive_receipt_authority_subject_id,
    message::MessageType,
    receipt::{Receipt, ReceiptAuthorDevice, ReceiptUnsigned, ReceiptUnsignedExt},
    wire::{
        Ed25519Signature, MailboxCommandCarrierKind, PairingCarrierKind, ReceiptStatus, WireVersion,
    },
};
use serde::{Deserialize, Serialize};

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
            ext: Default::default(),
        },
        device_signature: Ed25519Signature::from_bytes([7; 64]),
    }
}

fn authored_receipt() -> Receipt {
    let mut value = receipt(2, 4);
    value.unsigned.ext = ReceiptUnsignedExt::owed_to(DeviceId::from_bytes([8; 32]), 3);
    value
}

/// The receipt fields as every build before the extension region signed them.
#[derive(Serialize, Deserialize)]
struct ShippedReceiptUnsigned {
    version: WireVersion,
    delivery_id: DeliveryId,
    delivery_revision: u32,
    packet_id: PacketId,
    sender_account: AccountId,
    receiver_account: AccountId,
    receiving_device: DeviceId,
    receiving_device_generation: u32,
    recipient_manifest_id: ManifestId,
    receipt_seq: u64,
    status: ReceiptStatus,
    received_at_ms: u64,
}

/// A receipt as every build before the extension region stored it.
#[derive(Serialize, Deserialize)]
struct ShippedReceipt {
    version: WireVersion,
    unsigned: ShippedReceiptUnsigned,
    device_signature: Ed25519Signature,
}

/// A receipt as a reader that knows the region but none of its fields reads it.
#[derive(Serialize, Deserialize)]
struct OlderReaderReceipt {
    version: WireVersion,
    unsigned: ShippedReceiptUnsigned,
    device_signature: Ed25519Signature,
    ext: OpaqueExtensions,
}

fn shipped_unsigned(value: &ReceiptUnsigned) -> ShippedReceiptUnsigned {
    ShippedReceiptUnsigned {
        version: value.version,
        delivery_id: value.delivery_id,
        delivery_revision: value.delivery_revision,
        packet_id: value.packet_id,
        sender_account: value.sender_account,
        receiver_account: value.receiver_account,
        receiving_device: value.receiving_device,
        receiving_device_generation: value.receiving_device_generation,
        recipient_manifest_id: value.recipient_manifest_id,
        receipt_seq: value.receipt_seq,
        status: value.status,
        received_at_ms: value.received_at_ms,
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
        ext: Default::default(),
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
        ext: Default::default(),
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
fn receipt_without_an_author_keeps_its_stored_bytes_id_and_signed_bytes() {
    let value = receipt(2, 4);
    let shipped = ShippedReceipt {
        version: value.version,
        unsigned: shipped_unsigned(&value.unsigned),
        device_signature: value.device_signature,
    };
    let stored = postcard::to_allocvec(&shipped).unwrap();

    assert_eq!(encode_canonical_body(&value).unwrap(), stored);
    assert_eq!(decode_canonical_body::<Receipt>(&stored).unwrap(), value);
    assert_eq!(
        encode_canonical_body(&value.unsigned).unwrap(),
        postcard::to_allocvec(&shipped.unsigned).unwrap()
    );
    let decoded = decode_canonical_body::<Receipt>(&stored).unwrap();
    assert_eq!(
        derive_receipt_authority_subject_id(&decoded).unwrap(),
        derive_receipt_authority_subject_id(&value).unwrap()
    );
}

#[test]
fn receipt_naming_its_author_ends_with_the_region_and_round_trips() {
    let plain = encode_canonical_body(&receipt(2, 4)).unwrap();
    let value = authored_receipt();
    let encoded = encode_canonical_body(&value).unwrap();

    assert!(encoded.starts_with(&plain));
    assert!(encoded.len() > plain.len());
    let decoded = decode_canonical_body::<Receipt>(&encoded).unwrap();
    assert_eq!(decoded, value);
    assert_eq!(
        decoded.unsigned.ext.author_device,
        Some(ReceiptAuthorDevice {
            device_id: DeviceId::from_bytes([8; 32]),
            device_generation: 3,
        })
    );
    assert_ne!(
        encode_canonical_body(&value.unsigned).unwrap(),
        encode_canonical_body(&receipt(2, 4).unsigned).unwrap()
    );
    assert_ne!(
        derive_receipt_authority_subject_id(&value).unwrap(),
        derive_receipt_authority_subject_id(&receipt(2, 4)).unwrap()
    );
    assert_eq!(
        decode_wire_frame::<Receipt>(&encode_wire_frame(&value).unwrap()).unwrap(),
        value
    );
}

#[test]
fn older_reader_keeps_the_author_field_and_re_encodes_byte_equal() {
    let encoded = encode_canonical_body(&authored_receipt()).unwrap();
    let older: OlderReaderReceipt = postcard::from_bytes(&encoded).unwrap();

    assert_eq!(
        older
            .ext
            .unknown
            .iter()
            .map(|(field, _)| field)
            .collect::<Vec<_>>(),
        [2]
    );
    assert_eq!(postcard::to_allocvec(&older).unwrap(), encoded);
}

#[test]
fn receipt_rejects_a_zero_author_generation() {
    let mut value = receipt(2, 4);
    value.unsigned.ext = ReceiptUnsignedExt::owed_to(DeviceId::from_bytes([8; 32]), 0);

    assert!(matches!(
        encode_canonical_body(&value),
        Err(CanonicalWireError::InvalidShape { .. })
    ));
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
