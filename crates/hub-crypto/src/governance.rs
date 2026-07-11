//! Cryptographic governance operations and manifest-proof checks.
//!
//! This module verifies canonical ids, signatures, key validity, and binding
//! ownership. It deliberately does not reduce the governance DAG or decide
//! whether an operation is semantically accepted; `hub-viewbase` owns that in
//! Phase 04.

use std::fmt;

use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    governance::{
        DeviceAuthorizedPayloadV1, DeviceRevokedPayloadV1, DeviceRevokedWithLanesPayloadV1,
        GovernanceActionPayloadV1, GovernanceOpIdBodyV1, GovernanceRefsV1,
        RootGovernanceEnvelopeV1, RootGovernanceUnsignedV1, derive_governance_op_id,
    },
    ids::{DeviceId, MailboxInboxId, OperationId},
    manifest::{ManifestGovernanceProofV1, TransportBindingV1},
    wire::{GovernanceActionKindV1, SparseMerkleRootV1, WireVersionV1},
};

use crate::{
    CryptoError, DeviceKeyBundle, RootSigningKey,
    provider::validate_hpke_public_key,
    signing::{verify_manifest_checkpoint, verify_root_governance, verify_transport_binding},
};

impl RootSigningKey {
    pub fn authorize_device(
        &self,
        device: &DeviceKeyBundle,
        initial_transport_binding: TransportBindingV1,
        mailbox_inbox_id: MailboxInboxId,
        parents: GovernanceRefsV1,
        logical_height: u64,
    ) -> Result<RootGovernanceEnvelopeV1, CryptoError> {
        let payload = DeviceAuthorizedPayloadV1 {
            version: WireVersionV1::new(),
            device_id: device.device_id(),
            device_generation: device.generation(),
            signing_public_key: device.signing_key().public_key(),
            encryption_public_key: device.encryption_key().public_key(),
            initial_transport_binding,
            mailbox_inbox_id,
        };
        payload
            .validate_for_account(self.account_id())
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        verify_transport_binding(
            payload.signing_public_key,
            &payload.initial_transport_binding,
        )?;
        validate_hpke_public_key(payload.encryption_public_key)?;
        self.sign_action(
            GovernanceActionKindV1::AUTHORIZE,
            &payload,
            parents,
            logical_height,
        )
    }

    pub fn revoke_device(
        &self,
        device_id: DeviceId,
        device_generation: u32,
        frozen_seq: u64,
        frozen_head: Option<OperationId>,
        parents: GovernanceRefsV1,
        logical_height: u64,
    ) -> Result<RootGovernanceEnvelopeV1, CryptoError> {
        let payload = DeviceRevokedPayloadV1 {
            version: WireVersionV1::new(),
            device_id,
            device_generation,
            frozen_seq,
            frozen_head,
        };
        payload
            .validate_freeze_point()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        self.sign_action(
            GovernanceActionKindV1::REVOKE,
            &payload,
            parents,
            logical_height,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn revoke_device_with_lanes(
        &self,
        device_id: DeviceId,
        device_generation: u32,
        frozen_seq: u64,
        frozen_head: Option<OperationId>,
        lane_map_root: SparseMerkleRootV1,
        parents: GovernanceRefsV1,
        logical_height: u64,
    ) -> Result<RootGovernanceEnvelopeV1, CryptoError> {
        let payload = DeviceRevokedWithLanesPayloadV1 {
            version: WireVersionV1::new(),
            device_id,
            device_generation,
            frozen_seq,
            frozen_head,
            lane_map_root,
        };
        payload
            .validate_freeze_point()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        self.sign_action(
            GovernanceActionKindV1::REVOKE_WITH_LANES,
            &payload,
            parents,
            logical_height,
        )
    }

    fn sign_action<T: hub_core::codec::CanonicalBodyV1>(
        &self,
        action_kind: GovernanceActionKindV1,
        payload: &T,
        parents: GovernanceRefsV1,
        logical_height: u64,
    ) -> Result<RootGovernanceEnvelopeV1, CryptoError> {
        let action_payload = GovernanceActionPayloadV1::new(
            encode_canonical_body(payload).map_err(|_| CryptoError::CanonicalTranscriptFailed)?,
        )
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
        let id_body = GovernanceOpIdBodyV1 {
            version: WireVersionV1::new(),
            account_id: self.account_id(),
            parents,
            logical_height,
            action_kind,
            action_schema_version: 1,
            action_payload,
        };
        let governance_op_id = derive_governance_op_id(&id_body)
            .map_err(|_| CryptoError::CanonicalTranscriptFailed)?;
        self.sign_governance(RootGovernanceUnsignedV1 {
            version: WireVersionV1::new(),
            governance_op_id,
            id_body,
        })
    }
}

pub struct CryptographicallyVerifiedManifestProof<'a> {
    proof: &'a ManifestGovernanceProofV1,
}

impl CryptographicallyVerifiedManifestProof<'_> {
    #[must_use]
    pub fn proof(&self) -> &ManifestGovernanceProofV1 {
        self.proof
    }

    #[must_use]
    pub fn manifest(&self) -> &hub_core::manifest::DeviceManifestV1 {
        &self.proof.manifest
    }
}

impl fmt::Debug for CryptographicallyVerifiedManifestProof<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CryptographicallyVerifiedManifestProof")
            .field("manifest_id", &self.proof.manifest.manifest_id)
            .field(
                "governance_operation_count",
                &self.proof.governance_operations.len(),
            )
            .field("has_checkpoint", &self.proof.checkpoint.is_some())
            .finish()
    }
}

pub fn verify_manifest_governance_proof(
    proof: &ManifestGovernanceProofV1,
) -> Result<CryptographicallyVerifiedManifestProof<'_>, CryptoError> {
    proof
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    if proof.governance_operations.is_empty() {
        return Err(CryptoError::MissingGovernanceEvidence);
    }

    let account_id = proof.manifest.id_body.account_id;
    for operation in proof.governance_operations.as_slice() {
        verify_governance_operation_crypto(account_id, operation)?;
    }
    for entry in proof.manifest.id_body.active_devices.as_slice() {
        verify_transport_binding(entry.signing_public_key, &entry.transport_binding)?;
        validate_hpke_public_key(entry.encryption_public_key)?;
    }
    if let Some(checkpoint) = &proof.checkpoint {
        verify_manifest_checkpoint(account_id, checkpoint)?;
    }

    Ok(CryptographicallyVerifiedManifestProof { proof })
}

/// Verifies one governance node's canonical id, root signature, and nested
/// action cryptography without deciding whether the DAG node is accepted.
pub fn verify_governance_operation_crypto(
    account_id: hub_core::ids::AccountId,
    operation: &RootGovernanceEnvelopeV1,
) -> Result<(), CryptoError> {
    verify_root_governance(account_id, operation)?;
    verify_governance_action_crypto(operation)
}

fn verify_governance_action_crypto(
    operation: &RootGovernanceEnvelopeV1,
) -> Result<(), CryptoError> {
    if operation.unsigned.id_body.action_kind == GovernanceActionKindV1::AUTHORIZE {
        let payload = decode_canonical_body::<DeviceAuthorizedPayloadV1>(
            operation.unsigned.id_body.action_payload.as_slice(),
        )
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
        verify_transport_binding(
            payload.signing_public_key,
            &payload.initial_transport_binding,
        )?;
        validate_hpke_public_key(payload.encryption_public_key)
    } else if operation.unsigned.id_body.action_kind == GovernanceActionKindV1::REVOKE {
        decode_canonical_body::<DeviceRevokedPayloadV1>(
            operation.unsigned.id_body.action_payload.as_slice(),
        )
        .map(|_| ())
        .map_err(|_| CryptoError::InvalidProtocolBody)
    } else {
        decode_canonical_body::<DeviceRevokedWithLanesPayloadV1>(
            operation.unsigned.id_body.action_payload.as_slice(),
        )
        .map(|_| ())
        .map_err(|_| CryptoError::InvalidProtocolBody)
    }
}
