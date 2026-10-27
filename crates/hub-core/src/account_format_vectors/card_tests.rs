//! House card framing and compact authority-carrier capacity vectors.
//!
//! Core vectors validate shape only. Signatures here are fixture bytes; the
//! adjacent crypto vectors prove authentication of even and critical extensions.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::bounded::BoundedBytes;
use crate::bounded::BoundedString;
use crate::bounded::BoundedVec;
use crate::codec::CanonicalBytes;
use crate::codec::CanonicalWireError;
use crate::codec::UnknownPart;
use crate::codec::decode_canonical_body;
use crate::codec::encode_canonical_body;
use crate::governance::GovernanceRefs;
use crate::ids::AccountId;
use crate::ids::DeviceId;
use crate::ids::IrohEndpointId;
use crate::mailbox_next::authority::AccountAuthorityStart;
use crate::mailbox_next::ticket::DeviceCertificate;
use crate::manifest::ActiveDeviceEntry;
use crate::manifest::ActiveDevices;
use crate::manifest::DeviceRouteDirectAddresses;
use crate::manifest::DeviceRouteEnvelope;
use crate::manifest::DeviceRouteHintMode;
use crate::manifest::DeviceRouteUnsigned;
use crate::manifest::DirectRouteAddress;
use crate::manifest::ManifestProofBytes;
use crate::manifest::RelayUrls;
use crate::wire::Ed25519PublicKey;
use crate::wire::Ed25519Signature;
use crate::wire::WireVersion;
use crate::wire::X25519PublicKey;

fn fixture() -> (DeviceManifest, HubCard) {
    let device = ActiveDeviceEntry {
        device_id: DeviceId::from_bytes([2; 32]),
        device_generation: u32::MAX,
        signing_public_key: Ed25519PublicKey::from_bytes([3; 32]),
        encryption_public_key: X25519PublicKey::from_bytes([4; 32]),
        iroh_endpoint_id: IrohEndpointId::from_bytes([5; 32]),
    };
    let body = ManifestIdBody {
        version: WireVersion::new(),
        account_id: AccountId::from_bytes([1; 32]),
        generation: u32::MAX,
        governance_heads: GovernanceRefs::new(Vec::new()).unwrap(),
        active_devices: ActiveDevices::new(vec![device.clone()]).unwrap(),
        ext: Default::default(),
    };
    let manifest = DeviceManifest {
        version: WireVersion::new(),
        manifest_id: derive_manifest_id(&body).unwrap(),
        id_body: body,
    };
    let card = HubCard {
        version: WireVersion::new(),
        unsigned: HubCardUnsigned {
            version: WireVersion::new(),
            account_id: manifest.id_body.account_id,
            rotation_epoch: u32::MAX,
            signer_device_id: device.device_id,
            signer_device_generation: device.device_generation,
            signer_public_key: device.signing_public_key,
            iroh_endpoint_id: device.iroh_endpoint_id,
            route: None,
            manifest_id: manifest.manifest_id,
            manifest_generation: manifest.id_body.generation,
            inline_manifest_proof: None,
            ext: Default::default(),
        },
        device_signature: Ed25519Signature::from_bytes([6; 64]),
    };
    (manifest, card)
}

fn maximum_card() -> (DeviceManifest, HubCard) {
    let (manifest, mut card) = fixture();
    let relays = ["a", "b", "c", "d"]
        .into_iter()
        .map(|label| {
            let base = format!("https://{label}.example/");
            BoundedString::new(format!("{base}{}", "x".repeat(512 - base.len()))).unwrap()
        })
        .collect();
    let mut route = DeviceRouteUnsigned {
        version: WireVersion::new(),
        account_id: card.unsigned.account_id,
        device_id: card.unsigned.signer_device_id,
        device_generation: u32::MAX,
        route_generation: u64::MAX,
        issued_at_ms: u64::MAX - 600_000,
        expires_at_ms: u64::MAX,
        hint_mode: DeviceRouteHintMode::DIRECT_AND_RELAY,
        direct_addresses: DeviceRouteDirectAddresses::new(
            (1..=8)
                .map(|n| DirectRouteAddress::Ipv6 {
                    octets: [n; 16],
                    port: u16::MAX,
                })
                .collect(),
        )
        .unwrap(),
        relay_urls: RelayUrls::new(relays).unwrap(),
        ext: Default::default(),
    };
    route.ext.unknown.push(2, vec![7; 251]);
    card.unsigned.route = Some(DeviceRouteEnvelope {
        version: WireVersion::new(),
        unsigned: route,
        device_signature: Ed25519Signature::from_bytes([8; 64]),
    });
    card.unsigned.ext.unknown.push(2, vec![9; 251]);
    (manifest, card)
}

fn authority_start(manifest: &DeviceManifest, card: &HubCard) -> AccountAuthorityStart {
    let certificate = DeviceCertificate {
        device_id: card.unsigned.signer_device_id,
        device_generation: card.unsigned.signer_device_generation,
        signing_key: card.unsigned.signer_public_key.into_bytes(),
        encryption_key: [4; 32],
        pending: false,
        authorization_id: [10; 32],
        root_signature: Ed25519Signature::from_bytes([11; 64]),
        ext: Default::default(),
    };
    AccountAuthorityStart {
        account: manifest.id_body.account_id,
        manifest: BoundedBytes::new(encode_canonical_body(manifest).unwrap()).unwrap(),
        card: BoundedBytes::new(encode_canonical_body(card).unwrap()).unwrap(),
        publisher: CanonicalBytes::from_value(&certificate).unwrap(),
        revision: u64::MAX,
        governance_pages: 0,
        governance_bytes: 0,
        governance_digest: [12; 32],
        signature: Ed25519Signature::from_bytes([13; 64]),
        ext: Default::default(),
    }
}

#[test]
fn house_wrapper_keeps_one_in_place_unsigned_region_and_no_outer_region() {
    let (_, card) = fixture();
    let unsigned = encode_canonical_body(&card.unsigned).unwrap();
    let bytes = encode_canonical_body(&card).unwrap();
    assert_eq!(bytes.len(), 1 + unsigned.len() + 1 + 64);
    assert_eq!(bytes[1 + unsigned.len()], 0);
    let decoded = decode_canonical_body::<HubCard>(&bytes).unwrap();
    assert!(decoded == card);
    let mut trailing = bytes;
    trailing.push(0);
    assert!(matches!(
        decode_canonical_body::<HubCard>(&trailing),
        Err(CanonicalWireError::TrailingBytes { .. })
    ));
}

#[test]
fn largest_compact_card_fits_unchanged_authority_carrier_cap() {
    let (manifest, card) = maximum_card();
    let bytes = encode_canonical_body(&card).unwrap();
    assert_eq!(bytes.len(), 3139);
    assert!(bytes.len() < 65_536);
    let start = authority_start(&manifest, &card);
    let encoded = encode_canonical_body(&start).unwrap();
    let decoded = decode_canonical_body::<AccountAuthorityStart>(&encoded).unwrap();
    assert_eq!(decoded.card.as_slice(), bytes);
}

#[test]
fn exact_carrier_byte_cap_does_not_allow_padding_or_inline_proofs() {
    let (manifest, mut card) = fixture();
    let mut start = authority_start(&manifest, &card);
    start.card = BoundedBytes::new(vec![0; 65_536]).unwrap();
    assert!(encode_canonical_body(&start).is_err());
    assert!(BoundedBytes::<65_536>::new(vec![0; 65_537]).is_err());
    let proof = ManifestGovernanceProof {
        version: WireVersion::new(),
        manifest: CanonicalBytes::from_value(&manifest).unwrap(),
        governance_operations: BoundedVec::new(Vec::new()).unwrap(),
        checkpoint: None,
        ext: Default::default(),
    };
    card.unsigned.inline_manifest_proof =
        Some(ManifestProofBytes::new(encode_canonical_body(&proof).unwrap()).unwrap());
    let with_proof = authority_start(&manifest, &card);
    assert!(encode_canonical_body(&card).is_ok());
    assert!(encode_canonical_body(&with_proof).is_err());
}

#[test]
fn unknown_unsigned_critical_field_is_unknown_at_card_and_snapshot_boundaries() {
    let (manifest, mut card) = fixture();
    let mut start = authority_start(&manifest, &card);
    card.unsigned.ext.unknown.push(3, vec![1]);
    let raw = postcard::to_allocvec(&card).unwrap();
    assert!(matches!(
        decode_canonical_body::<HubCard>(&raw),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(3)))
    ));
    start.card = BoundedBytes::new(raw).unwrap();
    assert!(matches!(
        encode_canonical_body(&start),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(3)))
    ));
}
