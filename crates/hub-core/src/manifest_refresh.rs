use crate::codec::canonical_body;
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedVec, LimitError},
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, WireBody, decode_canonical_body,
        encode_canonical_body,
    },
    governance::{GovernanceEnvelope, GovernanceRefs},
    hub_card::HubCard,
    hub_card_governance_bootstrap::{
        HubCardGovernanceBootstrapAnchor, HubCardGovernanceBootstrapPage,
        HubCardGovernanceBootstrapRequest,
    },
    ids::{
        AccountId, DeviceId, GovernanceOpId, IrohEndpointId, ManifestId, ManifestRefreshClosureId,
        ManifestRefreshEnvelopeDigest, ManifestRefreshEvidenceSetHash, ManifestRefreshPageId,
        ManifestRefreshRequestId, ManifestRefreshRouteHash,
    },
    limits::{CONTROL_PAYLOAD_BYTES, MANIFEST_REFRESH_BODY_BYTES},
    message::MessageType,
    wire::{Ed25519Signature, ManifestRefreshKind, ManifestRefreshRequestNonce, WireVersion},
};

/// bound: history-pending:gov-checkpoint -- L6: root governance grows with every device add,
/// revoke and rotation for life; a ceiling far past real use only postpones the wall. The
/// governance checkpoint lane removes it.
pub const MAX_MANIFEST_REFRESH_RECORDS: usize = crate::limits::GOVERNANCE_OPERATIONS_CEILING;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_MANIFEST_REFRESH_PAGE_ENVELOPES: usize = 512;
/// bound: object -- the size of one item; nothing accumulates.
pub const MAX_MANIFEST_REFRESH_SELECTED_BODY_BYTES: usize = 262_000;

pub type ManifestRefreshEvidenceEntries =
    BoundedVec<ManifestRefreshEvidenceEntry, MAX_MANIFEST_REFRESH_RECORDS>;
pub type ManifestRefreshPageEnvelopes =
    BoundedVec<GovernanceEnvelope, MAX_MANIFEST_REFRESH_PAGE_ENVELOPES>;
/// One assembled refresh closure's envelopes, bounded by its own record cap.
pub type ManifestRefreshClosureEnvelopes =
    BoundedVec<GovernanceEnvelope, MAX_MANIFEST_REFRESH_RECORDS>;
pub type ManifestRefreshPayload = BoundedBytes<CONTROL_PAYLOAD_BYTES>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestRefreshRequestUnsigned {
    pub version: WireVersion,
    pub requester_account: AccountId,
    pub requester_device_id: DeviceId,
    pub requester_device_generation: u32,
    pub requester_manifest_id: ManifestId,
    pub initiator_endpoint_id: IrohEndpointId,
    pub responder_account: AccountId,
    pub responder_device_id: DeviceId,
    pub responder_device_generation: u32,
    pub responder_endpoint_id: IrohEndpointId,
    pub request_nonce: ManifestRefreshRequestNonce,
    pub limit: u16,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestRefreshRequest {
    pub version: WireVersion,
    pub request_id: ManifestRefreshRequestId,
    pub unsigned: ManifestRefreshRequestUnsigned,
    pub requester_signature: Ed25519Signature,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestRefreshEvidenceEntry {
    pub governance_op_id: GovernanceOpId,
    pub envelope_digest: ManifestRefreshEnvelopeDigest,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestRefreshEvidenceSetHashBody {
    pub version: WireVersion,
    pub responder_account: AccountId,
    pub entries: ManifestRefreshEvidenceEntries,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestRefreshClosureIdBody {
    pub version: WireVersion,
    pub responder_account: AccountId,
    pub target_manifest_id: ManifestId,
    pub target_governance_heads: GovernanceRefs,
    pub evidence_set_hash: ManifestRefreshEvidenceSetHash,
    pub route_hash: ManifestRefreshRouteHash,
    pub record_count: u64,
}

crate::codec::extensions! {
    /// Accepted contacts can acquire mailbox access through normal authority refresh.
    pub struct ManifestRefreshPageExtensions {
        /// Exact signed TicketExchange, present only on the final cross-account page.
        1 => mailbox_ticket: crate::codec::CanonicalBytes<crate::mailbox::request::TicketExchange, 2927>,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestRefreshPageUnsigned {
    pub version: WireVersion,
    pub request_id: ManifestRefreshRequestId,
    pub request_nonce: ManifestRefreshRequestNonce,
    pub requester_account: AccountId,
    pub responder_account: AccountId,
    pub target_manifest_id: ManifestId,
    pub target_governance_heads: GovernanceRefs,
    pub responder_device_id: DeviceId,
    pub responder_device_generation: u32,
    pub initiator_endpoint_id: IrohEndpointId,
    pub responder_endpoint_id: IrohEndpointId,
    pub closure_id: ManifestRefreshClosureId,
    pub page_index: u32,
    pub envelopes: ManifestRefreshPageEnvelopes,
    pub next_cursor: Option<GovernanceOpId>,
    pub complete: bool,
    pub route_card: Option<HubCard>,
    pub ext: ManifestRefreshPageExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestRefreshPage {
    pub version: WireVersion,
    pub page_id: ManifestRefreshPageId,
    pub unsigned: ManifestRefreshPageUnsigned,
    pub responder_signature: Ed25519Signature,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestRefreshBody {
    pub version: WireVersion,
    pub kind: ManifestRefreshKind,
    pub schema_version: u16,
    pub payload: ManifestRefreshPayload,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssembledManifestRefreshClosure {
    pub closure: ManifestRefreshClosureIdBody,
    pub envelopes: ManifestRefreshClosureEnvelopes,
    pub route_card: HubCard,
}

impl ManifestRefreshRequestUnsigned {
    pub fn validate_shape(&self) -> Result<(), ManifestRefreshShapeError> {
        let same_device = self.requester_account == self.responder_account
            && self.requester_device_id == self.responder_device_id
            && self.requester_device_generation == self.responder_device_generation;
        if self.requester_device_generation == 0
            || self.responder_device_generation == 0
            || all_zero(self.requester_account.as_bytes())
            || all_zero(self.requester_device_id.as_bytes())
            || all_zero(self.requester_manifest_id.as_bytes())
            || all_zero(self.initiator_endpoint_id.as_bytes())
            || all_zero(self.responder_account.as_bytes())
            || all_zero(self.responder_device_id.as_bytes())
            || all_zero(self.responder_endpoint_id.as_bytes())
            || all_zero(self.request_nonce.as_bytes())
            || self.initiator_endpoint_id == self.responder_endpoint_id
            || same_device
            || !(1..=MAX_MANIFEST_REFRESH_PAGE_ENVELOPES as u16).contains(&self.limit)
        {
            return Err(ManifestRefreshShapeError::InvalidRequest);
        }
        Ok(())
    }
}

impl ManifestRefreshRequest {
    pub fn validate_shape(&self) -> Result<(), ManifestRefreshShapeError> {
        self.unsigned.validate_shape()?;
        if derive_manifest_refresh_request_id(&self.unsigned)? != self.request_id {
            return Err(ManifestRefreshShapeError::IdentifierMismatch);
        }
        Ok(())
    }
}

impl ManifestRefreshEvidenceSetHashBody {
    pub fn new(
        responder_account: AccountId,
        entries: Vec<ManifestRefreshEvidenceEntry>,
    ) -> Result<Self, ManifestRefreshShapeError> {
        let body = Self {
            version: WireVersion::new(),
            responder_account,
            entries: ManifestRefreshEvidenceEntries::new(entries)?,
        };
        body.validate_shape()?;
        Ok(body)
    }

    pub fn validate_shape(&self) -> Result<(), ManifestRefreshShapeError> {
        if self.entries.is_empty()
            || self.entries.as_slice().iter().any(|entry| {
                all_zero(entry.governance_op_id.as_bytes())
                    || all_zero(entry.envelope_digest.as_bytes())
            })
            || self
                .entries
                .as_slice()
                .windows(2)
                .any(|pair| pair[0].governance_op_id >= pair[1].governance_op_id)
        {
            return Err(ManifestRefreshShapeError::InvalidEvidenceSet);
        }
        Ok(())
    }
}

impl ManifestRefreshClosureIdBody {
    pub fn validate_shape(&self) -> Result<(), ManifestRefreshShapeError> {
        if self.record_count == 0
            || self.record_count > MAX_MANIFEST_REFRESH_RECORDS as u64
            || all_zero(self.responder_account.as_bytes())
            || all_zero(self.target_manifest_id.as_bytes())
            || all_zero(self.evidence_set_hash.as_bytes())
            || all_zero(self.route_hash.as_bytes())
            || self.target_governance_heads.is_empty()
            || self
                .target_governance_heads
                .as_slice()
                .iter()
                .any(|head| all_zero(head.as_bytes()))
            || self
                .target_governance_heads
                .as_slice()
                .windows(2)
                .any(|pair| pair[0] >= pair[1])
        {
            return Err(ManifestRefreshShapeError::InvalidClosure);
        }
        Ok(())
    }
}

impl ManifestRefreshPageUnsigned {
    pub fn validate_shape(&self) -> Result<(), ManifestRefreshShapeError> {
        if let Some(ticket) = &self.ext.mailbox_ticket {
            if !self.complete || self.requester_account == self.responder_account {
                return Err(ManifestRefreshShapeError::InvalidPagination);
            }
            let ticket = ticket
                .decode()
                .map_err(|_| ManifestRefreshShapeError::InvalidPagination)?;
            if ticket.sender != self.responder_account || ticket.recipient != self.requester_account
            {
                return Err(ManifestRefreshShapeError::InvalidPagination);
            }
        }
        if self.responder_device_generation == 0
            || all_zero(self.request_id.as_bytes())
            || all_zero(self.request_nonce.as_bytes())
            || all_zero(self.requester_account.as_bytes())
            || all_zero(self.responder_account.as_bytes())
            || all_zero(self.target_manifest_id.as_bytes())
            || all_zero(self.responder_device_id.as_bytes())
            || all_zero(self.initiator_endpoint_id.as_bytes())
            || all_zero(self.responder_endpoint_id.as_bytes())
            || all_zero(self.closure_id.as_bytes())
            || self.initiator_endpoint_id == self.responder_endpoint_id
            || self.target_governance_heads.is_empty()
            || self
                .target_governance_heads
                .as_slice()
                .iter()
                .any(|head| all_zero(head.as_bytes()))
            || self
                .target_governance_heads
                .as_slice()
                .windows(2)
                .any(|pair| pair[0] >= pair[1])
        {
            return Err(ManifestRefreshShapeError::InvalidPage);
        }
        validate_envelopes(self.responder_account, self.envelopes.as_slice())?;
        let last = self
            .envelopes
            .as_slice()
            .last()
            .map(|envelope| envelope.unsigned.governance_op_id);
        match (self.complete, self.next_cursor, self.route_card.as_ref()) {
            (true, None, Some(card)) => self.validate_route_card(card)?,
            (false, Some(cursor), None) if Some(cursor) == last => {}
            _ => return Err(ManifestRefreshShapeError::InvalidCursor),
        }
        Ok(())
    }

    fn validate_route_card(&self, card: &HubCard) -> Result<(), ManifestRefreshShapeError> {
        card.validate_shape()
            .map_err(|_| ManifestRefreshShapeError::InvalidRouteCard)?;
        let route = &card.unsigned;
        if route.inline_manifest_proof.is_some()
            || route.account_id != self.responder_account
            || route.manifest_id != self.target_manifest_id
            || route.signer_device_id != self.responder_device_id
            || route.signer_device_generation != self.responder_device_generation
            || route.iroh_endpoint_id != self.responder_endpoint_id
        {
            return Err(ManifestRefreshShapeError::InvalidRouteCard);
        }
        Ok(())
    }
}

pub fn assemble_manifest_refresh_pages(
    request: &ManifestRefreshRequest,
    pages: &[ManifestRefreshPage],
) -> Result<AssembledManifestRefreshClosure, ManifestRefreshShapeError> {
    request.validate_shape()?;
    if pages.is_empty() {
        return Err(ManifestRefreshShapeError::InvalidPagination);
    }

    let mut closure_id = None;
    let mut target_manifest_id = None;
    let mut target_governance_heads = None;
    let mut responder_selector = None;
    let mut prior_cursor = None;
    let mut envelopes = Vec::new();
    let mut route_card = None;
    for (index, page) in pages.iter().enumerate() {
        page.validate_shape()?;
        let unsigned = &page.unsigned;
        let selector = (
            unsigned.responder_device_id,
            unsigned.responder_device_generation,
        );
        if unsigned.request_id != request.request_id
            || unsigned.request_nonce != request.unsigned.request_nonce
            || unsigned.requester_account != request.unsigned.requester_account
            || unsigned.responder_account != request.unsigned.responder_account
            || unsigned.responder_device_id != request.unsigned.responder_device_id
            || unsigned.responder_device_generation != request.unsigned.responder_device_generation
            || unsigned.initiator_endpoint_id != request.unsigned.initiator_endpoint_id
            || unsigned.responder_endpoint_id != request.unsigned.responder_endpoint_id
            || unsigned.page_index != index as u32
            || unsigned.envelopes.len() > usize::from(request.unsigned.limit)
            || closure_id.is_some_and(|expected| expected != unsigned.closure_id)
            || target_manifest_id.is_some_and(|expected| expected != unsigned.target_manifest_id)
            || target_governance_heads
                .as_ref()
                .is_some_and(|expected| expected != &unsigned.target_governance_heads)
            || responder_selector.is_some_and(|expected| expected != selector)
            || (index + 1 < pages.len() && unsigned.complete)
            || (index + 1 == pages.len() && !unsigned.complete)
        {
            return Err(ManifestRefreshShapeError::InvalidPagination);
        }
        if let (Some(cursor), Some(first)) = (
            prior_cursor,
            unsigned
                .envelopes
                .as_slice()
                .first()
                .map(|envelope| envelope.unsigned.governance_op_id),
        ) && first <= cursor
        {
            return Err(ManifestRefreshShapeError::InvalidPagination);
        }
        closure_id = Some(unsigned.closure_id);
        target_manifest_id = Some(unsigned.target_manifest_id);
        target_governance_heads = Some(unsigned.target_governance_heads.clone());
        responder_selector = Some(selector);
        prior_cursor = unsigned.next_cursor;
        envelopes.extend(unsigned.envelopes.as_slice().iter().cloned());
        if let Some(card) = unsigned.route_card.as_ref() {
            route_card = Some(card.clone());
        }
    }
    validate_envelopes(request.unsigned.responder_account, &envelopes)?;
    if envelopes.len() > MAX_MANIFEST_REFRESH_RECORDS {
        return Err(ManifestRefreshShapeError::InvalidClosure);
    }
    let target_governance_heads =
        target_governance_heads.ok_or(ManifestRefreshShapeError::InvalidClosure)?;
    validate_exact_ancestor_closure(target_governance_heads.as_slice(), &envelopes)?;
    let route_card = route_card.ok_or(ManifestRefreshShapeError::InvalidRouteCard)?;
    let entries = envelopes
        .iter()
        .map(|envelope| {
            Ok(ManifestRefreshEvidenceEntry {
                governance_op_id: envelope.unsigned.governance_op_id,
                envelope_digest: derive_manifest_refresh_envelope_digest(envelope)?,
            })
        })
        .collect::<Result<Vec<_>, CanonicalWireError>>()
        .map_err(|_| ManifestRefreshShapeError::InvalidClosure)?;
    let evidence =
        ManifestRefreshEvidenceSetHashBody::new(request.unsigned.responder_account, entries)?;
    let closure = ManifestRefreshClosureIdBody {
        version: WireVersion::new(),
        responder_account: request.unsigned.responder_account,
        target_manifest_id: target_manifest_id.ok_or(ManifestRefreshShapeError::InvalidClosure)?,
        target_governance_heads,
        evidence_set_hash: derive_manifest_refresh_evidence_set_hash(&evidence)
            .map_err(|_| ManifestRefreshShapeError::InvalidClosure)?,
        route_hash: derive_manifest_refresh_route_hash(&route_card)
            .map_err(|_| ManifestRefreshShapeError::InvalidRouteCard)?,
        record_count: u64::try_from(envelopes.len())
            .map_err(|_| ManifestRefreshShapeError::InvalidClosure)?,
    };
    closure.validate_shape()?;
    if derive_manifest_refresh_closure_id(&closure)?
        != closure_id.ok_or(ManifestRefreshShapeError::InvalidClosure)?
    {
        return Err(ManifestRefreshShapeError::InvalidClosure);
    }
    let envelopes = ManifestRefreshClosureEnvelopes::new(envelopes)
        .map_err(|_| ManifestRefreshShapeError::InvalidClosure)?;
    Ok(AssembledManifestRefreshClosure {
        closure,
        envelopes,
        route_card,
    })
}

impl ManifestRefreshPage {
    pub fn validate_shape(&self) -> Result<(), ManifestRefreshShapeError> {
        self.unsigned.validate_shape()?;
        if derive_manifest_refresh_page_id(&self.unsigned)? != self.page_id {
            return Err(ManifestRefreshShapeError::IdentifierMismatch);
        }
        Ok(())
    }
}

impl ManifestRefreshBody {
    pub fn from_request(request: &ManifestRefreshRequest) -> Result<Self, ManifestRefreshError> {
        Self::from_selected(ManifestRefreshKind::REQUEST, request)
    }

    pub fn from_page(page: &ManifestRefreshPage) -> Result<Self, ManifestRefreshError> {
        Self::from_selected(ManifestRefreshKind::PAGE, page)
    }

    pub fn from_hub_card_governance_bootstrap_request(
        request: &HubCardGovernanceBootstrapRequest,
    ) -> Result<Self, ManifestRefreshError> {
        Self::from_selected(
            ManifestRefreshKind::HUB_CARD_GOVERNANCE_BOOTSTRAP_REQUEST,
            request,
        )
    }

    pub fn from_hub_card_governance_bootstrap_anchor(
        anchor: &HubCardGovernanceBootstrapAnchor,
    ) -> Result<Self, ManifestRefreshError> {
        Self::from_selected(
            ManifestRefreshKind::HUB_CARD_GOVERNANCE_BOOTSTRAP_ANCHOR,
            anchor,
        )
    }

    pub fn from_hub_card_governance_bootstrap_page(
        page: &HubCardGovernanceBootstrapPage,
    ) -> Result<Self, ManifestRefreshError> {
        Self::from_selected(
            ManifestRefreshKind::HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE,
            page,
        )
    }

    fn from_selected<T: CanonicalBody>(
        kind: ManifestRefreshKind,
        selected: &T,
    ) -> Result<Self, ManifestRefreshError> {
        Ok(Self {
            ext: Default::default(),
            version: WireVersion::new(),
            kind,
            schema_version: 1,
            payload: ManifestRefreshPayload::new(encode_canonical_body(selected)?)?,
        })
    }

    pub fn decode_request(&self) -> Result<ManifestRefreshRequest, ManifestRefreshError> {
        self.decode_selected(ManifestRefreshKind::REQUEST)
    }

    pub fn decode_page(&self) -> Result<ManifestRefreshPage, ManifestRefreshError> {
        self.decode_selected(ManifestRefreshKind::PAGE)
    }

    pub fn decode_hub_card_governance_bootstrap_request(
        &self,
    ) -> Result<HubCardGovernanceBootstrapRequest, ManifestRefreshError> {
        self.decode_selected(ManifestRefreshKind::HUB_CARD_GOVERNANCE_BOOTSTRAP_REQUEST)
    }

    pub fn decode_hub_card_governance_bootstrap_anchor(
        &self,
    ) -> Result<HubCardGovernanceBootstrapAnchor, ManifestRefreshError> {
        self.decode_selected(ManifestRefreshKind::HUB_CARD_GOVERNANCE_BOOTSTRAP_ANCHOR)
    }

    pub fn decode_hub_card_governance_bootstrap_page(
        &self,
    ) -> Result<HubCardGovernanceBootstrapPage, ManifestRefreshError> {
        self.decode_selected(ManifestRefreshKind::HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE)
    }

    fn decode_selected<T: CanonicalBody>(
        &self,
        expected: ManifestRefreshKind,
    ) -> Result<T, ManifestRefreshError> {
        if self.schema_version != 1 || self.kind != expected {
            return Err(ManifestRefreshError::UnexpectedKind);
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
            .map_err(|_| CanonicalShapeError::new("invalid manifest-refresh-body-v1"))
    }

    pub fn validate_shape(&self) -> Result<(), ManifestRefreshShapeError> {
        if self.schema_version != 1 {
            return Err(ManifestRefreshShapeError::UnsupportedVersion);
        }
        let valid = match self.kind {
            ManifestRefreshKind::REQUEST => {
                decode_canonical_body::<ManifestRefreshRequest>(self.payload.as_slice()).is_ok()
            }
            ManifestRefreshKind::PAGE => {
                decode_canonical_body::<ManifestRefreshPage>(self.payload.as_slice()).is_ok()
            }
            ManifestRefreshKind::HUB_CARD_GOVERNANCE_BOOTSTRAP_REQUEST => {
                decode_canonical_body::<HubCardGovernanceBootstrapRequest>(self.payload.as_slice())
                    .is_ok()
            }
            ManifestRefreshKind::HUB_CARD_GOVERNANCE_BOOTSTRAP_ANCHOR => {
                decode_canonical_body::<HubCardGovernanceBootstrapAnchor>(self.payload.as_slice())
                    .is_ok()
            }
            ManifestRefreshKind::HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE => {
                decode_canonical_body::<HubCardGovernanceBootstrapPage>(self.payload.as_slice())
                    .is_ok()
            }
            _ => false,
        };
        if valid {
            Ok(())
        } else {
            Err(ManifestRefreshShapeError::InvalidSelectedPayload)
        }
    }
}

pub fn derive_manifest_refresh_request_id(
    unsigned: &ManifestRefreshRequestUnsigned,
) -> Result<ManifestRefreshRequestId, ManifestRefreshShapeError> {
    let bytes =
        encode_canonical_body(unsigned).map_err(|_| ManifestRefreshShapeError::InvalidRequest)?;
    Ok(ManifestRefreshRequestId::from_bytes(blake3::derive_key(
        "hub.manifest-refresh-request-id.v1",
        &bytes,
    )))
}

pub fn derive_manifest_refresh_envelope_digest(
    envelope: &GovernanceEnvelope,
) -> Result<ManifestRefreshEnvelopeDigest, CanonicalWireError> {
    let bytes = encode_canonical_body(envelope)?;
    Ok(ManifestRefreshEnvelopeDigest::from_bytes(
        blake3::derive_key("hub.manifest-refresh-envelope-digest.v1", &bytes),
    ))
}

pub fn derive_manifest_refresh_evidence_set_hash(
    body: &ManifestRefreshEvidenceSetHashBody,
) -> Result<ManifestRefreshEvidenceSetHash, CanonicalWireError> {
    let bytes = encode_canonical_body(body)?;
    Ok(ManifestRefreshEvidenceSetHash::from_bytes(
        blake3::derive_key("hub.manifest-refresh-evidence-set.v1", &bytes),
    ))
}

pub fn derive_manifest_refresh_route_hash(
    card: &HubCard,
) -> Result<ManifestRefreshRouteHash, CanonicalWireError> {
    let bytes = encode_canonical_body(card)?;
    Ok(ManifestRefreshRouteHash::from_bytes(blake3::derive_key(
        "hub.manifest-refresh-route.v1",
        &bytes,
    )))
}

pub fn derive_manifest_refresh_closure_id(
    body: &ManifestRefreshClosureIdBody,
) -> Result<ManifestRefreshClosureId, ManifestRefreshShapeError> {
    let bytes =
        encode_canonical_body(body).map_err(|_| ManifestRefreshShapeError::InvalidClosure)?;
    Ok(ManifestRefreshClosureId::from_bytes(blake3::derive_key(
        "hub.manifest-refresh-closure-id.v1",
        &bytes,
    )))
}

pub fn derive_manifest_refresh_page_id(
    unsigned: &ManifestRefreshPageUnsigned,
) -> Result<ManifestRefreshPageId, ManifestRefreshShapeError> {
    let bytes =
        encode_canonical_body(unsigned).map_err(|_| ManifestRefreshShapeError::InvalidPage)?;
    Ok(ManifestRefreshPageId::from_bytes(blake3::derive_key(
        "hub.manifest-refresh-page-id.v1",
        &bytes,
    )))
}

/// A carrier checks structure only: an operation this build does not know passes through for
/// the governance reducer to judge.
fn validate_envelopes(
    responder_account: AccountId,
    envelopes: &[GovernanceEnvelope],
) -> Result<(), ManifestRefreshShapeError> {
    if envelopes.is_empty()
        || envelopes
            .windows(2)
            .any(|pair| pair[0].unsigned.governance_op_id >= pair[1].unsigned.governance_op_id)
        || envelopes.iter().any(|envelope| {
            envelope.unsigned.id_body.account_id != responder_account
                || envelope
                    .validate_integrity()
                    .is_err_and(|error| error.unknown_part().is_none())
        })
    {
        return Err(ManifestRefreshShapeError::InvalidEnvelopes);
    }
    Ok(())
}

fn validate_exact_ancestor_closure(
    target_heads: &[GovernanceOpId],
    envelopes: &[GovernanceEnvelope],
) -> Result<(), ManifestRefreshShapeError> {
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
            .ok_or(ManifestRefreshShapeError::InvalidClosure)?;
        pending.extend(
            envelope
                .closure_parents(|parent| by_id.contains_key(parent))
                .iter()
                .copied(),
        );
    }
    if reachable.len() != envelopes.len() {
        return Err(ManifestRefreshShapeError::InvalidClosure);
    }
    Ok(())
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

canonical_body!(
    ManifestRefreshRequestUnsigned,
    "manifest-refresh-request-unsigned-v1",
    MAX_MANIFEST_REFRESH_SELECTED_BODY_BYTES,
    ManifestRefreshRequestUnsigned::validate_shape;
    ext = crate::limits::SMALL_EXTENSION_BYTES
);
canonical_body!(
    ManifestRefreshRequest,
    "manifest-refresh-request-v1",
    MAX_MANIFEST_REFRESH_SELECTED_BODY_BYTES,
    ManifestRefreshRequest::validate_shape;
    nested = |value: &ManifestRefreshRequest| crate::codec::validate_nested_body(&value.unsigned)
);
canonical_body!(
    ManifestRefreshEvidenceSetHashBody,
    "manifest-refresh-evidence-set-hash-body-v1",
    7 * 1024 * 1024,
    ManifestRefreshEvidenceSetHashBody::validate_shape
);
canonical_body!(
    ManifestRefreshClosureIdBody,
    "manifest-refresh-closure-id-body-v1",
    64 * 1024,
    ManifestRefreshClosureIdBody::validate_shape
);
canonical_body!(
    ManifestRefreshPageUnsigned,
    "manifest-refresh-page-unsigned-v1",
    MAX_MANIFEST_REFRESH_SELECTED_BODY_BYTES,
    ManifestRefreshPageUnsigned::validate_shape;
    ext = 2996;
    nested = |value: &ManifestRefreshPageUnsigned| {
for nested_0 in value.envelopes.as_slice() {
crate::codec::validate_nested_body(nested_0)?;
}
if let Some(nested_1) = &value.route_card {
crate::codec::validate_nested_body(nested_1)?;
}
Ok(())
}
);
canonical_body!(
    ManifestRefreshPage,
    "manifest-refresh-page-v1",
    MAX_MANIFEST_REFRESH_SELECTED_BODY_BYTES,
    ManifestRefreshPage::validate_shape;
    nested = |value: &ManifestRefreshPage| crate::codec::validate_nested_body(&value.unsigned)
);
canonical_body!(
    ManifestRefreshBody,
    "manifest-refresh-body-v1",
    MANIFEST_REFRESH_BODY_BYTES,
    ManifestRefreshBody::validate_canonical => |error| error;
    ext = crate::limits::SMALL_EXTENSION_BYTES
);

impl WireBody for ManifestRefreshBody {
    const MESSAGE_TYPE: MessageType = MessageType::ManifestRefresh;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ManifestRefreshShapeError {
    #[error(transparent)]
    Limit(#[from] LimitError),
    #[error("manifest-refresh schema version is unsupported")]
    UnsupportedVersion,
    #[error("manifest-refresh request is invalid")]
    InvalidRequest,
    #[error("manifest-refresh evidence set is invalid")]
    InvalidEvidenceSet,
    #[error("manifest-refresh closure is invalid")]
    InvalidClosure,
    #[error("manifest-refresh page is invalid")]
    InvalidPage,
    #[error("manifest-refresh governance envelopes are invalid")]
    InvalidEnvelopes,
    #[error("manifest-refresh page cursor, completion, or route marker is invalid")]
    InvalidCursor,
    #[error("manifest-refresh final route card is invalid")]
    InvalidRouteCard,
    #[error("manifest-refresh derived identifier mismatches its body")]
    IdentifierMismatch,
    #[error("manifest-refresh selected payload is invalid")]
    InvalidSelectedPayload,
    #[error("manifest-refresh response pagination is invalid")]
    InvalidPagination,
}

#[derive(Debug, thiserror::Error)]
pub enum ManifestRefreshError {
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    #[error(transparent)]
    PayloadLimit(#[from] LimitError),
    #[error("unexpected manifest-refresh body kind")]
    UnexpectedKind,
}
