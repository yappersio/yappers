//! Current card signatures authenticate exact house extension bytes and selectors.
//!
//! Correctly signed critical-field fixtures prove that successful Ed25519 alone
//! never grants route authority for data this reader does not understand.
#![allow(clippy::unwrap_used)]

use super::*;
use crate::{DeviceKeyBundle, provider, provider::SigningSecret};
use hub_core::{
    codec::{OpaqueExtensions, decode_canonical_body, encode_canonical_body},
    domains::{SignatureDomain, signature_preimage},
    governance::GovernanceRefs,
    hub_card::{HubCard, HubCardUnsigned},
    ids::{AccountId, DeviceId, IrohEndpointId},
    manifest::{ActiveDeviceEntry, ActiveDevices},
    manifest::{DeviceManifest, ManifestIdBody, derive_manifest_id},
    wire::WireVersion,
};
use zeroize::Zeroizing;

fn fixture() -> (DeviceKeyBundle, DeviceManifest, HubCardUnsigned) {
    let device = DeviceKeyBundle::from_secret_parts(
        DeviceId::from_bytes([2; 32]),
        1,
        Zeroizing::new([9; 32]),
        Zeroizing::new([10; 32]),
    )
    .unwrap();
    let id_body = ManifestIdBody {
        version: WireVersion::new(),
        account_id: AccountId::from_bytes([1; 32]),
        generation: 1,
        governance_heads: GovernanceRefs::new(Vec::new()).unwrap(),
        active_devices: ActiveDevices::new(vec![ActiveDeviceEntry {
            device_id: device.device_id(),
            device_generation: device.generation(),
            signing_public_key: device.signing_key().public_key(),
            encryption_public_key: device.encryption_key().public_key(),
            iroh_endpoint_id: IrohEndpointId::from_bytes([5; 32]),
        }])
        .unwrap(),
        ext: Default::default(),
    };
    let manifest = DeviceManifest {
        version: WireVersion::new(),
        manifest_id: derive_manifest_id(&id_body).unwrap(),
        id_body,
    };
    let unsigned = HubCardUnsigned {
        version: WireVersion::new(),
        account_id: manifest.id_body.account_id,
        rotation_epoch: 1,
        signer_device_id: device.device_id(),
        signer_device_generation: device.generation(),
        signer_public_key: device.signing_key().public_key(),
        iroh_endpoint_id: IrohEndpointId::from_bytes([5; 32]),
        route: None,
        manifest_id: manifest.manifest_id,
        manifest_generation: 1,
        inline_manifest_proof: None,
        ext: Default::default(),
    };
    (device, manifest, unsigned)
}

#[test]
fn correctly_signed_even_fields_roundtrip_under_the_existing_house_domain() {
    let (device, manifest, mut unsigned) = fixture();
    unsigned.ext = postcard::from_bytes(&[3, 2, 1, 9]).unwrap();
    let card = device.sign_hub_card(unsigned).unwrap();
    verify_account_card_signature(&card).unwrap();
    verify_account_card_for_current_manifest(&card, &manifest).unwrap();
    let preimage = signature_preimage(
        SignatureDomain::HubCard,
        &encode_canonical_body(&card.unsigned).unwrap(),
    )
    .unwrap();
    provider::verify_strict(
        card.unsigned.signer_public_key,
        &preimage,
        card.device_signature,
    )
    .unwrap();
    let bytes = encode_canonical_body(&card).unwrap();
    let decoded = decode_canonical_body::<HubCard>(&bytes).unwrap();
    assert_eq!(encode_canonical_body(&decoded).unwrap(), bytes);
    assert_eq!(decoded.device_signature, card.device_signature);
    let mut stripped = decoded;
    stripped.unsigned.ext = Default::default();
    assert!(matches!(
        verify_account_card_signature(&stripped),
        Err(CryptoError::InvalidSignature)
    ));
    let mut altered = card;
    altered.unsigned.rotation_epoch = 2;
    assert!(matches!(
        verify_account_card_signature(&altered),
        Err(CryptoError::InvalidSignature)
    ));
}

#[test]
fn complete_e256_region_is_signed_without_an_outer_extension() {
    let (device, manifest, mut unsigned) = fixture();
    let mut region = vec![0xfe, 0x01, 2, 0xfb, 0x01];
    region.extend_from_slice(&[19; 251]);
    unsigned.ext = postcard::from_bytes(&region).unwrap();
    let card = device.sign_hub_card(unsigned).unwrap();
    verify_account_card_for_current_manifest(&card, &manifest).unwrap();
    let unsigned = encode_canonical_body(&card.unsigned).unwrap();
    let encoded = encode_canonical_body(&card).unwrap();
    assert_eq!(encoded.len(), 1 + unsigned.len() + 64);
    let parsed = decode_canonical_body::<HubCard>(&encoded).unwrap();
    verify_account_card_signature(&parsed).unwrap();
    assert_eq!(encode_canonical_body(&parsed).unwrap(), encoded);
}

#[test]
fn valid_signature_over_critical_field_never_bypasses_understood_body_gate() {
    let (device, manifest, mut unsigned) = fixture();
    let critical: OpaqueExtensions = postcard::from_bytes(&[3, 3, 1, 9]).unwrap();
    unsigned.ext = critical;
    let (seed, _encryption) = device.secret_parts();
    let signer = SigningSecret::from_seed(seed);
    let signature =
        crate::signing::sign_canonical(&signer, SignatureDomain::HubCard, &unsigned).unwrap();
    let preimage = signature_preimage(
        SignatureDomain::HubCard,
        &encode_canonical_body(&unsigned).unwrap(),
    )
    .unwrap();
    provider::verify_strict(unsigned.signer_public_key, &preimage, signature).unwrap();
    assert!(matches!(
        device.sign_hub_card(unsigned.clone()),
        Err(CryptoError::UnsupportedMailboxBody)
    ));
    let card = HubCard {
        version: WireVersion::new(),
        unsigned,
        device_signature: signature,
    };
    assert!(matches!(
        verify_account_card_signature(&card),
        Err(CryptoError::UnsupportedMailboxBody)
    ));
    assert!(matches!(
        verify_account_card_for_current_manifest(&card, &manifest),
        Err(CryptoError::UnsupportedMailboxBody)
    ));
}

#[test]
fn signing_identity_and_current_manifest_selectors_remain_required() {
    let (device, mut manifest, mut unsigned) = fixture();
    unsigned.signer_device_generation = 2;
    assert!(matches!(
        device.sign_hub_card(unsigned.clone()),
        Err(CryptoError::SigningIdentityMismatch)
    ));
    unsigned.signer_device_generation = 1;
    let card = device.sign_hub_card(unsigned).unwrap();
    manifest.id_body.generation = 2;
    manifest.manifest_id = derive_manifest_id(&manifest.id_body).unwrap();
    assert!(matches!(
        verify_account_card_for_current_manifest(&card, &manifest),
        Err(CryptoError::SelectorMismatch)
    ));
}
