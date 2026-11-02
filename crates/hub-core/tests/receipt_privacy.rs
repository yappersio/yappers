//! Shared live-receipt privacy assertions retained when obsolete mailbox fixtures disappear.

use hub_core::{
    ids::{AccountId, DeliveryId, DeviceId, ManifestId, PacketId},
    receipt::{Receipt, ReceiptUnsigned},
    wire::{CapabilitySecret, Ed25519Signature, ReceiptStatus, WireVersion},
};

#[test]
fn shared_capability_debug_remains_redacted() {
    let secret = CapabilitySecret::from_bytes([0xa2; 32]);
    assert_eq!(format!("{secret:?}"), "CapabilitySecret([REDACTED])");
}

#[test]
fn live_receipt_debug_reports_status_without_identity_or_signature_metadata() {
    let receipt = Receipt {
        version: WireVersion::new(),
        unsigned: ReceiptUnsigned {
            version: WireVersion::new(),
            delivery_id: DeliveryId::from_bytes([0xb1; 16]),
            delivery_revision: 7,
            packet_id: PacketId::from_bytes([0xb2; 32]),
            sender_account: AccountId::from_bytes([0xb3; 32]),
            receiver_account: AccountId::from_bytes([0xb4; 32]),
            receiving_device: DeviceId::from_bytes([0xb5; 32]),
            receiving_device_generation: 1,
            recipient_manifest_id: ManifestId::from_bytes([0xb6; 32]),
            receipt_seq: 9,
            status: ReceiptStatus::RECEIVED,
            received_at_ms: 2_000_000_000_000,
            ext: Default::default(),
        },
        device_signature: Ed25519Signature::from_bytes([0xb7; 64]),
    };
    for debug in [format!("{:?}", receipt.unsigned), format!("{receipt:?}")] {
        assert!(debug.contains("status"));
        for forbidden in [
            "delivery_id",
            "packet_id",
            "sender_account",
            "receiver_account",
            "receiving_device",
            "manifest_id",
            "received_at_ms",
            "device_signature",
            "183, 183",
        ] {
            assert!(!debug.contains(forbidden), "leaked {forbidden}: {debug}");
        }
    }
}
