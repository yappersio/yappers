//! Unknown application content authenticates its exact raw artifact before parking.

#![allow(clippy::unwrap_used)]

use hub_core::bounded::BoundedBytes;
use hub_core::codec::CanonicalBytes;
use hub_core::codec::encode_canonical_body;
use hub_core::mailbox::authority::OfflineAuthority;
use hub_core::mailbox::copy::Inner;
use hub_core::mailbox::copy::InnerKind;
use hub_core::mailbox::inspect::inspect_inner;

use super::*;
use crate::CryptoError;

fn inner(authority: Option<&OfflineAuthority>, artifact: &[u8], unknown: bool) -> Vec<u8> {
    let body = Inner {
        kind: InnerKind::TICKET_EXCHANGE,
        not_after: 9000,
        authority: authority.map(|value| CanonicalBytes::from_value(value).unwrap()),
        artifact: BoundedBytes::new(artifact.to_vec()).unwrap(),
        ext: Default::default(),
    };
    let mut bytes = encode_canonical_body(&body).unwrap();
    if unknown {
        *bytes.first_mut().unwrap() = 4;
    }
    bytes.extend_from_slice(&[3, 2, 1, 9]);
    bytes
}

#[test]
fn signed_unknown_kind_preserves_even_extensions_and_authenticates_raw_artifact() {
    let (root, device, certificate, activation) = super::verification_tests::fixture();
    let artifact = b"future opaque application bytes";
    let evidence = super::verification_tests::evidence(
        &root,
        &device,
        &certificate,
        Some(&activation),
        artifact,
    );
    let bytes = inner(Some(&evidence), artifact, true);
    let inspected = inspect_inner(&bytes).unwrap();
    assert_eq!(inspected.kind(), InnerKind::from_code(4).unwrap());
    assert_eq!(inspected.exact_bytes(), bytes);
    assert_eq!(inspected.artifact(), artifact);
    let verified = verify_opaque_inner(
        root.account_id(),
        device.device_id(),
        device.generation(),
        &bytes,
        |_, _| false,
    )
    .unwrap();
    assert_eq!(verified.account(), root.account_id());
    assert_eq!(verified.device(), device.device_id());
    assert_eq!(verified.manifest_id(), &[3; 32]);

    let changed = inner(Some(&evidence), b"changed opaque application bytes", true);
    assert!(matches!(
        verify_opaque_inner(
            root.account_id(),
            device.device_id(),
            device.generation(),
            &changed,
            |_, _| false
        ),
        Err(CryptoError::ArtifactHashMismatch)
    ));
    assert!(matches!(
        verify_opaque_inner(
            root.account_id(),
            device.device_id(),
            device.generation(),
            &bytes,
            |_, _| true
        ),
        Err(CryptoError::SigningIdentityMismatch)
    ));
}

#[test]
fn absent_authority_and_known_kinds_cannot_use_opaque_authentication() {
    let (root, device, certificate, activation) = super::verification_tests::fixture();
    let artifact = b"opaque";
    let absent = inner(None, artifact, true);
    assert!(inspect_inner(&absent).is_err());
    assert!(
        verify_opaque_inner(
            root.account_id(),
            device.device_id(),
            device.generation(),
            &absent,
            |_, _| false
        )
        .is_err()
    );
    let evidence = super::verification_tests::evidence(
        &root,
        &device,
        &certificate,
        Some(&activation),
        artifact,
    );
    let known = inner(Some(&evidence), artifact, false);
    assert!(matches!(
        verify_opaque_inner(
            root.account_id(),
            device.device_id(),
            device.generation(),
            &known,
            |_, _| false
        ),
        Err(CryptoError::InvalidProtocolBody)
    ));
}
