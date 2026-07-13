use hub_core::{
    codec::decode_canonical_body,
    manifest::{ActiveDeviceEntry, ManifestGovernanceProof},
    pairing::PairingPreAuthorizationTranscript,
};
use hub_crypto::verify_manifest_governance_proof;
use hub_net::AuthenticatedTransportPeer;
use hub_viewbase::{ManifestCatalog, ValidatedManifest, validate_complete_governance};

use crate::{PairingClaimToken, PairingSessionRegistry, PairingSessionRegistryError};

#[derive(Clone, Debug)]
/// Self-contained root-signed approver proof. It may be stale and does not
/// authorize the new device; final root authorization remains mandatory.
pub struct VerifiedPairingApproverProof {
    manifest: ValidatedManifest,
    device: ActiveDeviceEntry,
}

impl VerifiedPairingApproverProof {
    #[must_use]
    pub fn manifest(&self) -> &hub_core::manifest::DeviceManifest {
        self.manifest.manifest()
    }

    #[must_use]
    pub fn device(&self) -> &ActiveDeviceEntry {
        &self.device
    }
}

pub fn validate_pairing_approver(
    registry: &mut PairingSessionRegistry,
    transcript: &PairingPreAuthorizationTranscript,
    claim_token: PairingClaimToken,
    peer: AuthenticatedTransportPeer,
    now_wall_ms: u64,
    now_monotonic_ms: u64,
) -> Result<VerifiedPairingApproverProof, PairingApproverAdmissionError> {
    validate_pairing_claim_offer(
        registry,
        transcript,
        claim_token,
        peer,
        now_wall_ms,
        now_monotonic_ms,
    )?;
    let result = verify_pairing_approver_proof(transcript, peer);
    if result.is_err() {
        registry.record_failed_attempt(claim_token, now_wall_ms, now_monotonic_ms)?;
    } else {
        commit_verified_pairing_approver(registry, claim_token, now_wall_ms, now_monotonic_ms)?;
    }
    result
}

pub(crate) fn validate_pairing_claim_offer(
    registry: &mut PairingSessionRegistry,
    transcript: &PairingPreAuthorizationTranscript,
    claim_token: PairingClaimToken,
    peer: AuthenticatedTransportPeer,
    now_wall_ms: u64,
    now_monotonic_ms: u64,
) -> Result<(), PairingApproverAdmissionError> {
    let peer_endpoint_id = peer.endpoint_id();
    if peer_endpoint_id != transcript.challenge.approver_endpoint_id {
        return Err(PairingApproverAdmissionError::TransportPeerMismatch);
    }
    registry.validate_reserved_offer(
        transcript,
        claim_token,
        peer_endpoint_id,
        now_wall_ms,
        now_monotonic_ms,
    )?;
    Ok(())
}

pub(crate) fn verify_pairing_approver_proof(
    transcript: &PairingPreAuthorizationTranscript,
    peer: AuthenticatedTransportPeer,
) -> Result<VerifiedPairingApproverProof, PairingApproverAdmissionError> {
    if peer.endpoint_id() != transcript.challenge.approver_endpoint_id {
        return Err(PairingApproverAdmissionError::TransportPeerMismatch);
    }
    validate_approver_proof(transcript, peer.endpoint_id())
}

pub(crate) fn commit_verified_pairing_approver(
    registry: &mut PairingSessionRegistry,
    claim_token: PairingClaimToken,
    now_wall_ms: u64,
    now_monotonic_ms: u64,
) -> Result<(), PairingApproverAdmissionError> {
    registry.mark_proof_validated(claim_token, now_wall_ms, now_monotonic_ms)?;
    Ok(())
}

fn validate_approver_proof(
    transcript: &PairingPreAuthorizationTranscript,
    peer_endpoint_id: hub_core::ids::IrohEndpointId,
) -> Result<VerifiedPairingApproverProof, PairingApproverAdmissionError> {
    transcript
        .validate_shape()
        .map_err(|_| PairingApproverAdmissionError::InvalidTranscript)?;

    let proof = decode_canonical_body::<ManifestGovernanceProof>(
        transcript.challenge.manifest_governance_proof.as_slice(),
    )?;
    verify_manifest_governance_proof(&proof)?;
    let account_id = proof.manifest.id_body.account_id;
    let governance =
        validate_complete_governance(account_id, proof.governance_operations.as_slice())?;
    if governance.authority_snapshot()?.manifest() != &proof.manifest {
        return Err(PairingApproverAdmissionError::ManifestDoesNotMatchCompleteProof);
    }

    let mut catalog = ManifestCatalog::new();
    catalog.validate_and_insert(&proof.manifest, proof.governance_operations.as_slice())?;
    let manifest = catalog
        .validated_manifest(proof.manifest.manifest_id)
        .ok_or(PairingApproverAdmissionError::ManifestNotValidated)?;
    let challenge = &transcript.challenge;
    let device = catalog
        .active_device(
            challenge.requested_account_id,
            challenge.approver_manifest_id,
            challenge.approver_device_id,
            challenge.approver_device_generation,
        )
        .ok_or(PairingApproverAdmissionError::ApproverDeviceInactive)?
        .clone();
    if device.encryption_public_key != challenge.approver_encryption_public_key
        || device.transport_binding.unsigned.iroh_endpoint_id != peer_endpoint_id
    {
        return Err(PairingApproverAdmissionError::ApproverBindingMismatch);
    }

    Ok(VerifiedPairingApproverProof { manifest, device })
}

#[derive(Debug, thiserror::Error)]
pub enum PairingApproverAdmissionError {
    #[error("pairing transcript is invalid")]
    InvalidTranscript,
    #[error("authenticated Iroh peer does not match the pairing approver")]
    TransportPeerMismatch,
    #[error("pairing manifest does not match its supplied complete governance proof")]
    ManifestDoesNotMatchCompleteProof,
    #[error("pairing manifest proof did not produce a validated manifest")]
    ManifestNotValidated,
    #[error("pairing approver device is not active in the trusted manifest")]
    ApproverDeviceInactive,
    #[error("pairing approver binding does not match the trusted manifest")]
    ApproverBindingMismatch,
    #[error(transparent)]
    Registry(#[from] PairingSessionRegistryError),
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    Governance(#[from] hub_viewbase::CompleteGovernanceError),
    #[error(transparent)]
    Manifest(#[from] hub_viewbase::ManifestError),
    #[error(transparent)]
    Catalog(#[from] hub_viewbase::ManifestCatalogError),
}
