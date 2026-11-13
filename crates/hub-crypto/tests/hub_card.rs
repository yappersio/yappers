#[path = "../../hub-core/tests/support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    governance::GovernanceRefs,
    hub_card::HubCardUnsigned,
    ids::IrohEndpointId,
    manifest::{
        ActiveDeviceEntry, ActiveDevices, DeviceManifest, DeviceManifestCheckpointUnsigned,
        DeviceRouteDirectAddresses, DeviceRouteEnvelope, DeviceRouteHintMode, DeviceRouteUnsigned,
        GovernanceProofOperations, ManifestGovernanceProof, ManifestIdBody, ManifestProofBytes,
        RelayUrls, derive_manifest_id,
    },
    wire::{Ed25519Signature, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, CryptoError, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey,
    verify_device_route_signature, verify_hub_card,
};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        self.0 = self.0.wrapping_add(1);
        destination.fill(self.0);
        Ok(())
    }
}

struct Fixture {
    root: RootSigningKey,
    device: DeviceKeyBundle,
    proof: ManifestGovernanceProof,
    route_generation: u64,
}

impl Fixture {
    fn new(route_generation: u64) -> Self {
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(40)).unwrap();
        let endpoint_id = IrohEndpointId::from_bytes([9; 32]);
        let authorize = root
            .authorize_device(
                &device,
                endpoint_id,
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let id_body = ManifestIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: root.account_id(),
            generation: 1,
            governance_heads: GovernanceRefs::new(vec![authorize.unsigned.governance_op_id])
                .unwrap(),
            active_devices: ActiveDevices::new(vec![ActiveDeviceEntry {
                device_id: device.device_id(),
                device_generation: device.generation(),
                signing_public_key: device.signing_key().public_key(),
                encryption_public_key: device.encryption_key().public_key(),
                iroh_endpoint_id: endpoint_id,
            }])
            .unwrap(),
        };
        let manifest = DeviceManifest {
            version: WireVersion::new(),
            manifest_id: derive_manifest_id(&id_body).unwrap(),
            id_body,
        };
        let checkpoint = root
            .sign_manifest_checkpoint(DeviceManifestCheckpointUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: root.account_id(),
                manifest_id: manifest.manifest_id,
                manifest_generation: manifest.id_body.generation,
                governance_heads: manifest.id_body.governance_heads.clone(),
            })
            .unwrap();
        let proof = ManifestGovernanceProof {
            ext: Default::default(),
            version: WireVersion::new(),
            manifest: hub_core::codec::CanonicalBytes::from_value(&(manifest))
                .expect("canonical manifest fixture"),
            governance_operations: GovernanceProofOperations::new(vec![authorize]).unwrap(),
            checkpoint: Some(checkpoint),
        };
        Self {
            root,
            device,
            proof,
            route_generation,
        }
    }

    fn unsigned(&self, route: DeviceRouteEnvelope) -> HubCardUnsigned {
        let manifest = self.proof.manifest.decode().unwrap();
        let entry = &manifest.id_body.active_devices.as_slice()[0];
        HubCardUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: self.root.account_id(),
            rotation_epoch: 3,
            signer_device_id: self.device.device_id(),
            signer_device_generation: self.device.generation(),
            signer_public_key: self.device.signing_key().public_key(),
            iroh_endpoint_id: entry.iroh_endpoint_id,
            route: Some(route),
            manifest_id: manifest.manifest_id,
            manifest_generation: manifest.id_body.generation,
            inline_manifest_proof: Some(
                ManifestProofBytes::new(encode_canonical_body(&self.proof).unwrap()).unwrap(),
            ),
        }
    }

    fn card(&self) -> hub_core::hub_card::HubCard {
        self.device
            .sign_hub_card(self.unsigned(route(
                self.root.account_id(),
                &self.device,
                self.route_generation,
            )))
            .unwrap()
    }
}

#[test]
fn signed_hub_card_verifies_against_its_resolved_manifest() {
    let fixture = Fixture::new(1);
    let card = fixture.card();

    let verified = verify_hub_card(
        &card,
        &hub_crypto::TestValidatedManifest(&fixture.proof.manifest.decode().unwrap()),
    )
    .unwrap();

    assert_eq!(verified.card(), &card);
    assert_eq!(
        verified.resolved_manifest(),
        &fixture.proof.manifest.decode().unwrap()
    );
    assert!(format!("{verified:?}").contains("rotation_epoch: 3"));
}

#[test]
fn hub_card_rejects_signature_and_signed_body_tamper() {
    let fixture = Fixture::new(1);
    let mut signature_tamper = fixture.card();
    signature_tamper.device_signature = tampered(signature_tamper.device_signature);
    assert_eq!(
        verify_hub_card(
            &signature_tamper,
            &hub_crypto::TestValidatedManifest(&fixture.proof.manifest.decode().unwrap())
        )
        .unwrap_err(),
        CryptoError::InvalidSignature
    );

    let mut body_tamper = fixture.card();
    body_tamper.unsigned.rotation_epoch += 1;
    assert_eq!(
        verify_hub_card(
            &body_tamper,
            &hub_crypto::TestValidatedManifest(&fixture.proof.manifest.decode().unwrap())
        )
        .unwrap_err(),
        CryptoError::InvalidSignature
    );
}

#[test]
fn hub_card_signing_rejects_wrong_local_selector_and_route_signature() {
    let fixture = Fixture::new(1);
    let baseline = route(fixture.root.account_id(), &fixture.device, 1);
    let mut wrong_selector = fixture.unsigned(baseline.clone());
    wrong_selector.signer_device_generation += 1;
    assert_eq!(
        fixture.device.sign_hub_card(wrong_selector).unwrap_err(),
        CryptoError::SigningIdentityMismatch
    );

    let mut bad_route = baseline;
    bad_route.device_signature = tampered(bad_route.device_signature);
    assert_eq!(
        fixture
            .device
            .sign_hub_card(fixture.unsigned(bad_route))
            .unwrap_err(),
        CryptoError::InvalidSignature
    );
}

#[test]
fn hub_card_rejects_tampered_inline_governance_proof() {
    let fixture = Fixture::new(1);
    let mut card = fixture.card();
    let mut proof = fixture.proof.clone();
    let mut operations = proof.governance_operations.into_inner();
    operations[0].signature = tampered(operations[0].signature);
    proof.governance_operations = GovernanceProofOperations::new(operations).unwrap();
    card.unsigned.inline_manifest_proof =
        Some(ManifestProofBytes::new(encode_canonical_body(&proof).unwrap()).unwrap());

    assert_eq!(
        verify_hub_card(
            &card,
            &hub_crypto::TestValidatedManifest(&fixture.proof.manifest.decode().unwrap())
        )
        .unwrap_err(),
        CryptoError::InvalidSignature
    );
}

#[test]
fn hub_card_accepts_independently_signed_route_generations() {
    let fixture = Fixture::new(1);
    let fresh = route(fixture.root.account_id(), &fixture.device, 2);
    let fresh_card = fixture
        .device
        .sign_hub_card(fixture.unsigned(fresh.clone()))
        .unwrap();
    assert_eq!(
        verify_hub_card(
            &fresh_card,
            &hub_crypto::TestValidatedManifest(&fixture.proof.manifest.decode().unwrap())
        )
        .unwrap()
        .card()
        .unsigned
        .route,
        Some(fresh)
    );

    let equal_generation = route(fixture.root.account_id(), &fixture.device, 1);
    fixture
        .device
        .sign_hub_card(fixture.unsigned(equal_generation))
        .unwrap();
    let newer_baseline = Fixture::new(2);
    let lower_generation = route(newer_baseline.root.account_id(), &newer_baseline.device, 1);
    newer_baseline
        .device
        .sign_hub_card(newer_baseline.unsigned(lower_generation))
        .unwrap();
}

#[test]
fn proofless_hub_card_allows_route_churn() {
    let fixture = Fixture::new(2);
    let mut rollback = fixture.unsigned(route(fixture.root.account_id(), &fixture.device, 1));
    rollback.inline_manifest_proof = None;
    let rollback = fixture.device.sign_hub_card(rollback).unwrap();
    verify_hub_card(
        &rollback,
        &hub_crypto::TestValidatedManifest(&fixture.proof.manifest.decode().unwrap()),
    )
    .unwrap();

    let fixture = Fixture::new(1);
    let mut conflict = fixture.unsigned(route(fixture.root.account_id(), &fixture.device, 1));
    conflict.inline_manifest_proof = None;
    let conflict = fixture.device.sign_hub_card(conflict).unwrap();
    verify_hub_card(
        &conflict,
        &hub_crypto::TestValidatedManifest(&fixture.proof.manifest.decode().unwrap()),
    )
    .unwrap();

    let mut unsigned = fixture.unsigned(route(fixture.root.account_id(), &fixture.device, 1));
    unsigned.inline_manifest_proof = None;
    let mut signature_tamper = fixture.device.sign_hub_card(unsigned).unwrap();
    signature_tamper.device_signature = tampered(signature_tamper.device_signature);
    assert_eq!(
        verify_hub_card(
            &signature_tamper,
            &hub_crypto::TestValidatedManifest(&fixture.proof.manifest.decode().unwrap())
        )
        .unwrap_err(),
        CryptoError::InvalidSignature
    );
}

#[test]
fn manifest_duplicate_stable_endpoint_is_rejected_before_hub_card_verification() {
    let fixture = Fixture::new(1);
    let other = DeviceKeyBundle::generate(1, &mut PatternEntropy(90)).unwrap();
    let mut manifest = fixture.proof.manifest.decode().unwrap().clone();
    let mut entries = manifest.id_body.active_devices.clone().into_inner();
    entries.push(ActiveDeviceEntry {
        device_id: other.device_id(),
        device_generation: other.generation(),
        signing_public_key: other.signing_key().public_key(),
        encryption_public_key: other.encryption_key().public_key(),
        iroh_endpoint_id: IrohEndpointId::from_bytes([9; 32]),
    });
    entries.sort_by_key(|entry| entry.device_id);
    manifest.id_body.active_devices = ActiveDevices::new(entries).unwrap();
    let mut unsigned = fixture.unsigned(route(fixture.root.account_id(), &fixture.device, 2));
    unsigned.inline_manifest_proof = None;
    unsigned.manifest_id = manifest.manifest_id;
    let card = fixture.device.sign_hub_card(unsigned).unwrap();
    assert_eq!(
        verify_hub_card(&card, &hub_crypto::TestValidatedManifest(&manifest)).unwrap_err(),
        CryptoError::InvalidProtocolBody
    );
}

#[test]
fn proofless_hub_card_rejects_stable_endpoint_substitution() {
    let fixture = Fixture::new(1);
    let mut unsigned = fixture.unsigned(route(fixture.root.account_id(), &fixture.device, 1));
    unsigned.inline_manifest_proof = None;
    unsigned.iroh_endpoint_id = IrohEndpointId::from_bytes([0x63; 32]);
    let card = fixture.device.sign_hub_card(unsigned).unwrap();
    assert_eq!(
        verify_hub_card(
            &card,
            &hub_crypto::TestValidatedManifest(&fixture.proof.manifest.decode().unwrap())
        )
        .unwrap_err(),
        CryptoError::SelectorMismatch
    );
}

fn route(
    account_id: hub_core::ids::AccountId,
    device: &DeviceKeyBundle,
    route_generation: u64,
) -> DeviceRouteEnvelope {
    let route = device
        .sign_device_route(DeviceRouteUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
            route_generation,
            issued_at_ms: 1_000,
            expires_at_ms: 2_000,
            hint_mode: DeviceRouteHintMode::ENDPOINT_ONLY,
            direct_addresses: DeviceRouteDirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap();
    verify_device_route_signature(device.signing_key().public_key(), &route).unwrap();
    route
}

fn tampered(signature: Ed25519Signature) -> Ed25519Signature {
    let mut bytes = signature.into_bytes();
    bytes[0] ^= 1;
    Ed25519Signature::from_bytes(bytes)
}
