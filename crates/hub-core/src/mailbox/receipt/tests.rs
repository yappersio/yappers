//! Future receipt entries have no state effect and do not discard known siblings.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body};

#[test]
fn unknown_receipt_state_and_critical_fields_are_retained_per_entry() {
    for critical in [false, true] {
        let known = ReceiptEntry {
            logical_id: DeliveryId::from_bytes([1; 16]),
            revision: 1,
            state: ReceiptState::READ,
            ext: Default::default(),
        };
        let mut future = known.clone();
        future.logical_id = DeliveryId::from_bytes([2; 16]);
        let bytes = if critical {
            future.ext.unknown.push(3, vec![42]);
            encode_canonical_body(&future).unwrap()
        } else {
            future.state = ReceiptState::from_code(77).unwrap();
            let mut bytes = postcard::to_allocvec(&future).unwrap();
            bytes.pop();
            bytes
        };
        let future = CanonicalBytes::from_bytes_preserving_unknown(bytes.clone()).unwrap();
        let receipt = DeviceReceipt {
            sender: AccountId::from_bytes([3; 32]),
            recipient: AccountId::from_bytes([4; 32]),
            device: DeviceId::from_bytes([5; 32]),
            device_generation: 1,
            entries: BoundedVec::new(vec![CanonicalBytes::from_value(&known).unwrap(), future])
                .unwrap(),
            signature: Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        };
        let raw = encode_canonical_body(&receipt).unwrap();
        let decoded = decode_canonical_body::<DeviceReceipt>(&raw).unwrap();
        assert_eq!(
            decoded.entries.as_slice()[0].decode().unwrap().state,
            ReceiptState::READ
        );
        assert!(matches!(
            decoded.entries.as_slice()[1].decode(),
            Err(CanonicalWireError::Unknown(_))
        ));
        assert_eq!(decoded.entries.as_slice()[1].as_bytes(), bytes);
        assert_eq!(encode_canonical_body(&decoded).unwrap(), raw);
    }
}

#[test]
fn opaque_receipt_entries_still_obey_distinct_identity_order() {
    let mut entry = ReceiptEntry {
        logical_id: DeliveryId::from_bytes([1; 16]),
        revision: 1,
        state: ReceiptState::READ,
        ext: Default::default(),
    };
    entry.ext.unknown.push(3, vec![42]);
    let unknown =
        CanonicalBytes::from_bytes_preserving_unknown(encode_canonical_body(&entry).unwrap())
            .unwrap();
    let receipt = DeviceReceipt {
        sender: AccountId::from_bytes([3; 32]),
        recipient: AccountId::from_bytes([4; 32]),
        device: DeviceId::from_bytes([5; 32]),
        device_generation: 1,
        entries: BoundedVec::new(vec![unknown.clone(), unknown]).unwrap(),
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    assert!(encode_canonical_body(&receipt).is_err());
}

#[test]
fn unknown_receipt_entry_never_hides_a_malformed_later_sibling() {
    let mut entry = ReceiptEntry {
        logical_id: DeliveryId::from_bytes([1; 16]),
        revision: 1,
        state: ReceiptState::READ,
        ext: Default::default(),
    };
    entry.ext.unknown.push(3, vec![42]);
    let unknown =
        CanonicalBytes::from_bytes_preserving_unknown(encode_canonical_body(&entry).unwrap())
            .unwrap();
    entry.logical_id = DeliveryId::from_bytes([0; 16]);
    let malformed = postcard::to_allocvec(&entry).unwrap();
    let framed =
        postcard::to_allocvec(&crate::bounded::BoundedBytes::<88>::new(malformed).unwrap())
            .unwrap();
    let malformed = postcard::from_bytes(&framed).unwrap();
    let receipt = DeviceReceipt {
        sender: AccountId::from_bytes([3; 32]),
        recipient: AccountId::from_bytes([4; 32]),
        device: DeviceId::from_bytes([5; 32]),
        device_generation: 1,
        entries: BoundedVec::new(vec![unknown, malformed]).unwrap(),
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    assert!(matches!(
        encode_canonical_body(&receipt),
        Err(CanonicalWireError::InvalidShape { .. })
    ));
}
