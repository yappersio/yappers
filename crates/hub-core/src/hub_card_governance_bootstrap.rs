//! Public, bounded governance bootstrap for Hub Cards without inline proofs.

use crate::codec::{CanonicalShapeError, canonical_body};
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{
    bounded::BoundedVec,
    codec::{CanonicalWireError, encode_canonical_body},
    governance::{GovernanceEnvelope, GovernanceRefs},
    hub_card::HubCard,
    ids::{
        AccountId, DeviceId, GovernanceOpId, HubCardGovernanceBootstrapAnchorId,
        HubCardGovernanceBootstrapEnvelopeDigest, HubCardGovernanceBootstrapEvidenceSetHash,
        HubCardGovernanceBootstrapPageId, HubCardGovernanceBootstrapRequestId, HubCardHash,
        IrohEndpointId, ManifestId,
    },
    limits::{
        HUB_CARD_NETWORK_BODY_BYTES, INLINE_HUB_CARD_BYTES, MANIFEST_PROOF_BYTES,
        MANIFEST_PROOF_OPERATIONS,
    },
    manifest::ManifestProofBytes,
    manifest_refresh::{
        MAX_MANIFEST_REFRESH_PAGE_ENVELOPES, MAX_MANIFEST_REFRESH_RECORDS,
        MAX_MANIFEST_REFRESH_SELECTED_BODY_BYTES,
    },
    wire::{
        Ed25519Signature, HubCardGovernanceBootstrapPurpose,
        HubCardGovernanceBootstrapRequestNonce, WireVersion,
    },
};

/// bound: history-pending:gov-checkpoint -- L6: root governance grows with every device add,
/// revoke and rotation for life; a ceiling far past real use only postpones the wall. The
/// governance checkpoint lane removes it.
pub const MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_OPERATIONS: usize = MAX_MANIFEST_REFRESH_RECORDS;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_ENVELOPES: usize =
    MAX_MANIFEST_REFRESH_PAGE_ENVELOPES;
/// bound: history-pending:gov-checkpoint -- L6: root governance grows with every device add,
/// revoke and rotation for life; a ceiling far past real use only postpones the wall. The
/// governance checkpoint lane removes it.
pub const MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_AGGREGATE_CLOSURE_BYTES: usize =
    crate::limits::GOVERNANCE_BYTES_CEILING;
/// bound: object -- the size of one item; nothing accumulates.
pub const MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_BODY_BYTES: usize =
    MAX_MANIFEST_REFRESH_SELECTED_BODY_BYTES;

pub type HubCardGovernanceBootstrapPageEnvelopes =
    BoundedVec<GovernanceEnvelope, MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_ENVELOPES>;
/// One assembled bootstrap closure's envelopes, bounded by its own operation cap.
pub type HubCardGovernanceBootstrapClosureEnvelopes =
    BoundedVec<GovernanceEnvelope, MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_OPERATIONS>;
pub type HubCardGovernanceBootstrapEvidenceEntries = BoundedVec<
    HubCardGovernanceBootstrapEvidenceEntry,
    MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_OPERATIONS,
>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubCardGovernanceBootstrapEvidenceEntry {
    pub version: WireVersion,
    pub governance_op_id: GovernanceOpId,
    pub envelope_digest: HubCardGovernanceBootstrapEnvelopeDigest,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubCardGovernanceBootstrapEvidenceSetHashBody {
    pub version: WireVersion,
    pub account_id: AccountId,
    pub entries: HubCardGovernanceBootstrapEvidenceEntries,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HubCardGovernanceBootstrapPath {
    Inline,
    PublicPages,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubCardGovernanceBootstrapRequestUnsigned {
    pub version: WireVersion,
    pub candidate_card_hash: HubCardHash,
    pub account_id: AccountId,
    pub card_rotation_epoch: u32,
    pub target_manifest_id: ManifestId,
    pub target_manifest_generation: u32,
    pub responder_device_id: DeviceId,
    pub responder_device_generation: u32,
    pub initiator_endpoint_id: IrohEndpointId,
    pub responder_endpoint_id: IrohEndpointId,
    pub purpose: HubCardGovernanceBootstrapPurpose,
    pub request_nonce: HubCardGovernanceBootstrapRequestNonce,
    pub limit: u16,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubCardGovernanceBootstrapRequest {
    pub version: WireVersion,
    pub request_id: HubCardGovernanceBootstrapRequestId,
    pub unsigned: HubCardGovernanceBootstrapRequestUnsigned,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubCardGovernanceBootstrapAnchorUnsigned {
    pub version: WireVersion,
    pub request_id: HubCardGovernanceBootstrapRequestId,
    pub candidate_card_hash: HubCardHash,
    pub account_id: AccountId,
    pub card_rotation_epoch: u32,
    pub target_manifest_id: ManifestId,
    pub target_manifest_generation: u32,
    pub target_governance_heads: GovernanceRefs,
    pub responder_device_id: DeviceId,
    pub responder_device_generation: u32,
    pub initiator_endpoint_id: IrohEndpointId,
    pub responder_endpoint_id: IrohEndpointId,
    pub purpose: HubCardGovernanceBootstrapPurpose,
    pub request_nonce: HubCardGovernanceBootstrapRequestNonce,
    pub limit: u16,
    pub evidence_set_hash: HubCardGovernanceBootstrapEvidenceSetHash,
    pub operation_count: u32,
    pub aggregate_closure_byte_count: u32,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubCardGovernanceBootstrapAnchor {
    pub version: WireVersion,
    pub anchor_id: HubCardGovernanceBootstrapAnchorId,
    pub unsigned: HubCardGovernanceBootstrapAnchorUnsigned,
    pub responder_signature: Ed25519Signature,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubCardGovernanceBootstrapPageUnsigned {
    pub version: WireVersion,
    pub request_id: HubCardGovernanceBootstrapRequestId,
    pub anchor_id: HubCardGovernanceBootstrapAnchorId,
    pub candidate_card_hash: HubCardHash,
    pub account_id: AccountId,
    pub card_rotation_epoch: u32,
    pub target_manifest_id: ManifestId,
    pub target_manifest_generation: u32,
    pub target_governance_heads: GovernanceRefs,
    pub responder_device_id: DeviceId,
    pub responder_device_generation: u32,
    pub initiator_endpoint_id: IrohEndpointId,
    pub responder_endpoint_id: IrohEndpointId,
    pub purpose: HubCardGovernanceBootstrapPurpose,
    pub request_nonce: HubCardGovernanceBootstrapRequestNonce,
    pub evidence_set_hash: HubCardGovernanceBootstrapEvidenceSetHash,
    pub operation_count: u32,
    pub aggregate_closure_byte_count: u32,
    pub page_index: u32,
    pub envelopes: HubCardGovernanceBootstrapPageEnvelopes,
    pub next_cursor: Option<GovernanceOpId>,
    pub complete: bool,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubCardGovernanceBootstrapPage {
    pub version: WireVersion,
    pub page_id: HubCardGovernanceBootstrapPageId,
    pub unsigned: HubCardGovernanceBootstrapPageUnsigned,
    pub responder_signature: Ed25519Signature,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssembledHubCardGovernanceBootstrap {
    pub anchor: HubCardGovernanceBootstrapAnchor,
    pub envelopes: HubCardGovernanceBootstrapClosureEnvelopes,
}

struct BootstrapBinding<'a> {
    candidate_card_hash: HubCardHash,
    account_id: AccountId,
    target_manifest_id: ManifestId,
    target_manifest_generation: u32,
    target_governance_heads: &'a GovernanceRefs,
    responder_device_id: DeviceId,
    responder_device_generation: u32,
    initiator_endpoint_id: IrohEndpointId,
    responder_endpoint_id: IrohEndpointId,
    purpose: HubCardGovernanceBootstrapPurpose,
    request_nonce: HubCardGovernanceBootstrapRequestNonce,
    evidence_set_hash: HubCardGovernanceBootstrapEvidenceSetHash,
    operation_count: u32,
    aggregate_closure_byte_count: u32,
}

impl<'a> From<&'a HubCardGovernanceBootstrapAnchorUnsigned> for BootstrapBinding<'a> {
    fn from(value: &'a HubCardGovernanceBootstrapAnchorUnsigned) -> Self {
        Self {
            candidate_card_hash: value.candidate_card_hash,
            account_id: value.account_id,
            target_manifest_id: value.target_manifest_id,
            target_manifest_generation: value.target_manifest_generation,
            target_governance_heads: &value.target_governance_heads,
            responder_device_id: value.responder_device_id,
            responder_device_generation: value.responder_device_generation,
            initiator_endpoint_id: value.initiator_endpoint_id,
            responder_endpoint_id: value.responder_endpoint_id,
            purpose: value.purpose,
            request_nonce: value.request_nonce,
            evidence_set_hash: value.evidence_set_hash,
            operation_count: value.operation_count,
            aggregate_closure_byte_count: value.aggregate_closure_byte_count,
        }
    }
}

impl<'a> From<&'a HubCardGovernanceBootstrapPageUnsigned> for BootstrapBinding<'a> {
    fn from(value: &'a HubCardGovernanceBootstrapPageUnsigned) -> Self {
        Self {
            candidate_card_hash: value.candidate_card_hash,
            account_id: value.account_id,
            target_manifest_id: value.target_manifest_id,
            target_manifest_generation: value.target_manifest_generation,
            target_governance_heads: &value.target_governance_heads,
            responder_device_id: value.responder_device_id,
            responder_device_generation: value.responder_device_generation,
            initiator_endpoint_id: value.initiator_endpoint_id,
            responder_endpoint_id: value.responder_endpoint_id,
            purpose: value.purpose,
            request_nonce: value.request_nonce,
            evidence_set_hash: value.evidence_set_hash,
            operation_count: value.operation_count,
            aggregate_closure_byte_count: value.aggregate_closure_byte_count,
        }
    }
}

pub fn hub_card_governance_bootstrap_path(
    operation_count: usize,
    inline_manifest_proof: Option<&ManifestProofBytes>,
    encoded_hub_card_bytes: usize,
) -> Result<HubCardGovernanceBootstrapPath, HubCardGovernanceBootstrapShapeError> {
    if operation_count == 0
        || operation_count > MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_OPERATIONS
        || encoded_hub_card_bytes == 0
        || encoded_hub_card_bytes > HUB_CARD_NETWORK_BODY_BYTES
    {
        return Err(HubCardGovernanceBootstrapShapeError::InvalidPolicy);
    }
    let inline_fits = operation_count <= MANIFEST_PROOF_OPERATIONS
        && encoded_hub_card_bytes <= INLINE_HUB_CARD_BYTES
        && inline_manifest_proof
            .is_some_and(|proof| !proof.is_empty() && proof.len() <= MANIFEST_PROOF_BYTES);
    if inline_fits {
        Ok(HubCardGovernanceBootstrapPath::Inline)
    } else {
        Ok(HubCardGovernanceBootstrapPath::PublicPages)
    }
}

impl HubCardGovernanceBootstrapEvidenceSetHashBody {
    pub fn validate_shape(&self) -> Result<(), HubCardGovernanceBootstrapShapeError> {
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
            return Err(HubCardGovernanceBootstrapShapeError::InvalidEvidenceSet);
        }
        Ok(())
    }
}

impl HubCardGovernanceBootstrapRequestUnsigned {
    pub fn validate_shape(&self) -> Result<(), HubCardGovernanceBootstrapShapeError> {
        if !self.purpose.is_known() {
            return Err(HubCardGovernanceBootstrapShapeError::UnknownPurpose(
                self.purpose.code(),
            ));
        }
        if all_zero(self.candidate_card_hash.as_bytes())
            || all_zero(self.account_id.as_bytes())
            || all_zero(self.target_manifest_id.as_bytes())
            || self.target_manifest_generation == 0
            || all_zero(self.responder_device_id.as_bytes())
            || self.responder_device_generation == 0
            || all_zero(self.initiator_endpoint_id.as_bytes())
            || all_zero(self.responder_endpoint_id.as_bytes())
            || self.initiator_endpoint_id == self.responder_endpoint_id
            || self.purpose != HubCardGovernanceBootstrapPurpose::HUB_CARD_IMPORT
            || all_zero(self.request_nonce.as_bytes())
            || !(1..=MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_ENVELOPES as u16).contains(&self.limit)
        {
            return Err(HubCardGovernanceBootstrapShapeError::InvalidRequest);
        }
        Ok(())
    }

    pub fn validate_for_card(
        &self,
        card: &HubCard,
    ) -> Result<(), HubCardGovernanceBootstrapShapeError> {
        self.validate_shape()?;
        card.validate_shape()
            .map_err(|_| HubCardGovernanceBootstrapShapeError::InvalidCard)?;
        let candidate = &card.unsigned;
        if candidate.inline_manifest_proof.is_some()
            || derive_hub_card_hash(card)
                .map_err(|_| HubCardGovernanceBootstrapShapeError::InvalidCard)?
                != self.candidate_card_hash
            || candidate.account_id != self.account_id
            || candidate.rotation_epoch != self.card_rotation_epoch
            || candidate.manifest_id != self.target_manifest_id
            || candidate.manifest_generation != self.target_manifest_generation
            || candidate.signer_device_id != self.responder_device_id
            || candidate.signer_device_generation != self.responder_device_generation
            || candidate.iroh_endpoint_id != self.responder_endpoint_id
        {
            return Err(HubCardGovernanceBootstrapShapeError::InvalidCard);
        }
        Ok(())
    }
}

impl HubCardGovernanceBootstrapRequest {
    pub fn validate_shape(&self) -> Result<(), HubCardGovernanceBootstrapShapeError> {
        self.unsigned.validate_shape()?;
        if derive_hub_card_governance_bootstrap_request_id(&self.unsigned)? != self.request_id {
            return Err(HubCardGovernanceBootstrapShapeError::IdentifierMismatch);
        }
        Ok(())
    }

    pub fn validate_for_card(
        &self,
        card: &HubCard,
    ) -> Result<(), HubCardGovernanceBootstrapShapeError> {
        self.validate_shape()?;
        self.unsigned.validate_for_card(card)
    }
}

impl HubCardGovernanceBootstrapAnchorUnsigned {
    pub fn validate_shape(&self) -> Result<(), HubCardGovernanceBootstrapShapeError> {
        if !self.purpose.is_known() {
            return Err(HubCardGovernanceBootstrapShapeError::UnknownPurpose(
                self.purpose.code(),
            ));
        }
        if all_zero(self.request_id.as_bytes())
            || !(1..=MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_ENVELOPES as u16).contains(&self.limit)
            || !valid_bootstrap_binding(self.into())
        {
            return Err(HubCardGovernanceBootstrapShapeError::InvalidAnchor);
        }
        Ok(())
    }

    pub fn validate_for_request(
        &self,
        request: &HubCardGovernanceBootstrapRequest,
    ) -> Result<(), HubCardGovernanceBootstrapShapeError> {
        request.validate_shape()?;
        self.validate_shape()?;
        let expected = &request.unsigned;
        if self.request_id != request.request_id
            || self.candidate_card_hash != expected.candidate_card_hash
            || self.account_id != expected.account_id
            || self.card_rotation_epoch != expected.card_rotation_epoch
            || self.target_manifest_id != expected.target_manifest_id
            || self.target_manifest_generation != expected.target_manifest_generation
            || self.responder_device_id != expected.responder_device_id
            || self.responder_device_generation != expected.responder_device_generation
            || self.initiator_endpoint_id != expected.initiator_endpoint_id
            || self.responder_endpoint_id != expected.responder_endpoint_id
            || self.purpose != expected.purpose
            || self.request_nonce != expected.request_nonce
            || self.limit != expected.limit
        {
            return Err(HubCardGovernanceBootstrapShapeError::BindingMismatch);
        }
        Ok(())
    }
}

impl HubCardGovernanceBootstrapAnchor {
    pub fn validate_shape(&self) -> Result<(), HubCardGovernanceBootstrapShapeError> {
        self.unsigned.validate_shape()?;
        if derive_hub_card_governance_bootstrap_anchor_id(&self.unsigned)? != self.anchor_id {
            return Err(HubCardGovernanceBootstrapShapeError::IdentifierMismatch);
        }
        Ok(())
    }

    pub fn validate_for_request(
        &self,
        request: &HubCardGovernanceBootstrapRequest,
    ) -> Result<(), HubCardGovernanceBootstrapShapeError> {
        self.validate_shape()?;
        self.unsigned.validate_for_request(request)
    }
}

impl HubCardGovernanceBootstrapPageUnsigned {
    pub fn validate_shape(&self) -> Result<(), HubCardGovernanceBootstrapShapeError> {
        if !self.purpose.is_known() {
            return Err(HubCardGovernanceBootstrapShapeError::UnknownPurpose(
                self.purpose.code(),
            ));
        }
        if all_zero(self.request_id.as_bytes())
            || all_zero(self.anchor_id.as_bytes())
            || !valid_bootstrap_binding(self.into())
            || !valid_envelopes(self.account_id, self.envelopes.as_slice())
        {
            return Err(HubCardGovernanceBootstrapShapeError::InvalidPage);
        }
        let last = self
            .envelopes
            .as_slice()
            .last()
            .map(|envelope| envelope.unsigned.governance_op_id);
        if (self.complete && self.next_cursor.is_some())
            || (!self.complete && self.next_cursor != last)
        {
            return Err(HubCardGovernanceBootstrapShapeError::InvalidPage);
        }
        Ok(())
    }

    pub fn validate_for_anchor(
        &self,
        anchor: &HubCardGovernanceBootstrapAnchor,
    ) -> Result<(), HubCardGovernanceBootstrapShapeError> {
        anchor.validate_shape()?;
        self.validate_shape()?;
        let expected = &anchor.unsigned;
        if self.request_id != expected.request_id
            || self.anchor_id != anchor.anchor_id
            || self.candidate_card_hash != expected.candidate_card_hash
            || self.account_id != expected.account_id
            || self.card_rotation_epoch != expected.card_rotation_epoch
            || self.target_manifest_id != expected.target_manifest_id
            || self.target_manifest_generation != expected.target_manifest_generation
            || self.target_governance_heads != expected.target_governance_heads
            || self.responder_device_id != expected.responder_device_id
            || self.responder_device_generation != expected.responder_device_generation
            || self.initiator_endpoint_id != expected.initiator_endpoint_id
            || self.responder_endpoint_id != expected.responder_endpoint_id
            || self.purpose != expected.purpose
            || self.request_nonce != expected.request_nonce
            || self.evidence_set_hash != expected.evidence_set_hash
            || self.operation_count != expected.operation_count
            || self.aggregate_closure_byte_count != expected.aggregate_closure_byte_count
            || self.envelopes.len() > usize::from(expected.limit)
        {
            return Err(HubCardGovernanceBootstrapShapeError::BindingMismatch);
        }
        Ok(())
    }
}

impl HubCardGovernanceBootstrapPage {
    pub fn validate_shape(&self) -> Result<(), HubCardGovernanceBootstrapShapeError> {
        self.unsigned.validate_shape()?;
        if derive_hub_card_governance_bootstrap_page_id(&self.unsigned)? != self.page_id {
            return Err(HubCardGovernanceBootstrapShapeError::IdentifierMismatch);
        }
        Ok(())
    }

    pub fn validate_for_anchor(
        &self,
        anchor: &HubCardGovernanceBootstrapAnchor,
    ) -> Result<(), HubCardGovernanceBootstrapShapeError> {
        self.validate_shape()?;
        self.unsigned.validate_for_anchor(anchor)
    }
}

pub fn assemble_hub_card_governance_bootstrap_pages(
    card: &HubCard,
    request: &HubCardGovernanceBootstrapRequest,
    anchor: &HubCardGovernanceBootstrapAnchor,
    pages: &[HubCardGovernanceBootstrapPage],
) -> Result<AssembledHubCardGovernanceBootstrap, HubCardGovernanceBootstrapShapeError> {
    request.validate_for_card(card)?;
    anchor.validate_for_request(request)?;
    if pages.is_empty() {
        return Err(HubCardGovernanceBootstrapShapeError::InvalidPagination);
    }
    let claimed_operation_count = anchor.unsigned.operation_count as usize;
    if pages.len() > claimed_operation_count {
        return Err(HubCardGovernanceBootstrapShapeError::InvalidPagination);
    }

    let mut envelopes = Vec::new();
    let mut aggregate_closure_byte_count = 0usize;
    for (index, page) in pages.iter().enumerate() {
        page.validate_for_anchor(anchor)?;
        encode_canonical_body(page)
            .map_err(|_| HubCardGovernanceBootstrapShapeError::InvalidPage)?;
        if page.unsigned.page_index
            != u32::try_from(index)
                .map_err(|_| HubCardGovernanceBootstrapShapeError::InvalidPagination)?
            || page.unsigned.complete != (index + 1 == pages.len())
        {
            return Err(HubCardGovernanceBootstrapShapeError::InvalidPagination);
        }
        if let (Some(previous), Some(next)) = (
            envelopes
                .last()
                .map(|value: &GovernanceEnvelope| value.unsigned.governance_op_id),
            page.unsigned
                .envelopes
                .as_slice()
                .first()
                .map(|value| value.unsigned.governance_op_id),
        ) && previous >= next
        {
            return Err(HubCardGovernanceBootstrapShapeError::InvalidPagination);
        }
        for envelope in page.unsigned.envelopes.as_slice() {
            let next_operation_count = envelopes
                .len()
                .checked_add(1)
                .ok_or(HubCardGovernanceBootstrapShapeError::InvalidClosure)?;
            if next_operation_count > claimed_operation_count
                || next_operation_count > MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_OPERATIONS
            {
                return Err(HubCardGovernanceBootstrapShapeError::InvalidClosure);
            }
            let encoded_envelope = encode_canonical_body(envelope)
                .map_err(|_| HubCardGovernanceBootstrapShapeError::InvalidClosure)?;
            let next_byte_count = aggregate_closure_byte_count
                .checked_add(encoded_envelope.len())
                .ok_or(HubCardGovernanceBootstrapShapeError::InvalidClosure)?;
            if next_byte_count > anchor.unsigned.aggregate_closure_byte_count as usize
                || next_byte_count > MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_AGGREGATE_CLOSURE_BYTES
            {
                return Err(HubCardGovernanceBootstrapShapeError::InvalidClosure);
            }
            envelopes.push(envelope.clone());
            aggregate_closure_byte_count = next_byte_count;
        }
    }

    if envelopes.len() != claimed_operation_count
        || aggregate_closure_byte_count != anchor.unsigned.aggregate_closure_byte_count as usize
    {
        return Err(HubCardGovernanceBootstrapShapeError::InvalidClosure);
    }
    validate_exact_ancestor_closure(
        anchor.unsigned.target_governance_heads.as_slice(),
        &envelopes,
    )?;
    if derive_closure_commitment(anchor.unsigned.account_id, &envelopes)?
        != anchor.unsigned.evidence_set_hash
    {
        return Err(HubCardGovernanceBootstrapShapeError::InvalidClosure);
    }
    let envelopes = HubCardGovernanceBootstrapClosureEnvelopes::new(envelopes)
        .map_err(|_| HubCardGovernanceBootstrapShapeError::InvalidClosure)?;
    Ok(AssembledHubCardGovernanceBootstrap {
        anchor: anchor.clone(),
        envelopes,
    })
}

pub fn derive_hub_card_hash(card: &HubCard) -> Result<HubCardHash, CanonicalWireError> {
    let bytes = encode_canonical_body(card)?;
    Ok(HubCardHash::from_bytes(blake3::derive_key(
        "hub.hub-card-hash.v1",
        &bytes,
    )))
}

pub fn derive_hub_card_governance_bootstrap_request_id(
    unsigned: &HubCardGovernanceBootstrapRequestUnsigned,
) -> Result<HubCardGovernanceBootstrapRequestId, HubCardGovernanceBootstrapShapeError> {
    let bytes = encode_canonical_body(unsigned)
        .map_err(|_| HubCardGovernanceBootstrapShapeError::InvalidRequest)?;
    Ok(HubCardGovernanceBootstrapRequestId::from_bytes(
        blake3::derive_key("hub.hub-card-governance-bootstrap-request-id.v1", &bytes),
    ))
}

pub fn derive_hub_card_governance_bootstrap_anchor_id(
    unsigned: &HubCardGovernanceBootstrapAnchorUnsigned,
) -> Result<HubCardGovernanceBootstrapAnchorId, HubCardGovernanceBootstrapShapeError> {
    let bytes = encode_canonical_body(unsigned)
        .map_err(|_| HubCardGovernanceBootstrapShapeError::InvalidAnchor)?;
    Ok(HubCardGovernanceBootstrapAnchorId::from_bytes(
        blake3::derive_key("hub.hub-card-governance-bootstrap-anchor-id.v1", &bytes),
    ))
}

pub fn derive_hub_card_governance_bootstrap_page_id(
    unsigned: &HubCardGovernanceBootstrapPageUnsigned,
) -> Result<HubCardGovernanceBootstrapPageId, HubCardGovernanceBootstrapShapeError> {
    let bytes = encode_canonical_body(unsigned)
        .map_err(|_| HubCardGovernanceBootstrapShapeError::InvalidPage)?;
    Ok(HubCardGovernanceBootstrapPageId::from_bytes(
        blake3::derive_key("hub.hub-card-governance-bootstrap-page-id.v1", &bytes),
    ))
}

pub fn derive_hub_card_governance_bootstrap_aggregate_closure_byte_count(
    envelopes: &[GovernanceEnvelope],
) -> Result<u32, HubCardGovernanceBootstrapShapeError> {
    let byte_count = envelopes.iter().try_fold(0usize, |total, envelope| {
        let bytes = encode_canonical_body(envelope)
            .map_err(|_| HubCardGovernanceBootstrapShapeError::InvalidClosure)?;
        total
            .checked_add(bytes.len())
            .ok_or(HubCardGovernanceBootstrapShapeError::InvalidClosure)
    })?;
    if byte_count == 0 || byte_count > MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_AGGREGATE_CLOSURE_BYTES {
        return Err(HubCardGovernanceBootstrapShapeError::InvalidClosure);
    }
    u32::try_from(byte_count).map_err(|_| HubCardGovernanceBootstrapShapeError::InvalidClosure)
}

pub fn derive_hub_card_governance_bootstrap_evidence_set_hash(
    account_id: AccountId,
    envelopes: &[GovernanceEnvelope],
) -> Result<HubCardGovernanceBootstrapEvidenceSetHash, HubCardGovernanceBootstrapShapeError> {
    derive_closure_commitment(account_id, envelopes)
}

fn derive_closure_commitment(
    account_id: AccountId,
    envelopes: &[GovernanceEnvelope],
) -> Result<HubCardGovernanceBootstrapEvidenceSetHash, HubCardGovernanceBootstrapShapeError> {
    if !valid_envelopes(account_id, envelopes) {
        return Err(HubCardGovernanceBootstrapShapeError::InvalidEvidenceSet);
    }
    let entries = envelopes
        .iter()
        .map(|envelope| {
            Ok(HubCardGovernanceBootstrapEvidenceEntry {
                version: WireVersion::new(),
                governance_op_id: envelope.unsigned.governance_op_id,
                envelope_digest: derive_hub_card_governance_bootstrap_envelope_digest(envelope)?,
            })
        })
        .collect::<Result<Vec<_>, HubCardGovernanceBootstrapShapeError>>()?;
    let evidence = HubCardGovernanceBootstrapEvidenceSetHashBody {
        version: WireVersion::new(),
        account_id,
        entries: HubCardGovernanceBootstrapEvidenceEntries::new(entries)
            .map_err(|_| HubCardGovernanceBootstrapShapeError::InvalidEvidenceSet)?,
    };
    evidence.validate_shape()?;
    let bytes = encode_canonical_body(&evidence)
        .map_err(|_| HubCardGovernanceBootstrapShapeError::InvalidEvidenceSet)?;
    Ok(HubCardGovernanceBootstrapEvidenceSetHash::from_bytes(
        blake3::derive_key("hub.hub-card-governance-bootstrap-evidence-set.v1", &bytes),
    ))
}

pub fn derive_hub_card_governance_bootstrap_envelope_digest(
    envelope: &GovernanceEnvelope,
) -> Result<HubCardGovernanceBootstrapEnvelopeDigest, HubCardGovernanceBootstrapShapeError> {
    envelope
        .validate_integrity()
        .map_err(|_| HubCardGovernanceBootstrapShapeError::InvalidEvidenceSet)?;
    let bytes = encode_canonical_body(envelope)
        .map_err(|_| HubCardGovernanceBootstrapShapeError::InvalidEvidenceSet)?;
    Ok(HubCardGovernanceBootstrapEnvelopeDigest::from_bytes(
        blake3::derive_key(
            "hub.hub-card-governance-bootstrap-envelope-digest.v1",
            &bytes,
        ),
    ))
}

fn valid_bootstrap_binding(binding: BootstrapBinding<'_>) -> bool {
    !all_zero(binding.candidate_card_hash.as_bytes())
        && !all_zero(binding.account_id.as_bytes())
        && !all_zero(binding.target_manifest_id.as_bytes())
        && binding.target_manifest_generation != 0
        && valid_heads(binding.target_governance_heads.as_slice())
        && !all_zero(binding.responder_device_id.as_bytes())
        && binding.responder_device_generation != 0
        && !all_zero(binding.initiator_endpoint_id.as_bytes())
        && !all_zero(binding.responder_endpoint_id.as_bytes())
        && binding.initiator_endpoint_id != binding.responder_endpoint_id
        && binding.purpose == HubCardGovernanceBootstrapPurpose::HUB_CARD_IMPORT
        && !all_zero(binding.request_nonce.as_bytes())
        && !all_zero(binding.evidence_set_hash.as_bytes())
        && (1..=MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_OPERATIONS as u32)
            .contains(&binding.operation_count)
        && (1..=MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_AGGREGATE_CLOSURE_BYTES as u32)
            .contains(&binding.aggregate_closure_byte_count)
}

fn valid_heads(heads: &[GovernanceOpId]) -> bool {
    !heads.is_empty()
        && !heads.iter().any(|head| all_zero(head.as_bytes()))
        && heads.windows(2).all(|pair| pair[0] < pair[1])
}

fn valid_envelopes(account_id: AccountId, envelopes: &[GovernanceEnvelope]) -> bool {
    !envelopes.is_empty()
        && envelopes
            .windows(2)
            .all(|pair| pair[0].unsigned.governance_op_id < pair[1].unsigned.governance_op_id)
        && envelopes.iter().all(|envelope| {
            envelope.unsigned.id_body.account_id == account_id
                && envelope.validate_integrity().is_ok()
        })
}

fn validate_exact_ancestor_closure(
    target_heads: &[GovernanceOpId],
    envelopes: &[GovernanceEnvelope],
) -> Result<(), HubCardGovernanceBootstrapShapeError> {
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
            .ok_or(HubCardGovernanceBootstrapShapeError::InvalidClosure)?;
        pending.extend(
            envelope
                .closure_parents(|parent| by_id.contains_key(parent))
                .iter()
                .copied(),
        );
    }
    if reachable.len() != envelopes.len() {
        return Err(HubCardGovernanceBootstrapShapeError::InvalidClosure);
    }
    Ok(())
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

fn hub_card_bootstrap_shape_error(
    reason: &'static str,
    error: HubCardGovernanceBootstrapShapeError,
) -> CanonicalShapeError {
    match error {
        HubCardGovernanceBootstrapShapeError::UnknownPurpose(code) => {
            CanonicalShapeError::unknown(code)
        }
        _ => CanonicalShapeError::new(reason),
    }
}

canonical_body!(
    HubCardGovernanceBootstrapEvidenceSetHashBody,
    "hub-card-governance-bootstrap-evidence-set-hash-body-v1",
    7 * 1024 * 1024,
    HubCardGovernanceBootstrapEvidenceSetHashBody::validate_shape
);
canonical_body!(
    HubCardGovernanceBootstrapRequestUnsigned,
    "hub-card-governance-bootstrap-request-unsigned-v1",
    64 * 1024,
    HubCardGovernanceBootstrapRequestUnsigned::validate_shape
    => |error| hub_card_bootstrap_shape_error(
        "invalid hub-card-governance-bootstrap-request-unsigned-v1",
        error
    );
    ext = crate::limits::SMALL_EXTENSION_BYTES
);
canonical_body!(
    HubCardGovernanceBootstrapRequest,
    "hub-card-governance-bootstrap-request-v1",
    64 * 1024,
    HubCardGovernanceBootstrapRequest::validate_shape
    => |error| hub_card_bootstrap_shape_error(
        "invalid hub-card-governance-bootstrap-request-v1",
        error
    );
    nested = |value: &HubCardGovernanceBootstrapRequest| crate::codec::validate_nested_body(&value.unsigned)
);
canonical_body!(
    HubCardGovernanceBootstrapAnchorUnsigned,
    "hub-card-governance-bootstrap-anchor-unsigned-v1",
    64 * 1024,
    HubCardGovernanceBootstrapAnchorUnsigned::validate_shape
    => |error| hub_card_bootstrap_shape_error(
        "invalid hub-card-governance-bootstrap-anchor-unsigned-v1",
        error
    );
    ext = crate::limits::SMALL_EXTENSION_BYTES
);
canonical_body!(
    HubCardGovernanceBootstrapAnchor,
    "hub-card-governance-bootstrap-anchor-v1",
    64 * 1024,
    HubCardGovernanceBootstrapAnchor::validate_shape
    => |error| hub_card_bootstrap_shape_error(
        "invalid hub-card-governance-bootstrap-anchor-v1",
        error
    );
    nested = |value: &HubCardGovernanceBootstrapAnchor| crate::codec::validate_nested_body(&value.unsigned)
);
canonical_body!(
    HubCardGovernanceBootstrapPageUnsigned,
    "hub-card-governance-bootstrap-page-unsigned-v1",
    MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_BODY_BYTES,
    HubCardGovernanceBootstrapPageUnsigned::validate_shape
    => |error| hub_card_bootstrap_shape_error(
        "invalid hub-card-governance-bootstrap-page-unsigned-v1",
        error
    );
    ext = crate::limits::SMALL_EXTENSION_BYTES;
    nested = |value: &HubCardGovernanceBootstrapPageUnsigned| {
for nested_0 in value.envelopes.as_slice() {
crate::codec::validate_nested_body(nested_0)?;
}
Ok(())
}
);
canonical_body!(
    HubCardGovernanceBootstrapPage,
    "hub-card-governance-bootstrap-page-v1",
    MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_BODY_BYTES,
    HubCardGovernanceBootstrapPage::validate_shape
    => |error| hub_card_bootstrap_shape_error(
        "invalid hub-card-governance-bootstrap-page-v1",
        error
    );
    nested = |value: &HubCardGovernanceBootstrapPage| crate::codec::validate_nested_body(&value.unsigned)
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum HubCardGovernanceBootstrapShapeError {
    #[error("Hub Card governance bootstrap policy is invalid")]
    InvalidPolicy,
    #[error("Hub Card governance bootstrap request is invalid")]
    InvalidRequest,
    #[error("Hub Card governance bootstrap purpose {0} is unknown to this build")]
    UnknownPurpose(u16),
    #[error("Hub Card governance bootstrap anchor is invalid")]
    InvalidAnchor,
    #[error("Hub Card governance bootstrap page is invalid")]
    InvalidPage,
    #[error("Hub Card candidate is invalid or does not match request selectors")]
    InvalidCard,
    #[error("Hub Card governance bootstrap derived identifier mismatches its body")]
    IdentifierMismatch,
    #[error("Hub Card governance bootstrap request, anchor, or page binding mismatches")]
    BindingMismatch,
    #[error("Hub Card governance bootstrap page sequence is incomplete or out of order")]
    InvalidPagination,
    #[error("Hub Card governance bootstrap closure is incomplete or mismatches its commitment")]
    InvalidClosure,
    #[error("Hub Card governance bootstrap evidence set is invalid")]
    InvalidEvidenceSet,
}
