//! Local receive bounds retain E64 and unknown receipt entries without fabricating packet IDs.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{
        CanonicalBody, CanonicalWireError, OpaqueExtensions, decode_canonical_body,
        encode_canonical_body,
    },
    wire::Ed25519Signature,
};

fn e64() -> OpaqueExtensions {
    let mut ext = OpaqueExtensions::empty();
    ext.unknown.push(2, vec![9; 61]);
    ext
}
fn held() -> ClientHeldIdentity {
    ClientHeldIdentity {
        account: AccountId::from_bytes([1; 32]),
        peer: AccountId::from_bytes([2; 32]),
        logical_id: DeliveryId::from_bytes([3; 16]),
        revision: u32::MAX,
        kind: InnerKind::PACKET,
        packet_id: Some(PacketId::from_bytes([4; 32])),
        artifact_hash: [5; 32],
        not_after: u64::MAX,
        received_at_ms: u64::MAX,
        ext: HeldIdentityExtensions {
            unknown: e64().unknown,
            ..Default::default()
        },
    }
}

#[test]
fn receive_rows_reserve_exact_complete_structural_bounds() {
    macro_rules! check {($($ty:ty),*$(,)?)=>{$(assert_eq!(<$ty>::MAX_BODY_BYTES,<$ty>::STRUCTURAL_MAX_BYTES);assert_eq!(<$ty>::MAX_EXTENSION_BYTES,64);)*};}
    check!(
        ClientHeldIdentity,
        ClientAckRow,
        ClientReceiptIntent,
        ClientQuarantineRow,
        ClientReceiveUsage,
        ClientReceiptPreference,
        ClientReceiptEvidence
    );
    assert_eq!(ClientHeldIdentity::MAX_BODY_BYTES, 237);
    assert_eq!(ClientReceiptIntent::MAX_BODY_BYTES, 239);
    assert_eq!(ClientReceiptEvidence::MAX_BODY_BYTES, 9969);
}

#[test]
fn held_identity_maximum_fields_e64_and_receipt_absence_roundtrip() {
    let row = held();
    let bytes = encode_canonical_body(&row).unwrap();
    // The open kind reserves three bytes; today's understood code uses one.
    assert_eq!(bytes.len() + 2, ClientHeldIdentity::MAX_BODY_BYTES);
    assert!(decode_canonical_body::<ClientHeldIdentity>(&bytes).unwrap() == row);
    assert!(matches!(
        decode_canonical_body::<ClientHeldIdentity>(&vec![0; 238]),
        Err(CanonicalWireError::BodyTooLarge {
            actual: 238,
            max: 237,
            ..
        })
    ));
    let mut receipt = row.clone();
    receipt.kind = InnerKind::RECEIPT;
    receipt.packet_id = None;
    assert!(encode_canonical_body(&receipt).is_ok());
    receipt.packet_id = row.packet_id;
    assert!(encode_canonical_body(&receipt).is_err());
    let mut future = row;
    future.ext = HeldIdentityExtensions::default();
    future.ext.unknown.push(3, vec![42]);
    let bytes = encode_canonical_body(&future).unwrap();
    assert!(matches!(
        decode_canonical_body::<ClientHeldIdentity>(&bytes),
        Err(CanonicalWireError::Unknown(_))
    ));
}

#[test]
fn live_holder_marker_preserves_future_fields_and_cannot_mark_a_receipt_as_live_packet_data() {
    let mut row = held();
    row.ext = HeldIdentityExtensions {
        live_received: Some(true),
        ..Default::default()
    };
    row.ext.unknown.push(8, vec![42]);
    let bytes = encode_canonical_body(&row).unwrap();
    let read: ClientHeldIdentity = decode_canonical_body(&bytes).unwrap();
    assert!(read == row);
    assert_eq!(encode_canonical_body(&read).unwrap(), bytes);
    row.kind = InnerKind::RECEIPT;
    row.packet_id = None;
    assert!(encode_canonical_body(&row).is_err());
}

#[test]
fn receipt_obligation_keeps_both_deadlines_and_maximum_batch_identity() {
    let row = ClientReceiptIntent {
        account: AccountId::from_bytes([1; 32]),
        peer: AccountId::from_bytes([2; 32]),
        logical_id: DeliveryId::from_bytes([3; 16]),
        revision: u32::MAX,
        receipt_state: ReceiptState::READ,
        device: DeviceId::from_bytes([4; 32]),
        generation: u32::MAX,
        not_after: u64::MAX,
        source_not_after: u64::MAX,
        not_before_ms: u64::MAX,
        state: ReceiptIntentState::SENDING,
        batch_id: Some(DeliveryId::from_bytes([5; 16])),
        ext: e64(),
    };
    let bytes = encode_canonical_body(&row).unwrap();
    // Both open state codes reserve three bytes for later current-family values.
    assert_eq!(bytes.len() + 4, ClientReceiptIntent::MAX_BODY_BYTES);
    assert!(decode_canonical_body::<ClientReceiptIntent>(&bytes).unwrap() == row);
    assert!(matches!(
        decode_canonical_body::<ClientReceiptIntent>(&vec![0; 240]),
        Err(CanonicalWireError::BodyTooLarge {
            actual: 240,
            max: 239,
            ..
        })
    ));
    let mut missing = row;
    missing.batch_id = None;
    assert!(encode_canonical_body(&missing).is_err());
}

#[test]
fn receipt_evidence_keeps_unknown_entries_and_known_siblings_exactly() {
    use crate::mailbox::receipt::{DeviceReceipt, ReceiptEntry};
    let known = ReceiptEntry {
        logical_id: DeliveryId::from_bytes([1; 16]),
        revision: 1,
        state: ReceiptState::DELIVERED,
        ext: Default::default(),
    };
    let mut future = known.clone();
    future.logical_id = DeliveryId::from_bytes([2; 16]);
    future.ext.unknown.push(3, vec![77]);
    let future =
        CanonicalBytes::from_bytes_preserving_unknown(encode_canonical_body(&future).unwrap())
            .unwrap();
    let receipt = DeviceReceipt {
        sender: AccountId::from_bytes([1; 32]),
        recipient: AccountId::from_bytes([2; 32]),
        device: DeviceId::from_bytes([3; 32]),
        device_generation: 1,
        entries: BoundedVec::new(vec![
            CanonicalBytes::from_value(&known).unwrap(),
            future.clone(),
        ])
        .unwrap(),
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    let row = ClientReceiptEvidence {
        account: receipt.sender,
        peer: receipt.recipient,
        receipt: CanonicalBytes::from_value(&receipt).unwrap(),
        authority: authority(),
        not_after: 1000,
        format_level: 1,
        ext: e64(),
    };
    let bytes = encode_canonical_body(&row).unwrap();
    let decoded: ClientReceiptEvidence = decode_canonical_body(&bytes).unwrap();
    let receipt = decoded.receipt.decode().unwrap();
    assert!(receipt.entries.as_slice()[0].decode().unwrap() == known);
    assert!(receipt.entries.as_slice()[1] == future);
    assert!(matches!(
        future.decode(),
        Err(CanonicalWireError::Unknown(_))
    ));
    assert_eq!(encode_canonical_body(&decoded).unwrap(), bytes);
    assert!(
        decode_canonical_body::<ClientReceiptEvidence>(&vec![
            0;
            ClientReceiptEvidence::MAX_BODY_BYTES
                + 1
        ])
        .is_err()
    );
}

#[test]
fn quarantine_scope_and_retry_extensions_preserve_future_optional_bytes() {
    let mut row = ClientQuarantineRow {
        account: AccountId::from_bytes([1; 32]),
        store: StoreId::from_bytes([2; 16]),
        copy: CanonicalBytes::from_value(&crate::mailbox::operation_tests::copy(0)).unwrap(),
        created_at_ms: 1,
        next_retry_ms: 30001,
        state: QuarantineState::PENDING_KEYS,
        format_level: 1,
        ext: QuarantineExtensions {
            peer: Some(AccountId::from_bytes([3; 32])),
            attempts: Some(2),
            pool_kind: Some(QuarantineState::PENDING_KEYS.code()),
            unknown: Default::default(),
        },
    };
    row.ext.unknown.push(8, vec![42]);
    let original = encode_canonical_body(&row).unwrap();
    let mut decoded: ClientQuarantineRow = decode_canonical_body(&original).unwrap();
    assert!(decoded == row);
    decoded.next_retry_ms = 60001;
    decoded.ext.attempts = Some(3);
    let rewritten = encode_canonical_body(&decoded).unwrap();
    assert!(decode_canonical_body::<ClientQuarantineRow>(&rewritten).unwrap() == decoded);
    assert_eq!(decoded.ext.unknown, row.ext.unknown);
    row.ext.unknown.push(9, vec![7]);
    assert!(matches!(
        decode_canonical_body::<ClientQuarantineRow>(&encode_canonical_body(&row).unwrap()),
        Err(CanonicalWireError::Unknown(_))
    ));
}

fn authority() -> CanonicalBytes<crate::mailbox::authority::OfflineAuthority, 3896> {
    use crate::mailbox::{
        authority::{AuthorityLocator, AuthorityRoute, OfflineAuthority},
        ids::GrantId,
        service::StoreIntroduction,
        ticket::DeviceCertificate,
    };
    let signature = Ed25519Signature::from_bytes([0; 64]);
    let store = StoreIntroduction {
        store_id: StoreId::from_bytes([1; 16]),
        endpoint: [2; 32],
        service_key: [3; 32],
        relay_hint: BoundedBytes::new(vec![]).unwrap(),
        expires_at: 9000,
        signature,
        ext: Default::default(),
    };
    let route = AuthorityRoute {
        store: CanonicalBytes::from_value(&store).unwrap(),
        record_id: [4; 32],
        read_grant: GrantId::from_bytes([5; 16]),
        read_seed: [6; 32],
        ext: Default::default(),
    };
    let locator = AuthorityLocator {
        manifest_id: [7; 32],
        revision: 1,
        plaintext_hash: [8; 32],
        seal_key: [9; 32],
        routes: BoundedVec::new(vec![CanonicalBytes::from_value(&route).unwrap()]).unwrap(),
        ext: Default::default(),
    };
    let certificate = DeviceCertificate {
        device_id: DeviceId::from_bytes([10; 32]),
        device_generation: 1,
        signing_key: [11; 32],
        encryption_key: [12; 32],
        pending: false,
        authorization_id: [13; 32],
        root_signature: signature,
        ext: Default::default(),
    };
    CanonicalBytes::from_value(&OfflineAuthority {
        certificate: CanonicalBytes::from_value(&certificate).unwrap(),
        account: CanonicalBytes::from_value(&locator).unwrap(),
        activation: None,
        artifact_hash: [14; 32],
        signature,
        ext: Default::default(),
    })
    .unwrap()
}
