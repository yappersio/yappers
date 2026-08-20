//! Bounded root-governance evidence bound to one friend packet or receipt.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{
    bounded::BoundedVec,
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, WireBody, decode_canonical_body,
        encode_canonical_body, private,
    },
    frame::FRAME_HEADER_LEN,
    governance::{GovernanceRefs, RootGovernanceEnvelope},
    hub_card_governance_bootstrap::{
        MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_AGGREGATE_CLOSURE_BYTES,
        MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_OPERATIONS,
        MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_BODY_BYTES,
        MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_ENVELOPES,
    },
    ids::{
        AccountId, CatalogRequestId, DeviceId, GovernanceOpId, ManifestAuthorityBindingId,
        ManifestAuthorityEnvelopeDigest, ManifestAuthorityEvidenceSetHash, ManifestId, PacketId,
        PairingSessionId, PeerGovernanceRequestId, ReceiptAuthoritySubjectId,
        RoomJoinSessionAuthoritySubjectId, RoomSessionAuthoritySubjectId,
        RoomSiblingAuthoritySubjectId, SpaceBlobPreflightAuthoritySubjectId,
    },
    manifest::{ManifestGovernanceProof, ManifestProofBytes},
    message::MessageType,
    receipt::Receipt,
    wire::{Ed25519Signature, WireVersion},
};

pub type ManifestAuthorityPageEnvelopes =
    BoundedVec<RootGovernanceEnvelope, MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_ENVELOPES>;
pub type ManifestAuthorityEvidenceEntries =
    BoundedVec<ManifestAuthorityEvidenceEntry, MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_OPERATIONS>;

/// A byte-limited nonterminal page can leave room for less than one next envelope.
/// Two such adjacent pages consume at least one page body of closure bytes.
pub const MAX_MANIFEST_AUTHORITY_PAGES: usize = 2
    * MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_AGGREGATE_CLOSURE_BYTES
        .div_ceil(MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_BODY_BYTES);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ManifestAuthoritySubject {
    Packet(PacketId),
    Receipt(ReceiptAuthoritySubjectId),
    Pairing(PairingSessionId),
    Catalog(CatalogRequestId),
    PeerGovernance(PeerGovernanceRequestId),
    RoomSession(RoomSessionAuthoritySubjectId),
    RoomJoinSession(RoomJoinSessionAuthoritySubjectId),
    RoomSiblingSession(RoomSiblingAuthoritySubjectId),
    SpaceBlobPreflight(SpaceBlobPreflightAuthoritySubjectId),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestAuthorityCommitment {
    pub version: WireVersion,
    pub account_id: AccountId,
    pub target_manifest_id: ManifestId,
    pub target_manifest_generation: u32,
    pub target_governance_heads: GovernanceRefs,
    pub evidence_set_hash: ManifestAuthorityEvidenceSetHash,
    pub operation_count: u32,
    pub aggregate_closure_byte_count: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestAuthorityBindingUnsigned {
    pub version: WireVersion,
    pub subject: ManifestAuthoritySubject,
    pub signer_device_id: DeviceId,
    pub signer_device_generation: u32,
    pub commitment: ManifestAuthorityCommitment,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestAuthorityBinding {
    pub version: WireVersion,
    pub binding_id: ManifestAuthorityBindingId,
    pub unsigned: ManifestAuthorityBindingUnsigned,
    pub device_signature: Ed25519Signature,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestAuthorityCarrier {
    pub version: WireVersion,
    pub binding: ManifestAuthorityBinding,
    pub inline_manifest_proof: Option<ManifestProofBytes>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestAuthorityPage {
    pub version: WireVersion,
    pub binding_id: ManifestAuthorityBindingId,
    pub commitment: ManifestAuthorityCommitment,
    pub page_index: u32,
    pub envelopes: ManifestAuthorityPageEnvelopes,
    pub next_cursor: Option<GovernanceOpId>,
    pub complete: bool,
}

#[derive(Serialize)]
struct ManifestAuthorityPageWirePrefix<'a> {
    version: WireVersion,
    binding_id: ManifestAuthorityBindingId,
    commitment: &'a ManifestAuthorityCommitment,
    page_index: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestAuthorityEvidenceEntry {
    pub version: WireVersion,
    pub governance_op_id: GovernanceOpId,
    pub envelope_digest: ManifestAuthorityEnvelopeDigest,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestAuthorityEvidenceSetBody {
    pub version: WireVersion,
    pub account_id: AccountId,
    pub entries: ManifestAuthorityEvidenceEntries,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssembledManifestAuthority {
    pub binding: ManifestAuthorityBinding,
    pub envelopes: Vec<RootGovernanceEnvelope>,
}

impl ManifestAuthorityCommitment {
    pub fn validate_shape(&self) -> Result<(), ManifestAuthorityShapeError> {
        if all_zero(self.account_id.as_bytes())
            || all_zero(self.target_manifest_id.as_bytes())
            || self.target_manifest_generation == 0
            || !valid_heads(self.target_governance_heads.as_slice())
            || all_zero(self.evidence_set_hash.as_bytes())
            || !(1..=MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_OPERATIONS as u32)
                .contains(&self.operation_count)
            || !(1..=MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_AGGREGATE_CLOSURE_BYTES as u32)
                .contains(&self.aggregate_closure_byte_count)
        {
            return Err(ManifestAuthorityShapeError::InvalidCommitment);
        }
        Ok(())
    }

    pub fn from_manifest_and_envelopes(
        manifest: &crate::manifest::DeviceManifest,
        envelopes: &[RootGovernanceEnvelope],
    ) -> Result<Self, ManifestAuthorityShapeError> {
        let envelope_refs = envelopes.iter().collect::<Vec<_>>();
        Self::from_manifest_and_envelope_refs(manifest, &envelope_refs)
    }

    pub fn from_manifest_and_envelope_refs(
        manifest: &crate::manifest::DeviceManifest,
        envelopes: &[&RootGovernanceEnvelope],
    ) -> Result<Self, ManifestAuthorityShapeError> {
        manifest
            .validate_integrity()
            .map_err(|_| ManifestAuthorityShapeError::ManifestMismatch)?;
        validate_exact_ancestor_closure_refs(
            manifest.id_body.governance_heads.as_slice(),
            envelopes,
        )?;
        let commitment = Self {
            version: WireVersion::new(),
            account_id: manifest.id_body.account_id,
            target_manifest_id: manifest.manifest_id,
            target_manifest_generation: manifest.id_body.generation,
            target_governance_heads: manifest.id_body.governance_heads.clone(),
            evidence_set_hash: derive_manifest_authority_evidence_set_hash_refs(
                manifest.id_body.account_id,
                envelopes,
            )?,
            operation_count: u32::try_from(envelopes.len())
                .map_err(|_| ManifestAuthorityShapeError::InvalidClosure)?,
            aggregate_closure_byte_count:
                derive_manifest_authority_aggregate_closure_byte_count_refs(envelopes)?,
        };
        commitment.validate_shape()?;
        Ok(commitment)
    }

    pub fn validate_envelopes(
        &self,
        envelopes: &[RootGovernanceEnvelope],
    ) -> Result<(), ManifestAuthorityShapeError> {
        self.validate_shape()?;
        if envelopes.len() != self.operation_count as usize
            || envelopes
                .windows(2)
                .any(|pair| pair[0].unsigned.governance_op_id >= pair[1].unsigned.governance_op_id)
            || envelopes.iter().any(|envelope| {
                envelope.unsigned.id_body.account_id != self.account_id
                    || envelope.validate_integrity().is_err()
            })
            || derive_manifest_authority_aggregate_closure_byte_count(envelopes)?
                != self.aggregate_closure_byte_count
        {
            return Err(ManifestAuthorityShapeError::InvalidClosure);
        }
        validate_exact_ancestor_closure(self.target_governance_heads.as_slice(), envelopes)?;
        if derive_manifest_authority_evidence_set_hash(self.account_id, envelopes)?
            != self.evidence_set_hash
        {
            return Err(ManifestAuthorityShapeError::CommitmentMismatch);
        }
        Ok(())
    }
}

impl ManifestAuthorityBindingUnsigned {
    pub fn validate_shape(&self) -> Result<(), ManifestAuthorityShapeError> {
        self.commitment.validate_shape()?;
        if all_zero(self.signer_device_id.as_bytes()) || self.signer_device_generation == 0 {
            return Err(ManifestAuthorityShapeError::InvalidBinding);
        }
        match self.subject {
            ManifestAuthoritySubject::Packet(packet_id) => {
                if all_zero(packet_id.as_bytes()) {
                    return Err(ManifestAuthorityShapeError::InvalidSubject);
                }
            }
            ManifestAuthoritySubject::Receipt(receipt_id) => {
                if all_zero(receipt_id.as_bytes()) {
                    return Err(ManifestAuthorityShapeError::InvalidSubject);
                }
            }
            ManifestAuthoritySubject::Pairing(session_id) => {
                if all_zero(session_id.as_bytes()) {
                    return Err(ManifestAuthorityShapeError::InvalidSubject);
                }
            }
            ManifestAuthoritySubject::Catalog(request_id) => {
                if all_zero(request_id.as_bytes()) {
                    return Err(ManifestAuthorityShapeError::InvalidSubject);
                }
            }
            ManifestAuthoritySubject::PeerGovernance(request_id) => {
                if all_zero(request_id.as_bytes()) {
                    return Err(ManifestAuthorityShapeError::InvalidSubject);
                }
            }
            ManifestAuthoritySubject::RoomSession(subject_id) => {
                if all_zero(subject_id.as_bytes()) {
                    return Err(ManifestAuthorityShapeError::InvalidSubject);
                }
            }
            ManifestAuthoritySubject::RoomJoinSession(subject_id) => {
                if all_zero(subject_id.as_bytes()) {
                    return Err(ManifestAuthorityShapeError::InvalidSubject);
                }
            }
            ManifestAuthoritySubject::RoomSiblingSession(subject_id) => {
                if all_zero(subject_id.as_bytes()) {
                    return Err(ManifestAuthorityShapeError::InvalidSubject);
                }
            }
            ManifestAuthoritySubject::SpaceBlobPreflight(subject_id) => {
                if all_zero(subject_id.as_bytes()) {
                    return Err(ManifestAuthorityShapeError::InvalidSubject);
                }
            }
        }
        Ok(())
    }
}

impl ManifestAuthorityBinding {
    pub fn validate_shape(&self) -> Result<(), ManifestAuthorityShapeError> {
        self.unsigned.validate_shape()?;
        if derive_manifest_authority_binding_id(&self.unsigned)? != self.binding_id {
            return Err(ManifestAuthorityShapeError::IdentifierMismatch);
        }
        Ok(())
    }
}

impl ManifestAuthorityCarrier {
    pub fn validate_shape(&self) -> Result<(), ManifestAuthorityShapeError> {
        self.binding.validate_shape()?;
        if let Some(proof_bytes) = &self.inline_manifest_proof {
            let proof = decode_canonical_body::<ManifestGovernanceProof>(proof_bytes.as_slice())
                .map_err(|_| ManifestAuthorityShapeError::InvalidInlineProof)?;
            let commitment = ManifestAuthorityCommitment::from_manifest_and_envelopes(
                &proof.manifest,
                proof.governance_operations.as_slice(),
            )?;
            if commitment != self.binding.unsigned.commitment {
                return Err(ManifestAuthorityShapeError::CommitmentMismatch);
            }
        }
        Ok(())
    }

    #[must_use]
    pub const fn requires_pages(&self) -> bool {
        self.inline_manifest_proof.is_none()
    }

    pub fn inline_for_packet(
        proof_bytes: ManifestProofBytes,
        packet: &crate::packet::PacketEnvelope,
        device_signature: Ed25519Signature,
    ) -> Result<Self, ManifestAuthorityShapeError> {
        let proof = decode_canonical_body::<ManifestGovernanceProof>(proof_bytes.as_slice())
            .map_err(|_| ManifestAuthorityShapeError::InvalidInlineProof)?;
        let commitment = ManifestAuthorityCommitment::from_manifest_and_envelopes(
            &proof.manifest,
            proof.governance_operations.as_slice(),
        )?;
        if commitment.account_id != packet.from_account
            || commitment.target_manifest_id != packet.sender_manifest_id
        {
            return Err(ManifestAuthorityShapeError::ManifestMismatch);
        }
        Self::inline(
            ManifestAuthoritySubject::Packet(packet.packet_id),
            packet.from_device,
            packet.from_device_generation,
            commitment,
            proof_bytes,
            device_signature,
        )
    }

    pub fn inline_for_receipt(
        proof_bytes: ManifestProofBytes,
        receipt: &Receipt,
        device_signature: Ed25519Signature,
    ) -> Result<Self, ManifestAuthorityShapeError> {
        let proof = decode_canonical_body::<ManifestGovernanceProof>(proof_bytes.as_slice())
            .map_err(|_| ManifestAuthorityShapeError::InvalidInlineProof)?;
        let commitment = ManifestAuthorityCommitment::from_manifest_and_envelopes(
            &proof.manifest,
            proof.governance_operations.as_slice(),
        )?;
        let unsigned = &receipt.unsigned;
        if commitment.account_id != unsigned.receiver_account
            || commitment.target_manifest_id != unsigned.recipient_manifest_id
        {
            return Err(ManifestAuthorityShapeError::ManifestMismatch);
        }
        Self::inline(
            ManifestAuthoritySubject::Receipt(
                derive_receipt_authority_subject_id(receipt)
                    .map_err(|_| ManifestAuthorityShapeError::InvalidSubject)?,
            ),
            unsigned.receiving_device,
            unsigned.receiving_device_generation,
            commitment,
            proof_bytes,
            device_signature,
        )
    }

    pub fn inline_for_pairing(
        proof_bytes: ManifestProofBytes,
        session_id: PairingSessionId,
        signer_device_id: DeviceId,
        signer_device_generation: u32,
        device_signature: Ed25519Signature,
    ) -> Result<Self, ManifestAuthorityShapeError> {
        let proof = decode_canonical_body::<ManifestGovernanceProof>(proof_bytes.as_slice())
            .map_err(|_| ManifestAuthorityShapeError::InvalidInlineProof)?;
        let commitment = ManifestAuthorityCommitment::from_manifest_and_envelopes(
            &proof.manifest,
            proof.governance_operations.as_slice(),
        )?;
        Self::inline(
            ManifestAuthoritySubject::Pairing(session_id),
            signer_device_id,
            signer_device_generation,
            commitment,
            proof_bytes,
            device_signature,
        )
    }

    fn inline(
        subject: ManifestAuthoritySubject,
        signer_device_id: DeviceId,
        signer_device_generation: u32,
        commitment: ManifestAuthorityCommitment,
        proof_bytes: ManifestProofBytes,
        device_signature: Ed25519Signature,
    ) -> Result<Self, ManifestAuthorityShapeError> {
        let unsigned = ManifestAuthorityBindingUnsigned {
            version: WireVersion::new(),
            subject,
            signer_device_id,
            signer_device_generation,
            commitment,
        };
        let carrier = Self {
            version: WireVersion::new(),
            binding: ManifestAuthorityBinding {
                version: WireVersion::new(),
                binding_id: derive_manifest_authority_binding_id(&unsigned)?,
                unsigned,
                device_signature,
            },
            inline_manifest_proof: Some(proof_bytes),
        };
        carrier.validate_shape()?;
        Ok(carrier)
    }
}

/// Upper bound for all framed proofless authority pages committed by `authority`.
pub fn proofless_manifest_authority_page_wire_allowance(
    authority: &ManifestAuthorityCarrier,
) -> Result<u64, ManifestAuthorityShapeError> {
    authority.validate_shape()?;
    if !authority.requires_pages() {
        return Ok(0);
    }

    let commitment = &authority.binding.unsigned.commitment;
    let operation_count = usize::try_from(commitment.operation_count)
        .map_err(|_| ManifestAuthorityShapeError::InvalidWireAllowance)?;
    let closure_byte_count = usize::try_from(commitment.aggregate_closure_byte_count)
        .map_err(|_| ManifestAuthorityShapeError::InvalidWireAllowance)?;
    let page_count =
        proofless_manifest_authority_page_count_bound(commitment, authority.binding.binding_id)?;
    let terminal_page_index = page_count
        .checked_sub(1)
        .ok_or(ManifestAuthorityShapeError::InvalidWireAllowance)?;
    let terminal_page_index = u32::try_from(terminal_page_index)
        .map_err(|_| ManifestAuthorityShapeError::InvalidWireAllowance)?;
    let page_prefix = ManifestAuthorityPageWirePrefix {
        version: WireVersion::new(),
        binding_id: authority.binding.binding_id,
        commitment,
        page_index: terminal_page_index,
    };
    let prefix_bytes = postcard_metadata_size(&page_prefix)?;
    let page_envelope_count = operation_count.min(MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_ENVELOPES);
    let envelope_count_bytes = postcard_metadata_size(&vec![(); page_envelope_count])?;
    let nonterminal_metadata_bytes = checked_manifest_authority_wire_add(
        checked_manifest_authority_wire_add(prefix_bytes, envelope_count_bytes)?,
        postcard_metadata_size(&Some(GovernanceOpId::from_bytes([0_u8; 32])))?,
    )?;
    let nonterminal_metadata_bytes = checked_manifest_authority_wire_add(
        nonterminal_metadata_bytes,
        postcard_metadata_size(&false)?,
    )?;
    let terminal_metadata_bytes = checked_manifest_authority_wire_add(
        checked_manifest_authority_wire_add(prefix_bytes, envelope_count_bytes)?,
        postcard_metadata_size(&Option::<GovernanceOpId>::None)?,
    )?;
    let terminal_metadata_bytes = checked_manifest_authority_wire_add(
        terminal_metadata_bytes,
        postcard_metadata_size(&true)?,
    )?;
    let page_count = u64::try_from(page_count)
        .map_err(|_| ManifestAuthorityShapeError::WireAllowanceOverflow)?;
    let nonterminal_page_count = page_count
        .checked_sub(1)
        .ok_or(ManifestAuthorityShapeError::InvalidWireAllowance)?;
    let closure_bytes = u64::try_from(closure_byte_count)
        .map_err(|_| ManifestAuthorityShapeError::WireAllowanceOverflow)?;
    let page_headers = page_count
        .checked_mul(
            u64::try_from(FRAME_HEADER_LEN)
                .map_err(|_| ManifestAuthorityShapeError::WireAllowanceOverflow)?,
        )
        .ok_or(ManifestAuthorityShapeError::WireAllowanceOverflow)?;
    let nonterminal_bytes = nonterminal_page_count
        .checked_mul(nonterminal_metadata_bytes)
        .ok_or(ManifestAuthorityShapeError::WireAllowanceOverflow)?;

    checked_manifest_authority_wire_add(
        checked_manifest_authority_wire_add(
            checked_manifest_authority_wire_add(closure_bytes, nonterminal_bytes)?,
            terminal_metadata_bytes,
        )?,
        page_headers,
    )
}

fn proofless_manifest_authority_page_count_bound(
    commitment: &ManifestAuthorityCommitment,
    binding_id: ManifestAuthorityBindingId,
) -> Result<usize, ManifestAuthorityShapeError> {
    let operation_count = usize::try_from(commitment.operation_count)
        .map_err(|_| ManifestAuthorityShapeError::InvalidWireAllowance)?;
    let closure_byte_count = u64::from(commitment.aggregate_closure_byte_count);
    let count_limited_page_count =
        operation_count.div_ceil(MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_ENVELOPES);
    let byte_limited_page_count = closure_byte_count
        .checked_mul(2)
        .ok_or(ManifestAuthorityShapeError::WireAllowanceOverflow)?
        .div_ceil(effective_page_body_capacity(
            maximum_nonterminal_page_body_metadata(commitment, binding_id)?,
        )?)
        .checked_sub(1)
        .ok_or(ManifestAuthorityShapeError::InvalidWireAllowance)?;
    let combined_page_count = count_limited_page_count
        .checked_add(
            usize::try_from(byte_limited_page_count)
                .map_err(|_| ManifestAuthorityShapeError::WireAllowanceOverflow)?,
        )
        .ok_or(ManifestAuthorityShapeError::WireAllowanceOverflow)?;
    Ok(operation_count
        .min(MAX_MANIFEST_AUTHORITY_PAGES)
        .min(combined_page_count))
}

fn maximum_nonterminal_page_body_metadata(
    commitment: &ManifestAuthorityCommitment,
    binding_id: ManifestAuthorityBindingId,
) -> Result<u64, ManifestAuthorityShapeError> {
    let maximum_page_index = MAX_MANIFEST_AUTHORITY_PAGES
        .checked_sub(1)
        .ok_or(ManifestAuthorityShapeError::InvalidWireAllowance)?;
    let page_prefix = ManifestAuthorityPageWirePrefix {
        version: WireVersion::new(),
        binding_id,
        commitment,
        page_index: u32::try_from(maximum_page_index)
            .map_err(|_| ManifestAuthorityShapeError::WireAllowanceOverflow)?,
    };
    let prefix_bytes = postcard_metadata_size(&page_prefix)?;
    let envelope_count_bytes =
        postcard_metadata_size(&vec![(); MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_ENVELOPES])?;
    let metadata_bytes = checked_manifest_authority_wire_add(prefix_bytes, envelope_count_bytes)?;
    let metadata_bytes = checked_manifest_authority_wire_add(
        metadata_bytes,
        postcard_metadata_size(&Some(GovernanceOpId::from_bytes([0_u8; 32])))?,
    )?;
    checked_manifest_authority_wire_add(metadata_bytes, postcard_metadata_size(&false)?)
}

fn effective_page_body_capacity(
    maximum_nonterminal_metadata: u64,
) -> Result<u64, ManifestAuthorityShapeError> {
    u64::try_from(MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_BODY_BYTES)
        .map_err(|_| ManifestAuthorityShapeError::WireAllowanceOverflow)?
        .checked_sub(maximum_nonterminal_metadata)
        .filter(|capacity| *capacity > 0)
        .ok_or(ManifestAuthorityShapeError::InvalidWireAllowance)
}

fn postcard_metadata_size<T: Serialize>(value: &T) -> Result<u64, ManifestAuthorityShapeError> {
    let bytes = postcard::experimental::serialized_size(value)
        .map_err(|_| ManifestAuthorityShapeError::InvalidWireAllowance)?;
    u64::try_from(bytes).map_err(|_| ManifestAuthorityShapeError::WireAllowanceOverflow)
}

fn checked_manifest_authority_wire_add(
    left: u64,
    right: u64,
) -> Result<u64, ManifestAuthorityShapeError> {
    left.checked_add(right)
        .ok_or(ManifestAuthorityShapeError::WireAllowanceOverflow)
}

impl ManifestAuthorityPage {
    pub fn validate_shape(&self) -> Result<(), ManifestAuthorityShapeError> {
        self.commitment.validate_shape()?;
        if all_zero(self.binding_id.as_bytes())
            || self.envelopes.is_empty()
            || self.envelopes.len() > self.commitment.operation_count as usize
            || !valid_envelopes(self.commitment.account_id, self.envelopes.as_slice())
        {
            return Err(ManifestAuthorityShapeError::InvalidPage);
        }
        let last = self
            .envelopes
            .as_slice()
            .last()
            .expect("validated authority page is non-empty")
            .unsigned
            .governance_op_id;
        if self.complete != self.next_cursor.is_none()
            || self.next_cursor.is_some_and(|cursor| cursor != last)
        {
            return Err(ManifestAuthorityShapeError::InvalidPagination);
        }
        Ok(())
    }
}

impl ManifestAuthorityEvidenceSetBody {
    pub fn from_envelopes(
        account_id: AccountId,
        envelopes: &[RootGovernanceEnvelope],
    ) -> Result<Self, ManifestAuthorityShapeError> {
        let envelope_refs = envelopes.iter().collect::<Vec<_>>();
        Self::from_envelope_refs(account_id, &envelope_refs)
    }

    pub fn from_envelope_refs(
        account_id: AccountId,
        envelopes: &[&RootGovernanceEnvelope],
    ) -> Result<Self, ManifestAuthorityShapeError> {
        if !valid_envelope_refs(account_id, envelopes) {
            return Err(ManifestAuthorityShapeError::InvalidEvidenceSet);
        }
        let entries = envelopes
            .iter()
            .map(|envelope| {
                Ok(ManifestAuthorityEvidenceEntry {
                    version: WireVersion::new(),
                    governance_op_id: envelope.unsigned.governance_op_id,
                    envelope_digest: derive_manifest_authority_envelope_digest(envelope)?,
                })
            })
            .collect::<Result<Vec<_>, ManifestAuthorityShapeError>>()?;
        Ok(Self {
            version: WireVersion::new(),
            account_id,
            entries: ManifestAuthorityEvidenceEntries::new(entries)
                .map_err(|_| ManifestAuthorityShapeError::InvalidEvidenceSet)?,
        })
    }

    pub fn validate_shape(&self) -> Result<(), ManifestAuthorityShapeError> {
        if all_zero(self.account_id.as_bytes())
            || self.entries.is_empty()
            || self
                .entries
                .as_slice()
                .windows(2)
                .any(|pair| pair[0].governance_op_id >= pair[1].governance_op_id)
            || self.entries.as_slice().iter().any(|entry| {
                all_zero(entry.governance_op_id.as_bytes())
                    || all_zero(entry.envelope_digest.as_bytes())
            })
        {
            return Err(ManifestAuthorityShapeError::InvalidEvidenceSet);
        }
        Ok(())
    }
}

pub fn assemble_manifest_authority_pages(
    carrier: &ManifestAuthorityCarrier,
    pages: &[ManifestAuthorityPage],
) -> Result<AssembledManifestAuthority, ManifestAuthorityShapeError> {
    carrier.validate_shape()?;
    if let Some(proof_bytes) = &carrier.inline_manifest_proof {
        if !pages.is_empty() {
            return Err(ManifestAuthorityShapeError::InvalidPagination);
        }
        let proof = decode_canonical_body::<ManifestGovernanceProof>(proof_bytes.as_slice())
            .map_err(|_| ManifestAuthorityShapeError::InvalidInlineProof)?;
        return Ok(AssembledManifestAuthority {
            binding: carrier.binding.clone(),
            envelopes: proof.governance_operations.into_inner(),
        });
    }
    if pages.is_empty() {
        return Err(ManifestAuthorityShapeError::InvalidPagination);
    }
    let commitment = &carrier.binding.unsigned.commitment;
    if pages.len() > MAX_MANIFEST_AUTHORITY_PAGES
        || pages.len() > commitment.operation_count as usize
    {
        return Err(ManifestAuthorityShapeError::InvalidPagination);
    }
    let mut envelopes = Vec::new();
    let mut aggregate_bytes = 0usize;
    for (index, page) in pages.iter().enumerate() {
        page.validate_shape()?;
        encode_canonical_body(page).map_err(|_| ManifestAuthorityShapeError::InvalidPage)?;
        if page.binding_id != carrier.binding.binding_id
            || page.commitment != *commitment
            || page.page_index
                != u32::try_from(index)
                    .map_err(|_| ManifestAuthorityShapeError::InvalidPagination)?
            || page.complete != (index + 1 == pages.len())
        {
            return Err(ManifestAuthorityShapeError::BindingMismatch);
        }
        if let (Some(previous), Some(next)) = (
            envelopes
                .last()
                .map(|value: &RootGovernanceEnvelope| value.unsigned.governance_op_id),
            page.envelopes
                .as_slice()
                .first()
                .map(|value| value.unsigned.governance_op_id),
        ) && previous >= next
        {
            return Err(ManifestAuthorityShapeError::InvalidPagination);
        }
        if !page.complete
            && page_accepts_next_envelope(
                page,
                pages[index + 1]
                    .envelopes
                    .as_slice()
                    .first()
                    .expect("nonterminal authority page has a following page"),
            )
        {
            return Err(ManifestAuthorityShapeError::InvalidPagination);
        }
        for envelope in page.envelopes.as_slice() {
            if envelopes.len() >= commitment.operation_count as usize {
                return Err(ManifestAuthorityShapeError::InvalidClosure);
            }
            aggregate_bytes = aggregate_bytes
                .checked_add(
                    encode_canonical_body(envelope)
                        .map_err(|_| ManifestAuthorityShapeError::InvalidClosure)?
                        .len(),
                )
                .filter(|bytes| *bytes <= commitment.aggregate_closure_byte_count as usize)
                .ok_or(ManifestAuthorityShapeError::InvalidClosure)?;
            envelopes.push(envelope.clone());
        }
    }
    if envelopes.len() != commitment.operation_count as usize
        || aggregate_bytes != commitment.aggregate_closure_byte_count as usize
    {
        return Err(ManifestAuthorityShapeError::InvalidClosure);
    }
    validate_exact_ancestor_closure(commitment.target_governance_heads.as_slice(), &envelopes)?;
    if derive_manifest_authority_evidence_set_hash(commitment.account_id, &envelopes)?
        != commitment.evidence_set_hash
    {
        return Err(ManifestAuthorityShapeError::CommitmentMismatch);
    }
    Ok(AssembledManifestAuthority {
        binding: carrier.binding.clone(),
        envelopes,
    })
}

pub fn paginate_manifest_authority_pages(
    carrier: &ManifestAuthorityCarrier,
    envelopes: &[RootGovernanceEnvelope],
) -> Result<Vec<ManifestAuthorityPage>, ManifestAuthorityShapeError> {
    carrier.validate_shape()?;
    if !carrier.requires_pages() {
        return Err(ManifestAuthorityShapeError::InvalidPagination);
    }

    let mut pages = Vec::new();
    let mut start = 0usize;
    while start < envelopes.len() {
        if pages.len() >= MAX_MANIFEST_AUTHORITY_PAGES {
            return Err(ManifestAuthorityShapeError::InvalidPagination);
        }
        let maximum =
            (start + MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_ENVELOPES).min(envelopes.len());
        let mut selected = None;
        for end in (start + 1..=maximum).rev() {
            let complete = end == envelopes.len();
            let page_envelopes = envelopes[start..end].to_vec();
            let page = ManifestAuthorityPage {
                version: WireVersion::new(),
                binding_id: carrier.binding.binding_id,
                commitment: carrier.binding.unsigned.commitment.clone(),
                page_index: u32::try_from(pages.len())
                    .map_err(|_| ManifestAuthorityShapeError::InvalidPagination)?,
                next_cursor: (!complete).then(|| {
                    page_envelopes
                        .last()
                        .expect("authority page is non-empty")
                        .unsigned
                        .governance_op_id
                }),
                envelopes: ManifestAuthorityPageEnvelopes::new(page_envelopes)
                    .map_err(|_| ManifestAuthorityShapeError::InvalidPage)?,
                complete,
            };
            if encode_canonical_body(&page).is_ok() {
                selected = Some((end, page));
                break;
            }
        }
        let (end, page) = selected.ok_or(ManifestAuthorityShapeError::InvalidPage)?;
        pages.push(page);
        start = end;
    }
    validate_generated_manifest_authority_pages(carrier, &pages, envelopes)?;
    Ok(pages)
}

fn validate_generated_manifest_authority_pages(
    carrier: &ManifestAuthorityCarrier,
    pages: &[ManifestAuthorityPage],
    envelopes: &[RootGovernanceEnvelope],
) -> Result<(), ManifestAuthorityShapeError> {
    carrier.validate_shape()?;
    if !carrier.requires_pages() || pages.is_empty() {
        return Err(ManifestAuthorityShapeError::InvalidPagination);
    }
    let commitment = &carrier.binding.unsigned.commitment;
    if pages.len() > MAX_MANIFEST_AUTHORITY_PAGES
        || pages.len() > commitment.operation_count as usize
    {
        return Err(ManifestAuthorityShapeError::InvalidPagination);
    }
    for (index, page) in pages.iter().enumerate() {
        page.validate_shape()?;
        encode_canonical_body(page).map_err(|_| ManifestAuthorityShapeError::InvalidPage)?;
        if page.binding_id != carrier.binding.binding_id
            || page.commitment != *commitment
            || page.page_index
                != u32::try_from(index)
                    .map_err(|_| ManifestAuthorityShapeError::InvalidPagination)?
            || page.complete != (index + 1 == pages.len())
        {
            return Err(ManifestAuthorityShapeError::BindingMismatch);
        }
        if let (Some(previous), Some(next)) = (
            pages[..index].last().and_then(|page| {
                page.envelopes
                    .as_slice()
                    .last()
                    .map(|envelope| envelope.unsigned.governance_op_id)
            }),
            page.envelopes
                .as_slice()
                .first()
                .map(|envelope| envelope.unsigned.governance_op_id),
        ) && previous >= next
        {
            return Err(ManifestAuthorityShapeError::InvalidPagination);
        }
        if !page.complete
            && page_accepts_next_envelope(
                page,
                pages[index + 1]
                    .envelopes
                    .as_slice()
                    .first()
                    .expect("nonterminal authority page has a following page"),
            )
        {
            return Err(ManifestAuthorityShapeError::InvalidPagination);
        }
    }

    let page_envelope_count = pages.iter().try_fold(0usize, |count, page| {
        count
            .checked_add(page.envelopes.len())
            .ok_or(ManifestAuthorityShapeError::InvalidClosure)
    })?;
    if page_envelope_count != commitment.operation_count as usize
        || envelopes.len() != commitment.operation_count as usize
    {
        return Err(ManifestAuthorityShapeError::InvalidClosure);
    }

    let mut offset = 0usize;
    for page in pages {
        let end = offset
            .checked_add(page.envelopes.len())
            .filter(|end| *end <= envelopes.len())
            .ok_or(ManifestAuthorityShapeError::InvalidPagination)?;
        if page.envelopes.as_slice() != &envelopes[offset..end] {
            return Err(ManifestAuthorityShapeError::InvalidPagination);
        }
        offset = end;
    }
    if offset != envelopes.len() {
        return Err(ManifestAuthorityShapeError::InvalidPagination);
    }

    let aggregate_bytes = envelopes.iter().try_fold(0usize, |total, envelope| {
        total
            .checked_add(
                encode_canonical_body(envelope)
                    .map_err(|_| ManifestAuthorityShapeError::InvalidClosure)?
                    .len(),
            )
            .ok_or(ManifestAuthorityShapeError::InvalidClosure)
    })?;
    if aggregate_bytes != commitment.aggregate_closure_byte_count as usize {
        return Err(ManifestAuthorityShapeError::InvalidClosure);
    }
    validate_exact_ancestor_closure(commitment.target_governance_heads.as_slice(), envelopes)?;
    if derive_manifest_authority_evidence_set_hash(commitment.account_id, envelopes)?
        != commitment.evidence_set_hash
    {
        return Err(ManifestAuthorityShapeError::CommitmentMismatch);
    }
    Ok(())
}

fn page_accepts_next_envelope(
    page: &ManifestAuthorityPage,
    next_envelope: &RootGovernanceEnvelope,
) -> bool {
    if page.envelopes.len() == MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_ENVELOPES {
        return false;
    }
    let mut envelopes = page.envelopes.clone().into_inner();
    envelopes.push(next_envelope.clone());
    let Ok(envelopes) = ManifestAuthorityPageEnvelopes::new(envelopes) else {
        return false;
    };
    let mut candidate = page.clone();
    candidate.envelopes = envelopes;
    candidate.next_cursor = Some(next_envelope.unsigned.governance_op_id);
    encode_canonical_body(&candidate).is_ok()
}

pub fn derive_manifest_authority_binding_id(
    unsigned: &ManifestAuthorityBindingUnsigned,
) -> Result<ManifestAuthorityBindingId, ManifestAuthorityShapeError> {
    let bytes =
        encode_canonical_body(unsigned).map_err(|_| ManifestAuthorityShapeError::InvalidBinding)?;
    Ok(ManifestAuthorityBindingId::from_bytes(blake3::derive_key(
        "hub.manifest-authority-binding-id.v1",
        &bytes,
    )))
}

pub fn derive_receipt_authority_subject_id(
    receipt: &Receipt,
) -> Result<ReceiptAuthoritySubjectId, CanonicalWireError> {
    let bytes = encode_canonical_body(receipt)?;
    Ok(ReceiptAuthoritySubjectId::from_bytes(blake3::derive_key(
        "hub.receipt-authority-subject-id.v1",
        &bytes,
    )))
}

pub fn derive_manifest_authority_evidence_set_hash(
    account_id: AccountId,
    envelopes: &[RootGovernanceEnvelope],
) -> Result<ManifestAuthorityEvidenceSetHash, ManifestAuthorityShapeError> {
    let envelope_refs = envelopes.iter().collect::<Vec<_>>();
    derive_manifest_authority_evidence_set_hash_refs(account_id, &envelope_refs)
}

pub fn derive_manifest_authority_evidence_set_hash_refs(
    account_id: AccountId,
    envelopes: &[&RootGovernanceEnvelope],
) -> Result<ManifestAuthorityEvidenceSetHash, ManifestAuthorityShapeError> {
    let body = ManifestAuthorityEvidenceSetBody::from_envelope_refs(account_id, envelopes)?;
    body.validate_shape()?;
    let bytes = encode_canonical_body(&body)
        .map_err(|_| ManifestAuthorityShapeError::InvalidEvidenceSet)?;
    Ok(ManifestAuthorityEvidenceSetHash::from_bytes(
        blake3::derive_key("hub.manifest-authority-evidence-set.v1", &bytes),
    ))
}

pub fn derive_manifest_authority_envelope_digest(
    envelope: &RootGovernanceEnvelope,
) -> Result<ManifestAuthorityEnvelopeDigest, ManifestAuthorityShapeError> {
    envelope
        .validate_integrity()
        .map_err(|_| ManifestAuthorityShapeError::InvalidEvidenceSet)?;
    let bytes = encode_canonical_body(envelope)
        .map_err(|_| ManifestAuthorityShapeError::InvalidEvidenceSet)?;
    Ok(ManifestAuthorityEnvelopeDigest::from_bytes(
        blake3::derive_key("hub.manifest-authority-envelope-digest.v1", &bytes),
    ))
}

pub fn derive_manifest_authority_aggregate_closure_byte_count(
    envelopes: &[RootGovernanceEnvelope],
) -> Result<u32, ManifestAuthorityShapeError> {
    let envelope_refs = envelopes.iter().collect::<Vec<_>>();
    derive_manifest_authority_aggregate_closure_byte_count_refs(&envelope_refs)
}

pub fn derive_manifest_authority_aggregate_closure_byte_count_refs(
    envelopes: &[&RootGovernanceEnvelope],
) -> Result<u32, ManifestAuthorityShapeError> {
    let bytes = envelopes.iter().try_fold(0usize, |total, envelope| {
        total
            .checked_add(
                encode_canonical_body(*envelope)
                    .map_err(|_| ManifestAuthorityShapeError::InvalidClosure)?
                    .len(),
            )
            .ok_or(ManifestAuthorityShapeError::InvalidClosure)
    })?;
    if bytes == 0 || bytes > MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_AGGREGATE_CLOSURE_BYTES {
        return Err(ManifestAuthorityShapeError::InvalidClosure);
    }
    u32::try_from(bytes).map_err(|_| ManifestAuthorityShapeError::InvalidClosure)
}

fn validate_exact_ancestor_closure(
    target_heads: &[GovernanceOpId],
    envelopes: &[RootGovernanceEnvelope],
) -> Result<(), ManifestAuthorityShapeError> {
    let envelope_refs = envelopes.iter().collect::<Vec<_>>();
    validate_exact_ancestor_closure_refs(target_heads, &envelope_refs)
}

fn validate_exact_ancestor_closure_refs(
    target_heads: &[GovernanceOpId],
    envelopes: &[&RootGovernanceEnvelope],
) -> Result<(), ManifestAuthorityShapeError> {
    if !valid_heads(target_heads) {
        return Err(ManifestAuthorityShapeError::InvalidClosure);
    }
    let by_id = envelopes
        .iter()
        .map(|envelope| (envelope.unsigned.governance_op_id, envelope))
        .collect::<BTreeMap<_, _>>();
    let mut pending = target_heads.to_vec();
    let mut reachable = BTreeSet::new();
    while let Some(operation_id) = pending.pop() {
        if !reachable.insert(operation_id) {
            continue;
        }
        let envelope = by_id
            .get(&operation_id)
            .ok_or(ManifestAuthorityShapeError::InvalidClosure)?;
        pending.extend(envelope.unsigned.id_body.parents.as_slice().iter().copied());
    }
    if reachable.len() != envelopes.len() {
        return Err(ManifestAuthorityShapeError::InvalidClosure);
    }
    Ok(())
}

fn valid_heads(heads: &[GovernanceOpId]) -> bool {
    !heads.is_empty()
        && !heads.iter().any(|head| all_zero(head.as_bytes()))
        && heads.windows(2).all(|pair| pair[0] < pair[1])
}

fn valid_envelopes(account_id: AccountId, envelopes: &[RootGovernanceEnvelope]) -> bool {
    let envelope_refs = envelopes.iter().collect::<Vec<_>>();
    valid_envelope_refs(account_id, &envelope_refs)
}

fn valid_envelope_refs(account_id: AccountId, envelopes: &[&RootGovernanceEnvelope]) -> bool {
    !envelopes.is_empty()
        && envelopes.len() <= MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_OPERATIONS
        && envelopes
            .windows(2)
            .all(|pair| pair[0].unsigned.governance_op_id < pair[1].unsigned.governance_op_id)
        && envelopes.iter().all(|envelope| {
            envelope.unsigned.id_body.account_id == account_id
                && envelope.validate_integrity().is_ok()
        })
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
    ManifestAuthorityCommitment,
    "manifest-authority-commitment-v1",
    4 * 1024,
    ManifestAuthorityCommitment::validate_shape
);
canonical!(
    ManifestAuthorityBindingUnsigned,
    "manifest-authority-binding-unsigned-v1",
    16 * 1024,
    ManifestAuthorityBindingUnsigned::validate_shape
);
canonical!(
    ManifestAuthorityBinding,
    "manifest-authority-binding-v1",
    16 * 1024,
    ManifestAuthorityBinding::validate_shape
);
canonical!(
    ManifestAuthorityCarrier,
    "manifest-authority-carrier-v1",
    crate::limits::MANIFEST_PROOF_BYTES + 16 * 1024,
    ManifestAuthorityCarrier::validate_shape
);
canonical!(
    ManifestAuthorityEvidenceSetBody,
    "manifest-authority-evidence-set-v1",
    7 * 1024 * 1024,
    ManifestAuthorityEvidenceSetBody::validate_shape
);
canonical!(
    ManifestAuthorityPage,
    "manifest-authority-page-v1",
    MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_BODY_BYTES,
    ManifestAuthorityPage::validate_shape
);

impl WireBody for ManifestAuthorityPage {
    const MESSAGE_TYPE: MessageType = MessageType::ManifestAuthority;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ManifestAuthorityShapeError {
    #[error("manifest authority commitment is invalid")]
    InvalidCommitment,
    #[error("manifest authority subject is invalid")]
    InvalidSubject,
    #[error("manifest authority binding is invalid")]
    InvalidBinding,
    #[error("manifest authority binding identifier mismatches")]
    IdentifierMismatch,
    #[error("manifest authority inline proof is invalid")]
    InvalidInlineProof,
    #[error("manifest authority commitment mismatches its evidence")]
    CommitmentMismatch,
    #[error("manifest authority binding or page selectors mismatch")]
    BindingMismatch,
    #[error("manifest authority page is invalid")]
    InvalidPage,
    #[error("manifest authority page sequence is invalid")]
    InvalidPagination,
    #[error("manifest authority closure is incomplete or invalid")]
    InvalidClosure,
    #[error("manifest authority evidence set is invalid")]
    InvalidEvidenceSet,
    #[error("manifest authority manifest selectors mismatch")]
    ManifestMismatch,
    #[error("manifest authority wire allowance inputs are invalid")]
    InvalidWireAllowance,
    #[error("manifest authority wire allowance arithmetic overflowed")]
    WireAllowanceOverflow,
}

#[cfg(test)]
mod tests {
    use crate::{
        bounded::{BoundedBytes, BoundedVec},
        codec::encode_canonical_body,
        governance::{
            DeviceAuthorizedPayload, GovernanceOpIdBody, RootGovernanceEnvelope,
            RootGovernanceUnsigned, derive_governance_op_id,
        },
        ids::{
            AccountId, DeviceId, GovernanceOpId, IrohEndpointId, MailboxInboxId,
            ManifestAuthorityBindingId, PacketId,
        },
        manifest::{
            ActiveDeviceEntry, DeviceManifest, GovernanceProofOperations, ManifestGovernanceProof,
            ManifestIdBody, ManifestProofBytes, derive_manifest_id,
        },
        manifest_authority::{
            MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_ENVELOPES, MAX_MANIFEST_AUTHORITY_PAGES,
            ManifestAuthorityBinding, ManifestAuthorityBindingUnsigned, ManifestAuthorityCarrier,
            ManifestAuthorityCommitment, ManifestAuthorityPage, ManifestAuthorityPageEnvelopes,
            ManifestAuthorityShapeError, ManifestAuthoritySubject,
            assemble_manifest_authority_pages, derive_manifest_authority_binding_id,
            paginate_manifest_authority_pages, proofless_manifest_authority_page_wire_allowance,
            validate_generated_manifest_authority_pages,
        },
        wire::{
            Ed25519PublicKey, Ed25519Signature, GovernanceActionKind, WireVersion, X25519PublicKey,
        },
    };

    fn fixture() -> (
        DeviceManifest,
        RootGovernanceEnvelope,
        ManifestAuthorityBindingUnsigned,
    ) {
        let version = WireVersion::new();
        let account_id = AccountId::from_bytes([1; 32]);
        let device_id = DeviceId::from_bytes([2; 32]);
        let signing_public_key = Ed25519PublicKey::from_bytes([3; 32]);
        let encryption_public_key = X25519PublicKey::from_bytes([4; 32]);
        let mailbox_inbox_id = MailboxInboxId::from_bytes([5; 32]);
        let payload = DeviceAuthorizedPayload {
            version,
            device_id,
            device_generation: 1,
            signing_public_key,
            encryption_public_key,
            iroh_endpoint_id: IrohEndpointId::from_bytes([6; 32]),
            mailbox_inbox_id,
        };
        let id_body = GovernanceOpIdBody {
            version,
            account_id,
            parents: BoundedVec::new(Vec::new()).unwrap(),
            logical_height: 0,
            action_kind: GovernanceActionKind::AUTHORIZE,
            action_schema_version: 1,
            action_payload: BoundedBytes::new(encode_canonical_body(&payload).unwrap()).unwrap(),
        };
        let operation = RootGovernanceEnvelope {
            version,
            unsigned: RootGovernanceUnsigned {
                version,
                governance_op_id: derive_governance_op_id(&id_body).unwrap(),
                id_body,
            },
            root_signature: Ed25519Signature::from_bytes([8; 64]),
        };
        let manifest_body = ManifestIdBody {
            version,
            account_id,
            generation: 1,
            governance_heads: BoundedVec::new(vec![operation.unsigned.governance_op_id]).unwrap(),
            active_devices: BoundedVec::new(vec![ActiveDeviceEntry {
                device_id,
                device_generation: 1,
                signing_public_key,
                encryption_public_key,
                iroh_endpoint_id: IrohEndpointId::from_bytes([6; 32]),
            }])
            .unwrap(),
            mailbox_inbox_id,
        };
        let manifest = DeviceManifest {
            version,
            manifest_id: derive_manifest_id(&manifest_body).unwrap(),
            id_body: manifest_body,
        };
        let commitment = ManifestAuthorityCommitment::from_manifest_and_envelopes(
            &manifest,
            std::slice::from_ref(&operation),
        )
        .unwrap();
        let unsigned = ManifestAuthorityBindingUnsigned {
            version,
            subject: ManifestAuthoritySubject::Packet(PacketId::from_bytes([9; 32])),
            signer_device_id: device_id,
            signer_device_generation: 1,
            commitment,
        };
        (manifest, operation, unsigned)
    }

    fn binding(unsigned: ManifestAuthorityBindingUnsigned) -> ManifestAuthorityBinding {
        ManifestAuthorityBinding {
            version: WireVersion::new(),
            binding_id: derive_manifest_authority_binding_id(&unsigned).unwrap(),
            unsigned,
            device_signature: Ed25519Signature::from_bytes([10; 64]),
        }
    }

    #[test]
    fn inline_and_paged_authority_assemble_identically() {
        let (manifest, operation, unsigned) = fixture();
        let binding = binding(unsigned);
        let proof = ManifestGovernanceProof {
            version: WireVersion::new(),
            manifest,
            governance_operations: GovernanceProofOperations::new(vec![operation.clone()]).unwrap(),
            checkpoint: None,
        };
        let inline = ManifestAuthorityCarrier {
            version: WireVersion::new(),
            binding: binding.clone(),
            inline_manifest_proof: Some(
                ManifestProofBytes::new(encode_canonical_body(&proof).unwrap()).unwrap(),
            ),
        };
        let proofless = ManifestAuthorityCarrier {
            version: WireVersion::new(),
            binding: binding.clone(),
            inline_manifest_proof: None,
        };
        let page = ManifestAuthorityPage {
            version: WireVersion::new(),
            binding_id: binding.binding_id,
            commitment: binding.unsigned.commitment.clone(),
            page_index: 0,
            envelopes: ManifestAuthorityPageEnvelopes::new(vec![operation.clone()]).unwrap(),
            next_cursor: None,
            complete: true,
        };

        assert_eq!(
            assemble_manifest_authority_pages(&inline, &[])
                .unwrap()
                .envelopes,
            vec![operation.clone()]
        );
        assert_eq!(
            assemble_manifest_authority_pages(&proofless, std::slice::from_ref(&page))
                .unwrap()
                .envelopes,
            vec![operation]
        );

        let mut tampered = page;
        tampered.commitment.operation_count = 2;
        assert!(assemble_manifest_authority_pages(&proofless, &[tampered]).is_err());
    }

    #[test]
    fn production_pagination_round_trips_page_envelope_cap_plus_one() {
        const OPERATION_COUNT: usize = MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_ENVELOPES + 1;

        let (mut manifest, operation, mut unsigned) = fixture();
        let account_id = manifest.id_body.account_id;
        let device_id = unsigned.signer_device_id;
        let mut chain = vec![operation];
        let mut parent = chain[0].unsigned.governance_op_id;

        for height in 1..OPERATION_COUNT {
            let operation = authorize_operation(
                account_id,
                device_id,
                parent,
                u64::try_from(height).unwrap(),
            );
            parent = operation.unsigned.governance_op_id;
            chain.push(operation);
        }
        chain.sort_by_key(|operation| operation.unsigned.governance_op_id);

        manifest.id_body.governance_heads = BoundedVec::new(vec![parent]).unwrap();
        manifest.manifest_id = derive_manifest_id(&manifest.id_body).unwrap();
        unsigned.commitment =
            ManifestAuthorityCommitment::from_manifest_and_envelopes(&manifest, &chain).unwrap();
        let binding = binding(unsigned);
        let carrier = ManifestAuthorityCarrier {
            version: WireVersion::new(),
            binding,
            inline_manifest_proof: None,
        };

        let pages = paginate_manifest_authority_pages(&carrier, &chain).unwrap();
        assert_eq!(pages.len(), 2);
        let page_bound = super::proofless_manifest_authority_page_count_bound(
            &carrier.binding.unsigned.commitment,
            carrier.binding.binding_id,
        )
        .unwrap();
        assert!(page_bound >= pages.len());
        assert!(
            page_bound
                < usize::try_from(carrier.binding.unsigned.commitment.operation_count).unwrap()
        );
        assert_eq!(
            pages[0].envelopes.len(),
            MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_ENVELOPES
        );
        assert_eq!(pages[1].envelopes.len(), 1);
        assert!(pages.iter().all(|page| encode_canonical_body(page).is_ok()));
        let actual_framed_page_bytes = pages.iter().fold(0_u64, |total, page| {
            let body_bytes = u64::try_from(encode_canonical_body(page).unwrap().len()).unwrap();
            total
                .checked_add(body_bytes)
                .and_then(|total| {
                    total.checked_add(u64::try_from(crate::frame::FRAME_HEADER_LEN).unwrap())
                })
                .expect("test framed page byte sum fits u64")
        });
        assert!(
            actual_framed_page_bytes
                <= proofless_manifest_authority_page_wire_allowance(&carrier).unwrap()
        );
        assert_eq!(
            assemble_manifest_authority_pages(&carrier, &pages)
                .unwrap()
                .envelopes,
            chain
        );
    }

    #[test]
    fn proofless_page_bound_reserves_nonterminal_metadata() {
        let (_manifest, _operation, unsigned) = fixture();
        let binding = binding(unsigned);
        let metadata = super::maximum_nonterminal_page_body_metadata(
            &binding.unsigned.commitment,
            binding.binding_id,
        )
        .unwrap();
        let effective_capacity = super::effective_page_body_capacity(metadata).unwrap();
        assert!(
            effective_capacity
                < u64::try_from(
                    crate::hub_card_governance_bootstrap::MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_BODY_BYTES,
                )
                .unwrap()
        );
        let operation_count = 3_usize;
        let closure_byte_count = effective_capacity.checked_add(1).unwrap();
        let count_limited_page_count =
            operation_count.div_ceil(MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_ENVELOPES);
        let byte_limited_page_count = closure_byte_count
            .checked_mul(2)
            .unwrap()
            .div_ceil(effective_capacity)
            .checked_sub(1)
            .unwrap();
        assert_eq!(
            count_limited_page_count
                .checked_add(usize::try_from(byte_limited_page_count).unwrap())
                .unwrap(),
            3
        );
    }

    #[test]
    fn borrowed_pagination_reports_page_errors_before_closure_errors() {
        let (_manifest, operation, unsigned) = fixture();
        let carrier = ManifestAuthorityCarrier {
            version: WireVersion::new(),
            binding: binding(unsigned),
            inline_manifest_proof: None,
        };
        let page = ManifestAuthorityPage {
            version: WireVersion::new(),
            binding_id: carrier.binding.binding_id,
            commitment: carrier.binding.unsigned.commitment.clone(),
            page_index: 0,
            envelopes: ManifestAuthorityPageEnvelopes::new(vec![operation.clone()]).unwrap(),
            next_cursor: None,
            complete: true,
        };

        let mut invalid_page = page.clone();
        invalid_page.binding_id = ManifestAuthorityBindingId::from_bytes([0; 32]);
        assert_eq!(
            validate_generated_manifest_authority_pages(&carrier, &[invalid_page], &[])
                .unwrap_err(),
            ManifestAuthorityShapeError::InvalidPage
        );

        let mut invalid_pagination = page;
        invalid_pagination.next_cursor = Some(operation.unsigned.governance_op_id);
        assert_eq!(
            validate_generated_manifest_authority_pages(&carrier, &[invalid_pagination], &[])
                .unwrap_err(),
            ManifestAuthorityShapeError::InvalidPagination
        );
    }

    #[test]
    fn splittable_nonterminal_authority_page_is_rejected() {
        let (mut manifest, operation, mut unsigned) = fixture();
        let account_id = manifest.id_body.account_id;
        let device_id = unsigned.signer_device_id;
        let child = authorize_operation(
            account_id,
            device_id,
            operation.unsigned.governance_op_id,
            1,
        );
        let mut chain = vec![operation, child.clone()];
        chain.sort_by_key(|operation| operation.unsigned.governance_op_id);

        manifest.id_body.governance_heads =
            BoundedVec::new(vec![child.unsigned.governance_op_id]).unwrap();
        manifest.manifest_id = derive_manifest_id(&manifest.id_body).unwrap();
        unsigned.commitment =
            ManifestAuthorityCommitment::from_manifest_and_envelopes(&manifest, &chain).unwrap();
        let carrier = ManifestAuthorityCarrier {
            version: WireVersion::new(),
            binding: binding(unsigned),
            inline_manifest_proof: None,
        };
        let first = ManifestAuthorityPage {
            version: WireVersion::new(),
            binding_id: carrier.binding.binding_id,
            commitment: carrier.binding.unsigned.commitment.clone(),
            page_index: 0,
            envelopes: ManifestAuthorityPageEnvelopes::new(vec![chain[0].clone()]).unwrap(),
            next_cursor: Some(chain[0].unsigned.governance_op_id),
            complete: false,
        };
        let final_page = ManifestAuthorityPage {
            version: WireVersion::new(),
            binding_id: carrier.binding.binding_id,
            commitment: carrier.binding.unsigned.commitment.clone(),
            page_index: 1,
            envelopes: ManifestAuthorityPageEnvelopes::new(vec![chain[1].clone()]).unwrap(),
            next_cursor: None,
            complete: true,
        };

        assert_eq!(
            assemble_manifest_authority_pages(&carrier, &[first, final_page]).unwrap_err(),
            ManifestAuthorityShapeError::InvalidPagination
        );
    }

    #[test]
    fn authority_page_sequence_above_cap_is_rejected() {
        let (_manifest, operation, unsigned) = fixture();
        let carrier = ManifestAuthorityCarrier {
            version: WireVersion::new(),
            binding: binding(unsigned),
            inline_manifest_proof: None,
        };
        let page = ManifestAuthorityPage {
            version: WireVersion::new(),
            binding_id: carrier.binding.binding_id,
            commitment: carrier.binding.unsigned.commitment.clone(),
            page_index: 0,
            envelopes: ManifestAuthorityPageEnvelopes::new(vec![operation]).unwrap(),
            next_cursor: None,
            complete: true,
        };
        let pages = vec![page; MAX_MANIFEST_AUTHORITY_PAGES + 1];

        assert_eq!(
            assemble_manifest_authority_pages(&carrier, &pages).unwrap_err(),
            ManifestAuthorityShapeError::InvalidPagination
        );
    }

    fn authorize_operation(
        account_id: AccountId,
        device_id: DeviceId,
        parent: GovernanceOpId,
        logical_height: u64,
    ) -> RootGovernanceEnvelope {
        let version = WireVersion::new();
        let payload = DeviceAuthorizedPayload {
            version,
            device_id,
            device_generation: 1,
            signing_public_key: Ed25519PublicKey::from_bytes([3; 32]),
            encryption_public_key: X25519PublicKey::from_bytes([4; 32]),
            iroh_endpoint_id: IrohEndpointId::from_bytes([6; 32]),
            mailbox_inbox_id: MailboxInboxId::from_bytes([5; 32]),
        };
        let id_body = GovernanceOpIdBody {
            version,
            account_id,
            parents: BoundedVec::new(vec![parent]).unwrap(),
            logical_height,
            action_kind: GovernanceActionKind::AUTHORIZE,
            action_schema_version: 1,
            action_payload: BoundedBytes::new(encode_canonical_body(&payload).unwrap()).unwrap(),
        };
        RootGovernanceEnvelope {
            version,
            unsigned: RootGovernanceUnsigned {
                version,
                governance_op_id: derive_governance_op_id(&id_body).unwrap(),
                id_body,
            },
            root_signature: Ed25519Signature::from_bytes([8; 64]),
        }
    }
}
