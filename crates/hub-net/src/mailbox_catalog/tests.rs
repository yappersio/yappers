//! Explicit-pin validation, per-store isolation and exact future configuration retention.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalWireError, OpaqueExtensions, UnknownPart},
    wire::Ed25519Signature,
};
use hub_crypto::mailbox_next::{MailboxSigningKey, PersistentDomain};

fn source(marker: u8) -> (StorePin, CatalogBytes) {
    let key = MailboxSigningKey::from_seed([marker; 32].into());
    let pin = StorePin::configured(StoreId::from_bytes([marker; 16]), key.public_key());
    let value = CatalogEntry {
        service_key: key.public_key().into_bytes(),
        store_id: pin.store_id(),
        endpoints: BoundedVec::new(vec![
            *iroh::SecretKey::from_bytes(&[marker.wrapping_add(1); 32])
                .public()
                .as_bytes(),
        ])
        .unwrap(),
        trusted_relays: BoundedVec::new(vec![
            BoundedBytes::new(b"https://configured.invalid/".to_vec()).unwrap(),
        ])
        .unwrap(),
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    (pin, sign(marker, value))
}

fn sign(marker: u8, mut value: CatalogEntry) -> CatalogBytes {
    value.signature = MailboxSigningKey::from_seed([marker; 32].into())
        .sign_persistent(
            PersistentDomain::Catalog,
            &[],
            &value.unsigned_bytes().unwrap(),
        )
        .unwrap();
    CatalogBytes::from_value(&value).unwrap()
}

#[test]
fn one_bad_signature_does_not_disable_a_different_configured_service() {
    let (pin, exact) = source(11);
    let mut tampered = exact.decode().unwrap();
    tampered.signature = Ed25519Signature::from_bytes([9; 64]);
    let tampered = CatalogBytes::from_value(&tampered).unwrap();
    let other = source(12);
    let other_id = other.0.store_id();
    let loaded = MailboxCatalog::from_configuration(vec![(pin, tampered.clone()), other]).unwrap();
    assert_eq!(loaded.issues.len(), 1);
    assert!(matches!(
        loaded.issues[0].problem,
        CatalogProblem::Signature(_)
    ));
    assert!(loaded.catalog.pin(pin.store_id()).is_none());
    assert!(loaded.catalog.pin(other_id).is_some());
    assert_eq!(
        loaded.catalog.source_entries()[0].1.as_bytes(),
        tampered.as_bytes()
    );
}

#[test]
fn a_self_signature_cannot_replace_the_independently_configured_pin() {
    let (pin, _) = source(11);
    let (_, untrusted) = source(12);
    let loaded = MailboxCatalog::from_configuration(vec![(pin, untrusted)]).unwrap();
    assert!(loaded.catalog.stores().next().is_none());
    assert_eq!(loaded.issues[0].store, pin.store_id());
    assert!(matches!(
        loaded.issues[0].problem,
        CatalogProblem::Signature(_)
    ));
}

#[test]
fn duplicate_sources_freeze_only_that_configured_service() {
    let first = source(11);
    let other = source(12);
    let other_id = other.0.store_id();
    let affected = first.0.store_id();
    let loaded = MailboxCatalog::from_configuration(vec![first.clone(), other, first]).unwrap();
    assert!(loaded.catalog.pin(affected).is_none());
    assert!(loaded.catalog.pin(other_id).is_some());
    assert!(matches!(
        loaded.issues[0].problem,
        CatalogProblem::Duplicate
    ));
    assert_eq!(loaded.catalog.source_entries().len(), 3);
}

#[test]
fn future_critical_configuration_is_retained_and_has_no_route_effect() {
    let (pin, exact) = source(11);
    let mut raw = exact.as_bytes().to_vec();
    raw.extend([3, 3, 1, 9]);
    let future = CatalogBytes::from_bytes_preserving_unknown(raw.clone()).unwrap();
    let other = source(12);
    let other_id = other.0.store_id();
    let loaded = MailboxCatalog::from_configuration(vec![(pin, future), other]).unwrap();
    assert!(matches!(
        loaded.issues[0].problem,
        CatalogProblem::Canonical(CanonicalWireError::Unknown(UnknownPart::CriticalField(3)))
    ));
    assert!(loaded.catalog.pin(pin.store_id()).is_none());
    assert!(loaded.catalog.pin(other_id).is_some());
    assert_eq!(loaded.catalog.source_entries()[0].1.as_bytes(), raw);
}

#[test]
fn four_configured_relays_and_ignorable_fields_keep_their_exact_signed_bytes() {
    let (pin, exact) = source(11);
    let mut value = exact.decode().unwrap();
    value.ext = postcard::from_bytes::<OpaqueExtensions>(&[3, 2, 1, 9]).unwrap();
    value.trusted_relays = BoundedVec::new(
        ["one", "two", "three", "four"]
            .into_iter()
            .map(|label| {
                BoundedBytes::new(format!("https://{label}.invalid/").into_bytes()).unwrap()
            })
            .collect(),
    )
    .unwrap();
    let exact = sign(11, value);
    let loaded = MailboxCatalog::from_configuration(vec![(pin, exact.clone())]).unwrap();
    assert!(loaded.issues.is_empty());
    let configured = loaded.catalog.get(pin.store_id()).unwrap();
    assert_eq!(configured.trusted_relays().len(), 4);
    assert_eq!(configured.exact().as_bytes(), exact.as_bytes());
    assert_eq!(configured.endpoints().len(), 1);
}

#[test]
fn configuration_count_is_bounded_before_signature_work() {
    assert!(
        MailboxCatalog::from_configuration(vec![source(11); MAX_CONFIGURED_STORES + 1]).is_err()
    );
    let empty = MailboxCatalog::from_configuration(Vec::new()).unwrap();
    assert!(empty.issues.is_empty());
    assert_eq!(empty.catalog.stores().count(), 0);
}
