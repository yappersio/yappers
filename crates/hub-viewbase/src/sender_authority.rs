//! Historical artifact authorship and current-carriage evaluation.
//!
//! Immutable artifact signatures use exact historical manifests. Current
//! carriage is independent and never changes historical settlement authority.

use hub_core::{
    codec::encode_canonical_body,
    governance::GovernanceEnvelope,
    ids::{AccountId, DeviceId, GovernanceOpId, IrohEndpointId, ManifestId},
    manifest::{ActiveDeviceEntry, DeviceManifest},
    manifest_authority::{ManifestAuthorityCommitment, derive_receipt_authority_subject_id},
    packet::PacketEnvelope,
    receipt::Receipt,
    sender_authority::{
        ArtifactAuthorityCarrier, ArtifactAuthorityShapeError, ArtifactSubject,
        CurrentCarriageProof, FinalizedArtifactAuthorityEvidence,
        HistoricalArtifactAuthorityEvidenceError,
    },
};
use hub_crypto::{
    VerifiedReceipt, verify_current_carriage_proof_signature, verify_packet_signature,
    verify_receipt_signature,
};

use crate::{GovernanceCas, ValidatedGovernanceClosure, ValidatedGovernanceClosureError};

/// Carrier-bound validated governance closures for one finalized artifact proof.
#[derive(Clone, Debug)]
pub struct ValidatedArtifactGovernance {
    subject: ArtifactSubject,
    closures: Box<[ValidatedGovernanceClosure]>,
    historical_evidence_ref: usize,
    current_evidence_ref: Option<usize>,
    current_proof: Option<CurrentCarriageProof>,
}

/// Carrier-bound historical governance for immutable artifact authorship only.
#[derive(Clone, Debug)]
pub struct ValidatedHistoricalArtifactGovernance {
    subject: ArtifactSubject,
    historical: ValidatedGovernanceClosure,
}

#[derive(Debug, thiserror::Error)]
pub enum ValidatedHistoricalArtifactGovernanceError {
    #[error(transparent)]
    HistoricalEvidence(#[from] HistoricalArtifactAuthorityEvidenceError),
    #[error("validated historical governance closure failed")]
    GovernanceClosure(#[source] ValidatedGovernanceClosureError),
    #[error("historical artifact evidence derived a different authority commitment")]
    CommitmentMismatch,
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

impl ValidatedHistoricalArtifactGovernance {
    /// Validates only the selected historical slot bound to the exact carrier.
    pub fn validate(
        carrier: &ArtifactAuthorityCarrier,
        finalized: &FinalizedArtifactAuthorityEvidence,
    ) -> Result<Self, ValidatedHistoricalArtifactGovernanceError> {
        let evidence_ref = carrier.historical_evidence_ref;
        let evidence = carrier
            .evidence
            .as_slice()
            .get(usize::from(evidence_ref))
            .ok_or(HistoricalArtifactAuthorityEvidenceError::InvalidHistoricalReference)?;
        let source = finalized.historical_closure_for(carrier)?;
        let historical = ValidatedGovernanceClosure::validate(
            evidence.commitment.account_id,
            source.iter().cloned(),
        )
        .map_err(ValidatedHistoricalArtifactGovernanceError::GovernanceClosure)?;
        if historical.manifest_authority_commitment() != &evidence.commitment {
            return Err(ValidatedHistoricalArtifactGovernanceError::CommitmentMismatch);
        }
        Ok(Self {
            subject: carrier.subject,
            historical,
        })
    }

    #[must_use]
    pub const fn subject(&self) -> ArtifactSubject {
        self.subject
    }

    #[must_use]
    pub const fn historical(&self) -> &ValidatedGovernanceClosure {
        &self.historical
    }
}

fn ensure_historical_ancestor(
    historical: &ValidatedGovernanceClosure,
    current: &ValidatedGovernanceClosure,
) -> Result<(), ValidatedArtifactGovernanceError> {
    ensure_historical_operations_ancestor(historical.operations(), current.operations())
}

fn ensure_historical_operations_ancestor(
    historical_operations: &[GovernanceEnvelope],
    current_operations: &[GovernanceEnvelope],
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
    historical: ValidatedGovernanceClosure,
    historical_author: ActiveDeviceEntry,
    current: Option<ValidatedGovernanceClosure>,
    governance_cas: GovernanceCas,
}

impl PreparedArtifactAuthorityEvaluation {
    #[must_use]
    pub const fn historical(&self) -> &ValidatedGovernanceClosure {
        &self.historical
    }

    /// The artifact author's entry the signature was verified with: from the named manifest, or
    /// from the base checkpoint's generation table when that manifest is below it
    /// ([`historical_author`]). Readers check the author with this, never by looking the named
    /// manifest up in [`Self::historical`].
    #[must_use]
    pub const fn historical_author(&self) -> &ActiveDeviceEntry {
        &self.historical_author
    }

    #[must_use]
    pub fn current(&self) -> Option<&ValidatedGovernanceClosure> {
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
    #[error("carrier subject does not bind artifact")]
    SubjectMismatch,
    #[error("historical commitment does not bind artifact selector")]
    HistoricalCommitmentMismatch,
    #[error("current commitment is not supplied current manifest")]
    CurrentCommitmentMismatch,
    #[error("current carriage proof is required")]
    MissingCurrentCarriage,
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
    validated: &ValidatedArtifactGovernance,
    durable_governance: Option<&ValidatedGovernanceClosure>,
    policy: PacketCarriagePolicy,
) -> Result<PreparedArtifactAuthorityEvaluation, ArtifactAuthorityEvaluationError> {
    evaluate_packet_ingress(packet, validated, durable_governance, policy)
}

/// Portable mailbox evidence authenticates the immutable packet without a live carriage transcript.
/// Current membership is checked against the complete captured/merged governance, including revocations.
pub fn evaluate_portable_packet_artifact_authority(
    artifact: &hub_crypto::mailbox::VerifiedPacketArtifact,
    historical: &ValidatedGovernanceClosure,
    current: &ValidatedGovernanceClosure,
    durable: Option<&ValidatedGovernanceClosure>,
) -> Result<PreparedArtifactAuthorityEvaluation, ArtifactAuthorityEvaluationError> {
    let packet = artifact.packet();
    if current.account_id() != packet.from_account {
        return Err(ArtifactAuthorityEvaluationError::AuthorityFork);
    }
    let (historical, author) = evaluate_historical_packet_ingress(
        packet,
        ArtifactSubject::packet(packet.packet_id),
        historical,
    )?;
    stable_packet_signer(packet, &author, current)?;
    prepare_evaluation(historical, author, current.clone(), durable)
}

/// Validates immutable packet authorship under the selected historical authority only.
pub fn evaluate_historical_packet_artifact_authority(
    packet: &PacketEnvelope,
    validated: &ValidatedHistoricalArtifactGovernance,
) -> Result<(), ArtifactAuthorityEvaluationError> {
    evaluate_historical_packet_ingress(packet, validated.subject(), validated.historical())
        .map(|_| ())
}

fn evaluate_packet_ingress(
    packet: &PacketEnvelope,
    validated: &ValidatedArtifactGovernance,
    durable_governance: Option<&ValidatedGovernanceClosure>,
    policy: PacketCarriagePolicy,
) -> Result<PreparedArtifactAuthorityEvaluation, ArtifactAuthorityEvaluationError> {
    let (historical, author) =
        evaluate_historical_packet_ingress(packet, validated.subject(), validated.historical())?;

    let current_closure = validated
        .current()
        .ok_or(ArtifactAuthorityEvaluationError::MissingCurrentCarriage)?;
    let current_proof = validated
        .current_proof()
        .ok_or(ArtifactAuthorityEvaluationError::MissingCurrentCarriage)?;
    let current_commitment = current_closure.manifest_authority_commitment();
    if !commitment_matches_manifest(current_commitment, current_closure.manifest()) {
        return Err(ArtifactAuthorityEvaluationError::CurrentCommitmentMismatch);
    }
    let current = current_closure.clone();
    let current_signer = stable_packet_signer(packet, &author, &current)?;
    if current_proof.unsigned.signer_device_id != packet.from_device
        || current_proof.unsigned.signer_device_generation != packet.from_device_generation
    {
        return Err(ArtifactAuthorityEvaluationError::CurrentSignerMismatch);
    }
    verify_current_carriage_proof_signature(current_signer.signing_public_key, current_proof)
        .map_err(|_| ArtifactAuthorityEvaluationError::InvalidCurrentProofSignature)?;
    validate_packet_carriage_endpoint(policy, current_signer.iroh_endpoint_id)?;
    prepare_evaluation(historical, author, current, durable_governance)
}

fn stable_packet_signer<'a>(
    packet: &PacketEnvelope,
    old: &ActiveDeviceEntry,
    current: &'a ValidatedGovernanceClosure,
) -> Result<&'a ActiveDeviceEntry, ArtifactAuthorityEvaluationError> {
    let current = active_device(
        current.manifest(),
        packet.from_device,
        packet.from_device_generation,
    )
    .ok_or(ArtifactAuthorityEvaluationError::CurrentSignerMissing)?;
    if !stable_device_authority_eq(old, current) {
        return Err(ArtifactAuthorityEvaluationError::SignerAuthorityChanged);
    }
    Ok(current)
}

fn evaluate_historical_packet_ingress(
    packet: &PacketEnvelope,
    subject: ArtifactSubject,
    historical: &ValidatedGovernanceClosure,
) -> Result<(ValidatedGovernanceClosure, ActiveDeviceEntry), ArtifactAuthorityEvaluationError> {
    packet
        .validate_integrity()
        .map_err(|_| ArtifactAuthorityEvaluationError::InvalidArtifact)?;
    if subject != ArtifactSubject::packet(packet.packet_id) {
        return Err(ArtifactAuthorityEvaluationError::SubjectMismatch);
    }
    let author = historical_author(
        historical,
        packet.from_account,
        packet.sender_manifest_id,
        packet.from_device,
        packet.from_device_generation,
        packet.created_at_ms,
    )?;
    verify_packet_signature(author.signing_public_key, packet)
        .map_err(|_| ArtifactAuthorityEvaluationError::InvalidArtifactSignature)?;
    Ok((historical.clone(), author))
}

/// The author of an artifact under its carried historical evidence (Blocker 2, option C).
///
/// Evidence that commits to the manifest the artifact names checks the author against that
/// manifest. Evidence rooted at a base governance checkpoint may commit to a later manifest: a
/// holder that pruned below the checkpoint cannot rebuild the named one, so a full-history and a
/// checkpoint-only sender both carry checkpoint-rooted evidence for it, and every receiver checks
/// the author against the checkpoint's generation table -- the generation's keys from its
/// selected authorization, still active at the artifact's own instant (`at_ms`: a packet's
/// `created_at_ms`, a receipt's `received_at_ms`). Any other evidence that does not commit to
/// the named manifest is refused.
fn historical_author(
    historical: &ValidatedGovernanceClosure,
    account_id: AccountId,
    named_manifest_id: ManifestId,
    device_id: DeviceId,
    device_generation: u32,
    at_ms: u64,
) -> Result<ActiveDeviceEntry, ArtifactAuthorityEvaluationError> {
    let commitment = historical.manifest_authority_commitment();
    if commitment.account_id != account_id {
        return Err(ArtifactAuthorityEvaluationError::HistoricalCommitmentMismatch);
    }
    if commitment.target_manifest_id == named_manifest_id {
        return active_device(historical.manifest(), device_id, device_generation)
            .cloned()
            .ok_or(ArtifactAuthorityEvaluationError::HistoricalSignerMissing);
    }
    let reduction = historical.complete_governance().reduction();
    if reduction.base_checkpoint.is_none() {
        return Err(ArtifactAuthorityEvaluationError::HistoricalCommitmentMismatch);
    }
    reduction
        .checkpoint_author(device_id, device_generation)
        .filter(|author| author.active_at_ms(at_ms))
        .map(|author| author.entry)
        .ok_or(ArtifactAuthorityEvaluationError::HistoricalSignerMissing)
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

/// Validates receipt authorship without packet relationship or durable frontier: the verified
/// receipt and the receiving device's entry it was verified with ([`historical_author`]).
pub fn evaluate_standalone_receipt_authorship(
    receipt: &Receipt,
    validated: &ValidatedArtifactGovernance,
) -> Result<(VerifiedReceipt, ActiveDeviceEntry), ArtifactAuthorityEvaluationError> {
    receipt
        .validate_shape()
        .map_err(|_| ArtifactAuthorityEvaluationError::InvalidArtifact)?;
    let subject = ArtifactSubject::receipt(
        derive_receipt_authority_subject_id(receipt)
            .map_err(|_| ArtifactAuthorityEvaluationError::InvalidArtifact)?,
    );
    if validated.subject() != subject {
        return Err(ArtifactAuthorityEvaluationError::SubjectMismatch);
    }
    let author = historical_author(
        validated.historical(),
        receipt.unsigned.receiver_account,
        receipt.unsigned.recipient_manifest_id,
        receipt.unsigned.receiving_device,
        receipt.unsigned.receiving_device_generation,
        receipt.unsigned.received_at_ms,
    )?;
    let verified = verify_receipt_signature(&author, receipt)
        .map_err(|_| ArtifactAuthorityEvaluationError::InvalidArtifactSignature)?;
    Ok((verified, author))
}

fn prepare_evaluation(
    historical: ValidatedGovernanceClosure,
    historical_author: ActiveDeviceEntry,
    current: ValidatedGovernanceClosure,
    durable_governance: Option<&ValidatedGovernanceClosure>,
) -> Result<PreparedArtifactAuthorityEvaluation, ArtifactAuthorityEvaluationError> {
    Ok(PreparedArtifactAuthorityEvaluation {
        historical,
        historical_author,
        governance_cas: prepare_governance_cas(durable_governance, &current)?,
        current: Some(current),
    })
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
) -> Option<&ActiveDeviceEntry> {
    manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| entry.device_id == device_id && entry.device_generation == generation)
}

fn stable_device_authority_eq(historical: &ActiveDeviceEntry, current: &ActiveDeviceEntry) -> bool {
    historical == current
}

fn prepare_governance_cas(
    durable: Option<&ValidatedGovernanceClosure>,
    current: &ValidatedGovernanceClosure,
) -> Result<GovernanceCas, ArtifactAuthorityEvaluationError> {
    let proposed = current.governance_cas_snapshot().clone();
    let Some(durable) = durable else {
        return Ok(GovernanceCas::new(
            crate::GovernanceCasSnapshot::Absent,
            proposed,
        ));
    };
    let expected = durable.governance_cas_snapshot().clone();
    if durable.account_id() != current.account_id() {
        return Err(ArtifactAuthorityEvaluationError::AuthorityFork);
    }
    if !holds_exactly(current, durable) {
        // The durable closure holds an operation the current one lacks or holds another copy
        // of: a void activation (finding #4) or a re-signed copy (finding #5). What is stored
        // is their union, which keeps the stored copy and never shrinks. When the union adds
        // only void activations to the current authority, that authority is current.
        let union = durable
            .union(current)
            .map_err(|_| ArtifactAuthorityEvaluationError::AuthorityFork)?;
        if union.adds_only_void_activations(current) {
            return Ok(GovernanceCas::new(
                expected,
                union.governance_cas_snapshot().clone(),
            ));
        }
        if union.adds_only_void_activations(durable) {
            return Err(ArtifactAuthorityEvaluationError::AuthorityRefreshRequired);
        }
        return Err(ArtifactAuthorityEvaluationError::AuthorityFork);
    }
    if durable.manifest().manifest_id == current.manifest().manifest_id {
        if expected != proposed {
            return Err(ArtifactAuthorityEvaluationError::AuthorityIdentifierCollision);
        }
        return Ok(GovernanceCas::new(expected, proposed));
    }
    let catalog = current.manifest_catalog();
    let current_anchor = current.trusted_manifest_anchor();
    if catalog
        .validate_historical_manifest(durable.manifest(), current_anchor)
        .is_ok()
    {
        return Ok(GovernanceCas::new(expected, proposed));
    }
    if durable
        .manifest_catalog()
        .validate_historical_manifest(current.manifest(), durable.trusted_manifest_anchor())
        .is_ok()
    {
        return Err(ArtifactAuthorityEvaluationError::AuthorityRefreshRequired);
    }
    Err(ArtifactAuthorityEvaluationError::AuthorityFork)
}

/// Whether `current` holds every operation of `durable` with the same bytes.
fn holds_exactly(
    current: &ValidatedGovernanceClosure,
    durable: &ValidatedGovernanceClosure,
) -> bool {
    let current = current.operations();
    durable.operations().iter().all(|operation| {
        current
            .binary_search_by_key(&operation.unsigned.governance_op_id, |held| {
                held.unsigned.governance_op_id
            })
            .is_ok_and(|at| current.get(at) == Some(operation))
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use hub_core::{
        bounded::BoundedVec,
        codec::encode_canonical_body,
        governance::{GovernanceEnvelope, GovernanceRefs},
        ids::{AccountId, DeliveryId, GovernanceOpId, PacketId},
        manifest::{ManifestGovernanceProof, ManifestProofBytes, derive_manifest_id},
        packet::derive_packet_id,
        sender_authority::{
            ArtifactAuthorityEvidence, ArtifactAuthorityEvidenceSlots,
            ArtifactAuthorityEvidenceSource, ArtifactAuthorityPagePlan,
            ArtifactAuthorityPageSequence, CurrentCarriageProofUnsigned, CurrentCarriageSlot,
        },
        wire::{ContentType, Ed25519Signature, PacketKind, PayloadClass, WireVersion},
    };
    use hub_crypto::{
        AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, PacketMetadata,
        RootSigningKey, encrypt_packet,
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
            ValidatedHistoricalArtifactGovernance::validate(&carrier, &finalized),
            Err(ValidatedHistoricalArtifactGovernanceError::CommitmentMismatch)
        ));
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
        distinct_bytes.signature = tamper(distinct_bytes.signature);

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
        tampered_operations[0].signature = tamper(tampered_operations[0].signature);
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

    #[test]
    fn historical_capability_ignores_mutable_current_proof_signer_and_ancestry() {
        let fixture = Fixture::new(MNEMONIC);
        let historical_operations = fixture.chain(1);
        let packet = signed_packet(&fixture, &historical_operations);
        let subject = ArtifactSubject::packet(packet.packet_id);
        let historical_evidence = evidence_for(fixture.account(), &historical_operations);

        let (carrier, finalized) =
            finalized_evidence(subject, historical_evidence.clone(), None, true);
        let historical =
            ValidatedHistoricalArtifactGovernance::validate(&carrier, &finalized).unwrap();
        let full = ValidatedArtifactGovernance::validate(&carrier, &finalized).unwrap();
        evaluate_historical_packet_artifact_authority(&packet, &historical).unwrap();
        assert!(matches!(
            evaluate_packet_artifact_authority(
                &packet,
                &full,
                None,
                PacketCarriagePolicy::MailboxStored,
            ),
            Err(ArtifactAuthorityEvaluationError::InvalidCurrentProofSignature)
        ));

        let current_operations = fixture.chain(3);
        let current_evidence = evidence_for(fixture.account(), &current_operations);
        let (carrier, finalized) = finalized_evidence(
            subject,
            historical_evidence.clone(),
            Some(current_evidence),
            false,
        );
        let historical =
            ValidatedHistoricalArtifactGovernance::validate(&carrier, &finalized).unwrap();
        let full = ValidatedArtifactGovernance::validate(&carrier, &finalized).unwrap();
        evaluate_historical_packet_artifact_authority(&packet, &historical).unwrap();
        assert!(matches!(
            evaluate_packet_artifact_authority(
                &packet,
                &full,
                None,
                PacketCarriagePolicy::MailboxStored,
            ),
            Err(ArtifactAuthorityEvaluationError::CurrentSignerMissing)
        ));

        let unrelated_current =
            evidence_for(fixture.account(), &[fixture.authorize(12, refs([]), 0)]);
        let (carrier, finalized) =
            finalized_evidence(subject, historical_evidence, Some(unrelated_current), false);
        ValidatedHistoricalArtifactGovernance::validate(&carrier, &finalized).unwrap();
        assert!(matches!(
            ValidatedArtifactGovernance::validate(&carrier, &finalized),
            Err(ValidatedArtifactGovernanceError::HistoricalNotAncestor)
        ));
    }

    #[test]
    fn historical_and_full_evaluators_agree_on_immutable_failures() {
        let fixture = Fixture::new(MNEMONIC);
        let operations = fixture.chain(1);
        let packet = signed_packet(&fixture, &operations);
        let evidence = evidence_for(fixture.account(), &operations);

        let mut cases = Vec::new();
        let mut invalid_artifact = packet.clone();
        invalid_artifact.ciphertext = hub_core::packet::PacketCiphertext::new(vec![1; 16]).unwrap();
        cases.push((
            invalid_artifact,
            ArtifactSubject::packet(packet.packet_id),
            evidence.clone(),
        ));

        cases.push((
            packet.clone(),
            ArtifactSubject::packet(PacketId::from_bytes([70; 32])),
            evidence.clone(),
        ));

        let foreign = Fixture::new(FOREIGN_MNEMONIC);
        cases.push((
            packet.clone(),
            ArtifactSubject::packet(packet.packet_id),
            evidence_for(foreign.account(), &foreign.chain(1)),
        ));

        let mut missing_signer = packet.clone();
        missing_signer.from_device = device_id(99);
        missing_signer.packet_id = derive_packet_id(&missing_signer.packet_id_body()).unwrap();
        cases.push((
            missing_signer.clone(),
            ArtifactSubject::packet(missing_signer.packet_id),
            evidence.clone(),
        ));

        let mut invalid_signature = packet;
        invalid_signature.device_signature = tamper(invalid_signature.device_signature);
        cases.push((
            invalid_signature.clone(),
            ArtifactSubject::packet(invalid_signature.packet_id),
            evidence,
        ));

        for (packet, subject, evidence) in cases {
            let (carrier, finalized) = finalized_evidence(subject, evidence, None, true);
            let historical =
                ValidatedHistoricalArtifactGovernance::validate(&carrier, &finalized).unwrap();
            let full = ValidatedArtifactGovernance::validate(&carrier, &finalized).unwrap();
            let historical_error =
                evaluate_historical_packet_artifact_authority(&packet, &historical).unwrap_err();
            let full_error = evaluate_packet_artifact_authority(
                &packet,
                &full,
                None,
                PacketCarriagePolicy::MailboxStored,
            )
            .unwrap_err();
            assert_eq!(
                immutable_failure_class(&historical_error),
                immutable_failure_class(&full_error)
            );
        }
    }

    /// Blocker 2, option C: an old packet and an old receipt naming a manifest below the base
    /// checkpoint. A full-history sender carries the exact old closure or the checkpoint-rooted
    /// current one; a pruned sender can carry only the latter. Every receiver gives each the same
    /// verdict, with the same author entry, and refuses a forged signature on every path.
    #[test]
    fn a_checkpoint_only_and_a_full_history_sender_get_the_same_verdict_on_old_artifacts() {
        let fixture = Fixture::new(MNEMONIC);
        let first = fixture.authorize(1, refs([]), 0);
        let second = fixture.authorize(2, refs([first.unsigned.governance_op_id]), 1);
        let old = vec![first.clone()];
        let packet = signed_packet(&fixture, &old);
        let named = ValidatedGovernanceClosure::validate(fixture.account(), old.iter().cloned())
            .unwrap()
            .manifest()
            .clone();
        assert_eq!(packet.sender_manifest_id, named.manifest_id);

        let complete = crate::validate_complete_governance(
            fixture.account(),
            &[first.clone(), second.clone()],
        )
        .unwrap();
        let parts = crate::sign_governance_checkpoint(&fixture.root, &complete).unwrap();
        let mut full_history = vec![first, second];
        full_history.extend(parts.iter().cloned());
        let exact = evidence_for(fixture.account(), &old);
        let full = evidence_for(fixture.account(), &full_history);
        let pruned = evidence_for(fixture.account(), &parts);
        assert_ne!(full.commitment.target_manifest_id, named.manifest_id);
        assert_eq!(
            full.commitment.target_manifest_id,
            pruned.commitment.target_manifest_id
        );

        let packet_subject = ArtifactSubject::packet(packet.packet_id);
        let packet_verdict = |packet: &PacketEnvelope, evidence: &ArtifactAuthorityEvidence| {
            let (carrier, finalized) =
                finalized_evidence(packet_subject, evidence.clone(), None, true);
            let historical =
                ValidatedHistoricalArtifactGovernance::validate(&carrier, &finalized).unwrap();
            evaluate_historical_packet_ingress(packet, packet_subject, historical.historical())
                .map(|(_, author)| author)
        };
        let author = packet_verdict(&packet, &exact).unwrap();
        assert_eq!(packet_verdict(&packet, &full), Ok(author.clone()));
        assert_eq!(packet_verdict(&packet, &pruned), Ok(author.clone()));
        let mut forged = packet.clone();
        forged.device_signature = tamper(forged.device_signature);
        for evidence in [&exact, &full, &pruned] {
            assert_eq!(
                packet_verdict(&forged, evidence),
                Err(ArtifactAuthorityEvaluationError::InvalidArtifactSignature)
            );
        }
        // Evidence that neither names the manifest nor is checkpoint-rooted stays refused.
        let unrelated = evidence_for(fixture.account(), &fixture.chain(3));
        assert_eq!(
            packet_verdict(&packet, &unrelated),
            Err(ArtifactAuthorityEvaluationError::HistoricalCommitmentMismatch)
        );

        let receiver = device(1);
        let receipt = receiver
            .sign_receipt(hub_core::receipt::ReceiptUnsigned {
                version: WireVersion::new(),
                delivery_id: DeliveryId::from_bytes([73; 16]),
                delivery_revision: 0,
                packet_id: PacketId::from_bytes([74; 32]),
                sender_account: Fixture::new(FOREIGN_MNEMONIC).account(),
                receiver_account: fixture.account(),
                receiving_device: receiver.device_id(),
                receiving_device_generation: receiver.generation(),
                recipient_manifest_id: named.manifest_id,
                receipt_seq: 1,
                status: hub_core::wire::ReceiptStatus::RECEIVED,
                received_at_ms: 5,
                ext: Default::default(),
            })
            .unwrap();
        let receipt_verdict = |receipt: &Receipt, evidence: &ArtifactAuthorityEvidence| {
            let subject =
                ArtifactSubject::receipt(derive_receipt_authority_subject_id(receipt).unwrap());
            let (carrier, finalized) = finalized_evidence(subject, evidence.clone(), None, true);
            let validated = ValidatedArtifactGovernance::validate(&carrier, &finalized).unwrap();
            evaluate_standalone_receipt_authorship(receipt, &validated).map(|(_, author)| author)
        };
        assert_eq!(receipt_verdict(&receipt, &exact), Ok(author.clone()));
        assert_eq!(receipt_verdict(&receipt, &full), Ok(author.clone()));
        assert_eq!(receipt_verdict(&receipt, &pruned), Ok(author));
        let mut forged = receipt;
        forged.device_signature = tamper(forged.device_signature);
        for evidence in [&exact, &full, &pruned] {
            assert_eq!(
                receipt_verdict(&forged, evidence),
                Err(ArtifactAuthorityEvaluationError::InvalidArtifactSignature)
            );
        }
    }

    #[test]
    fn governance_cas_classifies_equal_descendant_ancestor_and_fork() {
        let fixture = Fixture::new(MNEMONIC);
        let base_operation = fixture.authorize(1, refs([]), 0);
        let base = ValidatedGovernanceClosure::validate(
            fixture.account(),
            std::slice::from_ref(&base_operation).to_vec(),
        )
        .unwrap();
        let descendant_operation =
            fixture.authorize(2, refs([base_operation.unsigned.governance_op_id]), 1);
        let descendant = ValidatedGovernanceClosure::validate(
            fixture.account(),
            vec![base_operation.clone(), descendant_operation],
        )
        .unwrap();
        let sibling_operation =
            fixture.authorize(3, refs([base_operation.unsigned.governance_op_id]), 1);
        let sibling = ValidatedGovernanceClosure::validate(
            fixture.account(),
            vec![base_operation, sibling_operation],
        )
        .unwrap();

        let exact = prepare_governance_cas(Some(&base), &base).unwrap();
        assert_eq!(exact.expected(), base.governance_cas_snapshot());
        assert_eq!(exact.proposed(), base.governance_cas_snapshot());
        let advance = prepare_governance_cas(Some(&base), &descendant).unwrap();
        assert_eq!(advance.expected(), base.governance_cas_snapshot());
        assert_eq!(advance.proposed(), descendant.governance_cas_snapshot());
        assert!(matches!(
            prepare_governance_cas(Some(&descendant), &base),
            Err(ArtifactAuthorityEvaluationError::AuthorityRefreshRequired)
        ));
        assert!(matches!(
            prepare_governance_cas(Some(&descendant), &sibling),
            Err(ArtifactAuthorityEvaluationError::AuthorityFork)
        ));
    }

    /// Finding #4: a friend that first stored a removed device's late activation still takes the
    /// honest authority: their union only adds that activation, void, so it is no fork.
    #[test]
    fn governance_cas_takes_the_authority_that_refuses_a_late_activation() {
        use hub_core::{
            codec::decode_canonical_body,
            governance::{DeviceActivatedPayload, DeviceAuthorizedPayload},
            pairing_bootstrap::PairingBootstrapHash,
        };
        let fixture = Fixture::new(MNEMONIC);
        let first = fixture.authorize(1, refs([]), 0);
        let joiner = device(2);
        let legacy = fixture.authorize(2, refs([first.unsigned.governance_op_id]), 1);
        let payload: DeviceAuthorizedPayload =
            decode_canonical_body(legacy.unsigned.id_body.action_payload.as_slice()).unwrap();
        let pending = fixture
            .root
            .authorize_pending_device_payload(payload, refs([first.unsigned.governance_op_id]), 1)
            .unwrap();
        let activate = |marker: u8| {
            joiner
                .signing_key()
                .activate_device(
                    DeviceActivatedPayload {
                        ext: Default::default(),
                        version: WireVersion::new(),
                        account_id: fixture.account(),
                        device_id: joiner.device_id(),
                        device_generation: joiner.generation(),
                        authorization_op_id: pending.unsigned.governance_op_id,
                        bootstrap_hash: PairingBootstrapHash::from_bytes([marker; 32]),
                    },
                    refs([pending.unsigned.governance_op_id]),
                    2,
                )
                .unwrap()
        };
        let honest_activation = activate(91);
        let late_activation = activate(92);
        let removal = fixture
            .root
            .revoke_device(
                joiner.device_id(),
                1,
                0,
                None,
                refs([honest_activation.unsigned.governance_op_id]),
                3,
            )
            .unwrap();
        let stored = ValidatedGovernanceClosure::validate(
            fixture.account(),
            vec![first.clone(), pending.clone(), late_activation],
        )
        .unwrap();
        let honest = ValidatedGovernanceClosure::validate(
            fixture.account(),
            vec![first, pending, honest_activation, removal],
        )
        .unwrap();

        // The friend stores the union: the late activation stays, void, beside the honest ones.
        let union = stored.union(&honest).unwrap();
        assert_eq!(union.operations().len(), 5);
        assert!(union.adds_only_void_activations(&honest));
        let cas = prepare_governance_cas(Some(&stored), &honest).unwrap();
        assert_eq!(cas.expected(), stored.governance_cas_snapshot());
        assert_eq!(cas.proposed(), union.governance_cas_snapshot());
        assert!(matches!(
            prepare_governance_cas(Some(&honest), &stored),
            Err(ArtifactAuthorityEvaluationError::AuthorityRefreshRequired)
        ));
    }

    fn signed_packet(fixture: &Fixture, operations: &[GovernanceEnvelope]) -> PacketEnvelope {
        let sender = device(1);
        let sender_manifest =
            ValidatedGovernanceClosure::validate(fixture.account(), operations.iter().cloned())
                .unwrap()
                .manifest()
                .clone();
        let receiver_fixture = Fixture::new(FOREIGN_MNEMONIC);
        let receiver_manifest = ValidatedGovernanceClosure::validate(
            receiver_fixture.account(),
            receiver_fixture.chain(1),
        )
        .unwrap()
        .manifest()
        .clone();
        encrypt_packet(
            &sender,
            &sender_manifest,
            &receiver_manifest,
            PacketMetadata {
                delivery_id: DeliveryId::from_bytes([71; 16]),
                delivery_revision: 0,
                packet_seq: 1,
                created_at_ms: 1,
                expires_at_ms: None,
                kind: PacketKind::GENERIC,
                content_type: ContentType::new("application/octet-stream".to_owned()).unwrap(),
                schema_version: 1,
                payload_class: PayloadClass::INLINE,
            },
            b"historical authority test",
            &mut PatternEntropy(72),
        )
        .unwrap()
    }

    fn immutable_failure_class(error: &ArtifactAuthorityEvaluationError) -> u8 {
        match error {
            ArtifactAuthorityEvaluationError::InvalidArtifact => 1,
            ArtifactAuthorityEvaluationError::SubjectMismatch => 2,
            ArtifactAuthorityEvaluationError::HistoricalCommitmentMismatch => 3,
            ArtifactAuthorityEvaluationError::HistoricalSignerMissing => 4,
            ArtifactAuthorityEvaluationError::InvalidArtifactSignature => 5,
            _ => panic!("expected immutable historical failure, got {error:?}"),
        }
    }

    struct PatternEntropy(u8);

    impl EntropySource for PatternEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            destination.fill(self.0);
            self.0 = self.0.wrapping_add(1);
            Ok(())
        }
    }

    struct Fixture {
        root: RootSigningKey,
    }

    impl Fixture {
        fn new(mnemonic: &str) -> Self {
            Self {
                root: AccountMnemonic::import(mnemonic)
                    .unwrap()
                    .derive_root_signing_key()
                    .unwrap(),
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
        ) -> GovernanceEnvelope {
            let device = device(marker);
            self.root
                .authorize_device(
                    &device,
                    hub_core::ids::IrohEndpointId::from_bytes(device_id(marker).into_bytes()),
                    parents,
                    logical_height,
                )
                .unwrap()
        }

        fn chain(&self, length: usize) -> Vec<GovernanceEnvelope> {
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
        operations: &[GovernanceEnvelope],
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
        operations: &[GovernanceEnvelope],
    ) -> ArtifactAuthorityEvidence {
        let mut operations = operations.to_vec();
        operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
        evidence_for_canonical_manifest(manifest, operations)
    }

    fn evidence_for_canonical_manifest(
        manifest: DeviceManifest,
        operations: Vec<GovernanceEnvelope>,
    ) -> ArtifactAuthorityEvidence {
        let proof = ManifestGovernanceProof {
            ext: Default::default(),
            version: WireVersion::new(),
            manifest: hub_core::codec::CanonicalBytes::from_value(&(manifest.clone()))
                .expect("canonical manifest fixture"),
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
        operations: &[GovernanceEnvelope],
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
                        ext: Default::default(),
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
