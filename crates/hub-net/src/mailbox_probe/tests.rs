//! Signature, freshness and policy vectors use synthetic keys and no bound endpoints.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::CanonicalBytes,
    mailbox_next::{provisioning::Plan, service::Descriptor},
    wire::Ed25519Signature,
};
use hub_crypto::mailbox_next::{DESCRIPTOR_LIFETIME_MS, MailboxSigningKey};

pub(super) fn fixture() -> (StorePin, DescribeReply) {
    fixture_for(73)
}
pub(super) fn fixture_for(marker: u8) -> (StorePin, DescribeReply) {
    let service = MailboxSigningKey::from_seed([marker; 32].into());
    let descriptor = Descriptor {
        store_id: StoreId::from_bytes([marker; 16]),
        endpoint: *iroh::SecretKey::from_bytes(&[marker.wrapping_add(1); 32])
            .public()
            .as_bytes(),
        service_key: service.public_key().into_bytes(),
        region: BoundedBytes::new(b"test".to_vec()).unwrap(),
        relays: BoundedVec::new(vec![
            BoundedBytes::new(b"https://carried-only.invalid".to_vec()).unwrap(),
        ])
        .unwrap(),
        issued_at: 1000,
        expires_at: 1000 + DESCRIPTOR_LIFETIME_MS,
        optional_flags: 0,
        plan: CanonicalBytes::from_value(&Plan::DEFAULT_CERTIFICATE).unwrap(),
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    let (descriptor, introduction) = service
        .sign_service_description(descriptor, BoundedBytes::new(vec![]).unwrap())
        .unwrap();
    let pin = StorePin::configured(descriptor.store_id, service.public_key());
    (
        pin,
        DescribeReply {
            descriptor: CanonicalBytes::from_value(&descriptor).unwrap(),
            introduction: CanonicalBytes::from_value(&introduction).unwrap(),
            server_time_ms: Some(2000),
            certificate: None,
            ext: Default::default(),
        },
    )
}

#[test]
fn configured_service_pin_authenticates_both_bodies_and_the_observed_endpoint() {
    let (pin, reply) = fixture();
    let endpoint = reply.descriptor.decode().unwrap().endpoint;
    assert!(verify_probe_description(pin, endpoint, &reply, 2000).is_ok());
    let other = StorePin::configured(StoreId::from_bytes([2; 16]), pin.service_key());
    assert!(verify_description(other, &reply, 2000).is_err());
    let key = MailboxSigningKey::from_seed([75; 32].into()).public_key();
    let other = StorePin::configured(pin.store_id(), key);
    assert!(verify_description(other, &reply, 2000).is_err());
    assert!(matches!(
        verify_probe_description(pin, [9; 32], &reply, 2000),
        Err(DescriptionError::EndpointMismatch)
    ));
    let mut altered = reply.clone();
    let mut introduction = altered.introduction.decode().unwrap();
    introduction.endpoint = [8; 32];
    altered.introduction = CanonicalBytes::from_value(&introduction).unwrap();
    assert!(verify_description(pin, &altered, 2000).is_err());
}

#[test]
fn unsigned_server_time_cannot_make_an_expired_or_future_route_current() {
    let (pin, mut reply) = fixture();
    reply.server_time_ms = Some(u64::MAX);
    assert!(matches!(
        verify_description(pin, &reply, 999),
        Err(DescriptionError::NotYetValid)
    ));
    assert!(verify_description(pin, &reply, 1000).is_ok());
    let expires = reply.descriptor.decode().unwrap().expires_at;
    assert!(verify_description(pin, &reply, expires).is_ok());
    reply.server_time_ms = Some(1001);
    assert!(matches!(
        verify_description(pin, &reply, expires + 1),
        Err(DescriptionError::Expired)
    ));
}

#[test]
fn verified_carried_hints_do_not_install_local_relay_trust() {
    let (pin, reply) = fixture();
    let local = iroh::SecretKey::from_bytes(&[76; 32]).public();
    let generation = crate::relays::trusted::install(
        local,
        iroh::RelayMap::empty(),
        &crate::relays::RelayChoice::Default,
    );
    let route = verify_description(pin, &reply, 2000)
        .unwrap()
        .destination()
        .unwrap();
    assert!(crate::names_only_untrusted_relays(local, &route));
    assert_eq!(
        crate::relays::unreachable::reachable_addr(local, route)
            .relay_urls()
            .count(),
        0
    );
    crate::relays::trusted::forget_bind(local, generation);
}

#[test]
fn critical_discovery_data_is_not_interpreted_and_even_fields_remain_signed() {
    let (pin, reply) = fixture();
    let mut raw = encode_canonical_body(&reply).unwrap();
    raw.extend_from_slice(&[3, 3, 1, 9]);
    let (unknown, part) =
        hub_core::codec::decode_canonical_body_preserving_unknown::<DescribeReply>(&raw).unwrap();
    assert!(part.is_some());
    assert!(matches!(
        verify_description(pin, &unknown, 2000),
        Err(DescriptionError::Canonical(CanonicalWireError::Unknown(_)))
    ));
    let mut descriptor = reply.descriptor.decode().unwrap();
    let mut bytes = encode_canonical_body(&descriptor).unwrap();
    bytes.extend_from_slice(&[3, 2, 1, 9]);
    descriptor = decode_canonical_body(&bytes).unwrap();
    let mut edited = reply;
    edited.descriptor = CanonicalBytes::from_value(&descriptor).unwrap();
    assert!(verify_description(pin, &edited, 2000).is_err());
}

#[test]
fn a_no_signup_probe_never_accepts_an_unsolicited_certificate() {
    use hub_core::mailbox_next::{ids::AllocationId, provisioning::AllocationCertificate};
    let (pin, mut reply) = fixture();
    let descriptor = reply.descriptor.decode().unwrap();
    reply.certificate = Some(
        CanonicalBytes::from_value(&AllocationCertificate {
            store_id: pin.store_id(),
            allocation: AllocationId::from_bytes([3; 32]),
            recovery_key: [4; 32],
            recovery_encryption_key: [5; 32],
            plan: descriptor.plan,
            certificate_id: [6; 16],
            signature: Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        })
        .unwrap(),
    );
    assert!(matches!(
        verify_probe_description(pin, descriptor.endpoint, &reply, 2000),
        Err(DescriptionError::UnexpectedCertificate)
    ));
}
