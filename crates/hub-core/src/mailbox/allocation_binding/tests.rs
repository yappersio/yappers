//! Independent Python BLAKE3/TX vectors and unchanged structural bounds.
#![allow(clippy::unwrap_used)]
use super::*;
use crate::{
    codec::{CanonicalBody, CanonicalBytes, encode_canonical_body},
    mailbox::{
        grants::{Grant, GrantKind, GrantUpdate},
        records::RequestPolicy,
    },
};

#[test]
fn independent_allocation_binding_vectors_are_domain_and_owner_separated() {
    let allocation = AllocationId::from_bytes([0x44; 32]);
    let tag = [0x55; 32];
    assert_eq!(
        grant_id(allocation, &tag).unwrap().into_bytes(),
        [
            38, 56, 43, 198, 10, 235, 196, 120, 31, 94, 226, 19, 3, 162, 147, 32
        ]
    );
    assert_eq!(
        request_entry_id(allocation, &tag).unwrap(),
        [
            117, 83, 63, 208, 31, 61, 250, 101, 40, 110, 149, 198, 39, 220, 158, 179
        ]
    );
    assert_ne!(
        grant_id(allocation, &tag).unwrap(),
        grant_id(AllocationId::from_bytes([0x45; 32]), &tag).unwrap()
    );
    assert_ne!(
        grant_id(allocation, &tag).unwrap(),
        grant_id(allocation, &[0x56; 32]).unwrap()
    );
    assert_eq!(GrantUpdate::MAX_BODY_BYTES, 219);
    assert_eq!(RequestPolicy::MAX_BODY_BYTES, 547);
}

#[test]
fn allocation_tag_is_critical_exact_and_inside_existing_extension_budget() {
    let tag = [0x55; 32];
    let id = grant_id(AllocationId::from_bytes([0x44; 32]), &tag).unwrap();
    let grant = Grant {
        id,
        write_key: [3; 32],
        revision: 1,
        max_items: 1,
        max_bytes: 1024,
        message_wakes_per_hour: 1,
        call_wakes_per_hour: 1,
        state: super::super::grants::GrantState::ACTIVE,
        ext: Default::default(),
    };
    let update = GrantUpdate {
        kind: GrantKind::WRITE,
        id,
        payload: crate::bounded::BoundedBytes::new(encode_canonical_body(&grant).unwrap()).unwrap(),
        ext: AllocationBindingExtensions::new(tag),
    };
    let bytes = CanonicalBytes::<GrantUpdate, 219>::from_value(&update).unwrap();
    assert!(
        bytes
            .as_bytes()
            .ends_with(&[vec![34, 1, 32], tag.to_vec()].concat())
    );
    assert_eq!(bytes.decode().unwrap().ext.allocation_tag, Some(tag));
    let old_reader: crate::codec::OpaqueExtensions =
        postcard::from_bytes(&[vec![34, 1, 32], tag.to_vec()].concat()).unwrap();
    assert_eq!(
        crate::codec::ExtensionRegion::unknown_critical(&old_reader),
        Some(1)
    );
}
