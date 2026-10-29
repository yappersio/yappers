//! Typed service, recovery and slot authority vectors.
#![allow(clippy::unwrap_used)]

use super::*;
use hub_core::bounded::BoundedVec;
use hub_core::codec::CanonicalBytes;
use hub_core::mailbox::ids::StoreId;
use hub_core::mailbox::provisioning::AllocationCertificate;
use hub_core::mailbox::provisioning::Plan;
use hub_core::mailbox::provisioning::RootSlotRoster;
use hub_core::mailbox::provisioning::RosterSlot;
use hub_core::mailbox::service::CatalogEntry;
use hub_core::mailbox::work::WorkOffer;
use hub_core::mailbox::work::WorkPurpose;
use hub_core::wire::Ed25519Signature;

pub(super) fn roster_fixture() -> (RootSlotRoster, MailboxSigningKey, MailboxSigningKey) {
    let store = StoreId::from_bytes([0x11; 16]);
    let service = MailboxSigningKey::from_seed([0x33; 32].into());
    let recovery = MailboxSigningKey::from_seed([0x44; 32].into());
    let slot = MailboxSigningKey::from_seed([0x55; 32].into());
    let plan = CanonicalBytes::from_value(&Plan::DEFAULT_CERTIFICATE).unwrap();
    let certificate = service
        .sign_allocation_certificate(
            service.public_key(),
            AllocationCertificate {
                store_id: store,
                allocation: hub_core::mailbox::ids::AllocationId::from_bytes([0x22; 32]),
                recovery_key: recovery.public_key().into_bytes(),
                recovery_encryption_key: MailboxRecipientKey::from_ikm([0x66; 32].into())
                    .public_key()
                    .into_bytes(),
                plan: plan.clone(),
                certificate_id: [0x77; 16],
                signature: Ed25519Signature::from_bytes([0; 64]),
                ext: postcard::from_bytes(&[3, 2, 1, 9]).unwrap(),
            },
        )
        .unwrap();
    let roster = recovery
        .sign_root_slot_roster(
            service.public_key(),
            RootSlotRoster {
                store_id: store,
                allocation: certificate.allocation,
                recovery_key: certificate.recovery_key,
                recovery_encryption_key: certificate.recovery_encryption_key,
                plan,
                certificate: CanonicalBytes::from_value(&certificate).unwrap(),
                revision: 16384,
                epoch: 129,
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
                ext: postcard::from_bytes(&[3, 2, 1, 8]).unwrap(),
            },
        )
        .unwrap();
    (roster, service, recovery)
}

#[test]
fn typed_service_and_recovery_issuance_match_independent_goldens() {
    let (roster, service, recovery) = roster_fixture();
    let certificate = roster.certificate.decode().unwrap();
    typed_vectors::check(
        "allocation",
        &[0x33; 32],
        &[],
        &certificate.unsigned_bytes().unwrap(),
        certificate.signature,
    );
    typed_vectors::check(
        "slot-roster",
        &[0x44; 32],
        &[],
        &roster.unsigned_bytes().unwrap(),
        roster.signature,
    );
    verify_roster(
        &roster,
        service.public_key(),
        roster.store_id,
        roster.allocation,
    )
    .unwrap();
    assert!(
        recovery
            .sign_allocation_certificate(service.public_key(), certificate.clone())
            .is_err()
    );
    assert!(
        service
            .sign_root_slot_roster(service.public_key(), roster.clone())
            .is_err()
    );
    let mut critical_certificate = certificate;
    critical_certificate.ext = postcard::from_bytes(&[3, 3, 1, 9]).unwrap();
    assert!(matches!(
        service.sign_allocation_certificate(service.public_key(), critical_certificate),
        Err(CryptoError::UnsupportedMailboxBody)
    ));
    let mut critical_roster = roster;
    critical_roster.ext = postcard::from_bytes(&[3, 3, 1, 9]).unwrap();
    assert!(matches!(
        recovery.sign_root_slot_roster(service.public_key(), critical_roster),
        Err(CryptoError::UnsupportedMailboxBody)
    ));
}

#[test]
fn catalog_verifier_requires_pin_store_and_understood_body() {
    let (_, service, other) = roster_fixture();
    let mut catalog = CatalogEntry {
        service_key: service.public_key().into_bytes(),
        store_id: StoreId::from_bytes([0x11; 16]),
        endpoints: BoundedVec::new(vec![[0x88; 32]]).unwrap(),
        trusted_relays: BoundedVec::new(vec![]).unwrap(),
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: postcard::from_bytes(&[3, 2, 1, 7]).unwrap(),
    };
    catalog.signature = service
        .sign_persistent(
            PersistentDomain::Catalog,
            &[],
            &catalog.unsigned_bytes().unwrap(),
        )
        .unwrap();
    typed_vectors::check(
        "catalog",
        &[0x33; 32],
        &[],
        &catalog.unsigned_bytes().unwrap(),
        catalog.signature,
    );
    verify_catalog_entry(catalog.store_id, service.public_key(), &catalog).unwrap();
    let mut tampered = catalog.clone();
    tampered.endpoints = BoundedVec::new(vec![[0x89; 32]]).unwrap();
    assert!(verify_catalog_entry(catalog.store_id, service.public_key(), &tampered).is_err());
    assert!(verify_catalog_entry(catalog.store_id, other.public_key(), &catalog).is_err());
    assert!(
        verify_catalog_entry(
            StoreId::from_bytes([0x12; 16]),
            service.public_key(),
            &catalog
        )
        .is_err()
    );
    catalog.ext = postcard::from_bytes(&[3, 3, 1, 7]).unwrap();
    assert_eq!(
        verify_catalog_entry(catalog.store_id, service.public_key(), &catalog),
        Err(CryptoError::UnsupportedMailboxBody)
    );
}

#[test]
fn work_offer_issuance_uses_endpoint_actor_and_store_context() {
    let (_, endpoint, other) = roster_fixture();
    let store = StoreId::from_bytes([0x11; 16]);
    let offer = endpoint
        .sign_work_offer(
            store,
            endpoint.public_key(),
            WorkOffer {
                purpose: WorkPurpose::REQUEST,
                entry_id: [0x22; 16],
                subject: [0x33; 32],
                body_hash: [0x44; 32],
                writer_endpoint: [0x55; 32],
                expires_at: 16384,
                bits: 0,
                nonce: [0x66; 16],
                signature: Ed25519Signature::from_bytes([0; 64]),
                ext: postcard::from_bytes(&[3, 2, 1, 6]).unwrap(),
            },
        )
        .unwrap();
    typed_vectors::check(
        "request-work",
        &[0x33; 32],
        &[store.as_bytes()],
        &offer.unsigned_bytes().unwrap(),
        offer.signature,
    );
    verify_persistent(
        endpoint.public_key(),
        PersistentDomain::RequestWork,
        &[store.as_bytes()],
        &offer.unsigned_bytes().unwrap(),
        offer.signature,
    )
    .unwrap();
    assert!(
        other
            .sign_work_offer(store, endpoint.public_key(), offer.clone())
            .is_err()
    );
    let mut critical = offer;
    critical.ext = postcard::from_bytes(&[3, 3, 1, 6]).unwrap();
    assert!(matches!(
        endpoint.sign_work_offer(store, endpoint.public_key(), critical),
        Err(CryptoError::UnsupportedMailboxBody)
    ));
}
