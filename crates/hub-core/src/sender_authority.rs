//! Current-carriage authority for immutable packets and receipts.

use crate::codec::canonical_body;
use std::{cmp::Ordering, sync::Arc};

use serde::{Deserialize, Serialize};

use crate::{
    bounded::BoundedVec,
    codec::{WireBody, decode_canonical_body, encode_canonical_body},
    frame::FRAME_HEADER_LEN,
    governance::{GovernanceActionKind, GovernanceEnvelope},
    ids::{
        ArtifactSubjectId, DeviceId, GovernanceOpId, ManifestId, PacketId,
        ReceiptAuthoritySubjectId,
    },
    limits::{
        ARTIFACT_AUTHORITY_CARRIER_BODY_BYTES, ARTIFACT_AUTHORITY_COMBINED_CLOSURE_BYTES,
        ARTIFACT_AUTHORITY_COMBINED_OPERATIONS, ARTIFACT_AUTHORITY_EVIDENCE_SLOTS,
        ARTIFACT_AUTHORITY_PAGE_BODY_BYTES, ARTIFACT_AUTHORITY_PAGE_OPERATIONS,
    },
    manifest::{DeviceManifest, ManifestGovernanceProof, ManifestProofBytes},
    manifest_authority::{
        ManifestAuthorityCommitment, ManifestAuthorityShapeError,
        derive_receipt_authority_subject_id,
    },
    manifest_authority_closure::ManifestAuthorityClosureSource,
    message::MessageType,
    packet::PacketEnvelope,
    receipt::Receipt,
    wire::{Ed25519Signature, WireVersion},
};

mod paging;

pub use paging::{
    ArtifactAuthorityPageCursor, ArtifactAuthorityPagePlan, ArtifactAuthorityPageSequence,
};

pub type ArtifactAuthorityEvidenceSlots =
    BoundedVec<ArtifactAuthorityEvidence, ARTIFACT_AUTHORITY_EVIDENCE_SLOTS>;
pub type ArtifactAuthorityPageEnvelopes =
    BoundedVec<GovernanceEnvelope, ARTIFACT_AUTHORITY_PAGE_OPERATIONS>;

/// Explicit stable kind selector for one immutable artifact.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ArtifactKind(u8);

impl ArtifactKind {
    pub const PACKET: Self = Self(1);
    pub const RECEIPT: Self = Self(2);

    #[must_use]
    pub const fn code(self) -> u8 {
        self.0
    }

    #[must_use]
    pub const fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::PACKET),
            2 => Some(Self::RECEIPT),
            _ => None,
        }
    }
}

impl Serialize for ArtifactKind {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_u8(self.0)
    }
}

impl<'de> Deserialize<'de> for ArtifactKind {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let code = u8::deserialize(deserializer)?;
        Self::from_code(code).ok_or_else(|| serde::de::Error::custom("unknown artifact kind"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ArtifactSubject {
    pub kind: ArtifactKind,
    pub id: ArtifactSubjectId,
}

impl ArtifactSubject {
    #[must_use]
    pub const fn packet(packet_id: PacketId) -> Self {
        Self {
            kind: ArtifactKind::PACKET,
            id: ArtifactSubjectId::from_bytes(packet_id.into_bytes()),
        }
    }

    #[must_use]
    pub const fn receipt(receipt_id: ReceiptAuthoritySubjectId) -> Self {
        Self {
            kind: ArtifactKind::RECEIPT,
            id: ArtifactSubjectId::from_bytes(receipt_id.into_bytes()),
        }
    }

    pub fn validate_shape(&self) -> Result<(), ArtifactAuthorityShapeError> {
        if ArtifactKind::from_code(self.kind.code()).is_none() || all_zero(self.id.as_bytes()) {
            return Err(ArtifactAuthorityShapeError::InvalidSubject);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurrentCarriageProofUnsigned {
    pub version: WireVersion,
    pub subject: ArtifactSubject,
    pub signer_device_id: DeviceId,
    pub signer_device_generation: u32,
    pub current_authority: ManifestAuthorityCommitment,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurrentCarriageProof {
    pub version: WireVersion,
    pub unsigned: CurrentCarriageProofUnsigned,
    pub device_signature: Ed25519Signature,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactAuthorityEvidence {
    pub version: WireVersion,
    pub commitment: ManifestAuthorityCommitment,
    pub inline_manifest_proof: Option<ManifestProofBytes>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurrentCarriageSlot {
    pub version: WireVersion,
    pub proof: CurrentCarriageProof,
    pub evidence_ref: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactAuthorityCarrier {
    pub version: WireVersion,
    pub subject: ArtifactSubject,
    pub historical_evidence_ref: u8,
    pub current: Option<CurrentCarriageSlot>,
    pub evidence: ArtifactAuthorityEvidenceSlots,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactAuthorityPage {
    pub version: WireVersion,
    pub subject: ArtifactSubject,
    pub evidence_ref: u8,
    pub commitment: ManifestAuthorityCommitment,
    pub page_index: u32,
    pub envelopes: ArtifactAuthorityPageEnvelopes,
    pub next_cursor: Option<crate::ids::GovernanceOpId>,
    pub complete: bool,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug)]
pub struct ArtifactAuthorityEvidenceSource {
    commitment: ManifestAuthorityCommitment,
    closure: ManifestAuthorityClosureSource,
    inline_manifest_proof: Option<ManifestProofBytes>,
}

#[derive(Debug)]
pub struct PreparedArtifactAuthority {
    carrier: ArtifactAuthorityCarrier,
    page_plan: ArtifactAuthorityPagePlan,
}

/// Opaque, carrier-bound authority closures safe for deterministic evaluation.
///
/// Values originate only from canonical inline proofs or a completed page
/// sequence. Callers cannot provide arbitrary closure sources to evaluators.
#[derive(Clone, Debug)]
pub struct FinalizedArtifactAuthorityEvidence {
    carrier_digest: [u8; 32],
    subject: ArtifactSubject,
    closures: Vec<ManifestAuthorityClosureSource>,
}

#[derive(Debug, thiserror::Error)]
pub enum HistoricalArtifactAuthorityEvidenceError {
    #[error("historical artifact subject is invalid: {0}")]
    InvalidSubject(ArtifactAuthorityShapeError),
    #[error("historical artifact evidence reference is invalid")]
    InvalidHistoricalReference,
    #[error("historical artifact evidence is invalid: {0}")]
    InvalidHistoricalEvidence(ArtifactAuthorityShapeError),
    #[error("finalized artifact evidence does not bind the supplied carrier")]
    FinalizedCarrierBindingMismatch,
}

impl CurrentCarriageProofUnsigned {
    pub fn validate_shape(&self) -> Result<(), ArtifactAuthorityShapeError> {
        self.subject.validate_shape()?;
        self.current_authority.validate_shape()?;
        if all_zero(self.signer_device_id.as_bytes()) || self.signer_device_generation == 0 {
            return Err(ArtifactAuthorityShapeError::InvalidCurrentProof);
        }
        Ok(())
    }
}

impl CurrentCarriageProof {
    pub fn validate_shape(&self) -> Result<(), ArtifactAuthorityShapeError> {
        self.unsigned.validate_shape()?;
        if all_zero(self.device_signature.as_bytes()) {
            return Err(ArtifactAuthorityShapeError::InvalidCurrentProof);
        }
        Ok(())
    }
}

impl ArtifactAuthorityEvidence {
    pub fn validate_shape(&self) -> Result<(), ArtifactAuthorityShapeError> {
        self.commitment.validate_shape()?;
        if let Some(bytes) = &self.inline_manifest_proof {
            let proof = decode_canonical_body::<ManifestGovernanceProof>(bytes.as_slice())
                .map_err(|_| ArtifactAuthorityShapeError::InvalidInlineProof)?;
            let commitment = ManifestAuthorityCommitment::from_manifest_and_envelopes(
                &proof
                    .manifest
                    .decode()
                    .map_err(|_| ArtifactAuthorityShapeError::InvalidInlineProof)?,
                proof.governance_operations.as_slice(),
            )?;
            if commitment != self.commitment {
                return Err(ArtifactAuthorityShapeError::CommitmentMismatch);
            }
        }
        Ok(())
    }

    #[must_use]
    pub const fn requires_pages(&self) -> bool {
        self.inline_manifest_proof.is_none()
    }
}

impl CurrentCarriageSlot {
    pub fn validate_shape(&self) -> Result<(), ArtifactAuthorityShapeError> {
        self.proof.validate_shape()?;
        if self.evidence_ref > 1 {
            return Err(ArtifactAuthorityShapeError::InvalidEvidenceRef);
        }
        Ok(())
    }
}

impl ArtifactAuthorityCarrier {
    pub fn validate_shape(&self) -> Result<(), ArtifactAuthorityShapeError> {
        self.subject.validate_shape()?;
        if self.evidence.is_empty() {
            return Err(ArtifactAuthorityShapeError::InvalidEvidenceCount);
        }

        let mut previous = None;
        let mut operations = 0usize;
        let mut closure_bytes = 0usize;
        for evidence in self.evidence.as_slice() {
            evidence.validate_shape()?;
            let bytes = commitment_bytes(&evidence.commitment)?;
            if previous
                .as_ref()
                .is_some_and(|value: &Vec<u8>| value >= &bytes)
            {
                return Err(ArtifactAuthorityShapeError::InvalidEvidenceOrder);
            }
            previous = Some(bytes);
            operations = operations
                .checked_add(evidence.commitment.operation_count as usize)
                .ok_or(ArtifactAuthorityShapeError::ArithmeticOverflow)?;
            closure_bytes = closure_bytes
                .checked_add(evidence.commitment.aggregate_closure_byte_count as usize)
                .ok_or(ArtifactAuthorityShapeError::ArithmeticOverflow)?;
        }
        if operations > ARTIFACT_AUTHORITY_COMBINED_OPERATIONS
            || closure_bytes > ARTIFACT_AUTHORITY_COMBINED_CLOSURE_BYTES
        {
            return Err(ArtifactAuthorityShapeError::CombinedEvidenceLimit);
        }

        if self.historical_evidence_ref > 1 {
            return Err(ArtifactAuthorityShapeError::InvalidEvidenceRef);
        }
        match &self.current {
            None => {
                if self.evidence.len() != 1 || self.historical_evidence_ref != 0 {
                    return Err(ArtifactAuthorityShapeError::InvalidEvidenceReferences);
                }
            }
            Some(current) => {
                current.validate_shape()?;
                if current.proof.unsigned.subject != self.subject {
                    return Err(ArtifactAuthorityShapeError::SubjectMismatch);
                }
                match self.evidence.len() {
                    1 if self.historical_evidence_ref == 0 && current.evidence_ref == 0 => {}
                    2 if self.historical_evidence_ref != current.evidence_ref => {}
                    _ => return Err(ArtifactAuthorityShapeError::InvalidEvidenceReferences),
                }
                let selected = self.evidence_at(current.evidence_ref)?;
                if selected.commitment != current.proof.unsigned.current_authority {
                    return Err(ArtifactAuthorityShapeError::CommitmentMismatch);
                }
            }
        }
        Ok(())
    }

    fn evidence_at(
        &self,
        reference: u8,
    ) -> Result<&ArtifactAuthorityEvidence, ArtifactAuthorityShapeError> {
        if reference > 1 {
            return Err(ArtifactAuthorityShapeError::InvalidEvidenceRef);
        }
        self.evidence
            .as_slice()
            .get(reference as usize)
            .ok_or(ArtifactAuthorityShapeError::DanglingEvidenceRef)
    }
}

/// Upper bound for all framed proofless artifact-authority pages committed by
/// `carrier`.
pub fn proofless_artifact_authority_page_wire_allowance(
    carrier: &ArtifactAuthorityCarrier,
) -> Result<u64, ArtifactAuthorityShapeError> {
    carrier.validate_shape()?;

    carrier
        .evidence
        .as_slice()
        .iter()
        .enumerate()
        .filter(|(_, evidence)| evidence.requires_pages())
        .try_fold(0_u64, |total, (index, evidence)| {
            let evidence_ref =
                u8::try_from(index).map_err(|_| ArtifactAuthorityShapeError::ArithmeticOverflow)?;
            checked_artifact_authority_wire_add(
                total,
                proofless_artifact_authority_slot_wire_allowance(
                    carrier.subject,
                    evidence_ref,
                    &evidence.commitment,
                )?,
            )
        })
}

fn proofless_artifact_authority_slot_wire_allowance(
    subject: ArtifactSubject,
    evidence_ref: u8,
    commitment: &ManifestAuthorityCommitment,
) -> Result<u64, ArtifactAuthorityShapeError> {
    let operation_count = u64::from(commitment.operation_count);
    let closure_bytes = u64::from(commitment.aggregate_closure_byte_count);
    let metadata = maximum_nonterminal_artifact_authority_page_body_metadata(
        subject,
        evidence_ref,
        commitment,
    )?;
    let effective_capacity = u64::try_from(ARTIFACT_AUTHORITY_PAGE_BODY_BYTES)
        .map_err(|_| ArtifactAuthorityShapeError::ArithmeticOverflow)?
        .checked_sub(metadata)
        .filter(|capacity| *capacity > 0)
        .ok_or(ArtifactAuthorityShapeError::ArithmeticOverflow)?;
    let count_limited_page_count = operation_count.div_ceil(
        u64::try_from(ARTIFACT_AUTHORITY_PAGE_OPERATIONS)
            .map_err(|_| ArtifactAuthorityShapeError::ArithmeticOverflow)?,
    );
    let byte_limited_page_count = closure_bytes
        .checked_mul(2)
        .ok_or(ArtifactAuthorityShapeError::ArithmeticOverflow)?
        .div_ceil(effective_capacity);
    let page_count = operation_count.min(
        count_limited_page_count
            .checked_add(byte_limited_page_count)
            .and_then(|count| count.checked_sub(1))
            .ok_or(ArtifactAuthorityShapeError::ArithmeticOverflow)?,
    );
    let per_page = checked_artifact_authority_wire_add(
        metadata,
        u64::try_from(FRAME_HEADER_LEN)
            .map_err(|_| ArtifactAuthorityShapeError::ArithmeticOverflow)?,
    )?;

    checked_artifact_authority_wire_add(
        closure_bytes,
        page_count
            .checked_mul(per_page)
            .ok_or(ArtifactAuthorityShapeError::ArithmeticOverflow)?,
    )
}

fn maximum_nonterminal_artifact_authority_page_body_metadata(
    subject: ArtifactSubject,
    evidence_ref: u8,
    commitment: &ManifestAuthorityCommitment,
) -> Result<u64, ArtifactAuthorityShapeError> {
    let prefix = ArtifactAuthorityPageWirePrefix {
        version: WireVersion::new(),
        subject,
        evidence_ref,
        commitment,
        page_index: u32::MAX,
    };
    let metadata = postcard_metadata_size(&prefix)?;
    let metadata = checked_artifact_authority_wire_add(
        metadata,
        postcard_metadata_size(&vec![(); ARTIFACT_AUTHORITY_PAGE_OPERATIONS])?,
    )?;
    let metadata = checked_artifact_authority_wire_add(
        metadata,
        postcard_metadata_size(&Some(GovernanceOpId::from_bytes([0_u8; 32])))?,
    )?;
    checked_artifact_authority_wire_add(metadata, postcard_metadata_size(&false)?)
}

#[derive(Serialize)]
struct ArtifactAuthorityPageWirePrefix<'a> {
    version: WireVersion,
    subject: ArtifactSubject,
    evidence_ref: u8,
    commitment: &'a ManifestAuthorityCommitment,
    page_index: u32,
}

fn postcard_metadata_size<T: Serialize>(value: &T) -> Result<u64, ArtifactAuthorityShapeError> {
    postcard::experimental::serialized_size(value)
        .map_err(|_| ArtifactAuthorityShapeError::ArithmeticOverflow)
        .and_then(|size| {
            u64::try_from(size).map_err(|_| ArtifactAuthorityShapeError::ArithmeticOverflow)
        })
}

fn checked_artifact_authority_wire_add(
    left: u64,
    right: u64,
) -> Result<u64, ArtifactAuthorityShapeError> {
    left.checked_add(right)
        .ok_or(ArtifactAuthorityShapeError::ArithmeticOverflow)
}

impl ArtifactAuthorityPage {
    pub fn validate_shape(&self) -> Result<(), ArtifactAuthorityShapeError> {
        self.subject.validate_shape()?;
        self.commitment.validate_shape()?;
        if self.evidence_ref > 1
            || self.envelopes.is_empty()
            || self.envelopes.len() > self.commitment.operation_count as usize
            || self
                .envelopes
                .as_slice()
                .windows(2)
                .any(|pair| pair[0].unsigned.governance_op_id >= pair[1].unsigned.governance_op_id)
            || self.envelopes.as_slice().iter().any(|envelope| {
                envelope.unsigned.id_body.account_id != self.commitment.account_id
                    || envelope.validate_integrity().is_err()
            })
        {
            return Err(ArtifactAuthorityShapeError::InvalidPage);
        }
        let last = self
            .envelopes
            .as_slice()
            .last()
            .expect("nonempty page checked")
            .unsigned
            .governance_op_id;
        if self.complete != self.next_cursor.is_none()
            || self.next_cursor.is_some_and(|cursor| cursor != last)
        {
            return Err(ArtifactAuthorityShapeError::InvalidPageCursor);
        }
        Ok(())
    }
}

impl ArtifactAuthorityEvidenceSource {
    pub fn new(
        manifest: DeviceManifest,
        envelopes: Arc<[GovernanceEnvelope]>,
        inline_manifest_proof: Option<ManifestProofBytes>,
    ) -> Result<Self, ArtifactAuthorityShapeError> {
        Self::from_closure_source(
            manifest,
            ManifestAuthorityClosureSource::from_arc(envelopes),
            inline_manifest_proof,
        )
    }

    pub fn from_closure_source(
        manifest: DeviceManifest,
        closure: ManifestAuthorityClosureSource,
        inline_manifest_proof: Option<ManifestProofBytes>,
    ) -> Result<Self, ArtifactAuthorityShapeError> {
        let envelopes = closure.iter().collect::<Vec<_>>();
        let commitment =
            ManifestAuthorityCommitment::from_manifest_and_envelope_refs(&manifest, &envelopes)?;
        let evidence = ArtifactAuthorityEvidence {
            version: WireVersion::new(),
            commitment: commitment.clone(),
            inline_manifest_proof: inline_manifest_proof.clone(),
        };
        evidence.validate_shape()?;
        Ok(Self {
            commitment,
            closure,
            inline_manifest_proof,
        })
    }

    #[must_use]
    pub const fn commitment(&self) -> &ManifestAuthorityCommitment {
        &self.commitment
    }
    #[must_use]
    pub const fn closure(&self) -> &ManifestAuthorityClosureSource {
        &self.closure
    }
}

impl FinalizedArtifactAuthorityEvidence {
    /// Returns all closure evidence bound to this exact carrier in carrier slot order.
    pub fn closures_for(
        &self,
        carrier: &ArtifactAuthorityCarrier,
    ) -> Result<&[ManifestAuthorityClosureSource], ArtifactAuthorityShapeError> {
        carrier.validate_shape()?;
        if self.subject != carrier.subject
            || self.carrier_digest != paging::carrier_digest(carrier)?
        {
            return Err(ArtifactAuthorityShapeError::CommitmentMismatch);
        }
        if self.closures.len() != carrier.evidence.len() {
            return Err(ArtifactAuthorityShapeError::EvidenceNotFinalized);
        }
        Ok(&self.closures)
    }

    /// Returns only closure evidence bound to this exact carrier and slot.
    pub fn closure_for(
        &self,
        carrier: &ArtifactAuthorityCarrier,
        evidence_ref: u8,
    ) -> Result<&ManifestAuthorityClosureSource, ArtifactAuthorityShapeError> {
        self.closures_for(carrier)?
            .get(evidence_ref as usize)
            .ok_or(ArtifactAuthorityShapeError::DanglingEvidenceRef)
    }

    /// Returns only the selected historical closure bound to exact carrier bytes.
    /// Current-carriage fields are bound but intentionally not interpreted here.
    pub fn historical_closure_for(
        &self,
        carrier: &ArtifactAuthorityCarrier,
    ) -> Result<&ManifestAuthorityClosureSource, HistoricalArtifactAuthorityEvidenceError> {
        carrier
            .subject
            .validate_shape()
            .map_err(HistoricalArtifactAuthorityEvidenceError::InvalidSubject)?;
        let evidence_ref = carrier.historical_evidence_ref;
        if evidence_ref > 1 {
            return Err(HistoricalArtifactAuthorityEvidenceError::InvalidHistoricalReference);
        }
        let evidence = carrier
            .evidence
            .as_slice()
            .get(usize::from(evidence_ref))
            .ok_or(HistoricalArtifactAuthorityEvidenceError::InvalidHistoricalReference)?;
        evidence
            .validate_shape()
            .map_err(HistoricalArtifactAuthorityEvidenceError::InvalidHistoricalEvidence)?;
        if self.subject != carrier.subject
            || self.carrier_digest
                != paging::carrier_digest_unchecked(carrier).map_err(|_| {
                    HistoricalArtifactAuthorityEvidenceError::FinalizedCarrierBindingMismatch
                })?
            || self.closures.len() != carrier.evidence.len()
        {
            return Err(HistoricalArtifactAuthorityEvidenceError::FinalizedCarrierBindingMismatch);
        }
        self.closures
            .get(usize::from(evidence_ref))
            .ok_or(HistoricalArtifactAuthorityEvidenceError::FinalizedCarrierBindingMismatch)
    }
}

pub(super) fn inline_closure_for(
    evidence: &ArtifactAuthorityEvidence,
) -> Result<ManifestAuthorityClosureSource, ArtifactAuthorityShapeError> {
    let bytes = evidence
        .inline_manifest_proof
        .as_ref()
        .ok_or(ArtifactAuthorityShapeError::EvidenceNotFinalized)?;
    let proof = decode_canonical_body::<ManifestGovernanceProof>(bytes.as_slice())
        .map_err(|_| ArtifactAuthorityShapeError::InvalidInlineProof)?;
    let commitment = ManifestAuthorityCommitment::from_manifest_and_envelopes(
        &proof
            .manifest
            .decode()
            .map_err(|_| ArtifactAuthorityShapeError::InvalidInlineProof)?,
        proof.governance_operations.as_slice(),
    )?;
    if commitment != evidence.commitment {
        return Err(ArtifactAuthorityShapeError::CommitmentMismatch);
    }
    Ok(ManifestAuthorityClosureSource::from_arc(Arc::from(
        proof.governance_operations.as_slice().to_vec(),
    )))
}

impl PreparedArtifactAuthority {
    #[must_use]
    pub const fn carrier(&self) -> &ArtifactAuthorityCarrier {
        &self.carrier
    }
    #[must_use]
    pub const fn page_plan(&self) -> &ArtifactAuthorityPagePlan {
        &self.page_plan
    }
    #[must_use]
    pub fn into_parts(self) -> (ArtifactAuthorityCarrier, ArtifactAuthorityPagePlan) {
        (self.carrier, self.page_plan)
    }
}

impl ArtifactAuthorityEvidenceSource {
    /// Whether this historical evidence may carry an artifact naming `named`: it commits to that
    /// manifest, or it is rooted at a governance checkpoint, so a manifest below the checkpoint is
    /// checked against its generation table (Blocker 2, option C). The receiver's evaluation
    /// decides which applies.
    fn binds_named_manifest(&self, named: ManifestId) -> bool {
        self.commitment.target_manifest_id == named
            || self.closure.iter().any(|operation| {
                operation.unsigned.id_body.action_kind == GovernanceActionKind::CHECKPOINT
            })
    }
}

pub fn prepare_packet_authority(
    packet: &PacketEnvelope,
    historical: ArtifactAuthorityEvidenceSource,
    current: Option<(CurrentCarriageProof, ArtifactAuthorityEvidenceSource)>,
) -> Result<PreparedArtifactAuthority, ArtifactAuthorityShapeError> {
    packet
        .validate_integrity()
        .map_err(|_| ArtifactAuthorityShapeError::InvalidArtifact)?;
    if historical.commitment.account_id != packet.from_account
        || !historical.binds_named_manifest(packet.sender_manifest_id)
    {
        return Err(ArtifactAuthorityShapeError::HistoricalArtifactMismatch);
    }
    prepare_artifact_authority(
        ArtifactSubject::packet(packet.packet_id),
        historical,
        current,
    )
}

pub fn prepare_receipt_authority(
    receipt: &Receipt,
    historical: ArtifactAuthorityEvidenceSource,
    current: Option<(CurrentCarriageProof, ArtifactAuthorityEvidenceSource)>,
) -> Result<PreparedArtifactAuthority, ArtifactAuthorityShapeError> {
    receipt
        .validate_shape()
        .map_err(|_| ArtifactAuthorityShapeError::InvalidArtifact)?;
    if historical.commitment.account_id != receipt.unsigned.receiver_account
        || !historical.binds_named_manifest(receipt.unsigned.recipient_manifest_id)
    {
        return Err(ArtifactAuthorityShapeError::HistoricalArtifactMismatch);
    }
    let subject = ArtifactSubject::receipt(
        derive_receipt_authority_subject_id(receipt)
            .map_err(|_| ArtifactAuthorityShapeError::InvalidArtifact)?,
    );
    prepare_artifact_authority(subject, historical, current)
}

fn prepare_artifact_authority(
    subject: ArtifactSubject,
    historical: ArtifactAuthorityEvidenceSource,
    current: Option<(CurrentCarriageProof, ArtifactAuthorityEvidenceSource)>,
) -> Result<PreparedArtifactAuthority, ArtifactAuthorityShapeError> {
    subject.validate_shape()?;
    let historical_commitment = historical.commitment.clone();
    let current = current
        .map(|(proof, source)| {
            proof.validate_shape()?;
            if proof.unsigned.subject != subject
                || proof.unsigned.current_authority != source.commitment
            {
                return Err(ArtifactAuthorityShapeError::CommitmentMismatch);
            }
            Ok((proof, source))
        })
        .transpose()?;
    let current_commitment = current
        .as_ref()
        .map(|(proof, _)| proof.unsigned.current_authority.clone());
    let mut sources = vec![historical];
    if let Some((_, source)) = &current {
        let source = source.clone();
        sources.push(source);
    }
    sources.sort_by(|left, right| {
        compare_commitments(left.commitment(), right.commitment())
            .expect("validated commitments encode canonically")
    });
    let mut retained: Vec<ArtifactAuthorityEvidenceSource> = Vec::new();
    for source in sources {
        if let Some(existing) = retained.last_mut()
            && existing.commitment() == source.commitment()
        {
            if existing.closure.iter().ne(source.closure.iter()) {
                return Err(ArtifactAuthorityShapeError::CommitmentMismatch);
            }
            match (
                &existing.inline_manifest_proof,
                &source.inline_manifest_proof,
            ) {
                (Some(left), Some(right)) if left != right => {
                    return Err(ArtifactAuthorityShapeError::InvalidInlineProof);
                }
                (None, Some(proof)) => existing.inline_manifest_proof = Some(proof.clone()),
                _ => {}
            }
            continue;
        }
        retained.push(source);
    }
    let evidence = ArtifactAuthorityEvidenceSlots::new(
        retained
            .iter()
            .map(|source| ArtifactAuthorityEvidence {
                version: WireVersion::new(),
                commitment: source.commitment.clone(),
                inline_manifest_proof: source.inline_manifest_proof.clone(),
            })
            .collect(),
    )
    .map_err(|_| ArtifactAuthorityShapeError::InvalidEvidenceCount)?;
    let historical_ref = evidence_ref_for(&evidence, &historical_commitment)?;
    let current_slot: Option<CurrentCarriageSlot> = current
        .map(|(proof, _)| {
            let evidence_ref = evidence_ref_for(
                &evidence,
                current_commitment
                    .as_ref()
                    .expect("current commitment retained"),
            )?;
            Ok::<CurrentCarriageSlot, ArtifactAuthorityShapeError>(CurrentCarriageSlot {
                version: WireVersion::new(),
                proof,
                evidence_ref,
            })
        })
        .transpose()?;
    let carrier = ArtifactAuthorityCarrier {
        version: WireVersion::new(),
        subject,
        historical_evidence_ref: historical_ref,
        current: current_slot,
        evidence,
    };
    carrier.validate_shape()?;
    let page_plan = ArtifactAuthorityPagePlan::new(&carrier, retained)?;
    Ok(PreparedArtifactAuthority { carrier, page_plan })
}

fn evidence_ref_for(
    evidence: &ArtifactAuthorityEvidenceSlots,
    commitment: &ManifestAuthorityCommitment,
) -> Result<u8, ArtifactAuthorityShapeError> {
    evidence
        .as_slice()
        .iter()
        .position(|value| value.commitment == *commitment)
        .ok_or(ArtifactAuthorityShapeError::DanglingEvidenceRef)
        .and_then(|index| {
            u8::try_from(index).map_err(|_| ArtifactAuthorityShapeError::InvalidEvidenceCount)
        })
}

pub(crate) fn commitment_bytes(
    commitment: &ManifestAuthorityCommitment,
) -> Result<Vec<u8>, ArtifactAuthorityShapeError> {
    encode_canonical_body(commitment).map_err(|_| ArtifactAuthorityShapeError::InvalidCommitment)
}

pub(crate) fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

fn compare_commitments(
    left: &ManifestAuthorityCommitment,
    right: &ManifestAuthorityCommitment,
) -> Result<Ordering, ArtifactAuthorityShapeError> {
    Ok(commitment_bytes(left)?.cmp(&commitment_bytes(right)?))
}

canonical_body!(
    CurrentCarriageProofUnsigned,
    "current-carriage-proof-unsigned-v1",
    16 * 1024,
    CurrentCarriageProofUnsigned::validate_shape;
    ext = crate::limits::SMALL_EXTENSION_BYTES
);
canonical_body!(
    CurrentCarriageProof,
    "current-carriage-proof-v1",
    16 * 1024,
    CurrentCarriageProof::validate_shape;
    nested = |value: &CurrentCarriageProof| crate::codec::validate_nested_body(&value.unsigned)
);
canonical_body!(
    ArtifactAuthorityEvidence,
    "artifact-authority-evidence-v1",
    crate::limits::MANIFEST_PROOF_BYTES + 8 * 1024,
    ArtifactAuthorityEvidence::validate_shape
);
canonical_body!(
    ArtifactAuthorityCarrier,
    "artifact-authority-carrier-v1",
    ARTIFACT_AUTHORITY_CARRIER_BODY_BYTES,
    ArtifactAuthorityCarrier::validate_shape;
    nested = |value: &ArtifactAuthorityCarrier| {
if let Some(nested_0) = &value.current {
(nested_0).validate_nested_regions()?;
}
Ok(())
}
);
canonical_body!(
    ArtifactAuthorityPage,
    "artifact-authority-page-v1",
    ARTIFACT_AUTHORITY_PAGE_BODY_BYTES,
    ArtifactAuthorityPage::validate_shape;
    ext = crate::limits::SMALL_EXTENSION_BYTES;
    nested = |value: &ArtifactAuthorityPage| {
for nested_0 in value.envelopes.as_slice() {
crate::codec::validate_nested_body(nested_0)?;
}
Ok(())
}
);

impl WireBody for ArtifactAuthorityPage {
    const MESSAGE_TYPE: MessageType = MessageType::ArtifactAuthority;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ArtifactAuthorityShapeError {
    #[error("artifact authority commitment is invalid")]
    InvalidCommitment,
    #[error("artifact authority subject is invalid")]
    InvalidSubject,
    #[error("artifact authority current proof is invalid")]
    InvalidCurrentProof,
    #[error("artifact authority enclosing artifact is invalid")]
    InvalidArtifact,
    #[error("artifact authority historical commitment mismatches enclosing artifact")]
    HistoricalArtifactMismatch,
    #[error("artifact authority evidence count is invalid")]
    InvalidEvidenceCount,
    #[error("artifact authority evidence is not canonical sorted unique")]
    InvalidEvidenceOrder,
    #[error("artifact authority evidence reference is invalid")]
    InvalidEvidenceRef,
    #[error("artifact authority evidence reference is dangling")]
    DanglingEvidenceRef,
    #[error("artifact authority evidence references are not exact")]
    InvalidEvidenceReferences,
    #[error("artifact authority inline proof is invalid")]
    InvalidInlineProof,
    #[error("artifact authority commitment mismatches evidence")]
    CommitmentMismatch,
    #[error("artifact authority subjects mismatch")]
    SubjectMismatch,
    #[error("artifact authority combined evidence limit exceeded")]
    CombinedEvidenceLimit,
    #[error("artifact authority page is invalid")]
    InvalidPage,
    #[error("artifact authority page cursor is invalid")]
    InvalidPageCursor,
    #[error("artifact authority page sequence is invalid")]
    InvalidPageSequence,
    #[error("artifact authority page plan mismatches carrier")]
    PagePlanMismatch,
    #[error("artifact authority EOF state is invalid")]
    InvalidEof,
    #[error("artifact authority evidence is not finalized")]
    EvidenceNotFinalized,
    #[error("artifact authority arithmetic overflow")]
    ArithmeticOverflow,
    #[error(transparent)]
    ManifestAuthority(#[from] ManifestAuthorityShapeError),
}

impl CurrentCarriageSlot {
    pub(crate) fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        let value = self;
        crate::codec::validate_nested_body(&value.proof)?;
        Ok(())
    }
}
