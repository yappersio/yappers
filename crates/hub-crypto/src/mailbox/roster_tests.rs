//! Service/root/slot signature authority separation vectors.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use hub_core::bounded::BoundedVec;
use hub_core::codec::CanonicalBytes;
use hub_core::mailbox::ids::StoreId;
use hub_core::mailbox::provisioning::AllocationCertificate;
use hub_core::mailbox::provisioning::Plan;
use hub_core::mailbox::provisioning::RootSlotRoster;
use hub_core::mailbox::provisioning::RosterSlot;
use hub_core::wire::Ed25519Signature;
use zeroize::Zeroizing;

use super::*;

fn fixture() -> (
    RootSlotRoster,
    MailboxSigningKey,
    MailboxRootSecrets,
    MailboxSigningKey,
) {
    let store = StoreId::from_bytes([1; 16]);
    let service = MailboxSigningKey::from_seed(Zeroizing::new([2; 32]));
    let root = MailboxRootSecrets::derive(&[3; 64], store).unwrap();
    let slot = derive_slot_key(&[4; 32], store, root.allocation()).unwrap();
    let plan = CanonicalBytes::from_value(&Plan::DEFAULT_CERTIFICATE).unwrap();
    let mut certificate = AllocationCertificate {
        store_id: store,
        allocation: root.allocation(),
        recovery_key: root.recovery_signing().public_key().into_bytes(),
        recovery_encryption_key: root.recovery_encryption().public_key().into_bytes(),
        plan: plan.clone(),
        certificate_id: [5; 16],
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    certificate.signature = service
        .sign_persistent(
            PersistentDomain::Allocation,
            &[],
            &certificate.unsigned_bytes().unwrap(),
        )
        .unwrap();
    let mut roster = RootSlotRoster {
        store_id: store,
        allocation: root.allocation(),
        recovery_key: certificate.recovery_key,
        recovery_encryption_key: certificate.recovery_encryption_key,
        plan,
        certificate: CanonicalBytes::from_value(&certificate).unwrap(),
        revision: 1,
        epoch: 1,
        slots: BoundedVec::new(vec![
            CanonicalBytes::from_value(&RosterSlot {
                slot: slot_id(slot.public_key(), store).unwrap(),
                slot_key: slot.public_key().into_bytes(),
                pending: false,
                activation_rule: None,
                ext: Default::default(),
            })
            .unwrap(),
        ])
        .unwrap(),
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    roster.signature = root
        .recovery_signing()
        .sign_persistent(
            PersistentDomain::SlotRoster,
            &[],
            &roster.unsigned_bytes().unwrap(),
        )
        .unwrap();
    (roster, service, root, slot)
}

#[test]
fn slot_key_cannot_replace_root_authority_or_service_admission() {
    let (mut roster, service, root, slot) = fixture();
    let store = roster.store_id;
    verify_roster(&roster, service.public_key(), store, root.allocation()).unwrap();
    assert!(verify_roster(&roster, slot.public_key(), store, root.allocation()).is_err());
    roster.signature = slot
        .sign_persistent(
            PersistentDomain::SlotRoster,
            &[],
            &roster.unsigned_bytes().unwrap(),
        )
        .unwrap();
    assert!(verify_roster(&roster, service.public_key(), store, root.allocation()).is_err());
}

#[test]
fn correct_root_signature_cannot_authorize_unknown_critical_roster_fields() {
    let (mut roster, service, root, _) = fixture();
    roster.ext = postcard::from_bytes(&[3, 9, 1, 9]).unwrap();
    let unsigned = roster.unsigned_bytes().unwrap();
    roster.signature = root
        .recovery_signing()
        .sign_persistent(PersistentDomain::SlotRoster, &[], &unsigned)
        .unwrap();
    verify_persistent(
        root.recovery_signing().public_key(),
        PersistentDomain::SlotRoster,
        &[],
        &unsigned,
        roster.signature,
    )
    .unwrap();
    assert_eq!(
        verify_roster(
            &roster,
            service.public_key(),
            roster.store_id,
            root.allocation()
        ),
        Err(crate::CryptoError::UnsupportedMailboxBody)
    );
}
