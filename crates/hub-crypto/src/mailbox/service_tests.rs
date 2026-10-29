//! Produced daily introductions preserve the service pin and root authority-access commitment.

#![allow(clippy::unwrap_used)]

use hub_core::bounded::BoundedBytes;
use hub_core::bounded::BoundedVec;
use hub_core::codec::CanonicalBytes;
use hub_core::mailbox::authority::AuthorityLocator;
use hub_core::mailbox::authority::AuthorityRoute;
use hub_core::mailbox::ids::StoreId;
use hub_core::mailbox::provisioning::Plan;
use hub_core::mailbox::request::RequestBootstrap;
use hub_core::mailbox::request::RequestEntry;
use hub_core::mailbox::service::Descriptor;
use hub_core::mailbox::service::StoreIntroduction;
use hub_core::wire::Ed25519Signature;
use zeroize::Zeroizing;

use super::*;
use crate::{CryptoError, RootSigningKey};

fn fixture() -> (MailboxSigningKey, Descriptor) {
    let key = MailboxSigningKey::from_seed(Zeroizing::new([2; 32]));
    let descriptor = Descriptor {
        store_id: StoreId::from_bytes([1; 16]),
        endpoint: [3; 32],
        service_key: key.public_key().into_bytes(),
        region: BoundedBytes::new(b"eu-1".to_vec()).unwrap(),
        relays: BoundedVec::new(vec![
            BoundedBytes::new(b"https://relay.example".to_vec()).unwrap(),
        ])
        .unwrap(),
        issued_at: 1000,
        expires_at: 1000 + DESCRIPTOR_LIFETIME_MS,
        optional_flags: 1,
        plan: CanonicalBytes::from_value(&Plan::DEFAULT_CERTIFICATE).unwrap(),
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    (key, descriptor)
}

fn locator(introduction: &StoreIntroduction) -> AuthorityLocator {
    let read = MailboxSigningKey::from_seed(Zeroizing::new([9; 32]));
    AuthorityLocator {
        manifest_id: [0; 32],
        revision: 0,
        plaintext_hash: [0; 32],
        seal_key: [8; 32],
        routes: BoundedVec::new(vec![
            CanonicalBytes::from_value(&AuthorityRoute {
                store: CanonicalBytes::from_value(introduction).unwrap(),
                record_id: [0; 32],
                read_grant: authority_read_id(
                    hub_core::mailbox::ids::AllocationId::from_bytes([0x44; 32]),
                    read.public_key(),
                )
                .unwrap(),
                read_seed: [9; 32],
                ext: Default::default(),
            })
            .unwrap(),
        ])
        .unwrap(),
        ext: Default::default(),
    }
}

#[test]
fn daily_pair_refresh_changes_signatures_without_changing_root_access() {
    let (key, descriptor) = fixture();
    let hint = BoundedBytes::new(b"https://untrusted-hint.example".to_vec()).unwrap();
    let (first, introduction) = key
        .sign_service_description(descriptor, hint.clone())
        .unwrap();
    verify_service_description(first.store_id, key.public_key(), &first, &introduction).unwrap();
    assert_eq!(introduction.relay_hint.as_slice(), hint.as_slice());
    let root = RootSigningKey::from_seed(Zeroizing::new([7; 32]));
    let access = locator(&introduction);
    let route = access.routes.as_slice().first().unwrap().decode().unwrap();
    let read = MailboxSigningKey::from_seed(Zeroizing::new(route.read_seed));
    let mut tuple = Vec::new();
    tuple.extend_from_slice(first.store_id.as_bytes());
    tuple.extend_from_slice(&first.service_key);
    tuple.extend_from_slice(route.read_grant.as_bytes());
    tuple.extend_from_slice(read.public_key().as_bytes());
    let bootstrap = root
        .sign_mailbox_request_bootstrap(RequestBootstrap {
            epoch: 1,
            request_key: MailboxRecipientKey::from_ikm(Zeroizing::new([6; 32]))
                .public_key()
                .into_bytes(),
            copy_key: [11; 32],
            entries: BoundedVec::new(vec![
                CanonicalBytes::from_value(&RequestEntry {
                    store_id: first.store_id,
                    entry_id: [10; 16],
                    ext: Default::default(),
                })
                .unwrap(),
            ])
            .unwrap(),
            invitation_token: [12; 32],
            authority_access_hash: authority_access_hash(
                &access.seal_key,
                &[tuple.try_into().unwrap()],
            )
            .unwrap(),
            root_signature: Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        })
        .unwrap();
    verify_bootstrap_access(root.account_id(), &bootstrap, &access, |_| {
        Some(key.public_key())
    })
    .unwrap();
    let mut next = first.clone();
    next.issued_at += DESCRIPTOR_LIFETIME_MS;
    next.expires_at += DESCRIPTOR_LIFETIME_MS;
    next.endpoint = [4; 32];
    let (next, fresh) = key.sign_service_description(next, hint).unwrap();
    verify_service_description(first.store_id, key.public_key(), &next, &fresh).unwrap();
    assert_eq!(fresh.store_id, introduction.store_id);
    assert_ne!(next.signature, first.signature);
    assert_ne!(fresh.signature, introduction.signature);
    verify_bootstrap_access(root.account_id(), &bootstrap, &locator(&fresh), |_| {
        Some(key.public_key())
    })
    .unwrap();
}

#[test]
fn valid_individual_signatures_cannot_hide_pair_or_pin_mismatches() {
    let (key, descriptor) = fixture();
    let (descriptor, introduction) = key
        .sign_service_description(descriptor, BoundedBytes::new(vec![]).unwrap())
        .unwrap();
    let other = MailboxSigningKey::from_seed(Zeroizing::new([8; 32]));
    assert!(
        verify_service_description(
            descriptor.store_id,
            other.public_key(),
            &descriptor,
            &introduction
        )
        .is_err()
    );
    for field in 0..4 {
        let mut changed = introduction.clone();
        match field {
            0 => changed.store_id = StoreId::from_bytes([9; 16]),
            1 => changed.endpoint = [9; 32],
            2 => changed.expires_at += 1,
            _ => changed.service_key = other.public_key().into_bytes(),
        }
        changed.signature = key
            .sign_persistent(
                PersistentDomain::StoreIntroduction,
                &[],
                &changed.unsigned_bytes().unwrap(),
            )
            .unwrap();
        assert!(
            verify_service_description(
                descriptor.store_id,
                key.public_key(),
                &descriptor,
                &changed
            )
            .is_err()
        );
    }
}

#[test]
fn duration_and_unknown_critical_fields_never_produce_service_authority() {
    let (key, descriptor) = fixture();
    let hint = BoundedBytes::new(vec![]).unwrap();
    let mut changed = descriptor.clone();
    changed.expires_at -= 1;
    assert!(key.sign_service_description(changed, hint.clone()).is_err());
    changed = descriptor.clone();
    changed.issued_at = u64::MAX;
    assert!(key.sign_service_description(changed, hint.clone()).is_err());
    let (mut descriptor, mut introduction) = key
        .sign_service_description(descriptor, hint.clone())
        .unwrap();
    descriptor.ext = postcard::from_bytes(&[3, 3, 1, 9]).unwrap();
    descriptor.signature = key
        .sign_persistent(
            PersistentDomain::Descriptor,
            &[],
            &descriptor.unsigned_bytes().unwrap(),
        )
        .unwrap();
    assert_eq!(
        verify_service_description(
            descriptor.store_id,
            key.public_key(),
            &descriptor,
            &introduction
        ),
        Err(CryptoError::UnsupportedMailboxBody)
    );
    assert!(matches!(
        key.sign_service_description(descriptor.clone(), hint),
        Err(CryptoError::UnsupportedMailboxBody)
    ));
    descriptor.ext = Default::default();
    descriptor.signature = key
        .sign_persistent(
            PersistentDomain::Descriptor,
            &[],
            &descriptor.unsigned_bytes().unwrap(),
        )
        .unwrap();
    introduction.ext = postcard::from_bytes(&[3, 3, 1, 9]).unwrap();
    introduction.signature = key
        .sign_persistent(
            PersistentDomain::StoreIntroduction,
            &[],
            &introduction.unsigned_bytes().unwrap(),
        )
        .unwrap();
    assert_eq!(
        verify_service_description(
            descriptor.store_id,
            key.public_key(),
            &descriptor,
            &introduction
        ),
        Err(CryptoError::UnsupportedMailboxBody)
    );
}
