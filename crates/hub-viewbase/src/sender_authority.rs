//! Historical artifact authorship and current-carriage evaluation.
//!
//! Immutable artifact signatures use exact historical manifests. Current
//! carriage is independent and never changes historical settlement authority.

use hub_core::{
    codec::encode_canonical_body,
    governance::RootGovernanceEnvelope,
    ids::{DeviceId, GovernanceOpId, IrohEndpointId},
    manifest::DeviceManifest,
    manifest_authority::{ManifestAuthorityCommitment, derive_receipt_authority_subject_id},
    packet::PacketEnvelope,
    receipt::Receipt,
    sender_authority::{
        ArtifactAuthorityCarrier, ArtifactAuthorityShapeError, ArtifactSubject,
        CurrentCarriageProof, FinalizedArtifactAuthorityEvidence,
    },
};
use hub_crypto::{
    verify_current_carriage_proof_signature, verify_governance_operation_crypto,
    verify_packet_signature, verify_receipt_for_manifest,
};

use crate::{
    GovernanceCas, GovernanceCasSnapshot, ManifestCatalog, ManifestCatalogError,
    TrustedHistoricalManifest, TrustedManifestAnchor, ValidatedGovernanceClosure,
    ValidatedGovernanceClosureError,
};

const GOVERNANCE_CAS_FINGERPRINT_DOMAIN: &str = "hub.sender-authority-governance-cas.v1";

/// Carrier-bound validated governance closures for one finalized artifact proof.
#[derive(Clone, Debug)]
pub struct ValidatedArtifactGovernance {
    subject: ArtifactSubject,
    closures: Box<[ValidatedGovernanceClosure]>,
    historical_evidence_ref: usize,
    current_evidence_ref: Option<usize>,
    current_proof: Option<CurrentCarriageProof>,
}

#[derive(Debug, thiserror::Error)]
pub enum ValidatedArtifactGovernanceError {
    #[error(transparent)]
    FinalizedEvidence(#[from] ArtifactAuthorityShapeError),
    #[error("validated governance closure failed for artifact evidence slot {evidence_ref}")]
    GovernanceClosure {
        evidence_ref: u8,
        #[source]
        source: ValidatedGovernanceClosureError,
    },
    #[error("artifact evidence slot {evidence_ref} derived a different authority commitment")]
    CommitmentMismatch { evidence_ref: u8 },
    #[error("historical and current artifact authority accounts differ")]
    AccountMismatch,
    #[error(
        "authenticated artifact authority operation differs for governance id: {governance_op_id:?}"
    )]
    GovernanceOperationEnvelopeMismatch { governance_op_id: GovernanceOpId },
    #[error("historical artifact authority is not an ancestor of current authority")]
    HistoricalNotAncestor,
}

impl ValidatedArtifactGovernance {
    /// Validates all finalized carrier slots once and retains only reusable authority values.
    pub fn validate(
        carrier: &ArtifactAuthorityCarrier,
        finalized: &FinalizedArtifactAuthorityEvidence,
    ) -> Result<Self, ValidatedArtifactGovernanceError> {
        let sources = finalized.closures_for(carrier)?;
        let mut closures = Vec::with_capacity(sources.len());
        for (index, (evidence, source)) in carrier
            .evidence
            .as_slice()
            .iter()
            .zip(sources.iter())
            .enumerate()
        {
            let evidence_ref = u8::try_from(index)
                .map_err(|_| ArtifactAuthorityShapeError::InvalidEvidenceCount)?;
            let closure = ValidatedGovernanceClosure::validate(
                evidence.commitment.account_id,
                source.iter().cloned(),
            )
            .map_err(
                |source| ValidatedArtifactGovernanceError::GovernanceClosure {
                    evidence_ref,
                    source,
                },
            )?;
            if closure.manifest_authority_commitment() != &evidence.commitment {
                return Err(ValidatedArtifactGovernanceError::CommitmentMismatch { evidence_ref });
            }
            closures.push(closure);
        }

        let historical_evidence_ref = usize::from(carrier.historical_evidence_ref);
        let (current_evidence_ref, current_proof) =
            carrier.current.as_ref().map_or((None, None), |current| {
                (
                    Some(usize::from(current.evidence_ref)),
                    Some(current.proof.clone()),
                )
            });
        if let Some(current_evidence_ref) = current_evidence_ref
            && historical_evidence_ref != current_evidence_ref
        {
            let historical = &closures[historical_evidence_ref];
            let current = &closures[current_evidence_ref];
            if historical.account_id() != current.account_id() {
                return Err(ValidatedArtifactGovernanceError::AccountMismatch);
            }
            ensure_historical_ancestor(historical, current)?;
        }

        Ok(Self {
            subject: carrier.subject,
            closures: closures.into_boxed_slice(),
            historical_evidence_ref,
            current_evidence_ref,
            current_proof,
        })
    }

    #[must_use]
    pub const fn subject(&self) -> ArtifactSubject {
        self.subject
    }

    #[must_use]
    pub fn historical(&self) -> &ValidatedGovernanceClosure {
        &self.closures[self.historical_evidence_ref]
    }

    #[must_use]
    pub fn current(&self) -> Option<&ValidatedGovernanceClosure> {
        self.current_evidence_ref.map(|index| &self.closures[index])
    }

    #[must_use]
    pub fn current_proof(&self) -> Option<&CurrentCarriageProof> {
        self.current_proof.as_ref()
    }
}

fn ensure_historical_ancestor(
    historical: &ValidatedGovernanceClosure,
    current: &ValidatedGovernanceClosure,
) -> Result<(), ValidatedArtifactGovernanceError> {
    ensure_historical_operations_ancestor(historical.operations(), current.operations())
}

fn ensure_historical_operations_ancestor(
    historical_operations: &[RootGovernanceEnvelope],
    current_operations: &[RootGovernanceEnvelope],
) -> Result<(), ValidatedArtifactGovernanceError> {
    let mut historical_index = 0;
    let mut current_index = 0;
    while historical_index < historical_operations.len() {
        let historical_operation = &historical_operations[historical_index];
        let historical_id = historical_operation.unsigned.governance_op_id;
        while current_index < current_operations.len()
            && current_operations[current_index].unsigned.governance_op_id < historical_id
        {
            current_index += 1;
        }
        let Some(current_operation) = current_operations.get(current_index) else {
            return Err(ValidatedArtifactGovernanceError::HistoricalNotAncestor);
        };
        if current_operation.unsigned.governance_op_id != historical_id {
            return Err(ValidatedArtifactGovernanceError::HistoricalNotAncestor);
        }
        let historical_bytes = encode_canonical_body(historical_operation).map_err(|_| {
            ValidatedArtifactGovernanceError::GovernanceOperationEnvelopeMismatch {
                governance_op_id: historical_id,
            }
        })?;
        let current_bytes = encode_canonical_body(current_operation).map_err(|_| {
            ValidatedArtifactGovernanceError::GovernanceOperationEnvelopeMismatch {
                governance_op_id: historical_id,
            }
        })?;
        if historical_bytes != current_bytes {
            return Err(
                ValidatedArtifactGovernanceError::GovernanceOperationEnvelopeMismatch {
                    governance_op_id: historical_id,
                },
            );
        }
        historical_index += 1;
        current_index += 1;
    }
    Ok(())
}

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
    use std::sync::Arc;

    use super::*;
    use hub_core::{
        bounded::BoundedVec,
        codec::encode_canonical_body,
        governance::{GovernanceRefs, RootGovernanceEnvelope},
        ids::{AccountId, GovernanceOpId, MailboxInboxId, PacketId},
        manifest::{ManifestGovernanceProof, ManifestProofBytes, derive_manifest_id},
        sender_authority::{
            ArtifactAuthorityEvidence, ArtifactAuthorityEvidenceSlots,
            ArtifactAuthorityEvidenceSource, ArtifactAuthorityPagePlan,
            ArtifactAuthorityPageSequence, CurrentCarriageProofUnsigned, CurrentCarriageSlot,
        },
        wire::{Ed25519Signature, WireVersion},
    };
    use hub_crypto::{
        AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey,
    };

    use crate::governance::{
        GovernanceValidationCounts, governance_validation_counts,
        reset_governance_validation_counts,
    };

    const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    const FOREIGN_MNEMONIC: &str =
        "legal winner thank year wave sausage worth useful legal winner thank yellow";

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

    #[test]
    fn shared_slot_validates_513_operations_once_and_aliases_both_accessors() {
        let fixture = Fixture::new(MNEMONIC);
        let subject = ArtifactSubject::packet(PacketId::from_bytes([1; 32]));
        let (carrier, finalized) =
            proofless_shared_finalized_evidence(subject, fixture.account(), &fixture.chain(513));

        reset_governance_validation_counts();
        let validated = ValidatedArtifactGovernance::validate(&carrier, &finalized).unwrap();
        assert_eq!(
            governance_validation_counts(),
            GovernanceValidationCounts {
                signature_checks: 513,
                reductions: 1,
            }
        );
        assert_eq!(validated.subject(), subject);
        assert!(validated.current_proof().is_some());
        assert!(std::ptr::eq(
            validated.historical(),
            validated.current().unwrap()
        ));

        let _ = validated.historical().manifest();
        let _ = validated.current().unwrap().manifest_catalog();
        let _ = validated.current_proof().unwrap();
        assert_eq!(
            governance_validation_counts(),
            GovernanceValidationCounts {
                signature_checks: 513,
                reductions: 1,
            }
        );

        let mut modified = carrier.clone();
        modified.subject.id = hub_core::ids::ArtifactSubjectId::from_bytes([2; 32]);
        assert!(matches!(
            ValidatedArtifactGovernance::validate(&modified, &finalized),
            Err(ValidatedArtifactGovernanceError::FinalizedEvidence(
                ArtifactAuthorityShapeError::SubjectMismatch
            ))
        ));
    }

    #[test]
    fn proofless_finalized_mismatched_manifest_commitment_is_rejected() {
        let fixture = Fixture::new(MNEMONIC);
        let subject = ArtifactSubject::packet(PacketId::from_bytes([5; 32]));
        let semantic_operations = fixture.chain(1);
        let mut wire_manifest = ValidatedGovernanceClosure::validate(
            fixture.account(),
            semantic_operations.iter().cloned(),
        )
        .unwrap()
        .manifest()
        .clone();
        let mut active_devices = wire_manifest.id_body.active_devices.as_slice().to_vec();
        active_devices[0].iroh_endpoint_id = IrohEndpointId::from_bytes([15; 32]);
        wire_manifest.id_body.active_devices = BoundedVec::new(active_devices).unwrap();
        wire_manifest.manifest_id = derive_manifest_id(&wire_manifest.id_body).unwrap();
        let source = ArtifactAuthorityEvidenceSource::new(
            wire_manifest,
            Arc::from(semantic_operations),
            None,
        )
        .unwrap();
        let commitment = source.commitment().clone();
        let carrier = ArtifactAuthorityCarrier {
            version: WireVersion::new(),
            subject,
            historical_evidence_ref: 0,
            current: None,
            evidence: ArtifactAuthorityEvidenceSlots::new(vec![ArtifactAuthorityEvidence {
                version: WireVersion::new(),
                commitment,
                inline_manifest_proof: None,
            }])
            .unwrap(),
        };
        let page_plan =
            ArtifactAuthorityPagePlan::from_evidence_sources(&carrier, vec![source]).unwrap();
        let mut sequence = ArtifactAuthorityPageSequence::new(&carrier).unwrap();
        page_plan
            .for_each_page(|page| sequence.accept_page(page).unwrap())
            .unwrap();
        sequence.accept_eof().unwrap();
        let finalized = sequence.finalize().unwrap();

        assert!(matches!(
            ValidatedArtifactGovernance::validate(&carrier, &finalized),
            Err(ValidatedArtifactGovernanceError::CommitmentMismatch { evidence_ref: 0 })
        ));
    }

    #[test]
    fn distinct_slots_validate_each_slot_once_and_require_historical_ancestry() {
        let fixture = Fixture::new(MNEMONIC);
        let subject = ArtifactSubject::packet(PacketId::from_bytes([3; 32]));
        let historical_operations = fixture.chain(1);
        let current_operations = vec![
            historical_operations[0].clone(),
            fixture.authorize(
                2,
                refs([historical_operations[0].unsigned.governance_op_id]),
                1,
            ),
        ];
        let historical = evidence_for(fixture.account(), &historical_operations);
        let current = evidence_for(fixture.account(), &current_operations);
        let (carrier, finalized) = finalized_evidence(subject, historical, Some(current), false);

        reset_governance_validation_counts();
        let validated = ValidatedArtifactGovernance::validate(&carrier, &finalized).unwrap();
        assert_eq!(
            governance_validation_counts(),
            GovernanceValidationCounts {
                signature_checks: 3,
                reductions: 2,
            }
        );
        assert!(!std::ptr::eq(
            validated.historical(),
            validated.current().unwrap()
        ));

        let unrelated_historical =
            evidence_for(fixture.account(), &[fixture.authorize(11, refs([]), 0)]);
        let unrelated_current =
            evidence_for(fixture.account(), &[fixture.authorize(12, refs([]), 0)]);
        let (carrier, finalized) = finalized_evidence(
            subject,
            unrelated_historical,
            Some(unrelated_current),
            false,
        );
        assert!(matches!(
            ValidatedArtifactGovernance::validate(&carrier, &finalized),
            Err(ValidatedArtifactGovernanceError::HistoricalNotAncestor)
        ));
    }

    #[test]
    fn ancestry_helper_rejects_same_id_with_differing_envelope_bytes() {
        let fixture = Fixture::new(MNEMONIC);
        let operation = fixture.authorize(16, refs([]), 0);
        let mut distinct_bytes = operation.clone();
        distinct_bytes.root_signature = tamper(distinct_bytes.root_signature);

        assert!(matches!(
            ensure_historical_operations_ancestor(&[operation], &[distinct_bytes]),
            Err(ValidatedArtifactGovernanceError::GovernanceOperationEnvelopeMismatch { .. })
        ));
    }

    #[test]
    fn rejects_tampered_and_cross_account_slots() {
        let fixture = Fixture::new(MNEMONIC);
        let subject = ArtifactSubject::packet(PacketId::from_bytes([4; 32]));
        let operations = fixture.chain(1);
        let manifest =
            ValidatedGovernanceClosure::validate(fixture.account(), operations.iter().cloned())
                .unwrap()
                .manifest()
                .clone();
        let mut tampered_operations = operations;
        tampered_operations[0].root_signature = tamper(tampered_operations[0].root_signature);
        let tampered = evidence_for_manifest(manifest.clone(), &tampered_operations);
        let (carrier, finalized) = finalized_evidence(subject, tampered, None, false);
        assert!(matches!(
            ValidatedArtifactGovernance::validate(&carrier, &finalized),
            Err(ValidatedArtifactGovernanceError::GovernanceClosure { .. })
        ));

        let foreign = Fixture::new(FOREIGN_MNEMONIC);
        let historical = evidence_for(fixture.account(), &fixture.chain(1));
        let current = evidence_for(foreign.account(), &foreign.chain(1));
        let (carrier, finalized) = finalized_evidence(subject, historical, Some(current), false);
        assert!(matches!(
            ValidatedArtifactGovernance::validate(&carrier, &finalized),
            Err(ValidatedArtifactGovernanceError::AccountMismatch)
        ));
    }

    struct Fixture {
        root: RootSigningKey,
        mailbox: MailboxInboxId,
    }

    impl Fixture {
        fn new(mnemonic: &str) -> Self {
            Self {
                root: AccountMnemonic::import(mnemonic)
                    .unwrap()
                    .derive_root_signing_key()
                    .unwrap(),
                mailbox: MailboxInboxId::from_bytes([8; 32]),
            }
        }

        fn account(&self) -> AccountId {
            self.root.account_id()
        }

        fn authorize(
            &self,
            marker: u16,
            parents: GovernanceRefs,
            logical_height: u64,
        ) -> RootGovernanceEnvelope {
            let device = device(marker);
            self.root
                .authorize_device(
                    &device,
                    hub_core::ids::IrohEndpointId::from_bytes(device_id(marker).into_bytes()),
                    self.mailbox,
                    parents,
                    logical_height,
                )
                .unwrap()
        }

        fn chain(&self, length: usize) -> Vec<RootGovernanceEnvelope> {
            let mut operations = Vec::with_capacity(length);
            let mut previous = None;
            for index in 0..length {
                let marker = u16::try_from(index / 2 + 1).unwrap();
                let parents = previous.map_or_else(|| refs([]), |id| refs([id]));
                let operation = if index % 2 == 0 {
                    self.authorize(marker, parents, index as u64)
                } else {
                    self.root
                        .revoke_device(device_id(marker), 1, 0, None, parents, index as u64)
                        .unwrap()
                };
                previous = Some(operation.unsigned.governance_op_id);
                operations.push(operation);
            }
            operations
        }
    }

    fn evidence_for(
        account_id: AccountId,
        operations: &[RootGovernanceEnvelope],
    ) -> ArtifactAuthorityEvidence {
        let mut operations = operations.to_vec();
        operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
        let manifest = ValidatedGovernanceClosure::validate(account_id, operations.iter().cloned())
            .unwrap()
            .manifest()
            .clone();
        evidence_for_canonical_manifest(manifest, operations)
    }

    fn evidence_for_manifest(
        manifest: DeviceManifest,
        operations: &[RootGovernanceEnvelope],
    ) -> ArtifactAuthorityEvidence {
        let mut operations = operations.to_vec();
        operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
        evidence_for_canonical_manifest(manifest, operations)
    }

    fn evidence_for_canonical_manifest(
        manifest: DeviceManifest,
        operations: Vec<RootGovernanceEnvelope>,
    ) -> ArtifactAuthorityEvidence {
        let proof = ManifestGovernanceProof {
            version: WireVersion::new(),
            manifest: manifest.clone(),
            governance_operations: BoundedVec::new(operations.clone()).unwrap(),
            checkpoint: None,
        };
        let proof = ManifestProofBytes::new(encode_canonical_body(&proof).unwrap()).unwrap();
        let source = ArtifactAuthorityEvidenceSource::new(
            manifest,
            Arc::from(operations),
            Some(proof.clone()),
        )
        .unwrap();
        ArtifactAuthorityEvidence {
            version: WireVersion::new(),
            commitment: source.commitment().clone(),
            inline_manifest_proof: Some(proof),
        }
    }

    fn proofless_shared_finalized_evidence(
        subject: ArtifactSubject,
        account_id: AccountId,
        operations: &[RootGovernanceEnvelope],
    ) -> (ArtifactAuthorityCarrier, FinalizedArtifactAuthorityEvidence) {
        let mut operations = operations.to_vec();
        operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
        let closure =
            ValidatedGovernanceClosure::validate(account_id, operations.iter().cloned()).unwrap();
        let source = ArtifactAuthorityEvidenceSource::new(
            closure.manifest().clone(),
            Arc::from(operations),
            None,
        )
        .unwrap();
        let commitment = source.commitment().clone();
        let carrier = ArtifactAuthorityCarrier {
            version: WireVersion::new(),
            subject,
            historical_evidence_ref: 0,
            current: Some(commitment.clone().into_current_slot(subject, 0)),
            evidence: ArtifactAuthorityEvidenceSlots::new(vec![ArtifactAuthorityEvidence {
                version: WireVersion::new(),
                commitment,
                inline_manifest_proof: None,
            }])
            .unwrap(),
        };
        let page_plan =
            ArtifactAuthorityPagePlan::from_evidence_sources(&carrier, vec![source]).unwrap();
        let mut sequence = ArtifactAuthorityPageSequence::new(&carrier).unwrap();
        page_plan
            .for_each_page(|page| sequence.accept_page(page).unwrap())
            .unwrap();
        sequence.accept_eof().unwrap();
        (carrier, sequence.finalize().unwrap())
    }

    fn finalized_evidence(
        subject: ArtifactSubject,
        historical: ArtifactAuthorityEvidence,
        current: Option<ArtifactAuthorityEvidence>,
        shared_current: bool,
    ) -> (ArtifactAuthorityCarrier, FinalizedArtifactAuthorityEvidence) {
        let historical_commitment = historical.commitment.clone();
        let current_commitment = match (shared_current, current.as_ref()) {
            (true, _) => Some(historical_commitment.clone()),
            (false, Some(current)) => Some(current.commitment.clone()),
            (false, None) => None,
        };
        let mut evidence = vec![historical];
        if let Some(current) = current {
            evidence.push(current);
        }
        evidence.sort_by_key(|evidence| encode_canonical_body(&evidence.commitment).unwrap());
        let historical_evidence_ref = evidence
            .iter()
            .position(|evidence| evidence.commitment == historical_commitment)
            .unwrap();
        let current_evidence_ref = current_commitment.as_ref().map(|commitment| {
            evidence
                .iter()
                .position(|evidence| evidence.commitment == *commitment)
                .unwrap()
        });
        let carrier = ArtifactAuthorityCarrier {
            version: WireVersion::new(),
            subject,
            historical_evidence_ref: u8::try_from(historical_evidence_ref).unwrap(),
            current: current_commitment.and_then(|commitment| {
                current_evidence_ref
                    .map(|evidence_ref| commitment.into_current_slot(subject, evidence_ref))
            }),
            evidence: ArtifactAuthorityEvidenceSlots::new(evidence).unwrap(),
        };
        let mut sequence = ArtifactAuthorityPageSequence::new(&carrier).unwrap();
        sequence.accept_eof().unwrap();
        (carrier, sequence.finalize().unwrap())
    }

    trait CurrentSlotExt {
        fn into_current_slot(
            self,
            subject: ArtifactSubject,
            evidence_ref: usize,
        ) -> CurrentCarriageSlot;
    }

    impl CurrentSlotExt for ManifestAuthorityCommitment {
        fn into_current_slot(
            self,
            subject: ArtifactSubject,
            evidence_ref: usize,
        ) -> CurrentCarriageSlot {
            CurrentCarriageSlot {
                version: WireVersion::new(),
                proof: CurrentCarriageProof {
                    version: WireVersion::new(),
                    unsigned: CurrentCarriageProofUnsigned {
                        version: WireVersion::new(),
                        subject,
                        signer_device_id: device_id(1),
                        signer_device_generation: 1,
                        current_authority: self,
                    },
                    device_signature: Ed25519Signature::from_bytes([9; 64]),
                },
                evidence_ref: u8::try_from(evidence_ref).unwrap(),
            }
        }
    }

    struct ScriptEntropy {
        values: [[u8; 32]; 3],
        index: usize,
    }

    impl EntropySource for ScriptEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            destination.copy_from_slice(&self.values[self.index]);
            self.index += 1;
            Ok(())
        }
    }

    fn device(marker: u16) -> DeviceKeyBundle {
        let device_id = device_id(marker);
        let mut signing = device_id.into_bytes();
        signing[0] ^= 0xa5;
        let mut encryption = device_id.into_bytes();
        encryption[1] ^= 0x5a;
        DeviceKeyBundle::generate(
            1,
            &mut ScriptEntropy {
                values: [device_id.into_bytes(), signing, encryption],
                index: 0,
            },
        )
        .unwrap()
    }

    fn device_id(marker: u16) -> DeviceId {
        let mut bytes = [0_u8; 32];
        bytes[..2].copy_from_slice(&marker.to_be_bytes());
        bytes[31] = 1;
        DeviceId::from_bytes(bytes)
    }

    fn refs<const N: usize>(ids: [GovernanceOpId; N]) -> GovernanceRefs {
        GovernanceRefs::new(ids.into()).unwrap()
    }

    fn tamper(signature: Ed25519Signature) -> Ed25519Signature {
        let mut bytes = signature.into_bytes();
        bytes[0] ^= 1;
        Ed25519Signature::from_bytes(bytes)
    }
}
