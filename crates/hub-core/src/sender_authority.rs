//! Dual-role sender authority for immutable packets and receipts.

use std::{cmp::Ordering, sync::Arc};

use serde::{Deserialize, Serialize};

use crate::{
    bounded::BoundedVec,
    codec::{
        CanonicalBody, CanonicalShapeError, decode_canonical_body, encode_canonical_body, private,
    },
    governance::RootGovernanceEnvelope,
    hub_card_governance_bootstrap::MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_BODY_BYTES,
    ids::{
        PacketId, ReceiptAuthoritySubjectId, SelectedTransportEvidenceDigest,
        SenderAuthorityBindingId,
    },
    limits::{
        SENDER_AUTHORITY_BUNDLE_BODY_BYTES, SENDER_AUTHORITY_COMBINED_CLOSURE_BYTES,
        SENDER_AUTHORITY_COMBINED_OPERATIONS, SENDER_AUTHORITY_EVIDENCE_SLOTS,
    },
    manifest::{DeviceManifest, ManifestGovernanceProof, ManifestProofBytes, TransportBinding},
    manifest_authority::{ManifestAuthorityCommitment, ManifestAuthorityShapeError},
    wire::{Ed25519Signature, WireVersion},
};

mod accounting;
mod paging;

pub use accounting::{SenderAuthorityAccountingError, SenderAuthoritySessionAccounting};
pub use paging::{
    SenderAuthorityClosure, SenderAuthorityClosureIter, SenderAuthorityClosureSource,
    SenderAuthorityPage, SenderAuthorityPageCursor, SenderAuthorityPageEnvelopes,
    SenderAuthorityPagePlan, SenderAuthorityPageSequence,
};

pub type SenderAuthorityEvidenceSlots =
    BoundedVec<SenderAuthorityEvidence, SENDER_AUTHORITY_EVIDENCE_SLOTS>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum AuthorityRole {
    Authorship,
    Current,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SenderAuthoritySubject {
    Packet(PacketId),
    Receipt(ReceiptAuthoritySubjectId),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SelectedTransportEvidence {
    Baseline(TransportBinding),
    Dynamic(TransportBinding),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SenderAuthorityBindingUnsigned {
    pub version: WireVersion,
    pub role: AuthorityRole,
    pub subject: SenderAuthoritySubject,
    pub signer_device_id: crate::ids::DeviceId,
    pub signer_device_generation: u32,
    pub commitment: ManifestAuthorityCommitment,
    pub selected_transport_digest: Option<SelectedTransportEvidenceDigest>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SenderAuthorityBinding {
    pub version: WireVersion,
    pub binding_id: SenderAuthorityBindingId,
    pub unsigned: SenderAuthorityBindingUnsigned,
    pub device_signature: Ed25519Signature,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthorityRoleSlot {
    pub version: WireVersion,
    pub role: AuthorityRole,
    pub binding: SenderAuthorityBinding,
    pub governance_evidence_ref: u8,
    pub selected_transport: Option<SelectedTransportEvidence>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SenderAuthorityEvidence {
    pub version: WireVersion,
    pub commitment: ManifestAuthorityCommitment,
    pub inline_manifest_proof: Option<ManifestProofBytes>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SenderAuthorityBundle {
    pub version: WireVersion,
    pub roles: [AuthorityRoleSlot; 2],
    pub evidence: SenderAuthorityEvidenceSlots,
}

#[derive(Clone, Debug)]
pub struct SenderAuthorityEvidenceSource {
    commitment: ManifestAuthorityCommitment,
    closure: SenderAuthorityClosureSource,
    inline_manifest_proof: Option<ManifestProofBytes>,
}

#[derive(Debug)]
pub struct PreparedSenderAuthority {
    bundle: SenderAuthorityBundle,
    page_plan: SenderAuthorityPagePlan,
}

impl SelectedTransportEvidence {
    #[must_use]
    pub const fn binding(&self) -> &TransportBinding {
        match self {
            Self::Baseline(binding) | Self::Dynamic(binding) => binding,
        }
    }

    pub fn validate_shape(&self) -> Result<(), SenderAuthorityShapeError> {
        self.binding()
            .unsigned
            .validate_hint_order()
            .map_err(|_| SenderAuthorityShapeError::InvalidTransport)
    }
}

impl SenderAuthorityBindingUnsigned {
    pub fn validate_shape(&self) -> Result<(), SenderAuthorityShapeError> {
        self.commitment.validate_shape()?;
        if all_zero(self.signer_device_id.as_bytes()) || self.signer_device_generation == 0 {
            return Err(SenderAuthorityShapeError::InvalidBinding);
        }
        match self.subject {
            SenderAuthoritySubject::Packet(id) if all_zero(id.as_bytes()) => {
                return Err(SenderAuthorityShapeError::InvalidSubject);
            }
            SenderAuthoritySubject::Receipt(id) if all_zero(id.as_bytes()) => {
                return Err(SenderAuthorityShapeError::InvalidSubject);
            }
            SenderAuthoritySubject::Packet(_) | SenderAuthoritySubject::Receipt(_) => {}
        }
        match (self.role, self.selected_transport_digest) {
            (AuthorityRole::Authorship, None) => Ok(()),
            (AuthorityRole::Current, Some(digest)) if !all_zero(digest.as_bytes()) => Ok(()),
            _ => Err(SenderAuthorityShapeError::InvalidRoleBinding),
        }
    }
}

impl SenderAuthorityBinding {
    pub fn validate_shape(&self) -> Result<(), SenderAuthorityShapeError> {
        self.unsigned.validate_shape()?;
        if derive_sender_authority_binding_id(&self.unsigned)? != self.binding_id {
            return Err(SenderAuthorityShapeError::IdentifierMismatch);
        }
        Ok(())
    }
}

impl AuthorityRoleSlot {
    pub fn validate_shape(&self) -> Result<(), SenderAuthorityShapeError> {
        self.binding.validate_shape()?;
        if self.role != self.binding.unsigned.role {
            return Err(SenderAuthorityShapeError::InvalidRoleBinding);
        }
        match (&self.role, &self.selected_transport) {
            (AuthorityRole::Authorship, None) => {
                if self.binding.unsigned.selected_transport_digest.is_some() {
                    return Err(SenderAuthorityShapeError::InvalidTransport);
                }
            }
            (AuthorityRole::Current, Some(transport)) => {
                transport.validate_shape()?;
                let binding = transport.binding();
                if binding.unsigned.account_id != self.binding.unsigned.commitment.account_id
                    || binding.unsigned.device_id != self.binding.unsigned.signer_device_id
                    || binding.unsigned.device_generation
                        != self.binding.unsigned.signer_device_generation
                    || Some(derive_selected_transport_evidence_digest(transport)?)
                        != self.binding.unsigned.selected_transport_digest
                {
                    return Err(SenderAuthorityShapeError::TransportMismatch);
                }
            }
            _ => return Err(SenderAuthorityShapeError::InvalidTransport),
        }
        Ok(())
    }
}

impl SenderAuthorityEvidence {
    pub fn validate_shape(&self) -> Result<(), SenderAuthorityShapeError> {
        self.commitment.validate_shape()?;
        if let Some(bytes) = &self.inline_manifest_proof {
            let proof = decode_canonical_body::<ManifestGovernanceProof>(bytes.as_slice())
                .map_err(|_| SenderAuthorityShapeError::InvalidInlineProof)?;
            let commitment = ManifestAuthorityCommitment::from_manifest_and_envelopes(
                &proof.manifest,
                proof.governance_operations.as_slice(),
            )?;
            if commitment != self.commitment {
                return Err(SenderAuthorityShapeError::CommitmentMismatch);
            }
        }
        Ok(())
    }

    #[must_use]
    pub const fn requires_pages(&self) -> bool {
        self.inline_manifest_proof.is_none()
    }
}

impl SenderAuthorityBundle {
    pub fn validate_shape(&self) -> Result<(), SenderAuthorityShapeError> {
        if self.roles[0].role != AuthorityRole::Authorship
            || self.roles[1].role != AuthorityRole::Current
        {
            return Err(SenderAuthorityShapeError::InvalidRoleOrder);
        }
        self.roles[0].validate_shape()?;
        self.roles[1].validate_shape()?;
        if self.roles[0].binding.unsigned.subject != self.roles[1].binding.unsigned.subject {
            return Err(SenderAuthorityShapeError::SubjectMismatch);
        }
        if matches!(
            self.roles[0].binding.unsigned.subject,
            SenderAuthoritySubject::Packet(_)
        ) && (self.roles[0].binding.unsigned.signer_device_id
            != self.roles[1].binding.unsigned.signer_device_id
            || self.roles[0].binding.unsigned.signer_device_generation
                != self.roles[1].binding.unsigned.signer_device_generation)
        {
            return Err(SenderAuthorityShapeError::PacketCurrentSignerMismatch);
        }
        if self.roles[0].binding.unsigned.commitment.account_id
            != self.roles[1].binding.unsigned.commitment.account_id
        {
            return Err(SenderAuthorityShapeError::SubjectMismatch);
        }
        if self.evidence.is_empty() {
            return Err(SenderAuthorityShapeError::InvalidEvidenceCount);
        }

        let mut previous: Option<Vec<u8>> = None;
        let mut operation_count = 0usize;
        let mut closure_bytes = 0usize;
        for evidence in self.evidence.as_slice() {
            evidence.validate_shape()?;
            let bytes = commitment_bytes(&evidence.commitment)?;
            if previous.as_ref().is_some_and(|value| value >= &bytes) {
                return Err(SenderAuthorityShapeError::InvalidEvidenceOrder);
            }
            previous = Some(bytes);
            operation_count = operation_count
                .checked_add(evidence.commitment.operation_count as usize)
                .ok_or(SenderAuthorityShapeError::ArithmeticOverflow)?;
            closure_bytes = closure_bytes
                .checked_add(evidence.commitment.aggregate_closure_byte_count as usize)
                .ok_or(SenderAuthorityShapeError::ArithmeticOverflow)?;
        }
        if operation_count > SENDER_AUTHORITY_COMBINED_OPERATIONS
            || closure_bytes > SENDER_AUTHORITY_COMBINED_CLOSURE_BYTES
        {
            return Err(SenderAuthorityShapeError::CombinedEvidenceLimit);
        }

        for slot in &self.roles {
            let evidence = self
                .evidence
                .as_slice()
                .get(slot.governance_evidence_ref as usize)
                .ok_or(SenderAuthorityShapeError::DanglingEvidenceRef)?;
            if evidence.commitment != slot.binding.unsigned.commitment {
                return Err(SenderAuthorityShapeError::CommitmentMismatch);
            }
        }
        Ok(())
    }

    pub fn validate_packet_same_author(&self) -> Result<(), SenderAuthorityShapeError> {
        self.validate_shape()?;
        if matches!(
            self.roles[0].binding.unsigned.subject,
            SenderAuthoritySubject::Packet(_)
        ) && (self.roles[0].binding.unsigned.signer_device_id
            != self.roles[1].binding.unsigned.signer_device_id
            || self.roles[0].binding.unsigned.signer_device_generation
                != self.roles[1].binding.unsigned.signer_device_generation)
        {
            return Err(SenderAuthorityShapeError::PacketCurrentSignerMismatch);
        }
        Ok(())
    }
}

impl SenderAuthorityEvidenceSource {
    pub fn new(
        manifest: DeviceManifest,
        envelopes: Arc<[RootGovernanceEnvelope]>,
        inline_manifest_proof: Option<ManifestProofBytes>,
    ) -> Result<Self, SenderAuthorityShapeError> {
        Self::from_closure_source(
            manifest,
            SenderAuthorityClosureSource::from_arc(envelopes),
            inline_manifest_proof,
        )
    }

    pub fn from_closure_source(
        manifest: DeviceManifest,
        closure: SenderAuthorityClosureSource,
        inline_manifest_proof: Option<ManifestProofBytes>,
    ) -> Result<Self, SenderAuthorityShapeError> {
        let envelope_refs = closure.iter().collect::<Vec<_>>();
        let commitment = ManifestAuthorityCommitment::from_manifest_and_envelope_refs(
            &manifest,
            &envelope_refs,
        )?;
        let evidence = SenderAuthorityEvidence {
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
    pub const fn closure(&self) -> &SenderAuthorityClosureSource {
        &self.closure
    }
}

impl PreparedSenderAuthority {
    #[must_use]
    pub const fn bundle(&self) -> &SenderAuthorityBundle {
        &self.bundle
    }

    #[must_use]
    pub const fn page_plan(&self) -> &SenderAuthorityPagePlan {
        &self.page_plan
    }

    #[must_use]
    pub fn into_parts(self) -> (SenderAuthorityBundle, SenderAuthorityPagePlan) {
        (self.bundle, self.page_plan)
    }
}

pub fn prepare_sender_authority(
    authorship_binding: SenderAuthorityBinding,
    current_binding: SenderAuthorityBinding,
    selected_transport: SelectedTransportEvidence,
    authorship_source: SenderAuthorityEvidenceSource,
    current_source: SenderAuthorityEvidenceSource,
) -> Result<PreparedSenderAuthority, SenderAuthorityShapeError> {
    if authorship_binding.unsigned.role != AuthorityRole::Authorship
        || current_binding.unsigned.role != AuthorityRole::Current
        || authorship_binding.unsigned.commitment != *authorship_source.commitment()
        || current_binding.unsigned.commitment != *current_source.commitment()
    {
        return Err(SenderAuthorityShapeError::InvalidRoleBinding);
    }

    let mut sources = vec![authorship_source, current_source];
    let ordering = compare_commitments(sources[0].commitment(), sources[1].commitment())?;
    if ordering == Ordering::Greater {
        sources.swap(0, 1);
    }
    if sources[0].commitment() == sources[1].commitment() {
        if sources[0].closure.iter().ne(sources[1].closure.iter()) {
            return Err(SenderAuthorityShapeError::CommitmentMismatch);
        }
        match (
            &sources[0].inline_manifest_proof,
            &sources[1].inline_manifest_proof,
        ) {
            (Some(left), Some(right)) if left != right => {
                return Err(SenderAuthorityShapeError::InvalidInlineProof);
            }
            (None, Some(right)) => sources[0].inline_manifest_proof = Some(right.clone()),
            _ => {}
        }
        sources.pop();
    }

    let evidence_values = sources
        .iter()
        .map(|source| {
            Ok(SenderAuthorityEvidence {
                version: WireVersion::new(),
                commitment: source.commitment().clone(),
                inline_manifest_proof: source.inline_manifest_proof.clone(),
            })
        })
        .collect::<Result<Vec<_>, SenderAuthorityShapeError>>()?;
    let evidence = SenderAuthorityEvidenceSlots::new(evidence_values)
        .map_err(|_| SenderAuthorityShapeError::InvalidEvidenceCount)?;
    let authorship_ref = evidence_ref_for(&evidence, &authorship_binding.unsigned.commitment)?;
    let current_ref = evidence_ref_for(&evidence, &current_binding.unsigned.commitment)?;
    let bundle = SenderAuthorityBundle {
        version: WireVersion::new(),
        roles: [
            AuthorityRoleSlot {
                version: WireVersion::new(),
                role: AuthorityRole::Authorship,
                binding: authorship_binding,
                governance_evidence_ref: authorship_ref,
                selected_transport: None,
            },
            AuthorityRoleSlot {
                version: WireVersion::new(),
                role: AuthorityRole::Current,
                binding: current_binding,
                governance_evidence_ref: current_ref,
                selected_transport: Some(selected_transport),
            },
        ],
        evidence,
    };
    bundle.validate_shape()?;
    let page_plan = SenderAuthorityPagePlan::new(&bundle, sources)?;
    Ok(PreparedSenderAuthority { bundle, page_plan })
}

pub fn derive_sender_authority_binding_id(
    unsigned: &SenderAuthorityBindingUnsigned,
) -> Result<SenderAuthorityBindingId, SenderAuthorityShapeError> {
    let bytes =
        encode_canonical_body(unsigned).map_err(|_| SenderAuthorityShapeError::InvalidBinding)?;
    Ok(SenderAuthorityBindingId::from_bytes(blake3::derive_key(
        "hub.sender-authority-binding-id.v1",
        &bytes,
    )))
}

pub fn derive_selected_transport_evidence_digest(
    evidence: &SelectedTransportEvidence,
) -> Result<SelectedTransportEvidenceDigest, SenderAuthorityShapeError> {
    evidence.validate_shape()?;
    let bytes =
        encode_canonical_body(evidence).map_err(|_| SenderAuthorityShapeError::InvalidTransport)?;
    Ok(SelectedTransportEvidenceDigest::from_bytes(
        blake3::derive_key("hub.selected-transport-evidence.v1", &bytes),
    ))
}

fn evidence_ref_for(
    evidence: &SenderAuthorityEvidenceSlots,
    commitment: &ManifestAuthorityCommitment,
) -> Result<u8, SenderAuthorityShapeError> {
    let index = evidence
        .as_slice()
        .iter()
        .position(|value| value.commitment == *commitment)
        .ok_or(SenderAuthorityShapeError::DanglingEvidenceRef)?;
    u8::try_from(index).map_err(|_| SenderAuthorityShapeError::InvalidEvidenceCount)
}

fn compare_commitments(
    left: &ManifestAuthorityCommitment,
    right: &ManifestAuthorityCommitment,
) -> Result<Ordering, SenderAuthorityShapeError> {
    Ok(commitment_bytes(left)?.cmp(&commitment_bytes(right)?))
}

fn commitment_bytes(
    commitment: &ManifestAuthorityCommitment,
) -> Result<Vec<u8>, SenderAuthorityShapeError> {
    encode_canonical_body(commitment).map_err(|_| SenderAuthorityShapeError::InvalidCommitment)
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

macro_rules! canonical {
    ($type:ty, $name:literal, $max:expr, $validator:expr) => {
        impl private::Sealed for $type {}
        impl CanonicalBody for $type {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = $max;

            fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
                ($validator)(self).map_err(|_| CanonicalShapeError::new(concat!("invalid ", $name)))
            }
        }
    };
}

canonical!(
    SelectedTransportEvidence,
    "selected-transport-evidence-v1",
    crate::limits::DEVICE_SYNC_CONTROL_BODY_BYTES + 16,
    SelectedTransportEvidence::validate_shape
);
canonical!(
    SenderAuthorityBindingUnsigned,
    "sender-authority-binding-unsigned-v1",
    16 * 1024,
    SenderAuthorityBindingUnsigned::validate_shape
);
canonical!(
    SenderAuthorityBinding,
    "sender-authority-binding-v1",
    16 * 1024,
    SenderAuthorityBinding::validate_shape
);
canonical!(
    SenderAuthorityEvidence,
    "sender-authority-evidence-v1",
    crate::limits::MANIFEST_PROOF_BYTES + 8 * 1024,
    SenderAuthorityEvidence::validate_shape
);
canonical!(
    SenderAuthorityBundle,
    "sender-authority-bundle-v1",
    SENDER_AUTHORITY_BUNDLE_BODY_BYTES,
    SenderAuthorityBundle::validate_shape
);
canonical!(
    SenderAuthorityPage,
    "sender-authority-page-v1",
    MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_BODY_BYTES,
    SenderAuthorityPage::validate_shape
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SenderAuthorityShapeError {
    #[error("sender authority commitment is invalid")]
    InvalidCommitment,
    #[error("sender authority subject is invalid")]
    InvalidSubject,
    #[error("sender authority binding is invalid")]
    InvalidBinding,
    #[error("sender authority role binding is invalid")]
    InvalidRoleBinding,
    #[error("sender authority binding identifier mismatches")]
    IdentifierMismatch,
    #[error("sender authority role order is invalid")]
    InvalidRoleOrder,
    #[error("sender authority role subjects mismatch")]
    SubjectMismatch,
    #[error("packet current signer differs from packet author")]
    PacketCurrentSignerMismatch,
    #[error("sender authority selected transport is invalid")]
    InvalidTransport,
    #[error("sender authority selected transport mismatches its binding")]
    TransportMismatch,
    #[error("sender authority evidence count is invalid")]
    InvalidEvidenceCount,
    #[error("sender authority evidence is not canonical sorted unique")]
    InvalidEvidenceOrder,
    #[error("sender authority evidence reference is dangling")]
    DanglingEvidenceRef,
    #[error("sender authority inline proof is invalid")]
    InvalidInlineProof,
    #[error("sender authority commitment mismatches evidence")]
    CommitmentMismatch,
    #[error("sender authority combined evidence limit exceeded")]
    CombinedEvidenceLimit,
    #[error("sender authority page is invalid")]
    InvalidPage,
    #[error("sender authority page cursor is invalid")]
    InvalidPageCursor,
    #[error("sender authority page sequence is invalid")]
    InvalidPageSequence,
    #[error("sender authority page plan mismatches its bundle")]
    PagePlanMismatch,
    #[error("sender authority EOF state is invalid")]
    InvalidEof,
    #[error("sender authority arithmetic overflow")]
    ArithmeticOverflow,
    #[error(transparent)]
    ManifestAuthority(#[from] ManifestAuthorityShapeError),
}
