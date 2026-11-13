use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    codec::encode_canonical_body,
    ids::{AccountId, DeviceId, GovernanceOpId, ManifestId, RelationshipEventId},
    limits::{
        FROZEN_RELATIONSHIP_LANE_PROOF_BYTES, RELATIONSHIP_FREEZE_OPENING_BYTES,
        RELATIONSHIP_FREEZE_OPENINGS, RELATIONSHIP_LANE_OVERFLOW_EVENTS,
        RELATIONSHIP_LANE_PROOF_BYTES, SIGNED_RELATIONSHIP_EVENT_BYTES,
    },
    relationship::SignedRelationshipEvent,
    relationship_policy::{RelationshipLaneOverflowWitnessBody, RelationshipPolicyError},
    relationship_smt::RelationshipLaneFreezeOpening,
    relationship_store::StoredRelationshipLaneQuarantine,
    wire::SparseMerkleRoot,
};
use hub_crypto::verify_relationship_event_signature;

use crate::{
    governance::{CompleteGovernance, DeviceGenerationState, FreezeConstraint, FreezeRestatement},
    manifest_catalog::ManifestCatalog,
};
mod authorization;
mod request;
pub(crate) use request::HistoricalRequest;
pub use request::{
    RelationshipRequestInput, RelationshipRequestReduction, RelationshipRequestStatus,
    reduce_relationship_request,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct RelationshipLaneSelector {
    pub event_account: AccountId,
    pub peer_account: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
}

impl RelationshipLaneSelector {
    #[must_use]
    pub fn is_valid(self) -> bool {
        self.event_account != self.peer_account && self.device_generation != 0
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RelationshipLaneQuarantine {
    lane_overflow_witness: Option<RelationshipLaneOverflowWitnessBody>,
    persisted_denial: Option<RelationshipLaneSelector>,
}

impl RelationshipLaneQuarantine {
    #[must_use]
    pub fn from_overflow_reduction(reduction: &RelationshipLaneReduction) -> Option<Self> {
        reduction.overflow_witness().cloned().map(|witness| Self {
            lane_overflow_witness: Some(witness),
            persisted_denial: None,
        })
    }

    /// Restores a denial-only token from authenticated durable evidence.
    ///
    /// # Safety
    /// Caller must prove the witness came from the exclusive local store and
    /// passed its complete startup/transaction audit. Network or
    /// caller-constructed values violate the authority boundary.
    pub unsafe fn restore_trusted_persisted(
        witness: RelationshipLaneOverflowWitnessBody,
    ) -> Result<Self, RelationshipPolicyError> {
        witness.validate_shape()?;
        Ok(Self {
            lane_overflow_witness: Some(witness),
            persisted_denial: None,
        })
    }

    /// Restores denial from a canonical durable-store row.
    ///
    /// # Safety
    /// Caller must prove the row was loaded through the exclusive relationship
    /// repository after key/value, reservation, usage, and frontier audit.
    pub unsafe fn restore_trusted_store_record(
        record: &StoredRelationshipLaneQuarantine,
    ) -> Result<Self, RelationshipPolicyError> {
        record
            .validate_shape()
            .map_err(|_| RelationshipPolicyError::InvalidLaneWitnessSet)?;
        Ok(Self {
            lane_overflow_witness: None,
            persisted_denial: Some(RelationshipLaneSelector {
                event_account: record.event_account,
                peer_account: record.peer_account,
                device_id: record.device_id,
                device_generation: record.device_generation,
            }),
        })
    }

    #[must_use]
    pub fn witness(&self) -> Option<&RelationshipLaneOverflowWitnessBody> {
        self.lane_overflow_witness.as_ref()
    }

    fn denies(
        &self,
        selector: RelationshipLaneSelector,
    ) -> Result<bool, RelationshipLaneReduceError> {
        match (self.lane_overflow_witness.as_ref(), self.persisted_denial) {
            (None, None) => Ok(false),
            (None, Some(persisted)) if persisted == selector => Ok(true),
            (None, Some(_)) => Err(RelationshipLaneReduceError::QuarantineSelectorMismatch),
            (Some(witness), _)
                if witness.event_account == selector.event_account
                    && witness.peer_account == selector.peer_account
                    && witness.device_id == selector.device_id
                    && witness.device_generation == selector.device_generation =>
            {
                Ok(true)
            }
            (Some(_), _) => Err(RelationshipLaneReduceError::QuarantineSelectorMismatch),
        }
    }
}

#[derive(Clone)]
pub struct RelationshipLaneInput<'a> {
    pub selector: RelationshipLaneSelector,
    pub governance: &'a CompleteGovernance,
    pub events: &'a [SignedRelationshipEvent],
    pub freeze_openings: &'a [RelationshipLaneFreezeOpening],
    pub manifests: &'a ManifestCatalog,
    pub quarantine: RelationshipLaneQuarantine,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EffectiveRelationshipFreeze {
    pub governance_op_id: GovernanceOpId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelationshipLaneBufferReason {
    GovernanceUnavailable,
    MissingManifest { manifest_id: ManifestId },
    MissingPredecessor { predecessor: RelationshipEventId },
    PredecessorBuffered { predecessor: RelationshipEventId },
    MissingFreezeOpening { governance_op_id: GovernanceOpId },
    MissingFreezeHead { event_id: RelationshipEventId },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RelationshipLaneRejectionReason {
    WrongSelector,
    InvalidCanonicalEvent,
    ManifestOutsideGovernance,
    UnauthorizedDeviceGeneration,
    InvalidSignature,
    ChangedAuthorizationAnchor,
    InvalidPredecessor { predecessor: RelationshipEventId },
    Fork { divergence_seq: u16 },
    LaneOverflowQuarantine,
    TooManyFreezeConstraints,
    InvalidFreezeOpening,
    FreezeHeadRejected { event_id: RelationshipEventId },
    OverflowCandidate,
    FreezeExcluded,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BufferedRelationshipEvent {
    pub event_id: RelationshipEventId,
    pub reason: RelationshipLaneBufferReason,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RejectedRelationshipEvent {
    pub event_id: RelationshipEventId,
    pub reason: RelationshipLaneRejectionReason,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelationshipLaneReduction {
    selector: RelationshipLaneSelector,
    verified_events: Vec<SignedRelationshipEvent>,
    accepted: Vec<SignedRelationshipEvent>,
    accepted_head: Option<RelationshipEventId>,
    buffered: Vec<BufferedRelationshipEvent>,
    rejected: Vec<RejectedRelationshipEvent>,
    governance_heads: Vec<GovernanceOpId>,
    effective_freezes: Vec<EffectiveRelationshipFreeze>,
    verified_freeze_openings: Vec<RelationshipLaneFreezeOpening>,
    retained_freeze_openings: Vec<RelationshipLaneFreezeOpening>,
    overflow_witness: Option<RelationshipLaneOverflowWitnessBody>,
    /// VB-4: the lane holds more events than a lane may; it is denied, every event refused.
    overflowed: bool,
    verified_event_count: usize,
    selector_evidence_present: bool,
}

#[cfg(test)]
impl RelationshipLaneReduction {
    pub(crate) fn from_test(
        selector: RelationshipLaneSelector,
        accepted: Vec<SignedRelationshipEvent>,
        governance_heads: Vec<GovernanceOpId>,
        verified_event_count: usize,
        selector_evidence_present: bool,
    ) -> Self {
        let accepted_head = accepted.last().map(|event| event.unsigned.event_id);
        let verified_events = accepted.clone();
        Self {
            selector,
            verified_events,
            accepted,
            accepted_head,
            buffered: Vec::new(),
            rejected: Vec::new(),
            governance_heads,
            effective_freezes: Vec::new(),
            verified_freeze_openings: Vec::new(),
            retained_freeze_openings: Vec::new(),
            overflow_witness: None,
            overflowed: false,
            verified_event_count,
            selector_evidence_present,
        }
    }
}

impl RelationshipLaneReduction {
    #[must_use]
    pub fn selector(&self) -> RelationshipLaneSelector {
        self.selector
    }

    /// Deterministically selected copies that passed event, manifest, device,
    /// and signature validation. They can still be forked, gapped, frozen, or
    /// otherwise denied by the final lane reduction.
    #[must_use]
    pub fn verified_events(&self) -> &[SignedRelationshipEvent] {
        &self.verified_events
    }

    #[must_use]
    pub fn accepted(&self) -> &[SignedRelationshipEvent] {
        &self.accepted
    }

    #[must_use]
    pub fn accepted_head(&self) -> Option<RelationshipEventId> {
        self.accepted_head
    }

    #[must_use]
    pub fn buffered(&self) -> &[BufferedRelationshipEvent] {
        &self.buffered
    }

    #[must_use]
    pub fn rejected(&self) -> &[RejectedRelationshipEvent] {
        &self.rejected
    }

    #[must_use]
    pub fn governance_heads(&self) -> &[GovernanceOpId] {
        &self.governance_heads
    }

    #[must_use]
    pub fn effective_freezes(&self) -> &[EffectiveRelationshipFreeze] {
        &self.effective_freezes
    }

    #[must_use]
    pub fn verified_freeze_openings(&self) -> &[RelationshipLaneFreezeOpening] {
        &self.verified_freeze_openings
    }

    /// Openings this lane keeps as evidence without applying them: those of the peer account's
    /// device removals that name a verified event of this lane as its head. A removed requester
    /// device commits the acceptance lane of each of its requests, which keeps that acceptance's
    /// consent in pair history but never freezes this lane. See
    /// [`Self::admit_acceptor_freeze_openings`].
    #[must_use]
    pub fn retained_freeze_openings(&self) -> &[RelationshipLaneFreezeOpening] {
        &self.retained_freeze_openings
    }

    /// Keeps each of `openings` that authenticates a verified event of this lane under a removal
    /// in `requester`'s governance: `requester` is this lane's peer account, the removal is one
    /// of its accepted removals or restatements, and the opening proves the head's
    /// membership in that removal's relationship lane map. Grants nothing by itself: pair
    /// history checks the same proof.
    pub fn admit_acceptor_freeze_openings(
        &mut self,
        requester: &CompleteGovernance,
        openings: &[RelationshipLaneFreezeOpening],
    ) {
        if requester.reduction().account_id != self.selector.peer_account {
            return;
        }
        let removals: Vec<_> = requester
            .reduction()
            .devices
            .iter()
            .flat_map(|device| &device.generations)
            .flat_map(|generation| {
                generation.freezes.iter().chain(
                    generation
                        .restatements
                        .iter()
                        .map(|restatement| &restatement.freeze),
                )
            })
            .collect();
        for opening in openings {
            self.retain_freeze_opening(opening, &removals);
        }
    }

    /// Keeps `opening` when it names a verified event of this lane as its head and proves it
    /// under one of `removals`.
    fn retain_freeze_opening(
        &mut self,
        opening: &RelationshipLaneFreezeOpening,
        removals: &[&FreezeConstraint],
    ) {
        let head = &opening.lane_head;
        let proven = head.account_id == self.selector.event_account
            && head.peer_account == self.selector.peer_account
            && head.device_id == self.selector.device_id
            && head.device_generation == self.selector.device_generation
            && opening.validate_shape().is_ok()
            && self
                .verified_events
                .iter()
                .find(|event| event.unsigned.event_id == head.event_id)
                .is_some_and(|event| head.validate_event(event).is_ok())
            && removals.iter().any(|freeze| {
                freeze.governance_op_id == opening.revoke_governance_op_id
                    && opening
                        .verify_membership_for_root(freeze.relationship_lane_map_root)
                        .unwrap_or(false)
            });
        if proven && !self.retained_freeze_openings.contains(opening) {
            self.retained_freeze_openings.push(opening.clone());
        }
    }

    #[must_use]
    pub fn overflow_witness(&self) -> Option<&RelationshipLaneOverflowWitnessBody> {
        self.overflow_witness.as_ref()
    }

    #[must_use]
    pub fn verified_event_count(&self) -> usize {
        self.verified_event_count
    }

    #[must_use]
    pub fn selector_evidence_present(&self) -> bool {
        self.selector_evidence_present
    }

    /// VB-4: whether the lane holds more events than a lane may (65 valid, or more than 65 at
    /// all). Such a lane is denied in reduction -- none of its events counts -- while the
    /// document that carries it still commits, so siblings converge on it.
    #[must_use]
    pub fn overflowed(&self) -> bool {
        self.overflowed
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RelationshipLaneReduceError {
    #[error("invalid relationship lane selector")]
    InvalidSelector,
    #[error("relationship governance account does not match lane event account")]
    GovernanceAccountMismatch,
    #[error("relationship event {index} exceeds raw byte limit: {actual} > {limit}")]
    EventBytes {
        index: usize,
        actual: usize,
        limit: usize,
    },
    #[error("relationship lane exceeds raw carrier byte limit: {actual} > {limit}")]
    RawCarrierBytes { actual: usize, limit: usize },
    #[error("relationship freeze opening count exceeds limit: {actual} > {limit}")]
    FreezeOpeningLimit { actual: usize, limit: usize },
    #[error("relationship freeze opening {index} exceeds byte limit: {actual} > {limit}")]
    FreezeOpeningBytes {
        index: usize,
        actual: usize,
        limit: usize,
    },
    #[error("relationship freeze openings are not strictly governance-id sorted and unique")]
    NonCanonicalFreezeOpenings,
    #[error("frozen relationship carrier exceeds byte limit: {actual} > {limit}")]
    FrozenCarrierBytes { actual: usize, limit: usize },
    #[error("relationship raw size measurement failed")]
    RawSize,
    #[error("relationship lane quarantine belongs to another selector")]
    QuarantineSelectorMismatch,
}

enum Candidate {
    Valid(SignedRelationshipEvent),
    Buffered(SignedRelationshipEvent, RelationshipLaneBufferReason),
    Rejected(RelationshipLaneRejectionReason),
}

pub fn reduce_relationship_lane(
    input: RelationshipLaneInput<'_>,
) -> Result<RelationshipLaneReduction, RelationshipLaneReduceError> {
    if !input.selector.is_valid() {
        return Err(RelationshipLaneReduceError::InvalidSelector);
    }
    if input.governance.reduction().account_id != input.selector.event_account {
        return Err(RelationshipLaneReduceError::GovernanceAccountMismatch);
    }
    // VB-4: a lane past its overflow size is denied, never refused: the union carrying it
    // commits, and none of its events counts.
    if input.events.len() > RELATIONSHIP_LANE_OVERFLOW_EVENTS {
        let mut output = empty_output(input.selector, input.governance);
        output.selector_evidence_present = true;
        output.overflowed = true;
        output.rejected = group_by_id(input.events)
            .into_keys()
            .map(|event_id| RejectedRelationshipEvent {
                event_id,
                reason: RelationshipLaneRejectionReason::OverflowCandidate,
            })
            .collect();
        sort_output(&mut output);
        return Ok(output);
    }
    let raw_event_bytes = preflight_events(input.events)?;
    let opening_bytes = preflight_openings(input.freeze_openings)?;
    if !input.freeze_openings.is_empty() {
        enforce_frozen_carrier_bytes(raw_event_bytes, opening_bytes)?;
    }
    let ordinary_raw_size = input.events.len() <= 64;
    if ordinary_raw_size {
        enforce_raw_lane_bytes(raw_event_bytes)?;
    }

    let grouped = group_by_id(input.events);

    let mut output = empty_output(input.selector, input.governance);
    let lane_quarantined = input.quarantine.denies(input.selector)?;
    output.selector_evidence_present = lane_quarantined;
    if lane_quarantined {
        if !ordinary_raw_size {
            enforce_raw_lane_bytes(raw_event_bytes)?;
        }
        output.rejected = grouped
            .keys()
            .copied()
            .map(|event_id| RejectedRelationshipEvent {
                event_id,
                reason: RelationshipLaneRejectionReason::LaneOverflowQuarantine,
            })
            .collect();
        return Ok(output);
    }

    let generation = find_generation(input.governance, input.selector);
    let accepted_governance: BTreeSet<_> = input
        .governance
        .reduction()
        .accepted
        .iter()
        .map(|node| node.governance_op_id)
        .collect();
    let mut valid = BTreeMap::new();

    for (event_id, copies) in grouped {
        let selected = select_copy(
            copies,
            input.selector,
            generation,
            &accepted_governance,
            input.manifests,
        );
        match selected {
            Candidate::Valid(event) => {
                valid.insert(event_id, event);
            }
            Candidate::Buffered(event, reason) => {
                let _ = event;
                output
                    .buffered
                    .push(BufferedRelationshipEvent { event_id, reason });
            }
            Candidate::Rejected(reason) => output
                .rejected
                .push(RejectedRelationshipEvent { event_id, reason }),
        }
    }
    output.verified_event_count = valid.len();
    output.verified_events = valid.values().cloned().collect();
    output.selector_evidence_present |= !valid.is_empty();

    if valid.len() == RELATIONSHIP_LANE_OVERFLOW_EVENTS {
        let ids: Vec<_> = valid.keys().copied().collect();
        output.overflow_witness = Some(
            RelationshipLaneOverflowWitnessBody::from_candidate(
                input.selector.event_account,
                input.selector.peer_account,
                input.selector.device_id,
                input.selector.device_generation,
                &ids,
            )
            .expect("65 validated unique relationship events form an overflow witness"),
        );
        output.overflowed = true;
        reject_all_valid(
            &mut output,
            valid,
            RelationshipLaneRejectionReason::OverflowCandidate,
        );
        sort_output(&mut output);
        return Ok(output);
    }
    if !ordinary_raw_size {
        enforce_raw_lane_bytes(raw_event_bytes)?;
    }

    let Some(generation) = generation else {
        buffer_all_valid(
            &mut output,
            valid,
            RelationshipLaneBufferReason::GovernanceUnavailable,
        );
        sort_output(&mut output);
        return Ok(output);
    };
    output.effective_freezes = generation
        .freezes
        .iter()
        .map(|freeze| EffectiveRelationshipFreeze {
            governance_op_id: freeze.governance_op_id,
        })
        .collect();
    output
        .effective_freezes
        .sort_by_key(|freeze| freeze.governance_op_id);

    if generation.freezes.len() > 3 {
        reject_all_valid(
            &mut output,
            valid,
            RelationshipLaneRejectionReason::TooManyFreezeConstraints,
        );
        sort_output(&mut output);
        return Ok(output);
    }
    if generation.authorization.is_none()
        || generation.conflicting_authorizations
        || !generation.conflict_resolved
    {
        buffer_all_valid(
            &mut output,
            valid,
            RelationshipLaneBufferReason::GovernanceUnavailable,
        );
        sort_output(&mut output);
        return Ok(output);
    }
    if generation.freezes.is_empty() && !input.freeze_openings.is_empty() {
        reject_all_valid(
            &mut output,
            valid,
            RelationshipLaneRejectionReason::InvalidFreezeOpening,
        );
        sort_output(&mut output);
        return Ok(output);
    }

    let graph = reduce_graph(valid, &mut output);
    if generation.freezes.is_empty() {
        accept_common_heads(
            graph,
            &mut output,
            RelationshipLaneRejectionReason::Fork { divergence_seq: 1 },
        );
    } else {
        reduce_frozen(
            input.selector,
            graph,
            &generation.freezes,
            &generation.restatements,
            input.freeze_openings,
            &mut output,
        );
    }
    sort_output(&mut output);
    Ok(output)
}

fn group_by_id(
    events: &[SignedRelationshipEvent],
) -> BTreeMap<RelationshipEventId, Vec<&SignedRelationshipEvent>> {
    let mut grouped = BTreeMap::new();
    for event in events {
        grouped
            .entry(event.unsigned.event_id)
            .or_insert_with(Vec::new)
            .push(event);
    }
    grouped
}

fn empty_output(
    selector: RelationshipLaneSelector,
    governance: &CompleteGovernance,
) -> RelationshipLaneReduction {
    let mut governance_heads = governance.reduction().governance_heads.clone();
    governance_heads.sort_unstable();
    RelationshipLaneReduction {
        selector,
        verified_events: Vec::new(),
        accepted: Vec::new(),
        accepted_head: None,
        buffered: Vec::new(),
        rejected: Vec::new(),
        governance_heads,
        effective_freezes: Vec::new(),
        verified_freeze_openings: Vec::new(),
        retained_freeze_openings: Vec::new(),
        overflow_witness: None,
        overflowed: false,
        verified_event_count: 0,
        selector_evidence_present: false,
    }
}

fn find_generation(
    governance: &CompleteGovernance,
    selector: RelationshipLaneSelector,
) -> Option<&DeviceGenerationState> {
    governance
        .reduction()
        .devices
        .iter()
        .find(|device| device.device_id == selector.device_id)?
        .generations
        .iter()
        .find(|generation| generation.device_generation == selector.device_generation)
}

fn select_copy(
    mut copies: Vec<&SignedRelationshipEvent>,
    selector: RelationshipLaneSelector,
    generation: Option<&DeviceGenerationState>,
    accepted_governance: &BTreeSet<GovernanceOpId>,
    manifests: &ManifestCatalog,
) -> Candidate {
    copies.sort_by_key(|event| copy_rank(event));
    let mut buffered = None;
    let mut rejected: Option<RelationshipLaneRejectionReason> = None;
    for event in copies {
        match validate_copy(event, selector, generation, accepted_governance, manifests) {
            Ok(()) => return Candidate::Valid(event.clone()),
            Err(CopyFailure::Buffered(reason)) => {
                buffered.get_or_insert((event.clone(), reason));
            }
            Err(CopyFailure::Rejected(reason)) => {
                rejected = Some(rejected.map_or(reason, |current| current.min(reason)));
            }
        }
    }
    if let Some((event, reason)) = buffered {
        Candidate::Buffered(event, reason)
    } else {
        Candidate::Rejected(
            rejected.unwrap_or(RelationshipLaneRejectionReason::InvalidCanonicalEvent),
        )
    }
}

fn copy_rank(event: &SignedRelationshipEvent) -> (Option<Vec<u8>>, [u8; 64]) {
    (
        encode_canonical_body(event).ok(),
        event.device_signature.into_bytes(),
    )
}

enum CopyFailure {
    Buffered(RelationshipLaneBufferReason),
    Rejected(RelationshipLaneRejectionReason),
}

fn validate_copy(
    event: &SignedRelationshipEvent,
    selector: RelationshipLaneSelector,
    generation: Option<&DeviceGenerationState>,
    accepted_governance: &BTreeSet<GovernanceOpId>,
    manifests: &ManifestCatalog,
) -> Result<(), CopyFailure> {
    event.validate_integrity().map_err(|_| {
        CopyFailure::Rejected(RelationshipLaneRejectionReason::InvalidCanonicalEvent)
    })?;
    let body = &event.unsigned.id_body;
    if body.account_id != selector.event_account
        || body.peer_account != selector.peer_account
        || body.author_device_id != selector.device_id
        || body.author_device_generation != selector.device_generation
    {
        return Err(CopyFailure::Rejected(
            RelationshipLaneRejectionReason::WrongSelector,
        ));
    }
    let signing_key = authorization::authorize_author(
        selector,
        body.author_manifest_id,
        generation,
        accepted_governance,
        manifests,
    )?;
    verify_relationship_event_signature(signing_key, event)
        .map_err(|_| CopyFailure::Rejected(RelationshipLaneRejectionReason::InvalidSignature))
}

fn preflight_events(
    events: &[SignedRelationshipEvent],
) -> Result<usize, RelationshipLaneReduceError> {
    let mut total = 0_usize;
    for (index, event) in events.iter().enumerate() {
        let actual = postcard::experimental::serialized_size(event)
            .map_err(|_| RelationshipLaneReduceError::RawSize)?;
        if actual > SIGNED_RELATIONSHIP_EVENT_BYTES {
            return Err(RelationshipLaneReduceError::EventBytes {
                index,
                actual,
                limit: SIGNED_RELATIONSHIP_EVENT_BYTES,
            });
        }
        total = total.saturating_add(actual);
    }
    Ok(total)
}

fn enforce_raw_lane_bytes(actual: usize) -> Result<(), RelationshipLaneReduceError> {
    if actual > RELATIONSHIP_LANE_PROOF_BYTES {
        return Err(RelationshipLaneReduceError::RawCarrierBytes {
            actual,
            limit: RELATIONSHIP_LANE_PROOF_BYTES,
        });
    }
    Ok(())
}

fn preflight_openings(
    openings: &[RelationshipLaneFreezeOpening],
) -> Result<usize, RelationshipLaneReduceError> {
    if openings.len() > RELATIONSHIP_FREEZE_OPENINGS {
        return Err(RelationshipLaneReduceError::FreezeOpeningLimit {
            actual: openings.len(),
            limit: RELATIONSHIP_FREEZE_OPENINGS,
        });
    }
    if !openings
        .windows(2)
        .all(|pair| pair[0].revoke_governance_op_id < pair[1].revoke_governance_op_id)
    {
        return Err(RelationshipLaneReduceError::NonCanonicalFreezeOpenings);
    }
    let mut total = 0_usize;
    for (index, opening) in openings.iter().enumerate() {
        let actual = postcard::experimental::serialized_size(opening)
            .map_err(|_| RelationshipLaneReduceError::RawSize)?;
        if actual > RELATIONSHIP_FREEZE_OPENING_BYTES {
            return Err(RelationshipLaneReduceError::FreezeOpeningBytes {
                index,
                actual,
                limit: RELATIONSHIP_FREEZE_OPENING_BYTES,
            });
        }
        total = total.saturating_add(actual);
    }
    Ok(total)
}

fn enforce_frozen_carrier_bytes(
    event_bytes: usize,
    opening_bytes: usize,
) -> Result<(), RelationshipLaneReduceError> {
    let actual = event_bytes.saturating_add(opening_bytes);
    if actual > FROZEN_RELATIONSHIP_LANE_PROOF_BYTES {
        return Err(RelationshipLaneReduceError::FrozenCarrierBytes {
            actual,
            limit: FROZEN_RELATIONSHIP_LANE_PROOF_BYTES,
        });
    }
    Ok(())
}

struct LaneGraph {
    complete: BTreeMap<RelationshipEventId, SignedRelationshipEvent>,
    heads: Vec<RelationshipEventId>,
}

fn reduce_graph(
    events: BTreeMap<RelationshipEventId, SignedRelationshipEvent>,
    output: &mut RelationshipLaneReduction,
) -> LaneGraph {
    let all_ids: BTreeSet<_> = events.keys().copied().collect();
    let mut buffered_ids: BTreeSet<_> = output.buffered.iter().map(|item| item.event_id).collect();
    let mut rejected_ids: BTreeSet<_> = output.rejected.iter().map(|item| item.event_id).collect();
    let mut ordered: Vec<_> = events.into_values().collect();
    ordered.sort_by_key(event_sort_key);
    let mut complete = BTreeMap::new();
    let mut anchors = BTreeMap::new();

    for event in ordered {
        let id = event.unsigned.event_id;
        let body = &event.unsigned.id_body;
        if body.lane_seq == 1 {
            anchors.insert(id, body.author_manifest_id);
            complete.insert(id, event);
            continue;
        }
        let predecessor = body
            .previous_event_id
            .expect("validated relationship event");
        let Some(previous) = complete.get(&predecessor) else {
            if buffered_ids.contains(&predecessor) {
                output.buffered.push(BufferedRelationshipEvent {
                    event_id: id,
                    reason: RelationshipLaneBufferReason::PredecessorBuffered { predecessor },
                });
                buffered_ids.insert(id);
            } else if rejected_ids.contains(&predecessor) || all_ids.contains(&predecessor) {
                output.rejected.push(RejectedRelationshipEvent {
                    event_id: id,
                    reason: RelationshipLaneRejectionReason::InvalidPredecessor { predecessor },
                });
                rejected_ids.insert(id);
            } else {
                output.buffered.push(BufferedRelationshipEvent {
                    event_id: id,
                    reason: RelationshipLaneBufferReason::MissingPredecessor { predecessor },
                });
                buffered_ids.insert(id);
            }
            continue;
        };
        if previous.unsigned.id_body.lane_seq.checked_add(1) != Some(body.lane_seq) {
            output.rejected.push(RejectedRelationshipEvent {
                event_id: id,
                reason: RelationshipLaneRejectionReason::InvalidPredecessor { predecessor },
            });
            rejected_ids.insert(id);
            continue;
        }
        let anchor = anchors[&predecessor];
        if body.author_manifest_id != anchor {
            output.rejected.push(RejectedRelationshipEvent {
                event_id: id,
                reason: RelationshipLaneRejectionReason::ChangedAuthorizationAnchor,
            });
            rejected_ids.insert(id);
            continue;
        }
        anchors.insert(id, anchor);
        complete.insert(id, event);
    }

    let predecessors: BTreeSet<_> = complete
        .values()
        .filter_map(|event| event.unsigned.id_body.previous_event_id)
        .collect();
    let mut heads: Vec<_> = complete
        .keys()
        .filter(|id| !predecessors.contains(id))
        .copied()
        .collect();
    heads.sort_unstable();
    LaneGraph { complete, heads }
}

fn accept_common_heads(
    graph: LaneGraph,
    output: &mut RelationshipLaneReduction,
    fallback: RelationshipLaneRejectionReason,
) {
    let paths: Vec<_> = graph
        .heads
        .iter()
        .filter_map(|head| path_to_root(*head, &graph.complete))
        .collect();
    let prefix = common_prefix(&paths);
    let divergence_seq = prefix.len().saturating_add(1) as u16;
    let reason = match fallback {
        RelationshipLaneRejectionReason::Fork { .. } => {
            RelationshipLaneRejectionReason::Fork { divergence_seq }
        }
        other => other,
    };
    accept_ids(graph.complete, &prefix, output, reason);
}

/// Each of `freezes` cuts the lane at the head its own opening names. A lane that holds no
/// opening of a removal takes the head a restatement of it names instead; an opening of the
/// removal itself always wins, so a restatement never moves a cutoff a lane already holds.
fn reduce_frozen(
    selector: RelationshipLaneSelector,
    graph: LaneGraph,
    freezes: &[FreezeConstraint],
    restatements: &[FreezeRestatement],
    openings: &[RelationshipLaneFreezeOpening],
    output: &mut RelationshipLaneReduction,
) {
    let rejected_ids: BTreeSet<_> = output.rejected.iter().map(|item| item.event_id).collect();
    let roots: BTreeMap<_, _> = freezes
        .iter()
        .chain(restatements.iter().map(|restatement| &restatement.freeze))
        .map(|freeze| (freeze.governance_op_id, freeze.relationship_lane_map_root))
        .collect();
    let mut by_id: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for opening in openings {
        by_id
            .entry(opening.revoke_governance_op_id)
            .or_default()
            .push(opening);
    }
    if by_id.keys().any(|id| !roots.contains_key(id))
        || by_id.values().any(|copies| copies.len() != 1)
    {
        reject_all_valid(
            output,
            graph.complete,
            RelationshipLaneRejectionReason::InvalidFreezeOpening,
        );
        return;
    }
    let opening_of = |id: GovernanceOpId| by_id.get(&id).and_then(|items| items.first()).copied();

    let mut used = BTreeSet::new();
    let mut selected_heads = Vec::new();
    for freeze in freezes {
        let Some(opening) = opening_of(freeze.governance_op_id).or_else(|| {
            restatements
                .iter()
                .filter(|restatement| restatement.restates.contains(&freeze.governance_op_id))
                .find_map(|restatement| opening_of(restatement.freeze.governance_op_id))
        }) else {
            buffer_all_valid(
                output,
                graph.complete,
                RelationshipLaneBufferReason::MissingFreezeOpening {
                    governance_op_id: freeze.governance_op_id,
                },
            );
            return;
        };
        let head = &opening.lane_head;
        if head.account_id != selector.event_account
            || head.peer_account != selector.peer_account
            || head.device_id != selector.device_id
            || head.device_generation != selector.device_generation
        {
            reject_all_valid(
                output,
                graph.complete,
                RelationshipLaneRejectionReason::InvalidFreezeOpening,
            );
            return;
        }
        let Some(head_event) = graph.complete.get(&head.event_id) else {
            if rejected_ids.contains(&head.event_id) {
                reject_all_valid(
                    output,
                    graph.complete,
                    RelationshipLaneRejectionReason::FreezeHeadRejected {
                        event_id: head.event_id,
                    },
                );
                return;
            }
            buffer_all_valid(
                output,
                graph.complete,
                RelationshipLaneBufferReason::MissingFreezeHead {
                    event_id: head.event_id,
                },
            );
            return;
        };
        if !opening_proves(opening, head_event, roots[&opening.revoke_governance_op_id]) {
            reject_all_valid(
                output,
                graph.complete,
                RelationshipLaneRejectionReason::InvalidFreezeOpening,
            );
            return;
        }
        used.insert(opening.revoke_governance_op_id);
        selected_heads.push(head.event_id);
    }
    // An opening this lane did not need -- a restatement's where the removal's own is held --
    // stays as evidence only while it still proves its head.
    let verified: Vec<_> = openings
        .iter()
        .filter(|opening| {
            used.contains(&opening.revoke_governance_op_id)
                || graph
                    .complete
                    .get(&opening.lane_head.event_id)
                    .is_some_and(|head_event| {
                        opening_proves(opening, head_event, roots[&opening.revoke_governance_op_id])
                    })
        })
        .cloned()
        .collect();

    let paths: Vec<_> = selected_heads
        .iter()
        .filter_map(|head| path_to_root(*head, &graph.complete))
        .collect();
    debug_assert_eq!(paths.len(), selected_heads.len());
    let prefix = common_prefix(&paths);
    accept_ids(
        graph.complete,
        &prefix,
        output,
        RelationshipLaneRejectionReason::FreezeExcluded,
    );
    output.verified_freeze_openings = verified;
}

/// `opening` names `head_event` and proves it under `root`.
fn opening_proves(
    opening: &RelationshipLaneFreezeOpening,
    head_event: &SignedRelationshipEvent,
    root: SparseMerkleRoot,
) -> bool {
    opening.lane_head.validate_event(head_event).is_ok()
        && opening.validate_shape().is_ok()
        && opening.verify_membership_for_root(root).unwrap_or(false)
}

fn path_to_root(
    head: RelationshipEventId,
    events: &BTreeMap<RelationshipEventId, SignedRelationshipEvent>,
) -> Option<Vec<RelationshipEventId>> {
    let mut reversed = Vec::new();
    let mut current = head;
    for _ in 0..=events.len() {
        let event = events.get(&current)?;
        reversed.push(current);
        match event.unsigned.id_body.previous_event_id {
            Some(previous) => current = previous,
            None => {
                reversed.reverse();
                return Some(reversed);
            }
        }
    }
    None
}

fn common_prefix(paths: &[Vec<RelationshipEventId>]) -> Vec<RelationshipEventId> {
    let Some(first) = paths.first() else {
        return Vec::new();
    };
    let length = paths
        .iter()
        .map(Vec::len)
        .min()
        .unwrap_or(0)
        .min(first.len());
    (0..length)
        .take_while(|index| paths.iter().all(|path| path[*index] == first[*index]))
        .map(|index| first[index])
        .collect()
}

fn accept_ids(
    events: BTreeMap<RelationshipEventId, SignedRelationshipEvent>,
    accepted_ids: &[RelationshipEventId],
    output: &mut RelationshipLaneReduction,
    rejection: RelationshipLaneRejectionReason,
) {
    let accepted: BTreeSet<_> = accepted_ids.iter().copied().collect();
    for (event_id, event) in events {
        if accepted.contains(&event_id) {
            output.accepted.push(event);
        } else {
            output.rejected.push(RejectedRelationshipEvent {
                event_id,
                reason: rejection,
            });
        }
    }
}

fn buffer_all_valid(
    output: &mut RelationshipLaneReduction,
    events: BTreeMap<RelationshipEventId, SignedRelationshipEvent>,
    reason: RelationshipLaneBufferReason,
) {
    output.buffered.extend(
        events
            .into_keys()
            .map(|event_id| BufferedRelationshipEvent { event_id, reason }),
    );
}

fn reject_all_valid(
    output: &mut RelationshipLaneReduction,
    events: BTreeMap<RelationshipEventId, SignedRelationshipEvent>,
    reason: RelationshipLaneRejectionReason,
) {
    output.rejected.extend(
        events
            .into_keys()
            .map(|event_id| RejectedRelationshipEvent { event_id, reason }),
    );
}

fn sort_output(output: &mut RelationshipLaneReduction) {
    output.accepted.sort_by_key(event_sort_key);
    output.accepted_head = output.accepted.last().map(|event| event.unsigned.event_id);
    output.buffered.sort_by_key(|event| event.event_id);
    output.rejected.sort_by_key(|event| event.event_id);
}

fn event_sort_key(event: &SignedRelationshipEvent) -> (u16, RelationshipEventId) {
    (event.unsigned.id_body.lane_seq, event.unsigned.event_id)
}
