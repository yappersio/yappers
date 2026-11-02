//! Receipts authenticate the issuing recipient, never the original message sender.

#![allow(clippy::unwrap_used)]

use hub_core::bounded::BoundedVec;
use hub_core::codec::CanonicalBytes;
use hub_core::codec::encode_canonical_body;
use hub_core::ids::AccountId;
use hub_core::ids::DeliveryId;
use hub_core::mailbox::receipt::DeviceReceipt;
use hub_core::mailbox::receipt::ReceiptEntry;
use hub_core::mailbox::receipt::ReceiptState;
use hub_core::wire::Ed25519Signature;

use super::*;

#[test]
fn receipt_evidence_binds_issuing_recipient_and_intended_original_sender() {
    let (root, device, certificate, activation) = super::verification_tests::fixture();
    let original_sender = AccountId::from_bytes([0x42; 32]);
    let mut receipt = DeviceReceipt {
        sender: original_sender,
        recipient: root.account_id(),
        device: device.device_id(),
        device_generation: device.generation(),
        entries: BoundedVec::new(vec![
            CanonicalBytes::from_value(&ReceiptEntry {
                logical_id: DeliveryId::from_bytes([3; 16]),
                revision: 300,
                state: ReceiptState::DELIVERED,
                ext: Default::default(),
            })
            .unwrap(),
        ])
        .unwrap(),
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    let (seed, _) = device.secret_parts();
    receipt.signature = MailboxSigningKey::from_seed(seed)
        .sign_persistent(
            PersistentDomain::DeviceReceipt,
            &[],
            &receipt.unsigned_bytes().unwrap(),
        )
        .unwrap();
    let artifact = encode_canonical_body(&receipt).unwrap();
    let evidence = super::verification_tests::evidence(
        &root,
        &device,
        &certificate,
        Some(&activation),
        &artifact,
    );
    let verified = match verify_receipt_artifact(
        &evidence,
        &artifact,
        root.account_id(),
        original_sender,
        |_, _| false,
    )
    .unwrap()
    {
        AuthenticatedArtifact::Known(value) => Some(value),
        AuthenticatedArtifact::Unknown(_) => None,
    }
    .unwrap();
    assert_eq!(verified.authority().account(), root.account_id());
    assert_eq!(verified.receipt().sender, original_sender);
    assert!(
        verify_receipt_artifact(
            &evidence,
            &artifact,
            root.account_id(),
            root.account_id(),
            |_, _| false
        )
        .is_err()
    );
    assert!(
        verify_receipt_artifact(
            &evidence,
            &artifact,
            root.account_id(),
            original_sender,
            |_, _| true
        )
        .is_err()
    );
}
