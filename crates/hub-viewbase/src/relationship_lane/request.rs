//! RequestPlain consent uses the lane authorizer without entering lane sequencing.
//! Re-reduced against complete authority; no I/O or ticket installation (I15/I21).
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::*;
use crate::relationship_pair::{AcceptedPairRelationshipEvent, PublicRelationshipEventKind};
use hub_core::{
    bounded::BoundedVec,
    codec::{CanonicalWireError, UnknownPart, decode_canonical_body},
    ids::FriendRequestId,
    mailbox::request::RequestPlain,
    relationship_publication::{
        derive_relationship_mailbox_request_id, relationship_request_incarnation,
    },
    view::RelationshipEventProvenance,
    wire::WireVersion,
};
use hub_crypto::mailbox::verify_live_request_signature;
use std::sync::Arc;

/// Complete authority context for one exact signed request in a document pair.
pub struct RelationshipRequestInput<'a> {
    /// Either owner of this relationship document.
    pub owner: AccountId,
    /// The other document account; must differ from owner.
    pub peer: AccountId,
    /// Exact signed consent artifact; its sender determines the author direction.
    pub request: &'a RequestPlain,
    /// Sender's complete accepted governance; absent authority buffers.
    pub governance: Option<&'a CompleteGovernance>,
    /// Sender's retained, validated manifest anchors.
    pub manifests: &'a ManifestCatalog,
    /// Shared document freeze evidence; only a matching accepted lane prefix may preserve old consent.
    pub freeze_openings: Arc<[RelationshipLaneFreezeOpening]>,
}

/// Inert failures remain distinct from missing authority and future semantics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RelationshipRequestStatus {
    /// Signed request can enter pair reduction, subject to direction/private denials.
    Accepted,
    /// Existing lane authority is incomplete and may be acquired within its budgets.
    Buffered(RelationshipLaneBufferReason),
    /// Proven invalid binding or denied author; no consent or capability effects.
    Rejected(RelationshipLaneRejectionReason),
    /// Retain future critical semantics without interpreting them as consent.
    Unknown(UnknownPart),
}

/// Unforgeable result of request signature and shared lane authorization checks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelationshipRequestReduction {
    status: RelationshipRequestStatus,
    accepted: Option<AcceptedPairRelationshipEvent>,
    historical: Option<HistoricalRequest>,
}

/// Signature/anchor-checked historical input grants no consent without a peer acceptance and root prefix.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HistoricalRequest {
    /// Exact signature/anchor-checked node, without current-author permission.
    pub(crate) node: AcceptedPairRelationshipEvent,
    /// Every effective requester freeze must authenticate the selected acceptance prefix.
    pub(crate) freezes: Vec<FreezeConstraint>,
    /// Restatements of those freezes, used only where a freeze's own opening is missing.
    pub(crate) restatements: Vec<FreezeRestatement>,
    /// Shared raw evidence, rechecked against each effective root by pair reduction.
    pub(crate) openings: Arc<[RelationshipLaneFreezeOpening]>,
}
impl RelationshipRequestReduction {
    /// Incomplete authority or anchors grant no requested-node capability.
    pub fn buffered(reason: RelationshipLaneBufferReason) -> Self {
        Self {
            status: RelationshipRequestStatus::Buffered(reason),
            accepted: None,
            historical: None,
        }
    }
    /// A certified key differing from its accepted authorization is inert.
    pub fn unauthorized_author() -> Self {
        Self {
            status: RelationshipRequestStatus::Rejected(
                RelationshipLaneRejectionReason::UnauthorizedDeviceGeneration,
            ),
            accepted: None,
            historical: None,
        }
    }

    /// Classifies acceptance, temporary missing authority, invalid or future input.
    pub fn status(&self) -> &RelationshipRequestStatus {
        &self.status
    }
    /// Validated requested node, with no lane position or causal parents.
    /// Direction reduction must still apply its selector and lane denials.
    pub fn accepted(&self) -> Option<&AcceptedPairRelationshipEvent> {
        self.accepted.as_ref()
    }
    pub(crate) fn historical(&self) -> Option<&HistoricalRequest> {
        self.historical.as_ref()
    }

    /// REL-22: the incarnation of the request node this reduction holds, current or historical;
    /// `None` when it holds none (buffered, rejected or unknown). Only an incarnation of a held
    /// request node admits lane events.
    #[must_use]
    pub fn held_incarnation(&self) -> Option<RelationshipEventId> {
        self.accepted
            .as_ref()
            .or_else(|| self.historical.as_ref().map(|history| &history.node))
            .map(|node| node.incarnation)
    }
}

/// Reduces one request using the same manifest/device gate as signed lane events.
/// Missing field 1 is inert. Frozen authors cannot establish pending consent.
/// Pair reduction may preserve historical consent only through an authenticated acceptance prefix.
pub fn reduce_relationship_request(
    input: RelationshipRequestInput<'_>,
) -> RelationshipRequestReduction {
    let result = validate(&input);
    match result {
        Ok(accepted) => {
            let selector = accepted.lane_selector();
            let generation = input
                .governance
                .and_then(|governance| find_generation(governance, selector));
            if let Some(generation) = generation.filter(|generation| !generation.freezes.is_empty())
            {
                return RelationshipRequestReduction {
                    status: RelationshipRequestStatus::Rejected(
                        RelationshipLaneRejectionReason::FreezeExcluded,
                    ),
                    accepted: None,
                    historical: Some(HistoricalRequest {
                        node: accepted,
                        freezes: generation.freezes.clone(),
                        restatements: generation.restatements.clone(),
                        openings: input.freeze_openings,
                    }),
                };
            }
            if generation.is_none_or(|generation| !generation.active) {
                return RelationshipRequestReduction {
                    status: RelationshipRequestStatus::Rejected(
                        RelationshipLaneRejectionReason::UnauthorizedDeviceGeneration,
                    ),
                    accepted: None,
                    historical: None,
                };
            }
            RelationshipRequestReduction {
                status: RelationshipRequestStatus::Accepted,
                accepted: Some(accepted),
                historical: None,
            }
        }
        Err(status) => RelationshipRequestReduction {
            status,
            accepted: None,
            historical: None,
        },
    }
}

fn validate(
    input: &RelationshipRequestInput<'_>,
) -> Result<AcceptedPairRelationshipEvent, RelationshipRequestStatus> {
    let rejected = RelationshipRequestStatus::Rejected;
    let request = input.request;
    let raw = encode_canonical_body(request).map_err(canonical_failure)?;
    decode_canonical_body::<RequestPlain>(&raw).map_err(canonical_failure)?;
    let anchor = request.ext.author_manifest_id.ok_or(rejected(
        RelationshipLaneRejectionReason::InvalidCanonicalEvent,
    ))?;
    if input.owner == input.peer
        || request.sender == request.recipient
        || !((request.sender == input.owner && request.recipient == input.peer)
            || (request.sender == input.peer && request.recipient == input.owner))
    {
        return Err(rejected(RelationshipLaneRejectionReason::WrongSelector));
    }
    let verified = verify_live_request_signature(request, request.recipient)
        .map_err(|_| rejected(RelationshipLaneRejectionReason::InvalidSignature))?;
    let event_id = derive_relationship_mailbox_request_id(request).map_err(canonical_failure)?;
    let incarnation = relationship_request_incarnation(request, event_id);
    let selector = RelationshipLaneSelector {
        event_account: request.sender,
        peer_account: request.recipient,
        device_id: verified.device_id,
        device_generation: verified.device_generation,
        incarnation,
    };
    let governance = input.governance.ok_or(RelationshipRequestStatus::Buffered(
        RelationshipLaneBufferReason::GovernanceUnavailable,
    ))?;
    if governance.reduction().account_id != request.sender {
        return Err(rejected(RelationshipLaneRejectionReason::WrongSelector));
    }
    let generation = find_generation(governance, selector);
    let accepted_governance = governance
        .reduction()
        .accepted
        .iter()
        .map(|node| node.governance_op_id)
        .collect();
    let key = authorization::authorize_author(
        selector,
        ManifestId::from_bytes(anchor),
        generation,
        &accepted_governance,
        governance.reduction(),
        input.manifests,
    )
    .map_err(author_failure)?;
    if key != verified.signing_key {
        return Err(rejected(
            RelationshipLaneRejectionReason::UnauthorizedDeviceGeneration,
        ));
    }
    // A request naming a manifest below the base checkpoint carries a card of that manifest,
    // which no holder can derive any more (Blocker 2, option C): its author passed the
    // checkpoint's generation table above and the request signature covers the card bytes, so
    // every holder leaves the card unchecked alike.
    let below_base = governance.reduction().below_base(
        input
            .manifests
            .manifest(ManifestId::from_bytes(anchor))
            .map_or(&[][..], |manifest| {
                manifest.id_body.governance_heads.as_slice()
            }),
    ) || (governance.reduction().base_checkpoint.is_some()
        && input
            .manifests
            .manifest(ManifestId::from_bytes(anchor))
            .is_none());
    if let Some(bytes) = request.ext.direct_card.as_ref().filter(|_| !below_base) {
        let card = decode_canonical_body::<hub_core::hub_card::HubCard>(bytes.as_slice())
            .map_err(canonical_failure)?;
        let manifest = input
            .manifests
            .manifest(ManifestId::from_bytes(anchor))
            .ok_or(RelationshipRequestStatus::Buffered(
                RelationshipLaneBufferReason::MissingManifest {
                    manifest_id: ManifestId::from_bytes(anchor),
                },
            ))?;
        hub_crypto::check_hub_card(&card, manifest)
            .map_err(|_| rejected(RelationshipLaneRejectionReason::InvalidSignature))?;
    }
    let generation = generation.ok_or(RelationshipRequestStatus::Buffered(
        RelationshipLaneBufferReason::GovernanceUnavailable,
    ))?;
    if generation.freezes.len() > 3 {
        return Err(rejected(
            RelationshipLaneRejectionReason::TooManyFreezeConstraints,
        ));
    }
    if generation.authorization.is_none()
        || generation.conflicting_authorizations
        || !generation.conflict_resolved
    {
        return Err(RelationshipRequestStatus::Buffered(
            RelationshipLaneBufferReason::GovernanceUnavailable,
        ));
    }
    let provenance = RelationshipEventProvenance {
        version: WireVersion::new(),
        event_id,
        event_account: request.sender,
        author_manifest_id: ManifestId::from_bytes(anchor),
        governance_heads: BoundedVec::new(governance.reduction().governance_heads.clone())
            .map_err(|_| rejected(RelationshipLaneRejectionReason::InvalidCanonicalEvent))?,
        freeze_governance_ids: BoundedVec::new(Vec::new())
            .map_err(|_| rejected(RelationshipLaneRejectionReason::InvalidCanonicalEvent))?,
    };
    provenance
        .validate_shape()
        .map_err(|_| rejected(RelationshipLaneRejectionReason::InvalidCanonicalEvent))?;
    Ok(AcceptedPairRelationshipEvent {
        event_id,
        event_account: request.sender,
        peer_account: request.recipient,
        author_device_id: verified.device_id,
        author_device_generation: verified.device_generation,
        kind: PublicRelationshipEventKind::Requested,
        request_id: FriendRequestId::from_bytes(request.request_id),
        referenced_event_id: None,
        causal_parents: Vec::new(),
        provenance,
        created_at_ms: request.created_at,
        supersedes: request.ext.supersedes.map(RelationshipEventId::from_bytes),
        incarnation,
    })
}
fn canonical_failure(error: CanonicalWireError) -> RelationshipRequestStatus {
    match error {
        CanonicalWireError::Unknown(part) => RelationshipRequestStatus::Unknown(part),
        _ => RelationshipRequestStatus::Rejected(
            RelationshipLaneRejectionReason::InvalidCanonicalEvent,
        ),
    }
}
fn author_failure(failure: CopyFailure) -> RelationshipRequestStatus {
    match failure {
        CopyFailure::Buffered(reason) => RelationshipRequestStatus::Buffered(reason),
        CopyFailure::Rejected(reason) => RelationshipRequestStatus::Rejected(reason),
    }
}
