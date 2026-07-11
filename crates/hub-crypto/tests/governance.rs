use hub_core::{
    codec::encode_canonical_body,
    governance::{
        DeviceAuthorizedPayloadV1, GovernanceActionPayloadV1, GovernanceOpIdBodyV1,
        GovernanceRefsV1, RootGovernanceUnsignedV1, derive_governance_op_id,
    },
    ids::{IrohEndpointId, MailboxInboxId, OperationId},
    manifest::{
        ActiveDeviceEntryV1, ActiveDevicesV1, DeviceManifestCheckpointUnsignedV1, DeviceManifestV1,
        DirectAddressesV1, GovernanceProofOperationsV1, ManifestGovernanceProofV1,
        ManifestIdBodyV1, RelayUrlsV1, TransportBindingUnsignedV1, derive_manifest_id,
    },
    wire::{
        Ed25519SignatureV1, GovernanceActionKindV1, SparseMerkleRootV1, WireVersionV1,
        X25519PublicKeyV1,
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

    assert_eq!(verified.manifest(), &fixture.proof.manifest);
    assert_eq!(verified.proof(), &fixture.proof);
    assert!(format!("{verified:?}").contains("governance_operation_count: 1"));
}

#[test]
fn manifest_proof_rejects_root_checkpoint_and_nested_binding_tamper() {
    let fixture = Fixture::new();

    let mut root_tamper = fixture.proof.clone();
    let mut operations = root_tamper.governance_operations.into_inner();
    operations[0].root_signature = tampered_signature(operations[0].root_signature);
    root_tamper.governance_operations = GovernanceProofOperationsV1::new(operations).unwrap();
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
    let mut payload = hub_core::codec::decode_canonical_body::<DeviceAuthorizedPayloadV1>(
        operation.unsigned.id_body.action_payload.as_slice(),
    )
    .unwrap();
    payload.initial_transport_binding.device_signature =
        tampered_signature(payload.initial_transport_binding.device_signature);
    let malformed_authorize = sign_authorize_payload(&fixture.root, payload);
    assert_eq!(
        verify_governance_operation_crypto(fixture.root.account_id(), &malformed_authorize)
            .unwrap_err(),
        CryptoError::InvalidSignature
    );
    let mut binding_tamper = fixture.proof.clone();
    binding_tamper.governance_operations =
        GovernanceProofOperationsV1::new(vec![malformed_authorize]).unwrap();
    assert_eq!(
        verify_manifest_governance_proof(&binding_tamper).unwrap_err(),
        CryptoError::InvalidSignature
    );
}

#[test]
fn manifest_proof_rejects_low_order_active_encryption_key_and_missing_evidence() {
    let fixture = Fixture::new();
    let mut low_order = fixture.proof.clone();
    let mut active_devices = low_order.manifest.id_body.active_devices.into_inner();
    active_devices[0].encryption_public_key = X25519PublicKeyV1::from_bytes([0; 32]);
    low_order.manifest.id_body.active_devices = ActiveDevicesV1::new(active_devices).unwrap();
    low_order.manifest.manifest_id = derive_manifest_id(&low_order.manifest.id_body).unwrap();
    low_order.checkpoint = Some(
        fixture
            .root
            .sign_manifest_checkpoint(checkpoint_unsigned(&low_order.manifest))
            .unwrap(),
    );
    assert_eq!(
        verify_manifest_governance_proof(&low_order).unwrap_err(),
        CryptoError::InvalidPublicKey
    );

    let operation = &fixture.proof.governance_operations.as_slice()[0];
    let mut payload = hub_core::codec::decode_canonical_body::<DeviceAuthorizedPayloadV1>(
        operation.unsigned.id_body.action_payload.as_slice(),
    )
    .unwrap();
    payload.encryption_public_key = X25519PublicKeyV1::from_bytes([0; 32]);
    let low_order_authorize = sign_authorize_payload(&fixture.root, payload);
    assert_eq!(
        verify_governance_operation_crypto(fixture.root.account_id(), &low_order_authorize)
            .unwrap_err(),
        CryptoError::InvalidPublicKey
    );

    let mut missing = fixture.proof;
    missing.governance_operations = GovernanceProofOperationsV1::new(Vec::new()).unwrap();
    assert!(missing.checkpoint.is_some());
    assert_eq!(
        verify_manifest_governance_proof(&missing).unwrap_err(),
        CryptoError::MissingGovernanceEvidence
    );
}

#[test]
fn root_governance_constructors_reject_invalid_binding_and_freeze_points() {
    let fixture = Fixture::new();
    let mut binding = fixture.binding;
    binding.device_signature = tampered_signature(binding.device_signature);
    assert_eq!(
        fixture
            .root
            .authorize_device(
                &fixture.device,
                binding,
                fixture.mailbox_inbox_id,
                GovernanceRefsV1::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap_err(),
        CryptoError::InvalidSignature
    );

    assert_eq!(
        fixture
            .root
            .revoke_device(
                fixture.device.device_id(),
                fixture.device.generation(),
                1,
                None,
                GovernanceRefsV1::new(vec![fixture.authorize_id]).unwrap(),
                1,
            )
            .unwrap_err(),
        CryptoError::InvalidProtocolBody
    );

    let revoke = fixture
        .root
        .revoke_device(
            fixture.device.device_id(),
            fixture.device.generation(),
            1,
            Some(OperationId::from_bytes([7; 32])),
            GovernanceRefsV1::new(vec![fixture.authorize_id]).unwrap(),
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
            SparseMerkleRootV1::from_bytes([9; 32]),
            GovernanceRefsV1::new(vec![fixture.authorize_id]).unwrap(),
            1,
        )
        .unwrap();
    assert_eq!(
        revoke_with_lanes.unsigned.id_body.action_kind,
        GovernanceActionKindV1::REVOKE_WITH_LANES
    );
    verify_governance_operation_crypto(fixture.root.account_id(), &revoke_with_lanes).unwrap();
}

struct Fixture {
    root: RootSigningKey,
    device: DeviceKeyBundle,
    binding: hub_core::manifest::TransportBindingV1,
    mailbox_inbox_id: MailboxInboxId,
    authorize_id: hub_core::ids::GovernanceOpId,
    proof: ManifestGovernanceProofV1,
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
        let binding = device
            .sign_transport_binding(TransportBindingUnsignedV1 {
                version: WireVersionV1::new(),
                account_id: root.account_id(),
                device_id: device.device_id(),
                device_generation: device.generation(),
                iroh_endpoint_id: IrohEndpointId::from_bytes([9; 32]),
                addressing_generation: 1,
                direct_addresses: DirectAddressesV1::new(Vec::new()).unwrap(),
                relay_urls: RelayUrlsV1::new(Vec::new()).unwrap(),
            })
            .unwrap();
        let mailbox_inbox_id = MailboxInboxId::from_bytes([8; 32]);
        let authorize = root
            .authorize_device(
                &device,
                binding.clone(),
                mailbox_inbox_id,
                GovernanceRefsV1::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let authorize_id = authorize.unsigned.governance_op_id;
        let manifest = manifest(
            &root,
            &device,
            binding.clone(),
            mailbox_inbox_id,
            authorize_id,
        );
        let checkpoint = root
            .sign_manifest_checkpoint(checkpoint_unsigned(&manifest))
            .unwrap();
        let proof = ManifestGovernanceProofV1 {
            version: WireVersionV1::new(),
            manifest,
            governance_operations: GovernanceProofOperationsV1::new(vec![authorize]).unwrap(),
            checkpoint: Some(checkpoint),
        };

        Self {
            root,
            device,
            binding,
            mailbox_inbox_id,
            authorize_id,
            proof,
        }
    }
}

fn manifest(
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    binding: hub_core::manifest::TransportBindingV1,
    mailbox_inbox_id: MailboxInboxId,
    authorize_id: hub_core::ids::GovernanceOpId,
) -> DeviceManifestV1 {
    let id_body = ManifestIdBodyV1 {
        version: WireVersionV1::new(),
        account_id: root.account_id(),
        generation: 1,
        governance_heads: GovernanceRefsV1::new(vec![authorize_id]).unwrap(),
        active_devices: ActiveDevicesV1::new(vec![ActiveDeviceEntryV1 {
            device_id: device.device_id(),
            device_generation: device.generation(),
            signing_public_key: device.signing_key().public_key(),
            encryption_public_key: device.encryption_key().public_key(),
            transport_binding: binding,
        }])
        .unwrap(),
        mailbox_inbox_id,
    };
    DeviceManifestV1 {
        version: WireVersionV1::new(),
        manifest_id: derive_manifest_id(&id_body).unwrap(),
        id_body,
    }
}

fn checkpoint_unsigned(manifest: &DeviceManifestV1) -> DeviceManifestCheckpointUnsignedV1 {
    DeviceManifestCheckpointUnsignedV1 {
        version: WireVersionV1::new(),
        account_id: manifest.id_body.account_id,
        manifest_id: manifest.manifest_id,
        manifest_generation: manifest.id_body.generation,
        governance_heads: manifest.id_body.governance_heads.clone(),
    }
}

fn sign_authorize_payload(
    root: &RootSigningKey,
    payload: DeviceAuthorizedPayloadV1,
) -> hub_core::governance::RootGovernanceEnvelopeV1 {
    let id_body = GovernanceOpIdBodyV1 {
        version: WireVersionV1::new(),
        account_id: root.account_id(),
        parents: GovernanceRefsV1::new(Vec::new()).unwrap(),
        logical_height: 0,
        action_kind: GovernanceActionKindV1::AUTHORIZE,
        action_schema_version: 1,
        action_payload: GovernanceActionPayloadV1::new(encode_canonical_body(&payload).unwrap())
            .unwrap(),
    };
    root.sign_governance(RootGovernanceUnsignedV1 {
        version: WireVersionV1::new(),
        governance_op_id: derive_governance_op_id(&id_body).unwrap(),
        id_body,
    })
    .unwrap()
}

fn tampered_signature(signature: Ed25519SignatureV1) -> Ed25519SignatureV1 {
    let mut bytes = signature.into_bytes();
    bytes[0] ^= 1;
    Ed25519SignatureV1::from_bytes(bytes)
}
