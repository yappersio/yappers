//! Signed, bounded same-account governance ancestor paging for pairing bootstrap.

use crate::codec::canonical_body;
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{
    bounded::BoundedVec,
    codec::encode_canonical_body,
    governance::GovernanceEnvelope,
    ids::{
        AccountGovernanceClosureId, AccountGovernanceEnvelopeDigest,
        AccountGovernanceEvidenceSetHash, AccountGovernancePageId, AccountGovernanceRequestId,
        AccountId, DeviceId, GovernanceOpId, IrohEndpointId, ManifestId,
    },
    limits::GOVERNANCE_HEADS_PARENTS,
    pairing_bootstrap::PairingBootstrapHash,
    wire::{AccountGovernanceRequestNonce, Ed25519Signature, WireVersion},
};

/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_ACCOUNT_GOVERNANCE_TARGET_HEADS: usize = GOVERNANCE_HEADS_PARENTS;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_ACCOUNT_GOVERNANCE_PAGE_ENVELOPES: usize = 512;
/// bound: history-pending:gov-checkpoint -- L6: root governance grows with every device add,
/// revoke and rotation for life; a ceiling far past real use only postpones the wall. The
/// governance checkpoint lane removes it.
pub const MAX_ACCOUNT_GOVERNANCE_EVIDENCE_RECORDS: usize =
    crate::limits::GOVERNANCE_OPERATIONS_CEILING;
/// bound: object -- the size of one item; nothing accumulates.
pub const MAX_ACCOUNT_GOVERNANCE_SELECTED_BODY_BYTES: usize = 262_000;
/// Compact signed digest evidence carried once for an authority closure.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const MAX_ACCOUNT_GOVERNANCE_COMPACT_EVIDENCE_BODY_BYTES: usize = 7 * 1024 * 1024;
/// Aggregate standalone canonical governance-envelope bytes in one closure.
///
/// bound: history-pending:gov-checkpoint -- L6: root governance grows with every device add,
/// revoke and rotation for life; a ceiling far past real use only postpones the wall. The
/// governance checkpoint lane removes it.
pub const MAX_ACCOUNT_GOVERNANCE_CLOSURE_BYTES: usize = crate::limits::GOVERNANCE_BYTES_CEILING;
/// Conservative cap for repeated closure and request metadata in one encoded page.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const MAX_ACCOUNT_GOVERNANCE_PAGE_METADATA_BYTES: usize = 128 * 1024;
/// Reserve for canonical collection framing changing when one envelope is appended.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const MAX_ACCOUNT_GOVERNANCE_DENSE_APPEND_OVERHEAD_BYTES: usize = 1024;
const MIN_ACCOUNT_GOVERNANCE_DENSE_PAGE_ENVELOPE_BYTES: usize =
    MAX_ACCOUNT_GOVERNANCE_SELECTED_BODY_BYTES
        - MAX_ACCOUNT_GOVERNANCE_PAGE_METADATA_BYTES
        - MAX_ACCOUNT_GOVERNANCE_DENSE_APPEND_OVERHEAD_BYTES;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
const MAX_ACCOUNT_GOVERNANCE_RECORD_DENSE_PAGES: usize =
    MAX_ACCOUNT_GOVERNANCE_EVIDENCE_RECORDS.div_ceil(MAX_ACCOUNT_GOVERNANCE_PAGE_ENVELOPES);
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
const MAX_ACCOUNT_GOVERNANCE_BYTE_DENSE_PAGES: usize = (2 * MAX_ACCOUNT_GOVERNANCE_CLOSURE_BYTES)
    .div_ceil(MIN_ACCOUNT_GOVERNANCE_DENSE_PAGE_ENVELOPE_BYTES);
/// Every nonterminal page is record-full or cannot fit its successor's first envelope.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_ACCOUNT_GOVERNANCE_PAGE_TRANSFER_PAGES: usize =
    MAX_ACCOUNT_GOVERNANCE_RECORD_DENSE_PAGES + MAX_ACCOUNT_GOVERNANCE_BYTE_DENSE_PAGES + 1;
/// Closure bytes plus worst-case bounded metadata for every dense page.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const MAX_ACCOUNT_GOVERNANCE_PAGE_TRANSFER_BYTES: usize = MAX_ACCOUNT_GOVERNANCE_CLOSURE_BYTES
    + MAX_ACCOUNT_GOVERNANCE_PAGE_TRANSFER_PAGES * MAX_ACCOUNT_GOVERNANCE_PAGE_METADATA_BYTES;

pub type AccountGovernanceTargetHeads =
    BoundedVec<GovernanceOpId, MAX_ACCOUNT_GOVERNANCE_TARGET_HEADS>;
pub type AccountGovernancePageEnvelopes =
    BoundedVec<GovernanceEnvelope, MAX_ACCOUNT_GOVERNANCE_PAGE_ENVELOPES>;
pub type AccountGovernanceEvidenceEntries =
    BoundedVec<AccountGovernanceEvidenceEntry, MAX_ACCOUNT_GOVERNANCE_EVIDENCE_RECORDS>;
/// One assembled closure's envelopes, bounded by its own record evidence cap.
pub type AccountGovernanceClosureEnvelopes =
    BoundedVec<GovernanceEnvelope, MAX_ACCOUNT_GOVERNANCE_EVIDENCE_RECORDS>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountGovernanceRequestUnsigned {
    pub version: WireVersion,
    pub account_id: AccountId,
    pub target_manifest_id: ManifestId,
    pub target_heads: AccountGovernanceTargetHeads,
    pub bootstrap_hash: PairingBootstrapHash,
    pub requester_device_id: DeviceId,
    pub requester_device_generation: u32,
    pub requester_manifest_id: ManifestId,
    pub initiator_endpoint_id: IrohEndpointId,
    pub responder_endpoint_id: IrohEndpointId,
    pub request_nonce: AccountGovernanceRequestNonce,
    pub limit: u16,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountGovernanceRequest {
    pub version: WireVersion,
    pub request_id: AccountGovernanceRequestId,
    pub unsigned: AccountGovernanceRequestUnsigned,
    pub requester_signature: Ed25519Signature,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountGovernanceEvidenceEntry {
    pub version: WireVersion,
    pub governance_op_id: GovernanceOpId,
    pub envelope_digest: AccountGovernanceEnvelopeDigest,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountGovernanceEvidenceSetBody {
    pub version: WireVersion,
    pub account_id: AccountId,
    pub entries: AccountGovernanceEvidenceEntries,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountGovernanceClosureBody {
    pub version: WireVersion,
    pub account_id: AccountId,
    pub target_manifest_id: ManifestId,
    pub target_heads: AccountGovernanceTargetHeads,
    pub bootstrap_hash: PairingBootstrapHash,
    pub evidence_set_hash: AccountGovernanceEvidenceSetHash,
    pub evidence_count: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountGovernancePageUnsigned {
    pub version: WireVersion,
    pub request_id: AccountGovernanceRequestId,
    pub request_nonce: AccountGovernanceRequestNonce,
    pub account_id: AccountId,
    pub target_manifest_id: ManifestId,
    pub target_heads: AccountGovernanceTargetHeads,
    pub bootstrap_hash: PairingBootstrapHash,
    pub responder_device_id: DeviceId,
    pub responder_device_generation: u32,
    pub responder_manifest_id: ManifestId,
    pub initiator_endpoint_id: IrohEndpointId,
    pub responder_endpoint_id: IrohEndpointId,
    pub closure: AccountGovernanceClosureBody,
    pub closure_id: AccountGovernanceClosureId,
    pub page_index: u32,
    pub envelopes: AccountGovernancePageEnvelopes,
    pub next_cursor: Option<GovernanceOpId>,
    pub complete: bool,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountGovernancePage {
    pub version: WireVersion,
    pub page_id: AccountGovernancePageId,
    pub unsigned: AccountGovernancePageUnsigned,
    pub responder_signature: Ed25519Signature,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssembledAccountGovernanceClosure {
    pub closure: AccountGovernanceClosureBody,
    pub envelopes: AccountGovernanceClosureEnvelopes,
}

impl AccountGovernanceRequestUnsigned {
    pub fn validate_shape(&self) -> Result<(), AccountGovernanceShapeError> {
        if self.requester_device_generation == 0
            || !(1..=512).contains(&self.limit)
            || self.request_nonce.as_bytes() == &[0; 32]
            || all_zero(self.account_id.as_bytes())
            || all_zero(self.target_manifest_id.as_bytes())
            || all_zero(self.bootstrap_hash.as_bytes())
            || all_zero(self.requester_device_id.as_bytes())
            || self.requester_manifest_id != self.target_manifest_id
            || all_zero(self.initiator_endpoint_id.as_bytes())
            || all_zero(self.responder_endpoint_id.as_bytes())
            || self.initiator_endpoint_id == self.responder_endpoint_id
        {
            return Err(AccountGovernanceShapeError::InvalidRequest);
        }
        validate_heads(self.target_heads.as_slice())
    }
}

impl AccountGovernanceRequest {
    pub fn validate_shape(&self) -> Result<(), AccountGovernanceShapeError> {
        self.unsigned.validate_shape()?;
        if derive_account_governance_request_id(&self.unsigned)? != self.request_id {
            return Err(AccountGovernanceShapeError::IdentifierMismatch);
        }
        Ok(())
    }
}

impl AccountGovernanceEvidenceEntry {
    pub fn from_envelope(
        envelope: &GovernanceEnvelope,
    ) -> Result<Self, AccountGovernanceShapeError> {
        envelope
            .validate_integrity()
            .map_err(|_| AccountGovernanceShapeError::InvalidEnvelopes)?;
        Ok(Self {
            version: WireVersion::new(),
            governance_op_id: envelope.unsigned.governance_op_id,
            envelope_digest: derive_account_governance_envelope_digest(envelope)?,
        })
    }
}

impl AccountGovernanceEvidenceSetBody {
    pub fn validate_shape(&self) -> Result<(), AccountGovernanceShapeError> {
        if self.entries.is_empty()
            || all_zero(self.account_id.as_bytes())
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
            return Err(AccountGovernanceShapeError::InvalidEvidenceSet);
        }
        Ok(())
    }

    pub fn from_envelopes(
        account_id: AccountId,
        envelopes: &[GovernanceEnvelope],
    ) -> Result<Self, AccountGovernanceShapeError> {
        validate_envelopes(account_id, envelopes)?;
        let entries = envelopes
            .iter()
            .map(AccountGovernanceEvidenceEntry::from_envelope)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            version: WireVersion::new(),
            account_id,
            entries: AccountGovernanceEvidenceEntries::new(entries)
                .map_err(|_| AccountGovernanceShapeError::InvalidEvidenceSet)?,
        })
    }
}

impl AccountGovernanceClosureBody {
    pub fn validate_shape(&self) -> Result<(), AccountGovernanceShapeError> {
        validate_heads(self.target_heads.as_slice())?;
        if self.evidence_count == 0
            || self.evidence_count as usize > MAX_ACCOUNT_GOVERNANCE_EVIDENCE_RECORDS
            || all_zero(self.account_id.as_bytes())
            || all_zero(self.target_manifest_id.as_bytes())
            || all_zero(self.bootstrap_hash.as_bytes())
            || all_zero(self.evidence_set_hash.as_bytes())
        {
            return Err(AccountGovernanceShapeError::InvalidClosure);
        }
        Ok(())
    }

    pub fn from_evidence(
        account_id: AccountId,
        target_manifest_id: ManifestId,
        target_heads: AccountGovernanceTargetHeads,
        bootstrap_hash: PairingBootstrapHash,
        evidence: &AccountGovernanceEvidenceSetBody,
    ) -> Result<Self, AccountGovernanceShapeError> {
        evidence.validate_shape()?;
        if evidence.account_id != account_id
            || target_heads.as_slice().iter().any(|head| {
                !evidence
                    .entries
                    .as_slice()
                    .iter()
                    .any(|entry| entry.governance_op_id == *head)
            })
        {
            return Err(AccountGovernanceShapeError::EvidenceMismatch);
        }
        let body = Self {
            version: WireVersion::new(),
            account_id,
            target_manifest_id,
            target_heads,
            bootstrap_hash,
            evidence_set_hash: derive_account_governance_evidence_set_hash(evidence)?,
            evidence_count: u32::try_from(evidence.entries.len())
                .map_err(|_| AccountGovernanceShapeError::InvalidClosure)?,
        };
        body.validate_shape()?;
        Ok(body)
    }

    pub fn validate_evidence(
        &self,
        evidence: &AccountGovernanceEvidenceSetBody,
    ) -> Result<(), AccountGovernanceShapeError> {
        self.validate_shape()?;
        evidence.validate_shape()?;
        if self.evidence_count as usize != evidence.entries.len()
            || self.account_id != evidence.account_id
            || self.target_heads.as_slice().iter().any(|head| {
                !evidence
                    .entries
                    .as_slice()
                    .iter()
                    .any(|entry| entry.governance_op_id == *head)
            })
            || self.evidence_set_hash != derive_account_governance_evidence_set_hash(evidence)?
        {
            return Err(AccountGovernanceShapeError::EvidenceMismatch);
        }
        Ok(())
    }
}

impl AccountGovernancePageUnsigned {
    pub fn validate_shape(&self) -> Result<(), AccountGovernanceShapeError> {
        if self.responder_device_generation == 0
            || all_zero(self.request_id.as_bytes())
            || all_zero(self.request_nonce.as_bytes())
            || all_zero(self.responder_device_id.as_bytes())
            || all_zero(self.responder_manifest_id.as_bytes())
            || all_zero(self.initiator_endpoint_id.as_bytes())
            || all_zero(self.responder_endpoint_id.as_bytes())
            || self.initiator_endpoint_id == self.responder_endpoint_id
        {
            return Err(AccountGovernanceShapeError::InvalidPage);
        }
        validate_heads(self.target_heads.as_slice())?;
        self.closure.validate_shape()?;
        if self.account_id != self.closure.account_id
            || self.target_manifest_id != self.closure.target_manifest_id
            || self.target_heads != self.closure.target_heads
            || self.bootstrap_hash != self.closure.bootstrap_hash
            || derive_account_governance_closure_id(&self.closure)? != self.closure_id
        {
            return Err(AccountGovernanceShapeError::AuthorityMismatch);
        }
        validate_envelopes(self.account_id, self.envelopes.as_slice())?;
        let last = self
            .envelopes
            .as_slice()
            .last()
            .map(|envelope| envelope.unsigned.governance_op_id);
        if (self.complete && self.next_cursor.is_some())
            || (!self.complete && self.next_cursor != last)
        {
            return Err(AccountGovernanceShapeError::InvalidCursor);
        }
        Ok(())
    }

    pub fn validate_for_request(
        &self,
        request: &AccountGovernanceRequest,
    ) -> Result<(), AccountGovernanceShapeError> {
        request.validate_shape()?;
        self.validate_shape()?;
        let expected = &request.unsigned;
        if self.request_id != request.request_id
            || self.request_nonce != expected.request_nonce
            || self.account_id != expected.account_id
            || self.target_manifest_id != expected.target_manifest_id
            || self.target_heads != expected.target_heads
            || self.bootstrap_hash != expected.bootstrap_hash
            || self.initiator_endpoint_id != expected.initiator_endpoint_id
            || self.responder_endpoint_id != expected.responder_endpoint_id
            || self.envelopes.len() > usize::from(expected.limit)
        {
            return Err(AccountGovernanceShapeError::RequestMismatch);
        }
        Ok(())
    }
}

impl AccountGovernancePage {
    pub fn validate_shape(&self) -> Result<(), AccountGovernanceShapeError> {
        self.unsigned.validate_shape()?;
        if derive_account_governance_page_id(&self.unsigned)? != self.page_id {
            return Err(AccountGovernanceShapeError::IdentifierMismatch);
        }
        Ok(())
    }

    pub fn validate_for_request(
        &self,
        request: &AccountGovernanceRequest,
    ) -> Result<(), AccountGovernanceShapeError> {
        self.validate_shape()?;
        self.unsigned.validate_for_request(request)
    }
}

pub fn assemble_account_governance_pages(
    request: &AccountGovernanceRequest,
    pages: &[AccountGovernancePage],
) -> Result<AssembledAccountGovernanceClosure, AccountGovernanceShapeError> {
    request.validate_shape()?;
    if pages.len() > MAX_ACCOUNT_GOVERNANCE_PAGE_TRANSFER_PAGES {
        return Err(AccountGovernanceShapeError::PageTransferExceeded);
    }
    let first = pages
        .first()
        .ok_or(AccountGovernanceShapeError::IncompleteSequence)?;
    let closure = first.unsigned.closure.clone();
    let responder = (
        first.unsigned.responder_device_id,
        first.unsigned.responder_device_generation,
        first.unsigned.responder_manifest_id,
    );
    let mut envelopes = Vec::new();
    let mut closure_bytes = 0;
    let mut page_transfer_bytes = 0;
    for (index, page) in pages.iter().enumerate() {
        page.validate_for_request(request)?;
        let encoded_len = encode_canonical_body(page)
            .map_err(|_| AccountGovernanceShapeError::InvalidPage)?
            .len();
        let page_envelope_bytes =
            encoded_account_governance_envelopes_len(page.unsigned.envelopes.as_slice())?;
        encoded_len
            .checked_sub(page_envelope_bytes)
            .filter(|bytes| *bytes <= MAX_ACCOUNT_GOVERNANCE_PAGE_METADATA_BYTES)
            .ok_or(AccountGovernanceShapeError::PageTransferExceeded)?;
        page_transfer_bytes =
            checked_account_governance_page_transfer_bytes(page_transfer_bytes, encoded_len)
                .ok_or(AccountGovernanceShapeError::PageTransferExceeded)?;
        if page.unsigned.page_index
            != u32::try_from(index).map_err(|_| AccountGovernanceShapeError::IncompleteSequence)?
            || page.unsigned.closure != closure
            || (
                page.unsigned.responder_device_id,
                page.unsigned.responder_device_generation,
                page.unsigned.responder_manifest_id,
            ) != responder
            || page.unsigned.complete != (index + 1 == pages.len())
        {
            return Err(AccountGovernanceShapeError::IncompleteSequence);
        }
        if !page.unsigned.complete
            && account_governance_page_accepts_next_envelope(
                page,
                pages[index + 1]
                    .unsigned
                    .envelopes
                    .as_slice()
                    .first()
                    .expect("nonterminal governance page has a following page"),
            )
        {
            return Err(AccountGovernanceShapeError::SparsePage);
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
            return Err(AccountGovernanceShapeError::IncompleteSequence);
        }
        closure_bytes =
            checked_account_governance_closure_bytes(closure_bytes, page_envelope_bytes)
                .ok_or(AccountGovernanceShapeError::ClosureBytesExceeded)?;
        envelopes.extend(page.unsigned.envelopes.as_slice().iter().cloned());
        if envelopes.len() > MAX_ACCOUNT_GOVERNANCE_EVIDENCE_RECORDS {
            return Err(AccountGovernanceShapeError::InvalidEvidenceSet);
        }
    }
    let evidence =
        AccountGovernanceEvidenceSetBody::from_envelopes(request.unsigned.account_id, &envelopes)?;
    closure.validate_evidence(&evidence)?;
    validate_exact_ancestor_closure(closure.target_heads.as_slice(), &envelopes)?;
    let envelopes = AccountGovernanceClosureEnvelopes::new(envelopes)
        .map_err(|_| AccountGovernanceShapeError::InvalidEvidenceSet)?;
    Ok(AssembledAccountGovernanceClosure { closure, envelopes })
}

pub fn account_governance_closure_byte_count(
    account_id: AccountId,
    envelopes: &[GovernanceEnvelope],
) -> Result<usize, AccountGovernanceShapeError> {
    validate_envelopes(account_id, envelopes)?;
    let encoded_bytes = encoded_account_governance_envelopes_len(envelopes)?;
    checked_account_governance_closure_bytes(0, encoded_bytes)
        .ok_or(AccountGovernanceShapeError::ClosureBytesExceeded)
}

#[must_use]
pub fn checked_account_governance_closure_bytes(current: usize, next: usize) -> Option<usize> {
    current
        .checked_add(next)
        .filter(|total| *total <= MAX_ACCOUNT_GOVERNANCE_CLOSURE_BYTES)
}

#[must_use]
pub fn checked_account_governance_page_transfer_bytes(
    current: usize,
    next: usize,
) -> Option<usize> {
    current
        .checked_add(next)
        .filter(|total| *total <= MAX_ACCOUNT_GOVERNANCE_PAGE_TRANSFER_BYTES)
}

fn encoded_account_governance_envelopes_len(
    envelopes: &[GovernanceEnvelope],
) -> Result<usize, AccountGovernanceShapeError> {
    envelopes.iter().try_fold(0usize, |total, envelope| {
        let encoded_len = encode_canonical_body(envelope)
            .map_err(|_| AccountGovernanceShapeError::InvalidEnvelopes)?
            .len();
        total
            .checked_add(encoded_len)
            .ok_or(AccountGovernanceShapeError::ClosureBytesExceeded)
    })
}

fn account_governance_page_accepts_next_envelope(
    page: &AccountGovernancePage,
    next_envelope: &GovernanceEnvelope,
) -> bool {
    if page.unsigned.envelopes.len() == MAX_ACCOUNT_GOVERNANCE_PAGE_ENVELOPES {
        return false;
    }
    let mut envelopes = page.unsigned.envelopes.clone().into_inner();
    envelopes.push(next_envelope.clone());
    let Ok(envelopes) = AccountGovernancePageEnvelopes::new(envelopes) else {
        return false;
    };
    let mut candidate = page.clone();
    candidate.unsigned.envelopes = envelopes;
    candidate.unsigned.next_cursor = Some(next_envelope.unsigned.governance_op_id);
    let Ok(page_id) = derive_account_governance_page_id(&candidate.unsigned) else {
        return false;
    };
    candidate.page_id = page_id;
    encode_canonical_body(&candidate).is_ok()
}

fn validate_exact_ancestor_closure(
    target_heads: &[GovernanceOpId],
    envelopes: &[GovernanceEnvelope],
) -> Result<(), AccountGovernanceShapeError> {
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
            .ok_or(AccountGovernanceShapeError::IncompleteAncestorClosure)?;
        pending.extend(
            envelope
                .closure_parents(|parent| by_id.contains_key(parent))
                .iter()
                .copied(),
        );
    }
    if reachable.len() != envelopes.len() {
        return Err(AccountGovernanceShapeError::IncompleteAncestorClosure);
    }
    Ok(())
}

pub fn derive_account_governance_request_id(
    unsigned: &AccountGovernanceRequestUnsigned,
) -> Result<AccountGovernanceRequestId, AccountGovernanceShapeError> {
    let bytes =
        encode_canonical_body(unsigned).map_err(|_| AccountGovernanceShapeError::InvalidRequest)?;
    Ok(AccountGovernanceRequestId::from_bytes(blake3::derive_key(
        "hub.account-governance-request-id.v1",
        &bytes,
    )))
}

pub fn derive_account_governance_envelope_digest(
    envelope: &GovernanceEnvelope,
) -> Result<AccountGovernanceEnvelopeDigest, AccountGovernanceShapeError> {
    envelope
        .validate_integrity()
        .map_err(|_| AccountGovernanceShapeError::InvalidEnvelopes)?;
    let bytes = encode_canonical_body(envelope)
        .map_err(|_| AccountGovernanceShapeError::InvalidEnvelopes)?;
    Ok(AccountGovernanceEnvelopeDigest::from_bytes(
        blake3::derive_key("hub.account-governance-envelope-digest.v1", &bytes),
    ))
}

pub fn derive_account_governance_evidence_set_hash(
    body: &AccountGovernanceEvidenceSetBody,
) -> Result<AccountGovernanceEvidenceSetHash, AccountGovernanceShapeError> {
    let bytes =
        encode_canonical_body(body).map_err(|_| AccountGovernanceShapeError::InvalidEvidenceSet)?;
    Ok(AccountGovernanceEvidenceSetHash::from_bytes(
        blake3::derive_key("hub.account-governance-evidence-set-hash.v1", &bytes),
    ))
}

pub fn derive_account_governance_closure_id(
    body: &AccountGovernanceClosureBody,
) -> Result<AccountGovernanceClosureId, AccountGovernanceShapeError> {
    let bytes =
        encode_canonical_body(body).map_err(|_| AccountGovernanceShapeError::InvalidClosure)?;
    Ok(AccountGovernanceClosureId::from_bytes(blake3::derive_key(
        "hub.account-governance-closure-id.v1",
        &bytes,
    )))
}

pub fn derive_account_governance_page_id(
    unsigned: &AccountGovernancePageUnsigned,
) -> Result<AccountGovernancePageId, AccountGovernanceShapeError> {
    let bytes =
        encode_canonical_body(unsigned).map_err(|_| AccountGovernanceShapeError::InvalidPage)?;
    Ok(AccountGovernancePageId::from_bytes(blake3::derive_key(
        "hub.account-governance-page-id.v1",
        &bytes,
    )))
}

fn validate_heads(heads: &[GovernanceOpId]) -> Result<(), AccountGovernanceShapeError> {
    if heads.is_empty()
        || heads.iter().any(|head| all_zero(head.as_bytes()))
        || heads.windows(2).any(|pair| pair[0] >= pair[1])
    {
        return Err(AccountGovernanceShapeError::TargetsNotSortedUnique);
    }
    Ok(())
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

/// A carrier checks structure only: an operation this build does not know passes through for
/// the governance reducer to judge.
fn validate_envelopes(
    account_id: AccountId,
    envelopes: &[GovernanceEnvelope],
) -> Result<(), AccountGovernanceShapeError> {
    if envelopes.is_empty()
        || envelopes
            .windows(2)
            .any(|pair| pair[0].unsigned.governance_op_id >= pair[1].unsigned.governance_op_id)
        || envelopes.iter().any(|envelope| {
            envelope.unsigned.id_body.account_id != account_id
                || envelope
                    .validate_integrity()
                    .is_err_and(|error| error.unknown_part().is_none())
        })
    {
        return Err(AccountGovernanceShapeError::InvalidEnvelopes);
    }
    Ok(())
}

canonical_body!(
    AccountGovernanceRequestUnsigned,
    "account-governance-request-unsigned-v1",
    64 * 1024,
    AccountGovernanceRequestUnsigned::validate_shape;
    ext = crate::limits::SMALL_EXTENSION_BYTES
);
canonical_body!(
    AccountGovernanceRequest,
    "account-governance-request-v1",
    64 * 1024,
    AccountGovernanceRequest::validate_shape;
    nested = |value: &AccountGovernanceRequest| crate::codec::validate_nested_body(&value.unsigned)
);
canonical_body!(
    AccountGovernanceEvidenceSetBody,
    "account-governance-evidence-set-v1",
    MAX_ACCOUNT_GOVERNANCE_COMPACT_EVIDENCE_BODY_BYTES,
    AccountGovernanceEvidenceSetBody::validate_shape
);
canonical_body!(
    AccountGovernanceClosureBody,
    "account-governance-closure-body-v1",
    64 * 1024,
    AccountGovernanceClosureBody::validate_shape
);
canonical_body!(
    AccountGovernancePageUnsigned,
    "account-governance-page-unsigned-v1",
    MAX_ACCOUNT_GOVERNANCE_SELECTED_BODY_BYTES,
    AccountGovernancePageUnsigned::validate_shape;
    ext = crate::limits::SMALL_EXTENSION_BYTES;
    nested = |value: &AccountGovernancePageUnsigned| {
for nested_0 in value.envelopes.as_slice() {
crate::codec::validate_nested_body(nested_0)?;
}
Ok(())
}
);
canonical_body!(
    AccountGovernancePage,
    "account-governance-page-v1",
    MAX_ACCOUNT_GOVERNANCE_SELECTED_BODY_BYTES,
    AccountGovernancePage::validate_shape;
    nested = |value: &AccountGovernancePage| crate::codec::validate_nested_body(&value.unsigned)
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AccountGovernanceShapeError {
    #[error("account-governance request is invalid")]
    InvalidRequest,
    #[error("account-governance closure is invalid")]
    InvalidClosure,
    #[error("account-governance page is invalid")]
    InvalidPage,
    #[error("account-governance target heads are not nonempty, strictly sorted, and unique")]
    TargetsNotSortedUnique,
    #[error("account-governance envelopes are invalid or not strictly id-sorted and unique")]
    InvalidEnvelopes,
    #[error("account-governance evidence set is empty or not strictly id-sorted and unique")]
    InvalidEvidenceSet,
    #[error("account-governance evidence set does not match its closure commitment")]
    EvidenceMismatch,
    #[error("account-governance page cursor or completion marker is invalid")]
    InvalidCursor,
    #[error("account-governance derived identifier mismatches its body")]
    IdentifierMismatch,
    #[error("account-governance page authority target mismatches its closure")]
    AuthorityMismatch,
    #[error("account-governance page does not bind its request")]
    RequestMismatch,
    #[error("account-governance page sequence is incomplete or out of order")]
    IncompleteSequence,
    #[error("account-governance closure exceeds the canonical envelope byte limit")]
    ClosureBytesExceeded,
    #[error("account-governance encoded page transfer exceeds its bounded overhead budget")]
    PageTransferExceeded,
    #[error("account-governance nonterminal page is not densely packed")]
    SparsePage,
    #[error("account-governance evidence is not the exact target ancestor closure")]
    IncompleteAncestorClosure,
}
