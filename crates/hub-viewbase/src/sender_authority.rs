//! Historical artifact authorship and current-carriage evaluation.
//!
//! Immutable artifact signatures use exact historical manifests. Current
//! carriage is independent and never changes historical settlement authority.

use hub_core::{
    codec::encode_canonical_body,
    ids::{DeviceId, IrohEndpointId},
    manifest::DeviceManifest,
    manifest_authority::{ManifestAuthorityCommitment, derive_receipt_authority_subject_id},
    packet::PacketEnvelope,
    receipt::Receipt,
    sender_authority::{
        ArtifactAuthorityCarrier, ArtifactSubject, FinalizedArtifactAuthorityEvidence,
    },
};
use hub_crypto::{
    verify_current_carriage_proof_signature, verify_governance_operation_crypto,
    verify_packet_signature, verify_receipt_for_manifest,
};

use crate::{
    GovernanceCas, GovernanceCasSnapshot, ManifestCatalog, ManifestCatalogError,
    TrustedHistoricalManifest, TrustedManifestAnchor,
};

const GOVERNANCE_CAS_FINGERPRINT_DOMAIN: &str = "hub.sender-authority-governance-cas.v1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReceiptCarriagePolicy {
    DirectAnyActiveCurrent {
        authenticated_endpoint: IrohEndpointId,
    },
    MailboxOriginalSigner {
        authenticated_endpoint: IrohEndpointId,
    },
}

/// Transport context for packet authority evaluation.
///
/// `MailboxStored` applies only while a recipient retrieves an item the mailbox
/// service has already admitted. Its authenticated connection peer is the
/// mailbox service, not the packet sender, so no sender-endpoint comparison is
/// available at this layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PacketCarriagePolicy {
    Direct {
        authenticated_endpoint: IrohEndpointId,
    },
    MailboxStored,
}

/// Trusted manifests plus exact atomic durable-frontier transition.
#[derive(Clone, Debug)]
pub struct PreparedArtifactAuthorityEvaluation {
    historical: TrustedHistoricalManifest,
    current: Option<TrustedHistoricalManifest>,
    governance_cas: GovernanceCas,
}

impl PreparedArtifactAuthorityEvaluation {
    #[must_use]
    pub const fn historical(&self) -> &TrustedHistoricalManifest {
        &self.historical
    }

    #[must_use]
    pub const fn current(&self) -> Option<&TrustedHistoricalManifest> {
        self.current.as_ref()
    }

    #[must_use]
    pub const fn governance_cas(&self) -> &GovernanceCas {
        &self.governance_cas
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ArtifactAuthorityEvaluationError {
    #[error("artifact failed canonical integrity validation")]
    InvalidArtifact,
    #[error("artifact authority carrier failed shape validation")]
    InvalidCarrier,
    #[error("carrier subject does not bind artifact")]
    SubjectMismatch,
    #[error("receipt does not settle supplied packet")]
    ReceiptPacketMismatch,
    #[error("historical commitment does not bind artifact selector")]
    HistoricalCommitmentMismatch,
    #[error("current commitment is not supplied current manifest")]
    CurrentCommitmentMismatch,
    #[error("current carriage proof is required")]
    MissingCurrentCarriage,
    #[error("authority evidence reference is invalid")]
    InvalidEvidenceReference,
    #[error("authority evidence is not finalized for this carrier")]
    EvidenceNotFinalized,
    #[error("authority evidence closure does not match commitment")]
    ClosureMismatch,
    #[error("authority closure contains invalid governance cryptography")]
    InvalidGovernanceCrypto,
    #[error("manifest authority evidence is not trusted under current anchor")]
    UntrustedManifest,
    #[error("artifact signer is absent from historical manifest")]
    HistoricalSignerMissing,
    #[error("carriage signer is absent from current manifest")]
    CurrentSignerMissing,
    #[error("historical and current signer authority differ")]
    SignerAuthorityChanged,
    #[error("artifact signature is invalid for historical signer")]
    InvalidArtifactSignature,
    #[error("current carriage signer violates ingress policy")]
    CurrentSignerMismatch,
    #[error("current carriage proof signature is invalid")]
    InvalidCurrentProofSignature,
    #[error("authenticated endpoint does not match carriage signer endpoint")]
    EndpointMismatch,
    #[error("durable authority is newer than supplied current authority")]
    AuthorityRefreshRequired,
    #[error("durable and supplied current authority fork")]
    AuthorityFork,
    #[error("authority manifest identifier collides with distinct bytes")]
    AuthorityIdentifierCollision,
}

pub fn evaluate_packet_artifact_authority(
    packet: &PacketEnvelope,
    carrier: &ArtifactAuthorityCarrier,
    evidence: &FinalizedArtifactAuthorityEvidence,
    catalog: &ManifestCatalog,
    durable_frontier: &GovernanceCasSnapshot,
    current_anchor: &TrustedManifestAnchor,
    policy: PacketCarriagePolicy,
) -> Result<PreparedArtifactAuthorityEvaluation, ArtifactAuthorityEvaluationError> {
    evaluate_packet_ingress(
        packet,
        carrier,
        evidence,
        catalog,
        durable_frontier,
        current_anchor,
        policy,
    )
}

fn evaluate_packet_ingress(
    packet: &PacketEnvelope,
    carrier: &ArtifactAuthorityCarrier,
    evidence: &FinalizedArtifactAuthorityEvidence,
    catalog: &ManifestCatalog,
    durable_frontier: &GovernanceCasSnapshot,
    current_anchor: &TrustedManifestAnchor,
    policy: PacketCarriagePolicy,
) -> Result<PreparedArtifactAuthorityEvaluation, ArtifactAuthorityEvaluationError> {
    packet
        .validate_integrity()
        .map_err(|_| ArtifactAuthorityEvaluationError::InvalidArtifact)?;
    validate_carrier_subject(carrier, ArtifactSubject::packet(packet.packet_id))?;
    let historical_commitment = carrier_historical(carrier)?;
    if historical_commitment.account_id != packet.from_account
        || historical_commitment.target_manifest_id != packet.sender_manifest_id
    {
        return Err(ArtifactAuthorityEvaluationError::HistoricalCommitmentMismatch);
    }
    let historical = resolve_manifest(
        catalog,
        current_anchor,
        historical_commitment,
        source_for(carrier, evidence, carrier.historical_evidence_ref)?,
    )?;
    let historical_signer = active_device(
        historical.manifest(),
        packet.from_device,
        packet.from_device_generation,
    )
    .ok_or(ArtifactAuthorityEvaluationError::HistoricalSignerMissing)?;
    verify_packet_signature(historical_signer.signing_public_key, packet)
        .map_err(|_| ArtifactAuthorityEvaluationError::InvalidArtifactSignature)?;

    let current_slot = carrier
        .current
        .as_ref()
        .ok_or(ArtifactAuthorityEvaluationError::MissingCurrentCarriage)?;
    let current_evidence = carrier
        .evidence
        .as_slice()
        .get(current_slot.evidence_ref as usize)
        .ok_or(ArtifactAuthorityEvaluationError::InvalidEvidenceReference)?;
    if !commitment_matches_manifest(&current_evidence.commitment, current_anchor.manifest()) {
        return Err(ArtifactAuthorityEvaluationError::CurrentCommitmentMismatch);
    }
    let current = resolve_manifest(
        catalog,
        current_anchor,
        &current_evidence.commitment,
        source_for(carrier, evidence, current_slot.evidence_ref)?,
    )?;
    let current_signer = active_device(
        current.manifest(),
        packet.from_device,
        packet.from_device_generation,
    )
    .ok_or(ArtifactAuthorityEvaluationError::CurrentSignerMissing)?;
    if !stable_device_authority_eq(historical_signer, current_signer) {
        return Err(ArtifactAuthorityEvaluationError::SignerAuthorityChanged);
    }
    if current_slot.proof.unsigned.signer_device_id != packet.from_device
        || current_slot.proof.unsigned.signer_device_generation != packet.from_device_generation
    {
        return Err(ArtifactAuthorityEvaluationError::CurrentSignerMismatch);
    }
    verify_current_carriage_proof_signature(current_signer.signing_public_key, &current_slot.proof)
        .map_err(|_| ArtifactAuthorityEvaluationError::InvalidCurrentProofSignature)?;
    validate_packet_carriage_endpoint(policy, current_signer.iroh_endpoint_id)?;
    prepare_evaluation(
        historical,
        Some(current),
        &current_evidence.commitment,
        catalog,
        durable_frontier,
        current_anchor,
    )
}

fn validate_packet_carriage_endpoint(
    policy: PacketCarriagePolicy,
    signer_endpoint: IrohEndpointId,
) -> Result<(), ArtifactAuthorityEvaluationError> {
    match policy {
        PacketCarriagePolicy::Direct {
            authenticated_endpoint,
        } if authenticated_endpoint != signer_endpoint => {
            Err(ArtifactAuthorityEvaluationError::EndpointMismatch)
        }
        PacketCarriagePolicy::Direct { .. } | PacketCarriagePolicy::MailboxStored => Ok(()),
    }
}

/// Validates receipt authorship without packet relationship or durable frontier.
pub fn evaluate_standalone_receipt_authorship(
    receipt: &Receipt,
    carrier: &ArtifactAuthorityCarrier,
    evidence: &FinalizedArtifactAuthorityEvidence,
    catalog: &ManifestCatalog,
    current_anchor: &TrustedManifestAnchor,
) -> Result<TrustedHistoricalManifest, ArtifactAuthorityEvaluationError> {
    receipt
        .validate_shape()
        .map_err(|_| ArtifactAuthorityEvaluationError::InvalidArtifact)?;
    let subject = ArtifactSubject::receipt(
        derive_receipt_authority_subject_id(receipt)
            .map_err(|_| ArtifactAuthorityEvaluationError::InvalidArtifact)?,
    );
    validate_carrier_subject(carrier, subject)?;
    let historical_commitment = carrier_historical(carrier)?;
    if historical_commitment.account_id != receipt.unsigned.receiver_account
        || historical_commitment.target_manifest_id != receipt.unsigned.recipient_manifest_id
    {
        return Err(ArtifactAuthorityEvaluationError::HistoricalCommitmentMismatch);
    }
    let historical = resolve_manifest(
        catalog,
        current_anchor,
        historical_commitment,
        source_for(carrier, evidence, carrier.historical_evidence_ref)?,
    )?;
    active_device(
        historical.manifest(),
        receipt.unsigned.receiving_device,
        receipt.unsigned.receiving_device_generation,
    )
    .ok_or(ArtifactAuthorityEvaluationError::HistoricalSignerMissing)?;
    verify_receipt_for_manifest(receipt, historical.manifest())
        .map_err(|_| ArtifactAuthorityEvaluationError::InvalidArtifactSignature)?;
    Ok(historical)
}

pub fn evaluate_receipt_settlement_authority(
    packet: &PacketEnvelope,
    receipt: &Receipt,
    carrier: &ArtifactAuthorityCarrier,
    evidence: &FinalizedArtifactAuthorityEvidence,
    catalog: &ManifestCatalog,
    current_anchor: &TrustedManifestAnchor,
) -> Result<TrustedHistoricalManifest, ArtifactAuthorityEvaluationError> {
    packet
        .validate_integrity()
        .map_err(|_| ArtifactAuthorityEvaluationError::InvalidArtifact)?;
    if receipt.unsigned.delivery_id != packet.delivery_id
        || receipt.unsigned.delivery_revision != packet.delivery_revision
        || receipt.unsigned.packet_id != packet.packet_id
        || receipt.unsigned.sender_account != packet.from_account
        || receipt.unsigned.receiver_account != packet.to_account
        || receipt.unsigned.recipient_manifest_id != packet.recipient_manifest_id
    {
        return Err(ArtifactAuthorityEvaluationError::ReceiptPacketMismatch);
    }
    evaluate_standalone_receipt_authorship(receipt, carrier, evidence, catalog, current_anchor)
}

/// Receipt carriage starts from standalone authorship; packet is deliberately absent.
pub fn evaluate_receipt_carriage_authority(
    receipt: &Receipt,
    carrier: &ArtifactAuthorityCarrier,
    evidence: &FinalizedArtifactAuthorityEvidence,
    catalog: &ManifestCatalog,
    durable_frontier: &GovernanceCasSnapshot,
    current_anchor: &TrustedManifestAnchor,
    policy: ReceiptCarriagePolicy,
) -> Result<PreparedArtifactAuthorityEvaluation, ArtifactAuthorityEvaluationError> {
    let historical = evaluate_standalone_receipt_authorship(
        receipt,
        carrier,
        evidence,
        catalog,
        current_anchor,
    )?;
    let current_slot = carrier
        .current
        .as_ref()
        .ok_or(ArtifactAuthorityEvaluationError::MissingCurrentCarriage)?;
    let current_evidence = carrier
        .evidence
        .as_slice()
        .get(current_slot.evidence_ref as usize)
        .ok_or(ArtifactAuthorityEvaluationError::InvalidEvidenceReference)?;
    if !commitment_matches_manifest(&current_evidence.commitment, current_anchor.manifest()) {
        return Err(ArtifactAuthorityEvaluationError::CurrentCommitmentMismatch);
    }
    let current = resolve_manifest(
        catalog,
        current_anchor,
        &current_evidence.commitment,
        source_for(carrier, evidence, current_slot.evidence_ref)?,
    )?;
    let signer = active_device(
        current.manifest(),
        current_slot.proof.unsigned.signer_device_id,
        current_slot.proof.unsigned.signer_device_generation,
    )
    .ok_or(ArtifactAuthorityEvaluationError::CurrentSignerMissing)?;
    verify_current_carriage_proof_signature(signer.signing_public_key, &current_slot.proof)
        .map_err(|_| ArtifactAuthorityEvaluationError::InvalidCurrentProofSignature)?;
    let (authenticated_endpoint, require_original_signer) = match policy {
        ReceiptCarriagePolicy::DirectAnyActiveCurrent {
            authenticated_endpoint,
        } => (authenticated_endpoint, false),
        ReceiptCarriagePolicy::MailboxOriginalSigner {
            authenticated_endpoint,
        } => (authenticated_endpoint, true),
    };
    if authenticated_endpoint != signer.iroh_endpoint_id {
        return Err(ArtifactAuthorityEvaluationError::EndpointMismatch);
    }
    if require_original_signer {
        let historical_signer = active_device(
            historical.manifest(),
            receipt.unsigned.receiving_device,
            receipt.unsigned.receiving_device_generation,
        )
        .ok_or(ArtifactAuthorityEvaluationError::HistoricalSignerMissing)?;
        if !stable_device_authority_eq(historical_signer, signer) {
            return Err(ArtifactAuthorityEvaluationError::CurrentSignerMismatch);
        }
    }
    prepare_evaluation(
        historical,
        Some(current),
        &current_evidence.commitment,
        catalog,
        durable_frontier,
        current_anchor,
    )
}

fn prepare_evaluation(
    historical: TrustedHistoricalManifest,
    current: Option<TrustedHistoricalManifest>,
    current_commitment: &ManifestAuthorityCommitment,
    catalog: &ManifestCatalog,
    durable_frontier: &GovernanceCasSnapshot,
    current_anchor: &TrustedManifestAnchor,
) -> Result<PreparedArtifactAuthorityEvaluation, ArtifactAuthorityEvaluationError> {
    Ok(PreparedArtifactAuthorityEvaluation {
        historical,
        current,
        governance_cas: prepare_governance_cas(
            catalog,
            durable_frontier,
            current_anchor,
            current_commitment,
        )?,
    })
}

fn validate_carrier_subject(
    carrier: &ArtifactAuthorityCarrier,
    expected: ArtifactSubject,
) -> Result<(), ArtifactAuthorityEvaluationError> {
    carrier
        .validate_shape()
        .map_err(|_| ArtifactAuthorityEvaluationError::InvalidCarrier)?;
    if carrier.subject != expected {
        return Err(ArtifactAuthorityEvaluationError::SubjectMismatch);
    }
    Ok(())
}

fn carrier_historical(
    carrier: &ArtifactAuthorityCarrier,
) -> Result<&ManifestAuthorityCommitment, ArtifactAuthorityEvaluationError> {
    carrier
        .evidence
        .as_slice()
        .get(carrier.historical_evidence_ref as usize)
        .map(|evidence| &evidence.commitment)
        .ok_or(ArtifactAuthorityEvaluationError::InvalidEvidenceReference)
}

fn source_for<'a>(
    carrier: &ArtifactAuthorityCarrier,
    evidence: &'a FinalizedArtifactAuthorityEvidence,
    evidence_ref: u8,
) -> Result<
    &'a hub_core::manifest_authority_closure::ManifestAuthorityClosureSource,
    ArtifactAuthorityEvaluationError,
> {
    if evidence_ref > 1 || evidence_ref as usize >= carrier.evidence.len() {
        return Err(ArtifactAuthorityEvaluationError::InvalidEvidenceReference);
    }
    evidence
        .closure_for(carrier, evidence_ref)
        .map_err(|_| ArtifactAuthorityEvaluationError::EvidenceNotFinalized)
}

fn resolve_manifest(
    catalog: &ManifestCatalog,
    anchor: &TrustedManifestAnchor,
    commitment: &ManifestAuthorityCommitment,
    source: &hub_core::manifest_authority_closure::ManifestAuthorityClosureSource,
) -> Result<TrustedHistoricalManifest, ArtifactAuthorityEvaluationError> {
    let manifest = catalog
        .manifest(commitment.target_manifest_id)
        .ok_or(ArtifactAuthorityEvaluationError::UntrustedManifest)?;
    if !commitment_matches_manifest(commitment, manifest) {
        return Err(ArtifactAuthorityEvaluationError::ClosureMismatch);
    }
    let closure_refs = source.iter().collect::<Vec<_>>();
    let actual =
        ManifestAuthorityCommitment::from_manifest_and_envelope_refs(manifest, &closure_refs)
            .map_err(|_| ArtifactAuthorityEvaluationError::ClosureMismatch)?;
    if actual != *commitment {
        return Err(ArtifactAuthorityEvaluationError::ClosureMismatch);
    }
    for operation in &closure_refs {
        verify_governance_operation_crypto(commitment.account_id, operation)
            .map_err(|_| ArtifactAuthorityEvaluationError::InvalidGovernanceCrypto)?;
    }
    let trusted = catalog
        .validate_historical_manifest(manifest, anchor)
        .map_err(map_manifest_catalog_error)?;
    if !source.iter().eq(trusted.closure_source().iter()) {
        return Err(ArtifactAuthorityEvaluationError::ClosureMismatch);
    }
    Ok(trusted)
}

fn commitment_matches_manifest(
    commitment: &ManifestAuthorityCommitment,
    manifest: &DeviceManifest,
) -> bool {
    commitment.account_id == manifest.id_body.account_id
        && commitment.target_manifest_id == manifest.manifest_id
        && commitment.target_manifest_generation == manifest.id_body.generation
        && commitment.target_governance_heads == manifest.id_body.governance_heads
}

fn active_device(
    manifest: &DeviceManifest,
    device_id: DeviceId,
    generation: u32,
) -> Option<&hub_core::manifest::ActiveDeviceEntry> {
    manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| entry.device_id == device_id && entry.device_generation == generation)
}

fn stable_device_authority_eq(
    historical: &hub_core::manifest::ActiveDeviceEntry,
    current: &hub_core::manifest::ActiveDeviceEntry,
) -> bool {
    historical == current
}

fn prepare_governance_cas(
    catalog: &ManifestCatalog,
    durable: &GovernanceCasSnapshot,
    current: &TrustedManifestAnchor,
    current_commitment: &ManifestAuthorityCommitment,
) -> Result<GovernanceCas, ArtifactAuthorityEvaluationError> {
    let current_manifest_snapshot = snapshot_for_manifest(current.manifest());
    let current_commitment_snapshot = snapshot_for_commitment(current_commitment);
    let GovernanceCasSnapshot::Current {
        manifest_id,
        manifest_generation,
        governance_heads,
        commitment_fingerprint,
    } = durable
    else {
        return Ok(GovernanceCas::new(
            GovernanceCasSnapshot::Absent,
            current_commitment_snapshot,
        ));
    };
    let Some(durable_manifest) = catalog.manifest(*manifest_id) else {
        return Err(ArtifactAuthorityEvaluationError::AuthorityRefreshRequired);
    };
    let durable_snapshot = snapshot_for_manifest(durable_manifest);
    let stored_snapshot = GovernanceCasSnapshot::Current {
        manifest_id: *manifest_id,
        manifest_generation: *manifest_generation,
        governance_heads: governance_heads.clone(),
        commitment_fingerprint: *commitment_fingerprint,
    };
    if durable_snapshot != stored_snapshot {
        return Err(ArtifactAuthorityEvaluationError::AuthorityIdentifierCollision);
    }
    if current_manifest_snapshot == durable_snapshot {
        return Ok(GovernanceCas::new(
            stored_snapshot,
            current_commitment_snapshot,
        ));
    }
    if current.manifest_id() == *manifest_id {
        return Err(ArtifactAuthorityEvaluationError::AuthorityIdentifierCollision);
    }
    let durable_anchor = catalog
        .trusted_manifest_anchor(*manifest_id)
        .map_err(|_| ArtifactAuthorityEvaluationError::AuthorityRefreshRequired)?;
    if catalog
        .validate_historical_manifest(durable_anchor.manifest(), current)
        .is_ok()
    {
        return Ok(GovernanceCas::new(
            stored_snapshot,
            current_commitment_snapshot,
        ));
    }
    if catalog
        .validate_historical_manifest(current.manifest(), &durable_anchor)
        .is_ok()
    {
        return Err(ArtifactAuthorityEvaluationError::AuthorityRefreshRequired);
    }
    Err(ArtifactAuthorityEvaluationError::AuthorityFork)
}

fn snapshot_for_manifest(manifest: &DeviceManifest) -> GovernanceCasSnapshot {
    let bytes = encode_canonical_body(manifest).expect("validated manifest is canonical");
    GovernanceCasSnapshot::Current {
        manifest_id: manifest.manifest_id,
        manifest_generation: manifest.id_body.generation,
        governance_heads: manifest.id_body.governance_heads.clone(),
        commitment_fingerprint: blake3::derive_key(GOVERNANCE_CAS_FINGERPRINT_DOMAIN, &bytes),
    }
}

fn snapshot_for_commitment(commitment: &ManifestAuthorityCommitment) -> GovernanceCasSnapshot {
    let bytes = encode_canonical_body(commitment).expect("validated commitment is canonical");
    GovernanceCasSnapshot::Current {
        manifest_id: commitment.target_manifest_id,
        manifest_generation: commitment.target_manifest_generation,
        governance_heads: commitment.target_governance_heads.clone(),
        commitment_fingerprint: blake3::derive_key(GOVERNANCE_CAS_FINGERPRINT_DOMAIN, &bytes),
    }
}

fn map_manifest_catalog_error(_: ManifestCatalogError) -> ArtifactAuthorityEvaluationError {
    ArtifactAuthorityEvaluationError::UntrustedManifest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mailbox_retrieval_uses_same_signed_sender_without_direct_endpoint_binding() {
        let signer_endpoint = IrohEndpointId::from_bytes([1; 32]);
        let mailbox_service_endpoint = IrohEndpointId::from_bytes([2; 32]);

        assert_eq!(
            validate_packet_carriage_endpoint(
                PacketCarriagePolicy::Direct {
                    authenticated_endpoint: mailbox_service_endpoint,
                },
                signer_endpoint,
            ),
            Err(ArtifactAuthorityEvaluationError::EndpointMismatch)
        );
        assert_eq!(
            validate_packet_carriage_endpoint(PacketCarriagePolicy::MailboxStored, signer_endpoint),
            Ok(())
        );
    }

    #[test]
    fn stable_authority_requires_exact_complete_device_entry() {
        let make = |encryption_key| hub_core::manifest::ActiveDeviceEntry {
            device_id: DeviceId::from_bytes([3; 32]),
            device_generation: 1,
            signing_public_key: hub_core::wire::Ed25519PublicKey::from_bytes([4; 32]),
            encryption_public_key: hub_core::wire::X25519PublicKey::from_bytes(encryption_key),
            iroh_endpoint_id: IrohEndpointId::from_bytes([5; 32]),
        };
        assert!(!stable_device_authority_eq(&make([6; 32]), &make([7; 32])));
    }
}
