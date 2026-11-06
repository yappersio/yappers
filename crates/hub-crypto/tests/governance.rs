#[path = "../../hub-core/tests/support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    governance::{
        DeviceAuthorizedPayload, GovernanceActionPayload, GovernanceOpIdBody, GovernanceRefs,
        GovernanceUnsigned, derive_governance_op_id,
    },
    ids::{IrohEndpointId, OperationId},
    manifest::{
        ActiveDeviceEntry, ActiveDevices, DeviceManifest, DeviceManifestCheckpointUnsigned,
        GovernanceProofOperations, ManifestGovernanceProof, ManifestIdBody, derive_manifest_id,
    },
    wire::{
        Ed25519Signature, GovernanceActionKind, SparseMerkleRoot, WireVersion, X25519PublicKey,
    },
};
use hub_crypto::{
    AccountMnemonic, CryptoError, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey,
    verify_governance_operation_crypto, verify_manifest_governance_proof, verify_root_governance,
};

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        self.0 = self.0.wrapping_add(1);
        destination.fill(self.0);
        Ok(())
    }
}

#[test]
fn cryptographic_manifest_proof_verifies_without_reducing_governance_semantics() {
    let fixture = Fixture::new();

    let verified = verify_manifest_governance_proof(&fixture.proof).unwrap();

    assert_eq!(
        verified.manifest(),
        &fixture.proof.manifest.decode().unwrap()
    );
    assert_eq!(verified.proof(), &fixture.proof);
    assert!(format!("{verified:?}").contains("governance_operation_count: 1"));
}

#[test]
fn manifest_proof_rejects_root_checkpoint_and_nested_authorization_key_tamper() {
    let fixture = Fixture::new();

    let mut root_tamper = fixture.proof.clone();
    let mut operations = root_tamper.governance_operations.into_inner();
    operations[0].signature = tampered_signature(operations[0].signature);
    root_tamper.governance_operations = GovernanceProofOperations::new(operations).unwrap();
    assert_eq!(
        verify_manifest_governance_proof(&root_tamper).unwrap_err(),
        CryptoError::InvalidSignature
    );

    let mut checkpoint_tamper = fixture.proof.clone();
    let checkpoint = checkpoint_tamper.checkpoint.as_mut().unwrap();
    checkpoint.root_signature = tampered_signature(checkpoint.root_signature);
    assert_eq!(
        verify_manifest_governance_proof(&checkpoint_tamper).unwrap_err(),
        CryptoError::InvalidSignature
    );

    let operation = &fixture.proof.governance_operations.as_slice()[0];
    let mut payload = hub_core::codec::decode_canonical_body::<DeviceAuthorizedPayload>(
        operation.unsigned.id_body.action_payload.as_slice(),
    )
    .unwrap();
    payload.encryption_public_key = X25519PublicKey::from_bytes([
        1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0,
    ]);
    let malformed_authorize = sign_authorize_payload(&fixture.root, payload);
    assert_eq!(
        verify_governance_operation_crypto(fixture.root.account_id(), &malformed_authorize)
            .unwrap_err(),
        CryptoError::InvalidPublicKey
    );
    let mut binding_tamper = fixture.proof.clone();
    binding_tamper.governance_operations =
        GovernanceProofOperations::new(vec![malformed_authorize]).unwrap();
    assert_eq!(
        verify_manifest_governance_proof(&binding_tamper).unwrap_err(),
        CryptoError::InvalidPublicKey
    );
}

#[test]
fn manifest_proof_rejects_low_order_active_encryption_key_and_missing_evidence() {
    let fixture = Fixture::new();
    let mut low_order = fixture.proof.clone();
    let mut manifest = low_order.manifest.decode().unwrap();
    let mut active_devices = manifest.id_body.active_devices.into_inner();
    active_devices[0].encryption_public_key = X25519PublicKey::from_bytes([
        1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0,
    ]);
    manifest.id_body.active_devices = ActiveDevices::new(active_devices).unwrap();
    manifest.manifest_id = derive_manifest_id(&manifest.id_body).unwrap();
    low_order.manifest = hub_core::codec::CanonicalBytes::from_value(&manifest).unwrap();
    low_order.checkpoint = Some(
        fixture
            .root
            .sign_manifest_checkpoint(checkpoint_unsigned(&manifest))
            .unwrap(),
    );
    assert_eq!(
        verify_manifest_governance_proof(&low_order).unwrap_err(),
        CryptoError::InvalidPublicKey
    );

    let operation = &fixture.proof.governance_operations.as_slice()[0];
    let mut payload = hub_core::codec::decode_canonical_body::<DeviceAuthorizedPayload>(
        operation.unsigned.id_body.action_payload.as_slice(),
    )
    .unwrap();
    payload.encryption_public_key = X25519PublicKey::from_bytes([
        1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0,
    ]);
    let low_order_authorize = sign_authorize_payload(&fixture.root, payload);
    assert_eq!(
        verify_governance_operation_crypto(fixture.root.account_id(), &low_order_authorize)
            .unwrap_err(),
        CryptoError::InvalidPublicKey
    );

    let mut missing = fixture.proof;
    missing.governance_operations = GovernanceProofOperations::new(Vec::new()).unwrap();
    assert!(missing.checkpoint.is_some());
    assert_eq!(
        verify_manifest_governance_proof(&missing).unwrap_err(),
        CryptoError::MissingGovernanceEvidence
    );
}

#[test]
fn root_governance_constructors_reject_invalid_stable_endpoint_and_freeze_points() {
    let fixture = Fixture::new();
    assert_eq!(
        fixture
            .root
            .authorize_device(
                &fixture.device,
                IrohEndpointId::from_bytes([0; 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap_err(),
        CryptoError::InvalidProtocolBody
    );

    assert_eq!(
        fixture
            .root
            .revoke_device_with_lanes(
                fixture.device.device_id(),
                fixture.device.generation(),
                1,
                None,
                hub_core::wire::SparseMerkleRoot::from_bytes([0; 32]),
                None,
                GovernanceRefs::new(vec![fixture.authorize_id]).unwrap(),
                1,
                1,
            )
            .unwrap_err(),
        CryptoError::InvalidProtocolBody
    );

    let revoke = fixture
        .root
        .revoke_device_with_lanes(
            fixture.device.device_id(),
            fixture.device.generation(),
            1,
            Some(OperationId::from_bytes([7; 32])),
            hub_core::wire::SparseMerkleRoot::from_bytes([0; 32]),
            None,
            GovernanceRefs::new(vec![fixture.authorize_id]).unwrap(),
            1,
            1,
        )
        .unwrap();
    verify_root_governance(fixture.root.account_id(), &revoke).unwrap();
    verify_governance_operation_crypto(fixture.root.account_id(), &revoke).unwrap();

    let revoke_with_lanes = fixture
        .root
        .revoke_device_with_lanes(
            fixture.device.device_id(),
            fixture.device.generation(),
            1,
            Some(OperationId::from_bytes([8; 32])),
            SparseMerkleRoot::from_bytes([9; 32]),
            None,
            GovernanceRefs::new(vec![fixture.authorize_id]).unwrap(),
            1,
            1,
        )
        .unwrap();
    assert_eq!(
        revoke_with_lanes.unsigned.id_body.action_kind,
        GovernanceActionKind::REVOKE_WITH_LANES
    );
    verify_governance_operation_crypto(fixture.root.account_id(), &revoke_with_lanes).unwrap();
}

#[test]
fn root_can_authorize_verified_public_device_material_without_device_secrets() {
    let fixture = Fixture::new();
    let expected = fixture.proof.governance_operations.as_slice()[0].clone();
    let payload = hub_core::codec::decode_canonical_body::<DeviceAuthorizedPayload>(
        expected.unsigned.id_body.action_payload.as_slice(),
    )
    .unwrap();

    let authorized = fixture
        .root
        .authorize_device_payload(payload, GovernanceRefs::new(Vec::new()).unwrap(), 0)
        .unwrap();

    assert_eq!(authorized, expected);
}

struct Fixture {
    root: RootSigningKey,
    device: DeviceKeyBundle,

    authorize_id: hub_core::ids::GovernanceOpId,
    proof: ManifestGovernanceProof,
}

impl Fixture {
    fn new() -> Self {
        let root = AccountMnemonic::import(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        )
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
        let mut entropy = PatternEntropy(40);
        let device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
        let endpoint_id = IrohEndpointId::from_bytes([9; 32]);

        let authorize = root
            .authorize_device(
                &device,
                endpoint_id,
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let authorize_id = authorize.unsigned.governance_op_id;
        let manifest = manifest(&root, &device, endpoint_id, authorize_id);
        let checkpoint = root
            .sign_manifest_checkpoint(checkpoint_unsigned(&manifest))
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

            authorize_id,
            proof,
        }
    }
}

fn manifest(
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    iroh_endpoint_id: IrohEndpointId,

    authorize_id: hub_core::ids::GovernanceOpId,
) -> DeviceManifest {
    let id_body = ManifestIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: root.account_id(),
        generation: 1,
        governance_heads: GovernanceRefs::new(vec![authorize_id]).unwrap(),
        active_devices: ActiveDevices::new(vec![ActiveDeviceEntry {
            device_id: device.device_id(),
            device_generation: device.generation(),
            signing_public_key: device.signing_key().public_key(),
            encryption_public_key: device.encryption_key().public_key(),
            iroh_endpoint_id,
        }])
        .unwrap(),
    };
    DeviceManifest {
        version: WireVersion::new(),
        manifest_id: derive_manifest_id(&id_body).unwrap(),
        id_body,
    }
}

fn checkpoint_unsigned(manifest: &DeviceManifest) -> DeviceManifestCheckpointUnsigned {
    DeviceManifestCheckpointUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: manifest.id_body.account_id,
        manifest_id: manifest.manifest_id,
        manifest_generation: manifest.id_body.generation,
        governance_heads: manifest.id_body.governance_heads.clone(),
    }
}

fn sign_authorize_payload(
    root: &RootSigningKey,
    payload: DeviceAuthorizedPayload,
) -> hub_core::governance::GovernanceEnvelope {
    let id_body = GovernanceOpIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: root.account_id(),
        parents: GovernanceRefs::new(Vec::new()).unwrap(),
        logical_height: 0,
        action_kind: GovernanceActionKind::AUTHORIZE,
        action_schema_version: 1,
        action_payload: GovernanceActionPayload::new(encode_canonical_body(&payload).unwrap())
            .unwrap(),
    };
    root.sign_governance(GovernanceUnsigned {
        version: WireVersion::new(),
        governance_op_id: derive_governance_op_id(&id_body).unwrap(),
        id_body,
    })
    .unwrap()
}

fn tampered_signature(signature: Ed25519Signature) -> Ed25519Signature {
    let mut bytes = signature.into_bytes();
    bytes[0] ^= 1;
    Ed25519Signature::from_bytes(bytes)
}
