use hub_core::{
    codec::encode_canonical_body,
    governance::{
        DeviceActivatedPayload, GovernanceActionPayload, GovernanceEnvelope, GovernanceOpIdBody,
        GovernanceRefs, GovernanceSigner, GovernanceUnsigned, derive_governance_op_id,
    },
    ids::GovernanceOpId,
    pairing_bootstrap::PairingBootstrapHash,
    pairing_recovery::PairingRecoveryDeviceSelector,
    wire::{Ed25519PublicKey, Ed25519Signature, GovernanceActionKind, WireVersion},
};
pub fn wire_activation(
    requester: PairingRecoveryDeviceSelector,
    authorization_op_id: GovernanceOpId,
    bootstrap_hash: PairingBootstrapHash,
) -> GovernanceEnvelope {
    let payload = DeviceActivatedPayload {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: requester.account_id,
        device_id: requester.device_id,
        device_generation: requester.device_generation,
        authorization_op_id,
        bootstrap_hash,
    };
    let id_body = GovernanceOpIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: requester.account_id,
        parents: GovernanceRefs::new(vec![authorization_op_id]).unwrap(),
        logical_height: 1,
        action_kind: GovernanceActionKind::DEVICE_ACTIVATED,
        action_schema_version: 1,
        action_payload: GovernanceActionPayload::new(encode_canonical_body(&payload).unwrap())
            .unwrap(),
    };
    GovernanceEnvelope {
        signer: GovernanceSigner::Device {
            signing_public_key: Ed25519PublicKey::from_bytes([90; 32]),
        },
        unsigned: GovernanceUnsigned {
            version: WireVersion::new(),
            governance_op_id: derive_governance_op_id(&id_body).unwrap(),
            id_body,
        },
        signature: Ed25519Signature::from_bytes([91; 64]),
    }
}
