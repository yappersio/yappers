//! Correctly signed but inconsistent discovery pairs fail before route use.
#![allow(clippy::unwrap_used)]

use super::*;
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::CanonicalBytes,
};
use hub_crypto::mailbox_next::{MailboxSigningKey, PersistentDomain, verify_persistent};

fn resigned(mut descriptor: Descriptor, mut introduction: StoreIntroduction) -> DescribeReply {
    let signer = MailboxSigningKey::from_seed([73; 32].into());
    descriptor.signature = signer
        .sign_persistent(
            PersistentDomain::Descriptor,
            &[],
            &descriptor.unsigned_bytes().unwrap(),
        )
        .unwrap();
    introduction.signature = signer
        .sign_persistent(
            PersistentDomain::StoreIntroduction,
            &[],
            &introduction.unsigned_bytes().unwrap(),
        )
        .unwrap();
    verify_persistent(
        signer.public_key(),
        PersistentDomain::Descriptor,
        &[],
        &descriptor.unsigned_bytes().unwrap(),
        descriptor.signature,
    )
    .unwrap();
    verify_persistent(
        signer.public_key(),
        PersistentDomain::StoreIntroduction,
        &[],
        &introduction.unsigned_bytes().unwrap(),
        introduction.signature,
    )
    .unwrap();
    DescribeReply {
        descriptor: CanonicalBytes::from_value(&descriptor).unwrap(),
        introduction: CanonicalBytes::from_value(&introduction).unwrap(),
        server_time_ms: Some(2000),
        certificate: None,
        ext: Default::default(),
    }
}

#[test]
fn valid_signatures_do_not_excuse_a_mixed_identity_or_expiry_pair() {
    let (pin, reply) = super::tests::fixture();
    let descriptor = reply.descriptor.decode().unwrap();
    for edit in 0..3 {
        let mut introduction = reply.introduction.decode().unwrap();
        match edit {
            0 => {
                introduction.endpoint = *iroh::SecretKey::from_bytes(&[88; 32]).public().as_bytes()
            }
            1 => introduction.store_id = StoreId::from_bytes([88; 16]),
            _ => introduction.expires_at += 1,
        }
        let reply = resigned(descriptor.clone(), introduction);
        assert!(matches!(
            verify_description(pin, &reply, 2000),
            Err(DescriptionError::Signature(_))
        ));
    }
}

#[test]
fn valid_signatures_and_current_time_still_require_exactly_one_day() {
    let (pin, reply) = super::tests::fixture();
    for delta in [-1_i64, 1] {
        let mut descriptor = reply.descriptor.decode().unwrap();
        descriptor.expires_at = descriptor.expires_at.checked_add_signed(delta).unwrap();
        let mut introduction = reply.introduction.decode().unwrap();
        introduction.expires_at = descriptor.expires_at;
        let reply = resigned(descriptor, introduction);
        assert!(matches!(
            verify_description(pin, &reply, 2000),
            Err(DescriptionError::Signature(_))
        ));
    }
}

#[test]
fn a_signed_invalid_relay_hint_never_becomes_a_destination() {
    let (pin, reply) = super::tests::fixture();
    for hint in [vec![255], b"not a relay URL".to_vec()] {
        let mut descriptor = reply.descriptor.decode().unwrap();
        descriptor.relays = BoundedVec::new(vec![BoundedBytes::new(hint).unwrap()]).unwrap();
        let reply = resigned(descriptor, reply.introduction.decode().unwrap());
        assert!(matches!(
            verify_description(pin, &reply, 2000),
            Err(DescriptionError::InvalidRelay)
        ));
    }
}

#[test]
fn signed_ignorable_fields_survive_the_verified_route_exactly() {
    let (pin, reply) = super::tests::fixture();
    let mut descriptor = encode_canonical_body(&reply.descriptor.decode().unwrap()).unwrap();
    descriptor.extend_from_slice(&[3, 2, 1, 9]);
    let mut introduction = encode_canonical_body(&reply.introduction.decode().unwrap()).unwrap();
    introduction.extend_from_slice(&[3, 4, 1, 8]);
    let reply = resigned(
        decode_canonical_body(&descriptor).unwrap(),
        decode_canonical_body(&introduction).unwrap(),
    );
    let route = verify_description(pin, &reply, 2000).unwrap();
    assert_eq!(
        encode_canonical_body(route.descriptor()).unwrap(),
        reply.descriptor.as_bytes()
    );
    assert_eq!(
        encode_canonical_body(route.introduction()).unwrap(),
        reply.introduction.as_bytes()
    );
}
