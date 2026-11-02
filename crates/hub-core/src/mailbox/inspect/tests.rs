//! Unknown artifact inspection preserves exact bytes while requiring evidence.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::super::{
    authority::{AuthorityLocator, AuthorityRoute},
    ids::{GrantId, StoreId},
    service::StoreIntroduction,
    ticket::DeviceCertificate,
};
use super::*;
use crate::{
    bounded::BoundedVec,
    codec::{UnknownPart, encode_canonical_body},
    ids::DeviceId,
    wire::Ed25519Signature,
};

fn authority() -> CanonicalBytes<OfflineAuthority, 3896> {
    let signature = Ed25519Signature::from_bytes([0; 64]);
    let store = StoreIntroduction {
        store_id: StoreId::from_bytes([1; 16]),
        endpoint: [2; 32],
        service_key: [3; 32],
        relay_hint: BoundedBytes::new(vec![]).unwrap(),
        expires_at: 9_000,
        signature,
        ext: OpaqueExtensions::empty(),
    };
    let route = AuthorityRoute {
        store: CanonicalBytes::from_value(&store).unwrap(),
        record_id: [4; 32],
        read_grant: GrantId::from_bytes([5; 16]),
        read_seed: [6; 32],
        ext: OpaqueExtensions::empty(),
    };
    let locator = AuthorityLocator {
        manifest_id: [7; 32],
        revision: 1,
        plaintext_hash: [8; 32],
        seal_key: [9; 32],
        routes: BoundedVec::new(vec![CanonicalBytes::from_value(&route).unwrap()]).unwrap(),
        ext: OpaqueExtensions::empty(),
    };
    let certificate = DeviceCertificate {
        device_id: DeviceId::from_bytes([10; 32]),
        device_generation: 1,
        signing_key: [11; 32],
        encryption_key: [12; 32],
        pending: false,
        authorization_id: [13; 32],
        root_signature: signature,
        ext: OpaqueExtensions::empty(),
    };
    CanonicalBytes::from_value(&OfflineAuthority {
        certificate: CanonicalBytes::from_value(&certificate).unwrap(),
        account: CanonicalBytes::from_value(&locator).unwrap(),
        activation: None,
        artifact_hash: [14; 32],
        signature,
        ext: OpaqueExtensions::empty(),
    })
    .unwrap()
}

fn envelope(kind: u16) -> InnerEnvelope {
    InnerEnvelope {
        kind: InnerKind::from_code(kind).unwrap(),
        not_after: 9_000,
        authority: Some(authority()),
        artifact: BoundedBytes::new(vec![1, 2, 3]).unwrap(),
        ext: OpaqueExtensions::empty(),
    }
}

#[test]
fn known_inner_and_private_inspection_envelope_have_identical_encoding() {
    let envelope = envelope(0);
    let known = Inner {
        kind: envelope.kind,
        not_after: envelope.not_after,
        authority: envelope.authority.clone(),
        artifact: envelope.artifact.clone(),
        ext: envelope.ext.clone(),
    };
    let exact = encode_canonical_body(&known).unwrap();
    assert_eq!(encode_canonical_body(&envelope).unwrap(), exact);
    let inspected = inspect_inner(&exact).unwrap();
    assert!(!inspected.is_unknown_kind());
    assert_eq!(inspected.exact_bytes(), exact);
}

#[test]
fn future_kind_retains_even_extension_and_bounded_evidence_without_authorizing_it() {
    let mut envelope = envelope(4);
    envelope.ext.unknown.push(2, vec![5, 6, 7]);
    let exact = encode_canonical_body(&envelope).unwrap();
    assert!(matches!(
        decode_canonical_body::<Inner>(&exact),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(4)))
    ));
    let inspected = inspect_inner(&exact).unwrap();
    assert!(inspected.is_unknown_kind());
    assert_eq!(inspected.kind(), InnerKind::from_code(4).unwrap());
    assert_eq!(inspected.not_after(), 9_000);
    assert_eq!(inspected.artifact(), &[1, 2, 3]);
    assert!(inspected.authority().is_some());
    assert_eq!(inspected.exact_bytes(), exact);
}

#[test]
fn future_kind_without_authority_never_passes_inspection() {
    let mut envelope = envelope(3);
    envelope.authority = None;
    let mut exact = encode_canonical_body(&envelope).unwrap();
    exact[0] = 4;
    assert!(matches!(
        inspect_inner(&exact),
        Err(CanonicalWireError::InvalidShape { .. })
    ));
}

#[test]
fn unknown_critical_extension_stays_unknown_and_raw_encoding_survives() {
    let mut envelope = envelope(4);
    envelope.ext.unknown.push(3, vec![5, 6, 7]);
    let exact = encode_canonical_body(&envelope).unwrap();
    assert!(matches!(
        inspect_inner(&exact),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(3)))
    ));
    assert_eq!(encode_canonical_body(&envelope).unwrap(), exact);
}
