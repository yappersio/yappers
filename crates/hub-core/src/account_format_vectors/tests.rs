//! Account-format canonical size, hash binding and forward-region vectors.
//!
//! Fixtures contain no private account data and exercise pure wire boundaries.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use crate::{
    codec::{
        CanonicalBody, CanonicalWireError, UnknownPart, decode_canonical_body,
        encode_canonical_body,
    },
    governance::{GovernanceRefs, GovernanceShapeError},
    ids::{AccountId, DeviceId, GovernanceOpId, IrohEndpointId, ManifestId},
    manifest::{ActiveDeviceEntry, ActiveDevices, ManifestShapeError},
    wire::{Ed25519PublicKey, WireVersion, X25519PublicKey},
};

use super::*;

fn authorization() -> DeviceAuthorizedPayload {
    DeviceAuthorizedPayload {
        version: WireVersion::new(),
        device_id: DeviceId::from_bytes([1; 32]),
        device_generation: u32::MAX,
        signing_public_key: Ed25519PublicKey::from_bytes([2; 32]),
        encryption_public_key: X25519PublicKey::from_bytes([3; 32]),
        iroh_endpoint_id: IrohEndpointId::from_bytes([4; 32]),
        ext: AuthorizationExtensions::default(),
    }
}

fn manifest_body(maximum: bool) -> ManifestIdBody {
    let count = if maximum { 32 } else { 1 };
    let devices = (1..=count)
        .map(|number| ActiveDeviceEntry {
            device_id: DeviceId::from_bytes([number; 32]),
            device_generation: u32::MAX,
            signing_public_key: Ed25519PublicKey::from_bytes([number; 32]),
            encryption_public_key: X25519PublicKey::from_bytes([number; 32]),
            iroh_endpoint_id: IrohEndpointId::from_bytes([number; 32]),
        })
        .collect();
    ManifestIdBody {
        version: WireVersion::new(),
        account_id: AccountId::from_bytes([42; 32]),
        generation: u32::MAX,
        governance_heads: GovernanceRefs::new(
            (1..=count)
                .map(|number| GovernanceOpId::from_bytes([number; 32]))
                .collect(),
        )
        .unwrap(),
        active_devices: ActiveDevices::new(devices).unwrap(),
        ext: ManifestExtensions::default(),
    }
}

fn manifest(id_body: ManifestIdBody) -> DeviceManifest {
    DeviceManifest {
        version: WireVersion::new(),
        manifest_id: derive_manifest_id(&id_body).unwrap(),
        id_body,
    }
}

#[test]
fn authorization_has_no_inbox_and_reserves_exact_e2048() {
    let mut value = authorization();
    let core = encode_canonical_body(&value).unwrap();
    assert_eq!(core.len(), 134);
    assert_eq!(
        decode_canonical_body::<DeviceAuthorizedPayload>(&core).unwrap(),
        value
    );
    value.ext.unknown.push(2, vec![7; 2_043]);
    let bytes = encode_canonical_body(&value).unwrap();
    assert_eq!(bytes.len(), 2_182);
    assert_eq!(
        decode_canonical_body::<DeviceAuthorizedPayload>(&bytes).unwrap(),
        value
    );
    value.ext.unknown.push(4, Vec::new());
    assert!(matches!(
        encode_canonical_body(&value),
        Err(CanonicalWireError::ExtensionTooLarge { .. })
    ));
}

#[test]
fn authorization_retains_even_extensions_when_known_fields_change() {
    let mut original = authorization();
    original.ext.unknown.push(2, vec![9; 32]);
    original.ext.unknown.push(8, vec![8; 3]);
    let signed_payload = encode_canonical_body(&original).unwrap();
    let mut read = decode_canonical_body::<DeviceAuthorizedPayload>(&signed_payload).unwrap();
    assert_eq!(encode_canonical_body(&read).unwrap(), signed_payload);
    read.device_generation = 2;
    let modified = encode_canonical_body(&read).unwrap();
    let reread = decode_canonical_body::<DeviceAuthorizedPayload>(&modified).unwrap();
    assert_eq!(reread.ext, original.ext);
    assert_eq!(reread.device_generation, 2);
}

#[test]
fn authorization_critical_fields_are_unknown_and_zero_keys_are_invalid() {
    let mut value = authorization();
    value.ext.unknown.push(3, vec![1; 32]);
    let raw = encode_canonical_body(&value).unwrap();
    assert!(matches!(
        decode_canonical_body::<DeviceAuthorizedPayload>(&raw),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(3)))
    ));
    value.signing_public_key = Ed25519PublicKey::from_bytes([0; 32]);
    assert_eq!(
        value.validate_shape_without_account(),
        Err(GovernanceShapeError::ZeroSigningKey)
    );
}

#[test]
fn malformed_regions_and_truncated_authorization_are_hard_errors() {
    let core = encode_canonical_body(&authorization()).unwrap();
    let invalid_regions: &[&[u8]] = &[
        &[0],             // Explicit empty region.
        &[2, 0, 0],       // Forbidden field zero.
        &[4, 2, 0, 2, 0], // Duplicate field.
        &[4, 4, 0, 2, 0], // Out-of-order field.
        &[3, 2, 2, 1],    // Truncated value.
        &[0x82, 0, 2, 0], // Overlong region length.
    ];
    for suffix in invalid_regions {
        let mut invalid = core.clone();
        invalid.extend_from_slice(suffix);
        let error = decode_canonical_body::<DeviceAuthorizedPayload>(&invalid).unwrap_err();
        assert!(!matches!(error, CanonicalWireError::Unknown(_)));
    }
    for length in 0..core.len() {
        assert!(decode_canonical_body::<DeviceAuthorizedPayload>(&core[..length]).is_err());
    }
    let mut too_many = authorization();
    for field in 1..=33 {
        too_many.ext.unknown.push(field * 2, Vec::new());
    }
    assert!(matches!(
        encode_canonical_body(&too_many),
        Err(CanonicalWireError::ExtensionTooLarge { .. })
    ));
}

#[test]
fn maximal_manifest_and_physical_final_region_fit_existing_bound() {
    let mut body = manifest_body(true);
    body.ext.unknown.push(2, vec![5; 251]);
    let body_bytes = encode_canonical_body(&body).unwrap();
    assert_eq!(body_bytes.len(), MANIFEST_ID_MAX_ENCODING_BYTES);
    let value = manifest(body);
    let bytes = encode_canonical_body(&value).unwrap();
    assert_eq!(bytes.len(), MANIFEST_MAX_ENCODING_BYTES);
    assert!(bytes.len() <= DeviceManifest::MAX_BODY_BYTES);
    assert_eq!(
        decode_canonical_body::<DeviceManifest>(&bytes).unwrap(),
        value
    );
    assert!(bytes.ends_with(&body_bytes));
}

#[test]
fn manifest_empty_region_is_absent_and_unknown_fields_bind_the_identifier() {
    let body = manifest_body(false);
    let empty_body_bytes = encode_canonical_body(&body).unwrap();
    let value = manifest(body.clone());
    let bytes = encode_canonical_body(&value).unwrap();
    assert_eq!(bytes.len(), empty_body_bytes.len() + 33);
    assert_eq!(
        decode_canonical_body::<DeviceManifest>(&bytes).unwrap(),
        value
    );

    let mut future = body;
    future.ext.unknown.push(2, vec![3; 32]);
    let future_id = derive_manifest_id(&future).unwrap();
    assert_ne!(future_id, value.manifest_id);
    let mut forged = value;
    forged.id_body = future;
    assert_eq!(
        forged.validate_integrity(),
        Err(ManifestShapeError::IdentifierMismatch)
    );
    forged.manifest_id = future_id;
    let exact = encode_canonical_body(&forged).unwrap();
    let decoded = decode_canonical_body::<DeviceManifest>(&exact).unwrap();
    assert_eq!(encode_canonical_body(&decoded).unwrap(), exact);
    assert_eq!(decoded.manifest_id, future_id);
}

#[test]
fn manifest_critical_region_remains_unknown_at_both_boundaries() {
    let mut body = manifest_body(false);
    body.ext.unknown.push(1, vec![4]);
    let body_bytes = encode_canonical_body(&body).unwrap();
    assert!(matches!(
        decode_canonical_body::<ManifestIdBody>(&body_bytes),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(1)))
    ));
    let bytes = encode_canonical_body(&manifest(body)).unwrap();
    assert!(matches!(
        decode_canonical_body::<DeviceManifest>(&bytes),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(1)))
    ));
}

#[test]
fn manifest_rejects_duplicate_authority_and_wrong_id() {
    let mut body = manifest_body(true);
    let mut devices = body.active_devices.as_slice().to_vec();
    devices[1].signing_public_key = devices[0].signing_public_key;
    body.active_devices = ActiveDevices::new(devices).unwrap();
    assert_eq!(
        body.validate_canonical_order(),
        Err(ManifestShapeError::DuplicateSigningKey)
    );
    let mut value = manifest(manifest_body(false));
    value.manifest_id = ManifestId::from_bytes([8; 32]);
    assert_eq!(
        value.validate_integrity(),
        Err(ManifestShapeError::IdentifierMismatch)
    );
}
