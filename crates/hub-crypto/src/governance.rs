//! Cryptographic governance operations and manifest-proof checks.
//!
//! This module verifies canonical ids, signatures, key validity, and binding
//! ownership. It deliberately does not reduce the governance DAG or decide
//! whether an operation is semantically accepted; `hub-viewbase` owns that in
//! Phase 04.

use std::fmt;

use hub_core::{
    codec::encode_canonical_body,
    governance::{
        DeviceAuthorizedPayload, DeviceRevokedWithLanesPayload, GovernanceActionPayload,
        GovernanceEnvelope, GovernanceOpIdBody, GovernanceRefs, GovernanceUnsigned,
        derive_governance_op_id,
    },
    ids::{DeviceId, IrohEndpointId, OperationId},
    manifest::ManifestGovernanceProof,
    wire::{GovernanceActionKind, SparseMerkleRoot, WireVersion},
};

use crate::{
    CryptoError, DeviceKeyBundle, RootSigningKey, provider::validate_hpke_public_key,
    signing::verify_manifest_checkpoint,
};

impl RootSigningKey {
    pub fn authorize_device(
        &self,
        device: &DeviceKeyBundle,
        iroh_endpoint_id: IrohEndpointId,
        parents: GovernanceRefs,
        logical_height: u64,
    ) -> Result<GovernanceEnvelope, CryptoError> {
        let payload = DeviceAuthorizedPayload {
            ext: Default::default(),
            version: WireVersion::new(),
            device_id: device.device_id(),
            device_generation: device.generation(),
            signing_public_key: device.signing_key().public_key(),
            encryption_public_key: device.encryption_key().public_key(),
            iroh_endpoint_id,
        };
        self.authorize_device_payload(payload, parents, logical_height)
    }

    pub fn authorize_device_payload(
        &self,
        payload: DeviceAuthorizedPayload,
        parents: GovernanceRefs,
        logical_height: u64,
    ) -> Result<GovernanceEnvelope, CryptoError> {
        payload
            .validate_shape_without_account()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        validate_hpke_public_key(payload.encryption_public_key)?;
        self.sign_action(
            GovernanceActionKind::AUTHORIZE,
            1,
            &payload,
            parents,
            logical_height,
        )
    }

    /// New pairings remain outside the active manifest until the exact device
    /// durably installs its bootstrap and signs its own activation.
    pub fn authorize_pending_device(
        &self,
        device: &DeviceKeyBundle,
        iroh_endpoint_id: IrohEndpointId,
        parents: GovernanceRefs,
        logical_height: u64,
    ) -> Result<GovernanceEnvelope, CryptoError> {
        self.authorize_pending_device_payload(
            DeviceAuthorizedPayload {
                ext: Default::default(),
                version: WireVersion::new(),
                device_id: device.device_id(),
                device_generation: device.generation(),
                signing_public_key: device.signing_key().public_key(),
                encryption_public_key: device.encryption_key().public_key(),
                iroh_endpoint_id,
            },
            parents,
            logical_height,
        )
    }

    pub fn authorize_pending_device_payload(
        &self,
        payload: DeviceAuthorizedPayload,
        parents: GovernanceRefs,
        logical_height: u64,
    ) -> Result<GovernanceEnvelope, CryptoError> {
        payload
            .validate_shape_without_account()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        validate_hpke_public_key(payload.encryption_public_key)?;
        self.sign_action(
            GovernanceActionKind::AUTHORIZE,
            2,
            &payload,
            parents,
            logical_height,
        )
    }

    /// Test fixtures only: revokes a device that authored no relationship lane, as
    /// [`Self::revoke_device_with_lanes`] with the empty relationship lane map and no room lane
    /// map. A device's real revocation names the lanes it froze.
    #[cfg(any(test, feature = "internal-test-hooks"))]
    pub fn revoke_device(
        &self,
        device_id: DeviceId,
        device_generation: u32,
        frozen_seq: u64,
        frozen_head: Option<OperationId>,
        parents: GovernanceRefs,
        logical_height: u64,
    ) -> Result<GovernanceEnvelope, CryptoError> {
        let empty = hub_core::relationship_smt::RelationshipLaneMap::from_heads(&[])
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        self.revoke_device_with_lanes(
            device_id,
            device_generation,
            frozen_seq,
            frozen_head,
            empty.root(),
            None,
            parents,
            logical_height,
            1,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn revoke_device_with_lanes(
        &self,
        device_id: DeviceId,
        device_generation: u32,
        frozen_seq: u64,
        frozen_head: Option<OperationId>,
        relationship_lane_map_root: SparseMerkleRoot,
        room_lane_map_root: Option<SparseMerkleRoot>,
        parents: GovernanceRefs,
        logical_height: u64,
        revoked_at_ms: u64,
    ) -> Result<GovernanceEnvelope, CryptoError> {
        let payload = DeviceRevokedWithLanesPayload {
            version: WireVersion::new(),
            device_id,
            device_generation,
            frozen_seq,
            frozen_head,
            relationship_lane_map_root,
            room_lane_map_root,
            revoked_at_ms,
            ext: Default::default(),
        };
        payload
            .validate_freeze_point()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        self.sign_action(
            GovernanceActionKind::REVOKE_WITH_LANES,
            1,
            &payload,
            parents,
            logical_height,
        )
    }

    /// Signs a governance checkpoint over `parents`, the covered heads. The payload states what
    /// the covered operations reduce to (`hub_viewbase::governance_checkpoint_payload`); a device
    /// that holds them refuses a checkpoint that states anything else.
    pub fn sign_governance_checkpoint(
        &self,
        payload: &hub_core::governance::GovernanceCheckpointPayload,
        parents: GovernanceRefs,
        logical_height: u64,
    ) -> Result<GovernanceEnvelope, CryptoError> {
        self.sign_action(
            GovernanceActionKind::CHECKPOINT,
            1,
            payload,
            parents,
            logical_height,
        )
    }

    fn sign_action<T: hub_core::codec::CanonicalBody>(
        &self,
        action_kind: GovernanceActionKind,
        action_schema_version: u16,
        payload: &T,
        parents: GovernanceRefs,
        logical_height: u64,
    ) -> Result<GovernanceEnvelope, CryptoError> {
        let action_payload = GovernanceActionPayload::new(
            encode_canonical_body(payload).map_err(|_| CryptoError::CanonicalTranscriptFailed)?,
        )
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
        let id_body = GovernanceOpIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: self.account_id(),
            parents,
            logical_height,
            action_kind,
            action_schema_version,
            action_payload,
        };
        let governance_op_id = derive_governance_op_id(&id_body)
            .map_err(|_| CryptoError::CanonicalTranscriptFailed)?;
        self.sign_governance(GovernanceUnsigned {
            version: WireVersion::new(),
            governance_op_id,
            id_body,
        })
    }
}

pub struct CryptographicallyVerifiedManifestProof<'a> {
    proof: &'a ManifestGovernanceProof,
    manifest: hub_core::manifest::DeviceManifest,
}

impl CryptographicallyVerifiedManifestProof<'_> {
    #[must_use]
    pub fn proof(&self) -> &ManifestGovernanceProof {
        self.proof
    }

    #[must_use]
    pub fn manifest(&self) -> &hub_core::manifest::DeviceManifest {
        &self.manifest
    }
}

impl fmt::Debug for CryptographicallyVerifiedManifestProof<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CryptographicallyVerifiedManifestProof")
            .field("manifest_id", &self.manifest.manifest_id)
            .field(
                "governance_operation_count",
                &self.proof.governance_operations.len(),
            )
            .field("has_checkpoint", &self.proof.checkpoint.is_some())
            .finish()
    }
}

/// ADR 0063: `operation`, an ownership offer, acceptance or close, carries
/// its author account's root signature over the digest of its whole id body
/// with the signature zeroed. AccountId is the root public key, so the
/// operation alone settles it. An operation that is no title record is
/// refused.
pub fn verify_space_title_record(
    operation: &hub_core::room_scoped_operation::SignedRoomScopedOperation,
) -> Result<(), CryptoError> {
    let (signed, signature) =
        hub_core::room_scoped_control::SpaceTitleRecordSigned::of_operation(operation)
            .ok_or(CryptoError::InvalidProtocolBody)?;
    crate::signing::verify_canonical(
        hub_core::wire::Ed25519PublicKey::from_bytes(*signed.author_account_id.as_bytes()),
        hub_core::domains::SignatureDomain::SpaceTitleRecord,
        &signed,
        signature,
    )
}

pub fn verify_manifest_governance_proof(
    proof: &ManifestGovernanceProof,
) -> Result<CryptographicallyVerifiedManifestProof<'_>, CryptoError> {
    proof
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    if proof.governance_operations.is_empty() {
        return Err(CryptoError::MissingGovernanceEvidence);
    }

    let manifest = proof
        .manifest
        .decode()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let account_id = manifest.id_body.account_id;
    for operation in proof.governance_operations.as_slice() {
        verify_governance_operation_crypto(account_id, operation)?;
    }
    for entry in manifest.id_body.active_devices.as_slice() {
        validate_hpke_public_key(entry.encryption_public_key)?;
    }
    if let Some(checkpoint) = &proof.checkpoint {
        verify_manifest_checkpoint(account_id, checkpoint)?;
    }

    Ok(CryptographicallyVerifiedManifestProof { proof, manifest })
}

/// Verifies one governance node's canonical id, root signature, and nested
/// action cryptography without deciding whether the DAG node is accepted.
pub fn verify_governance_operation_crypto(
    account_id: hub_core::ids::AccountId,
    operation: &GovernanceEnvelope,
) -> Result<(), CryptoError> {
    crate::mailbox::verify_mailbox_governance_operation(account_id, operation)
}
