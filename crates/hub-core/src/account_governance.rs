//! Signed, bounded same-account governance ancestor paging for pairing bootstrap.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{
    bounded::BoundedVec,
    codec::{CanonicalBody, CanonicalShapeError, encode_canonical_body, private},
    governance::RootGovernanceEnvelope,
    ids::{
        AccountGovernanceClosureId, AccountGovernanceEnvelopeDigest,
        AccountGovernanceEvidenceSetHash, AccountGovernancePageId, AccountGovernanceRequestId,
        AccountId, DeviceId, GovernanceOpId, IrohEndpointId, ManifestId,
    },
    limits::GOVERNANCE_HEADS_PARENTS,
    pairing_bootstrap::PairingBootstrapHash,
    wire::{AccountGovernanceRequestNonce, Ed25519Signature, WireVersion},
};

pub const MAX_ACCOUNT_GOVERNANCE_TARGET_HEADS: usize = GOVERNANCE_HEADS_PARENTS;
pub const MAX_ACCOUNT_GOVERNANCE_PAGE_ENVELOPES: usize = 512;
pub const MAX_ACCOUNT_GOVERNANCE_EVIDENCE_RECORDS: usize = 100_000;
pub const MAX_ACCOUNT_GOVERNANCE_SELECTED_BODY_BYTES: usize = 262_000;
pub const MAX_ACCOUNT_GOVERNANCE_EVIDENCE_BODY_BYTES: usize = 7 * 1024 * 1024;

pub type AccountGovernanceTargetHeads =
    BoundedVec<GovernanceOpId, MAX_ACCOUNT_GOVERNANCE_TARGET_HEADS>;
pub type AccountGovernancePageEnvelopes =
    BoundedVec<RootGovernanceEnvelope, MAX_ACCOUNT_GOVERNANCE_PAGE_ENVELOPES>;
pub type AccountGovernanceEvidenceEntries =
    BoundedVec<AccountGovernanceEvidenceEntry, MAX_ACCOUNT_GOVERNANCE_EVIDENCE_RECORDS>;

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
    pub envelopes: Vec<RootGovernanceEnvelope>,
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
        envelope: &RootGovernanceEnvelope,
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
        envelopes: &[RootGovernanceEnvelope],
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
    for (index, page) in pages.iter().enumerate() {
        page.validate_for_request(request)?;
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
        if let (Some(previous), Some(next)) = (
            envelopes
                .last()
                .map(|value: &RootGovernanceEnvelope| value.unsigned.governance_op_id),
            page.unsigned
                .envelopes
                .as_slice()
                .first()
                .map(|value| value.unsigned.governance_op_id),
        ) && previous >= next
        {
            return Err(AccountGovernanceShapeError::IncompleteSequence);
        }
        envelopes.extend(page.unsigned.envelopes.as_slice().iter().cloned());
        if envelopes.len() > MAX_ACCOUNT_GOVERNANCE_EVIDENCE_RECORDS {
            return Err(AccountGovernanceShapeError::InvalidEvidenceSet);
        }
    }
    let evidence =
        AccountGovernanceEvidenceSetBody::from_envelopes(request.unsigned.account_id, &envelopes)?;
    closure.validate_evidence(&evidence)?;
    validate_exact_ancestor_closure(closure.target_heads.as_slice(), &envelopes)?;
    Ok(AssembledAccountGovernanceClosure { closure, envelopes })
}

fn validate_exact_ancestor_closure(
    target_heads: &[GovernanceOpId],
    envelopes: &[RootGovernanceEnvelope],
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
        pending.extend(envelope.unsigned.id_body.parents.as_slice().iter().copied());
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
    envelope: &RootGovernanceEnvelope,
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

fn validate_envelopes(
    account_id: AccountId,
    envelopes: &[RootGovernanceEnvelope],
) -> Result<(), AccountGovernanceShapeError> {
    if envelopes.is_empty()
        || envelopes
            .windows(2)
            .any(|pair| pair[0].unsigned.governance_op_id >= pair[1].unsigned.governance_op_id)
        || envelopes.iter().any(|envelope| {
            envelope.unsigned.id_body.account_id != account_id
                || envelope.validate_integrity().is_err()
        })
    {
        return Err(AccountGovernanceShapeError::InvalidEnvelopes);
    }
    Ok(())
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
    AccountGovernanceRequestUnsigned,
    "account-governance-request-unsigned-v1",
    64 * 1024,
    AccountGovernanceRequestUnsigned::validate_shape
);
canonical!(
    AccountGovernanceRequest,
    "account-governance-request-v1",
    64 * 1024,
    AccountGovernanceRequest::validate_shape
);
canonical!(
    AccountGovernanceEvidenceSetBody,
    "account-governance-evidence-set-v1",
    MAX_ACCOUNT_GOVERNANCE_EVIDENCE_BODY_BYTES,
    AccountGovernanceEvidenceSetBody::validate_shape
);
canonical!(
    AccountGovernanceClosureBody,
    "account-governance-closure-body-v1",
    64 * 1024,
    AccountGovernanceClosureBody::validate_shape
);
canonical!(
    AccountGovernancePageUnsigned,
    "account-governance-page-unsigned-v1",
    MAX_ACCOUNT_GOVERNANCE_SELECTED_BODY_BYTES,
    AccountGovernancePageUnsigned::validate_shape
);
canonical!(
    AccountGovernancePage,
    "account-governance-page-v1",
    MAX_ACCOUNT_GOVERNANCE_SELECTED_BODY_BYTES,
    AccountGovernancePage::validate_shape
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
    #[error("account-governance evidence is not the exact target ancestor closure")]
    IncompleteAncestorClosure,
}
