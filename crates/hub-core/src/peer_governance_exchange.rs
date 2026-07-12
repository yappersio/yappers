use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedVec, LimitError},
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, WireBody, decode_canonical_body,
        encode_canonical_body, private,
    },
    governance::RootGovernanceEnvelopeV1,
    ids::{
        AccountId, DeviceId, GovernanceOpId, IrohEndpointId, ManifestId, PeerGovernanceClosureId,
        PeerGovernanceEvidenceSetHashV1, PeerGovernancePageId, PeerGovernanceRequestId,
    },
    limits::{CONTROL_PAYLOAD_BYTES, PEER_GOVERNANCE_BODY_BYTES},
    message::MessageType,
    peer_governance::MAX_PEER_GOVERNANCE_RECORDS,
    wire::{Ed25519SignatureV1, PeerGovernanceKind, PeerGovernanceRequestNonce, WireVersion},
};

pub const MAX_PEER_GOVERNANCE_TARGETS: usize = 512;
pub const MAX_PEER_GOVERNANCE_PAGE_ENVELOPES: usize = 512;
pub const MAX_PEER_GOVERNANCE_SELECTED_BODY_BYTES: usize = 262_000;

pub type PeerGovernanceTargets = BoundedVec<GovernanceOpId, MAX_PEER_GOVERNANCE_TARGETS>;
pub type PeerGovernancePageEnvelopes =
    BoundedVec<RootGovernanceEnvelopeV1, MAX_PEER_GOVERNANCE_PAGE_ENVELOPES>;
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
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerGovernanceRequest {
    pub version: WireVersion,
    pub request_id: PeerGovernanceRequestId,
    pub unsigned: PeerGovernanceRequestUnsigned,
    pub requester_signature: Ed25519SignatureV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerGovernanceClosureIdBody {
    pub version: WireVersion,
    pub local_account: AccountId,
    pub peer_account: AccountId,
    pub target_manifest_id: ManifestId,
    pub target_governance_op_ids: PeerGovernanceTargets,
    pub evidence_set_hash: PeerGovernanceEvidenceSetHashV1,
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
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerGovernancePage {
    pub version: WireVersion,
    pub page_id: PeerGovernancePageId,
    pub unsigned: PeerGovernancePageUnsigned,
    pub responder_signature: Ed25519SignatureV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerGovernanceBody {
    pub version: WireVersion,
    pub kind: PeerGovernanceKind,
    pub schema_version: u16,
    pub payload: PeerGovernancePayload,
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
    ) -> Result<Self, PeerGovernanceExchangeError> {
        Self::from_selected(PeerGovernanceKind::REQUEST, request)
    }

    pub fn from_page(page: &PeerGovernancePage) -> Result<Self, PeerGovernanceExchangeError> {
        Self::from_selected(PeerGovernanceKind::PAGE, page)
    }

    fn from_selected<T: CanonicalBody>(
        kind: PeerGovernanceKind,
        selected: &T,
    ) -> Result<Self, PeerGovernanceExchangeError> {
        Ok(Self {
            version: WireVersion::new(),
            kind,
            schema_version: 1,
            payload: PeerGovernancePayload::new(encode_canonical_body(selected)?)?,
        })
    }

    pub fn decode_request(&self) -> Result<PeerGovernanceRequest, PeerGovernanceExchangeError> {
        self.decode_selected(PeerGovernanceKind::REQUEST)
    }

    pub fn decode_page(&self) -> Result<PeerGovernancePage, PeerGovernanceExchangeError> {
        self.decode_selected(PeerGovernanceKind::PAGE)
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

    pub fn validate_shape(&self) -> Result<(), PeerGovernanceExchangeShapeError> {
        if self.schema_version != 1 {
            return Err(PeerGovernanceExchangeShapeError::UnsupportedVersion);
        }
        let valid = match self.kind {
            PeerGovernanceKind::REQUEST => {
                decode_canonical_body::<PeerGovernanceRequest>(self.payload.as_slice()).is_ok()
            }
            PeerGovernanceKind::PAGE => {
                decode_canonical_body::<PeerGovernancePage>(self.payload.as_slice()).is_ok()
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

fn validate_envelopes(
    peer_account: AccountId,
    envelopes: &[RootGovernanceEnvelopeV1],
) -> Result<(), PeerGovernanceExchangeShapeError> {
    if envelopes.is_empty()
        || envelopes
            .windows(2)
            .any(|pair| pair[0].unsigned.governance_op_id >= pair[1].unsigned.governance_op_id)
        || envelopes.iter().any(|envelope| {
            envelope.unsigned.id_body.account_id != peer_account
                || envelope.validate_integrity().is_err()
        })
    {
        return Err(PeerGovernanceExchangeShapeError::InvalidEnvelopes);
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
    PeerGovernanceRequestUnsigned,
    "peer-governance-request-unsigned-v1",
    MAX_PEER_GOVERNANCE_SELECTED_BODY_BYTES,
    PeerGovernanceRequestUnsigned::validate_shape
);
canonical!(
    PeerGovernanceRequest,
    "peer-governance-request-v1",
    MAX_PEER_GOVERNANCE_SELECTED_BODY_BYTES,
    PeerGovernanceRequest::validate_shape
);
canonical!(
    PeerGovernanceClosureIdBody,
    "peer-governance-closure-id-body-v1",
    64 * 1024,
    PeerGovernanceClosureIdBody::validate_shape
);
canonical!(
    PeerGovernancePageUnsigned,
    "peer-governance-page-unsigned-v1",
    MAX_PEER_GOVERNANCE_SELECTED_BODY_BYTES,
    PeerGovernancePageUnsigned::validate_shape
);
canonical!(
    PeerGovernancePage,
    "peer-governance-page-v1",
    MAX_PEER_GOVERNANCE_SELECTED_BODY_BYTES,
    PeerGovernancePage::validate_shape
);
canonical!(
    PeerGovernanceBody,
    "peer-governance-body-v1",
    PEER_GOVERNANCE_BODY_BYTES,
    PeerGovernanceBody::validate_shape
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
}
