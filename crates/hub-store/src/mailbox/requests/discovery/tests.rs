//! Exact advisory discoveries survive restart and never install contact effects.
#![allow(clippy::unwrap_used)]
use super::*;
use crate::mailbox::test_support::owner_service;

#[test]
fn imported_discovery_retains_even_bytes_and_scope_across_restart_without_contact_effects() {
    let (f, _, mut discovery) = super::super::outbox_tests::outgoing();
    discovery.ext.unknown =
        postcard::from_bytes::<hub_core::codec::OpaqueExtensions>(&[3, 4, 1, 7])
            .unwrap()
            .unknown;
    let exact = CanonicalBytes::from_value(&discovery).unwrap();
    let local = f.local.account();
    let peer = discovery.account_id;
    let before = f.store.relationships().usage(local).unwrap();
    let accepted = f
        .store
        .account_views()
        .accepted_contact_since_published(local, peer)
        .unwrap();
    f.store
        .mailbox()
        .cache_request_discovery(local, &exact, |_| Some(owner_service().public_key()))
        .unwrap();
    assert_eq!(
        f.store
            .mailbox()
            .request_discovery(local, peer)
            .unwrap()
            .unwrap()
            .as_bytes(),
        exact.as_bytes()
    );
    assert!(
        f.store
            .mailbox()
            .request_discovery(peer, local)
            .unwrap()
            .is_none()
    );
    assert_eq!(f.store.relationships().usage(local).unwrap(), before);
    assert_eq!(
        f.store
            .account_views()
            .accepted_contact_since_published(local, peer)
            .unwrap(),
        accepted
    );
    assert!(
        f.store
            .mailbox()
            .load_ticket(local, peer)
            .unwrap()
            .is_none()
    );
    drop(f.store);
    let reopened = crate::Store::open(Some(f.directory.path())).unwrap();
    assert_eq!(
        reopened
            .mailbox()
            .request_discovery(local, peer)
            .unwrap()
            .unwrap()
            .as_bytes(),
        exact.as_bytes()
    );
}

#[test]
fn a_self_scope_wrong_pin_or_critical_discovery_cannot_replace_the_cache() {
    let (f, _, mut discovery) = super::super::outbox_tests::outgoing();
    let local = f.local.account();
    let exact = CanonicalBytes::from_value(&discovery).unwrap();
    f.store
        .mailbox()
        .cache_request_discovery(local, &exact, |_| Some(owner_service().public_key()))
        .unwrap();
    let before = f.store.persisted_rows_fingerprint().unwrap();
    assert!(
        f.store
            .mailbox()
            .cache_request_discovery(discovery.account_id, &exact, |_| Some(
                owner_service().public_key()
            ))
            .is_err()
    );
    assert!(
        f.store
            .mailbox()
            .cache_request_discovery(local, &exact, |_| Some(
                hub_core::wire::Ed25519PublicKey::from_bytes([91; 32])
            ))
            .is_err()
    );
    discovery.ext.unknown =
        postcard::from_bytes::<hub_core::codec::OpaqueExtensions>(&[3, 5, 1, 9])
            .unwrap()
            .unknown;
    let critical =
        CanonicalBytes::from_bytes_preserving_unknown(encode_canonical_body(&discovery).unwrap())
            .unwrap();
    assert!(
        f.store
            .mailbox()
            .cache_request_discovery(local, &critical, |_| Some(owner_service().public_key()))
            .is_err()
    );
    assert_eq!(f.store.persisted_rows_fingerprint().unwrap(), before);
}
