use crate::codec::canonical_body;
use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedVec, LimitError},
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, WireBody, decode_canonical_body,
        encode_canonical_body,
    },
    governance::GovernanceEnvelope,
    ids::{
        AccountId, DeviceId, GovernanceOpId, IrohEndpointId, ManifestId, PeerGovernanceClosureId,
        PeerGovernanceEvidenceSetHash, PeerGovernancePageId, PeerGovernanceRequestId,
    },
    limits::CONTROL_PAYLOAD_BYTES,
    manifest_authority::{
        ManifestAuthorityCarrier, ManifestAuthorityPage, ManifestAuthoritySubject,
    },
    message::MessageType,
    peer_governance::MAX_PEER_GOVERNANCE_RECORDS,
    wire::{Ed25519Signature, PeerGovernanceKind, PeerGovernanceRequestNonce, WireVersion},
};

/// bound: object -- bounds one read or exchange; nothing accumulates.
pub const MAX_PEER_GOVERNANCE_TARGETS: usize = 512;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_PEER_GOVERNANCE_PAGE_ENVELOPES: usize = 512;
/// bound: object -- the size of one item; nothing accumulates.
pub const MAX_PEER_GOVERNANCE_SELECTED_BODY_BYTES: usize = 262_000;
/// bound: object -- the size of one item; nothing accumulates.
pub const MAX_PEER_GOVERNANCE_WIRE_BODY_BYTES: usize = MAX_PEER_GOVERNANCE_SELECTED_BODY_BYTES
    + crate::limits::MANIFEST_AUTHORITY_CARRIER_BODY_BYTES
    + 128;

pub type PeerGovernanceTargets = BoundedVec<GovernanceOpId, MAX_PEER_GOVERNANCE_TARGETS>;
pub type PeerGovernancePageEnvelopes =
    BoundedVec<GovernanceEnvelope, MAX_PEER_GOVERNANCE_PAGE_ENVELOPES>;
pub type PeerGovernancePayload = BoundedBytes<CONTROL_PAYLOAD_BYTES>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerGovernanceRequestUnsigned {
    pub version: WireVersion,
    pub local_account: AccountId,
    pub peer_account: AccountId,
    pub target_manifest_id: ManifestId,
    pub target_governance_op_ids: PeerGovernanceTargets,
    pub requester_device_id: DeviceId,
    pub requester_device_generation: u32,
    pub requester_manifest_id: ManifestId,
    pub initiator_endpoint_id: IrohEndpointId,
    pub responder_endpoint_id: IrohEndpointId,
    pub request_nonce: PeerGovernanceRequestNonce,
    pub limit: u16,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerGovernanceRequest {
    pub version: WireVersion,
    pub request_id: PeerGovernanceRequestId,
    pub unsigned: PeerGovernanceRequestUnsigned,
    pub requester_signature: Ed25519Signature,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerGovernanceClosureIdBody {
    pub version: WireVersion,
    pub local_account: AccountId,
    pub peer_account: AccountId,
    pub target_manifest_id: ManifestId,
    pub target_governance_op_ids: PeerGovernanceTargets,
    pub evidence_set_hash: PeerGovernanceEvidenceSetHash,
    pub record_count: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerGovernancePageUnsigned {
    pub version: WireVersion,
    pub request_id: PeerGovernanceRequestId,
    pub request_nonce: PeerGovernanceRequestNonce,
    pub local_account: AccountId,
    pub peer_account: AccountId,
    pub target_manifest_id: ManifestId,
    pub responder_device_id: DeviceId,
    pub responder_device_generation: u32,
    pub responder_manifest_id: ManifestId,
    pub initiator_endpoint_id: IrohEndpointId,
    pub responder_endpoint_id: IrohEndpointId,
    pub closure_id: PeerGovernanceClosureId,
    pub page_index: u32,
    pub envelopes: PeerGovernancePageEnvelopes,
    pub next_cursor: Option<GovernanceOpId>,
    pub complete: bool,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerGovernancePage {
    pub version: WireVersion,
    pub page_id: PeerGovernancePageId,
    pub unsigned: PeerGovernancePageUnsigned,
    pub responder_signature: Ed25519Signature,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerGovernanceBody {
    pub version: WireVersion,
    pub kind: PeerGovernanceKind,
    pub schema_version: u16,
    pub payload: PeerGovernancePayload,
    pub manifest_authority: Option<ManifestAuthorityCarrier>,
    pub ext: crate::codec::OpaqueExtensions,
}

impl PeerGovernanceRequestUnsigned {
    pub fn validate_shape(&self) -> Result<(), PeerGovernanceExchangeShapeError> {
        if self.local_account == self.peer_account
            || self.requester_device_generation == 0
            || !(1..=512).contains(&self.limit)
        {
            return Err(PeerGovernanceExchangeShapeError::InvalidRequest);
        }
        validate_targets(self.target_governance_op_ids.as_slice())
    }
}

impl PeerGovernanceRequest {
    pub fn validate_shape(&self) -> Result<(), PeerGovernanceExchangeShapeError> {
        self.unsigned.validate_shape()?;
        if derive_peer_governance_request_id(&self.unsigned)? != self.request_id {
            return Err(PeerGovernanceExchangeShapeError::IdentifierMismatch);
        }
        Ok(())
    }
}

impl PeerGovernanceClosureIdBody {
    pub fn validate_shape(&self) -> Result<(), PeerGovernanceExchangeShapeError> {
        if self.local_account == self.peer_account
            || self.record_count == 0
            || self.record_count > MAX_PEER_GOVERNANCE_RECORDS as u64
        {
            return Err(PeerGovernanceExchangeShapeError::InvalidClosure);
        }
        validate_targets(self.target_governance_op_ids.as_slice())
    }
}

impl PeerGovernancePageUnsigned {
    pub fn validate_shape(&self) -> Result<(), PeerGovernanceExchangeShapeError> {
        if self.local_account == self.peer_account || self.responder_device_generation == 0 {
            return Err(PeerGovernanceExchangeShapeError::InvalidPage);
        }
        validate_envelopes(self.peer_account, self.envelopes.as_slice())?;
        let last = self
            .envelopes
            .as_slice()
            .last()
            .map(|envelope| envelope.unsigned.governance_op_id);
        if self.complete {
            if self.next_cursor.is_some() {
                return Err(PeerGovernanceExchangeShapeError::InvalidCursor);
            }
        } else if self.next_cursor != last {
            return Err(PeerGovernanceExchangeShapeError::InvalidCursor);
        }
        Ok(())
    }
}

impl PeerGovernancePage {
    pub fn validate_shape(&self) -> Result<(), PeerGovernanceExchangeShapeError> {
        self.unsigned.validate_shape()?;
        if derive_peer_governance_page_id(&self.unsigned)? != self.page_id {
            return Err(PeerGovernanceExchangeShapeError::IdentifierMismatch);
        }
        Ok(())
    }
}

impl PeerGovernanceBody {
    pub fn from_request(
        request: &PeerGovernanceRequest,
        manifest_authority: ManifestAuthorityCarrier,
    ) -> Result<Self, PeerGovernanceExchangeError> {
        validate_request_authority(request, &manifest_authority)?;
        Self::from_selected(
            PeerGovernanceKind::REQUEST,
            request,
            Some(manifest_authority),
        )
    }

    pub fn from_page(page: &PeerGovernancePage) -> Result<Self, PeerGovernanceExchangeError> {
        Self::from_selected(PeerGovernanceKind::PAGE, page, None)
    }

    pub fn from_manifest_authority_page(
        page: &ManifestAuthorityPage,
    ) -> Result<Self, PeerGovernanceExchangeError> {
        Self::from_selected(PeerGovernanceKind::MANIFEST_AUTHORITY_PAGE, page, None)
    }

    fn from_selected<T: CanonicalBody>(
        kind: PeerGovernanceKind,
        selected: &T,
        manifest_authority: Option<ManifestAuthorityCarrier>,
    ) -> Result<Self, PeerGovernanceExchangeError> {
        Ok(Self {
            ext: Default::default(),
            version: WireVersion::new(),
            kind,
            schema_version: 1,
            payload: PeerGovernancePayload::new(encode_canonical_body(selected)?)?,
            manifest_authority,
        })
    }

    pub fn decode_request(&self) -> Result<PeerGovernanceRequest, PeerGovernanceExchangeError> {
        let request = self.decode_selected(PeerGovernanceKind::REQUEST)?;
        let authority = self
            .manifest_authority
            .as_ref()
            .ok_or(PeerGovernanceExchangeError::InvalidRequestAuthority)?;
        validate_request_authority(&request, authority)?;
        Ok(request)
    }

    pub fn decode_page(&self) -> Result<PeerGovernancePage, PeerGovernanceExchangeError> {
        self.decode_selected(PeerGovernanceKind::PAGE)
    }

    pub fn decode_manifest_authority_page(
        &self,
    ) -> Result<ManifestAuthorityPage, PeerGovernanceExchangeError> {
        self.decode_selected(PeerGovernanceKind::MANIFEST_AUTHORITY_PAGE)
    }

    fn decode_selected<T: CanonicalBody>(
        &self,
        expected: PeerGovernanceKind,
    ) -> Result<T, PeerGovernanceExchangeError> {
        if self.schema_version != 1 || self.kind != expected {
            return Err(PeerGovernanceExchangeError::UnexpectedKind);
        }
        Ok(decode_canonical_body(self.payload.as_slice())?)
    }

    /// [`Self::validate_shape`] at the canonical boundary, where a kind this build does not know
    /// is unknown, never malformed.
    fn validate_canonical(&self) -> Result<(), CanonicalShapeError> {
        if !self.kind.is_known() {
            return Err(CanonicalShapeError::unknown(self.kind.code()));
        }
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid peer-governance-body-v1"))
    }

    pub fn validate_shape(&self) -> Result<(), PeerGovernanceExchangeShapeError> {
        if self.schema_version != 1 {
            return Err(PeerGovernanceExchangeShapeError::UnsupportedVersion);
        }
        let valid = match self.kind {
            PeerGovernanceKind::REQUEST => self.decode_request().is_ok(),
            PeerGovernanceKind::PAGE => {
                self.manifest_authority.is_none()
                    && decode_canonical_body::<PeerGovernancePage>(self.payload.as_slice()).is_ok()
            }
            PeerGovernanceKind::MANIFEST_AUTHORITY_PAGE => {
                self.manifest_authority.is_none()
                    && decode_canonical_body::<ManifestAuthorityPage>(self.payload.as_slice())
                        .is_ok()
            }
            _ => false,
        };
        if valid {
            Ok(())
        } else {
            Err(PeerGovernanceExchangeShapeError::InvalidSelectedPayload)
        }
    }
}

fn validate_request_authority(
    request: &PeerGovernanceRequest,
    authority: &ManifestAuthorityCarrier,
) -> Result<(), PeerGovernanceExchangeError> {
    authority
        .validate_shape()
        .map_err(|_| PeerGovernanceExchangeError::InvalidRequestAuthority)?;
    let binding = &authority.binding.unsigned;
    if binding.subject != ManifestAuthoritySubject::PeerGovernance(request.request_id)
        || binding.signer_device_id != request.unsigned.requester_device_id
        || binding.signer_device_generation != request.unsigned.requester_device_generation
        || binding.commitment.account_id != request.unsigned.local_account
        || binding.commitment.target_manifest_id != request.unsigned.requester_manifest_id
    {
        return Err(PeerGovernanceExchangeError::InvalidRequestAuthority);
    }
    Ok(())
}

pub fn derive_peer_governance_request_id(
    unsigned: &PeerGovernanceRequestUnsigned,
) -> Result<PeerGovernanceRequestId, PeerGovernanceExchangeShapeError> {
    let bytes = encode_canonical_body(unsigned)
        .map_err(|_| PeerGovernanceExchangeShapeError::InvalidRequest)?;
    Ok(PeerGovernanceRequestId::from_bytes(blake3::derive_key(
        "hub.peer-governance-request-id.v1",
        &bytes,
    )))
}

pub fn derive_peer_governance_closure_id(
    body: &PeerGovernanceClosureIdBody,
) -> Result<PeerGovernanceClosureId, PeerGovernanceExchangeShapeError> {
    let bytes = encode_canonical_body(body)
        .map_err(|_| PeerGovernanceExchangeShapeError::InvalidClosure)?;
    Ok(PeerGovernanceClosureId::from_bytes(blake3::derive_key(
        "hub.peer-governance-closure-id.v1",
        &bytes,
    )))
}

pub fn derive_peer_governance_page_id(
    unsigned: &PeerGovernancePageUnsigned,
) -> Result<PeerGovernancePageId, PeerGovernanceExchangeShapeError> {
    let bytes = encode_canonical_body(unsigned)
        .map_err(|_| PeerGovernanceExchangeShapeError::InvalidPage)?;
    Ok(PeerGovernancePageId::from_bytes(blake3::derive_key(
        "hub.peer-governance-page-id.v1",
        &bytes,
    )))
}

fn validate_targets(targets: &[GovernanceOpId]) -> Result<(), PeerGovernanceExchangeShapeError> {
    if targets.is_empty() || targets.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err(PeerGovernanceExchangeShapeError::TargetsNotSortedUnique);
    }
    Ok(())
}

/// A carrier checks structure only: an operation this build does not know passes through for
/// the governance reducer to judge.
fn validate_envelopes(
    peer_account: AccountId,
    envelopes: &[GovernanceEnvelope],
) -> Result<(), PeerGovernanceExchangeShapeError> {
    if envelopes.is_empty()
        || envelopes
            .windows(2)
            .any(|pair| pair[0].unsigned.governance_op_id >= pair[1].unsigned.governance_op_id)
        || envelopes.iter().any(|envelope| {
            envelope.unsigned.id_body.account_id != peer_account
                || envelope
                    .validate_integrity()
                    .is_err_and(|error| error.unknown_part().is_none())
        })
    {
        return Err(PeerGovernanceExchangeShapeError::InvalidEnvelopes);
    }
    Ok(())
}

canonical_body!(
    PeerGovernanceRequestUnsigned,
    "peer-governance-request-unsigned-v1",
    MAX_PEER_GOVERNANCE_SELECTED_BODY_BYTES,
    PeerGovernanceRequestUnsigned::validate_shape;
    ext = crate::limits::SMALL_EXTENSION_BYTES
);
canonical_body!(
    PeerGovernanceRequest,
    "peer-governance-request-v1",
    MAX_PEER_GOVERNANCE_SELECTED_BODY_BYTES,
    PeerGovernanceRequest::validate_shape;
    nested = |value: &PeerGovernanceRequest| crate::codec::validate_nested_body(&value.unsigned)
);
canonical_body!(
    PeerGovernanceClosureIdBody,
    "peer-governance-closure-id-body-v1",
    64 * 1024,
    PeerGovernanceClosureIdBody::validate_shape
);
canonical_body!(
    PeerGovernancePageUnsigned,
    "peer-governance-page-unsigned-v1",
    MAX_PEER_GOVERNANCE_SELECTED_BODY_BYTES,
    PeerGovernancePageUnsigned::validate_shape;
    ext = crate::limits::SMALL_EXTENSION_BYTES;
    nested = |value: &PeerGovernancePageUnsigned| {
for nested_0 in value.envelopes.as_slice() {
crate::codec::validate_nested_body(nested_0)?;
}
Ok(())
}
);
canonical_body!(
    PeerGovernancePage,
    "peer-governance-page-v1",
    MAX_PEER_GOVERNANCE_SELECTED_BODY_BYTES,
    PeerGovernancePage::validate_shape;
    nested = |value: &PeerGovernancePage| crate::codec::validate_nested_body(&value.unsigned)
);
canonical_body!(
    PeerGovernanceBody,
    "peer-governance-body-v1",
    MAX_PEER_GOVERNANCE_WIRE_BODY_BYTES,
    PeerGovernanceBody::validate_canonical => |error| error;
    ext = crate::limits::SMALL_EXTENSION_BYTES;
    nested = |value: &PeerGovernanceBody| {
if let Some(nested_0) = &value.manifest_authority {
crate::codec::validate_nested_body(nested_0)?;
}
Ok(())
}
);

impl WireBody for PeerGovernanceBody {
    const MESSAGE_TYPE: MessageType = MessageType::PeerGovernance;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PeerGovernanceExchangeShapeError {
    #[error("peer-governance schema version is unsupported")]
    UnsupportedVersion,
    #[error("peer-governance request is invalid")]
    InvalidRequest,
    #[error("peer-governance closure is invalid")]
    InvalidClosure,
    #[error("peer-governance page is invalid")]
    InvalidPage,
    #[error("peer-governance targets are not nonempty, strictly sorted, and unique")]
    TargetsNotSortedUnique,
    #[error("peer-governance envelopes are invalid or not strictly id-sorted and unique")]
    InvalidEnvelopes,
    #[error("peer-governance page cursor or completion marker is invalid")]
    InvalidCursor,
    #[error("peer-governance derived identifier mismatches its body")]
    IdentifierMismatch,
    #[error("peer-governance selected payload is invalid")]
    InvalidSelectedPayload,
}

#[derive(Debug, thiserror::Error)]
pub enum PeerGovernanceExchangeError {
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    #[error(transparent)]
    PayloadLimit(#[from] LimitError),
    #[error("unexpected peer-governance body kind")]
    UnexpectedKind,
    #[error("peer-governance request manifest authority does not match the request")]
    InvalidRequestAuthority,
}
