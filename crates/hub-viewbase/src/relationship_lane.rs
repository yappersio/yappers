use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    codec::encode_canonical_body,
    ids::{AccountId, DeviceId, GovernanceOpId, ManifestId, RelationshipEventId},
    limits::{
        FROZEN_RELATIONSHIP_LANE_PROOF_BYTES, RELATIONSHIP_FREEZE_OPENING_BYTES,
        RELATIONSHIP_FREEZE_OPENINGS, RELATIONSHIP_LANE_EVENTS, RELATIONSHIP_LANE_OVERFLOW_EVENTS,
        RELATIONSHIP_LANE_PROOF_BYTES, SIGNED_RELATIONSHIP_EVENT_BYTES,
    },
    relationship::{RelationshipEventIdBody, SignedRelationshipEvent, event_sort_key, follows},
    relationship_smt::RelationshipLaneFreezeOpening,
    wire::SparseMerkleRoot,
};
use hub_crypto::verify_relationship_event_signature;

use crate::{
    governance::{
        CompleteGovernance, DeviceGenerationState, FreezeConstraint, FreezeRestatement,
        GovernanceReduction,
    },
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
    /// L11: the relationship incarnation; each incarnation has its own lanes, which start at
    /// epoch zero, sequence one, and are never a fork of another incarnation's.
    pub incarnation: RelationshipEventId,
}

impl RelationshipLaneSelector {
    /// The lane `event` belongs to.
    #[must_use]
    pub fn of(event: &SignedRelationshipEvent) -> Self {
        Self::of_body(&event.unsigned.id_body)
    }

    /// The lane an event with id body `body` belongs to.
    #[must_use]
    pub fn of_body(body: &RelationshipEventIdBody) -> Self {
        Self {
            event_account: body.account_id,
            peer_account: body.peer_account,
            device_id: body.author_device_id,
            device_generation: body.author_device_generation,
            incarnation: body.incarnation(),
        }
    }

    /// The lane `head` is the head of.
    #[must_use]
    pub fn of_head(head: &hub_core::relationship_smt::RelationshipLaneHead) -> Self {
        Self {
            event_account: head.account_id,
            peer_account: head.peer_account,
            device_id: head.device_id,
            device_generation: head.device_generation,
            incarnation: head.incarnation,
        }
    }

    /// The lane a trusted head of an account view is the head of.
    #[must_use]
    pub fn of_trusted_head(head: &hub_core::view::TrustedRelationshipLaneHead) -> Self {
        Self {
            event_account: head.event_account,
            peer_account: head.peer_account,
            device_id: head.device_id,
            device_generation: head.device_generation,
            incarnation: head.incarnation,
        }
    }

    #[must_use]
    pub fn is_valid(self) -> bool {
        self.event_account != self.peer_account
            && self.device_generation != 0
            && self.incarnation.as_bytes() != &[0; 32]
    }
}

#[derive(Clone)]
pub struct RelationshipLaneInput<'a> {
    pub selector: RelationshipLaneSelector,
    pub governance: &'a CompleteGovernance,
    pub events: &'a [SignedRelationshipEvent],
    pub freeze_openings: &'a [RelationshipLaneFreezeOpening],
    pub manifests: &'a ManifestCatalog,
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
            overflowed: false,
            verified_event_count,
            selector_evidence_present,
        }
    }

    /// Marks the lane's generation as removed by `governance_op_id`, as a frozen lane is.
    pub(crate) fn freeze_for_test(&mut self, governance_op_id: GovernanceOpId) {
        self.effective_freezes
            .push(EffectiveRelationshipFreeze { governance_op_id });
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
        let proven = RelationshipLaneSelector::of_head(head) == self.selector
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

    /// ADR 0065: the events of a lane proof for the accepted `target`: its path back to the start
    /// of its epoch, then, for a later epoch, the closing event before it and as much of the end
    /// of that epoch as fits, at most 64 events in lane order. `None` when `target` is not
    /// accepted.
    #[must_use]
    pub fn proof_events(
        &self,
        target: RelationshipEventId,
    ) -> Option<Vec<SignedRelationshipEvent>> {
        let accepted: BTreeMap<_, _> = self
            .accepted
            .iter()
            .map(|event| (event.unsigned.event_id, event))
            .collect();
        let target_event = accepted.get(&target)?;
        let epoch = target_event.unsigned.id_body.lane_epoch();
        let mut proof = Vec::new();
        let mut current = Some(target);
        while let Some(id) = current {
            let Some(event) = accepted.get(&id) else {
                break;
            };
            let body = &event.unsigned.id_body;
            if body.lane_epoch() != epoch || proof.len() == RELATIONSHIP_LANE_EVENTS {
                break;
            }
            proof.push((*event).clone());
            current = body.lane_predecessor();
        }
        while let Some(id) = current {
            let Some(event) = accepted.get(&id) else {
                break;
            };
            if proof.len() == RELATIONSHIP_LANE_EVENTS
                || event.unsigned.id_body.lane_epoch() + 1 != epoch
            {
                break;
            }
            proof.push((*event).clone());
            current = event.unsigned.id_body.previous_event_id;
        }
        proof.sort_by_key(event_sort_key);
        Some(proof)
    }

    #[must_use]
    pub fn verified_event_count(&self) -> usize {
        self.verified_event_count
    }

    #[must_use]
    pub fn selector_evidence_present(&self) -> bool {
        self.selector_evidence_present
    }

    /// VB-4: whether one epoch of the lane holds more events than an epoch may (65 valid, or
    /// more than 65 at all). Such a lane is denied in reduction -- none of its events counts --
    /// while the document that carries it still commits, so siblings converge on it.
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
    // VB-4: a lane epoch past its overflow size is denied, never refused: the union carrying it
    // commits, and none of its events counts. ADR 0065: the bound is per epoch.
    if max_epoch_count(input.events.iter()) > RELATIONSHIP_LANE_OVERFLOW_EVENTS {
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
    let ordinary_raw_size = max_epoch_count(input.events.iter()) <= 64;
    if ordinary_raw_size {
        enforce_raw_lane_bytes(raw_event_bytes)?;
    }

    let grouped = group_by_id(input.events);

    let mut output = empty_output(input.selector, input.governance);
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
            input.governance.reduction(),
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

    if max_epoch_count(valid.values()) == RELATIONSHIP_LANE_OVERFLOW_EVENTS {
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
        accept_segments(graph, &mut output);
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
    reduction: &GovernanceReduction,
    manifests: &ManifestCatalog,
) -> Candidate {
    copies.sort_by_key(|event| copy_rank(event));
    let mut buffered = None;
    let mut rejected: Option<RelationshipLaneRejectionReason> = None;
    for event in copies {
        match validate_copy(
            event,
            selector,
            generation,
            accepted_governance,
            reduction,
            manifests,
        ) {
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
    reduction: &GovernanceReduction,
    manifests: &ManifestCatalog,
) -> Result<(), CopyFailure> {
    event.validate_integrity().map_err(|_| {
        CopyFailure::Rejected(RelationshipLaneRejectionReason::InvalidCanonicalEvent)
    })?;
    let body = &event.unsigned.id_body;
    if RelationshipLaneSelector::of(event) != selector {
        return Err(CopyFailure::Rejected(
            RelationshipLaneRejectionReason::WrongSelector,
        ));
    }
    let signing_key = authorization::authorize_author(
        selector,
        body.author_manifest_id,
        generation,
        accepted_governance,
        reduction,
        manifests,
    )?;
    verify_signature_once(signing_key, event)
        .map_err(|()| CopyFailure::Rejected(RelationshipLaneRejectionReason::InvalidSignature))
}

/// Signatures this process verified, as digests of (key, event id, signature): a lane event is
/// content-addressed and immutable, so its signature under one key verifies once. A reduction
/// re-reads a pair's whole history; without this every action would re-verify every signature
/// it ever held (cost growing with history). Bounded: the set starts over when full.
static VERIFIED_SIGNATURES: std::sync::Mutex<BTreeSet<[u8; 32]>> =
    std::sync::Mutex::new(BTreeSet::new());
/// bound: live -- an in-memory cache; the set starts over when full.
const VERIFIED_SIGNATURES_HELD: usize = 1 << 16;
thread_local! {
    static SIGNATURE_VERIFICATIONS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many relationship event signatures this thread actually verified (memo misses): the
/// per-action work a reduction does on signatures, which must not grow with history.
#[must_use]
pub fn relationship_signature_verifications() -> u64 {
    SIGNATURE_VERIFICATIONS.with(std::cell::Cell::get)
}

/// Drops every remembered signature verification, so nothing of an account that left stays in
/// this process (an account swap).
pub fn forget_verified_relationship_signatures() {
    if let Ok(mut set) = VERIFIED_SIGNATURES.lock() {
        set.clear();
    }
}

fn verify_signature_once(
    signing_key: hub_core::wire::Ed25519PublicKey,
    event: &SignedRelationshipEvent,
) -> Result<(), ()> {
    let mut hasher = blake3::Hasher::new();
    hasher.update(signing_key.as_bytes());
    hasher.update(event.unsigned.event_id.as_bytes());
    hasher.update(&event.device_signature.into_bytes());
    let digest = *hasher.finalize().as_bytes();
    let held = |set: &BTreeSet<[u8; 32]>| set.contains(&digest);
    if VERIFIED_SIGNATURES
        .lock()
        .map(|set| held(&set))
        .unwrap_or(false)
    {
        return Ok(());
    }
    SIGNATURE_VERIFICATIONS.with(|count| count.set(count.get() + 1));
    verify_relationship_event_signature(signing_key, event).map_err(|_| ())?;
    if let Ok(mut set) = VERIFIED_SIGNATURES.lock() {
        if set.len() >= VERIFIED_SIGNATURES_HELD {
            set.clear();
        }
        set.insert(digest);
    }
    Ok(())
}

/// The most events any one lane epoch holds among `events`, copies included (ADR 0065).
fn max_epoch_count<'a>(events: impl Iterator<Item = &'a SignedRelationshipEvent>) -> usize {
    let mut counts = BTreeMap::<u32, usize>::new();
    for event in events {
        *counts
            .entry(event.unsigned.id_body.lane_epoch())
            .or_default() += 1;
    }
    counts.into_values().max().unwrap_or(0)
}

/// Checks each event's raw size and returns the raw bytes of the largest lane epoch: a lane
/// carrier holds one epoch (ADR 0065), so its byte bound is per epoch.
fn preflight_events(
    events: &[SignedRelationshipEvent],
) -> Result<usize, RelationshipLaneReduceError> {
    let mut totals = BTreeMap::<u32, usize>::new();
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
        let total = totals
            .entry(event.unsigned.id_body.lane_epoch())
            .or_default();
        *total = total.saturating_add(actual);
    }
    Ok(totals.into_values().max().unwrap_or(0))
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
    // Valid events this pass held back for a missing predecessor, by id.
    let mut waiting = BTreeMap::new();

    for event in ordered {
        let id = event.unsigned.event_id;
        let body = &event.unsigned.id_body;
        let Some(predecessor) = body.lane_predecessor() else {
            anchors.insert(id, body.author_manifest_id);
            complete.insert(id, event);
            continue;
        };
        if !complete.contains_key(&predecessor)
            && body.lane_seq == 1
            && waiting
                .get(&predecessor)
                .is_some_and(|closing: &SignedRelationshipEvent| {
                    opens_after(&closing.unsigned.id_body, body)
                })
        {
            // ADR 0065: a signed closing event opens the next epoch even where this holder lacks
            // events before it (a carrier of a later epoch holds only that closing event). It
            // starts a segment of the lane; see `accept_segments` for how segments combine.
            let closing: SignedRelationshipEvent =
                waiting.remove(&predecessor).expect("waiting closing event");
            output.buffered.retain(|item| item.event_id != predecessor);
            buffered_ids.remove(&predecessor);
            anchors.insert(predecessor, closing.unsigned.id_body.author_manifest_id);
            complete.insert(predecessor, closing);
        }
        let Some(previous) = complete.get(&predecessor) else {
            if buffered_ids.contains(&predecessor) {
                output.buffered.push(BufferedRelationshipEvent {
                    event_id: id,
                    reason: RelationshipLaneBufferReason::PredecessorBuffered { predecessor },
                });
                buffered_ids.insert(id);
                waiting.insert(id, event);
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
                waiting.insert(id, event);
            }
            continue;
        };
        if !opens_after(&previous.unsigned.id_body, body) {
            output.rejected.push(RejectedRelationshipEvent {
                event_id: id,
                reason: RelationshipLaneRejectionReason::InvalidPredecessor { predecessor },
            });
            rejected_ids.insert(id);
            continue;
        }
        // A new epoch may take a new authorization anchor (ADR 0065): a manifest change never
        // strands a lane, because the device closes the epoch under the old one.
        let anchor = if body.lane_seq == 1 {
            body.author_manifest_id
        } else {
            anchors[&predecessor]
        };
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
    LaneGraph { complete }
}

/// One segment of a lane's complete events: its root (the lane's first event, or (ADR 0065) a
/// signed closing event whose earlier history this holder lacks) and its members in lane order.
struct Segment<'a> {
    root: &'a SignedRelationshipEvent,
    members: Vec<&'a SignedRelationshipEvent>,
}

/// The lane's segments in lane order, each member placed once (one pass over the events).
fn segments(complete: &BTreeMap<RelationshipEventId, SignedRelationshipEvent>) -> Vec<Segment<'_>> {
    let mut ordered: Vec<_> = complete.values().collect();
    ordered.sort_by_key(|event| event_sort_key(event));
    let mut root_of = BTreeMap::<RelationshipEventId, usize>::new();
    let mut segments: Vec<Segment<'_>> = Vec::new();
    for event in ordered {
        let id = event.unsigned.event_id;
        let index = match event
            .unsigned
            .id_body
            .lane_predecessor()
            .and_then(|previous| root_of.get(&previous).copied())
        {
            Some(index) => index,
            None => {
                segments.push(Segment {
                    root: event,
                    members: Vec::new(),
                });
                segments.len() - 1
            }
        };
        root_of.insert(id, index);
        segments[index].members.push(event);
    }
    segments
}

/// Whether `root` starts a segment that conflicts with what the earlier segments reached (their
/// highest position): only a closing event may start a later segment, and only past it. The
/// earlier segments holding the closing event's own place, or the place before it, means two
/// histories of one place: fork evidence.
fn overlaps(root: &SignedRelationshipEvent, reached: Option<(u32, u32)>) -> bool {
    let Some(top) = reached else {
        return false;
    };
    let (epoch, seq) = root.unsigned.id_body.lane_position();
    !root.unsigned.id_body.closes_lane_epoch() || top >= (epoch, seq.saturating_sub(1))
}

/// The highest position among `members`.
fn top_position(members: &[&SignedRelationshipEvent]) -> Option<(u32, u32)> {
    members
        .iter()
        .map(|event| event.unsigned.id_body.lane_position())
        .max()
}

/// The common prefix of the paths from `heads` back to their segment's root.
fn segment_prefix(
    heads: &[RelationshipEventId],
    complete: &BTreeMap<RelationshipEventId, SignedRelationshipEvent>,
) -> Vec<RelationshipEventId> {
    let paths: Vec<_> = heads
        .iter()
        .filter_map(|head| path_to_root(*head, complete))
        .collect();
    common_prefix(&paths)
}

/// The members of `segment` no other member follows.
fn segment_heads(segment: &Segment<'_>) -> Vec<RelationshipEventId> {
    let predecessors: BTreeSet<_> = segment
        .members
        .iter()
        .filter_map(|event| event.unsigned.id_body.lane_predecessor())
        .collect();
    segment
        .members
        .iter()
        .map(|event| event.unsigned.event_id)
        .filter(|id| !predecessors.contains(id))
        .collect()
}

/// Walks the lane's segments in order with the rules both the unfrozen and the frozen
/// reduction share: a segment keeps the common prefix of its heads; a fork inside a segment, two
/// segments starting at one place, or a segment overlapping an earlier one ends the lane there.
/// `stop_at` (a frozen lane's cutoff segment) ends the walk before that segment. Returns the
/// accepted ids, the rejection of each other walked member, and whether the walk ended on fork
/// evidence, with the highest position reached.
struct SegmentWalk {
    accepted: BTreeSet<RelationshipEventId>,
    reasons: BTreeMap<RelationshipEventId, RelationshipLaneRejectionReason>,
    ended: bool,
    reached: Option<(u32, u32)>,
}

fn walk_segments(
    segments: &[Segment<'_>],
    stop_at: usize,
    complete: &BTreeMap<RelationshipEventId, SignedRelationshipEvent>,
) -> SegmentWalk {
    let mut walk = SegmentWalk {
        accepted: BTreeSet::new(),
        reasons: BTreeMap::new(),
        ended: false,
        reached: None,
    };
    for (index, segment) in segments.iter().enumerate().take(stop_at) {
        let position = segment.root.unsigned.id_body.lane_position();
        let starts_together = segments
            .get(index + 1)
            .is_some_and(|next| next.root.unsigned.id_body.lane_position() == position)
            || index
                .checked_sub(1)
                .and_then(|previous| segments.get(previous))
                .is_some_and(|previous| previous.root.unsigned.id_body.lane_position() == position);
        if walk.ended || starts_together || overlaps(segment.root, walk.reached) {
            walk.ended = true;
            for event in &segment.members {
                walk.reasons.insert(
                    event.unsigned.event_id,
                    RelationshipLaneRejectionReason::Fork { divergence_seq: 1 },
                );
            }
            continue;
        }
        let heads = segment_heads(segment);
        let prefix = segment_prefix(&heads, complete);
        let divergence_seq = prefix.len().saturating_add(1) as u16;
        let prefix: BTreeSet<_> = prefix.into_iter().collect();
        for event in &segment.members {
            let id = event.unsigned.event_id;
            if prefix.contains(&id) {
                walk.accepted.insert(id);
            } else {
                walk.reasons
                    .insert(id, RelationshipLaneRejectionReason::Fork { divergence_seq });
            }
        }
        walk.ended |= heads.len() > 1;
        walk.reached = walk.reached.max(top_position(&segment.members));
    }
    walk
}

/// Accepts what an unfrozen lane's complete events prove: with the whole history there is one
/// segment and this is the common prefix of all heads, as for one continuous lane.
fn accept_segments(graph: LaneGraph, output: &mut RelationshipLaneReduction) {
    let segments = segments(&graph.complete);
    let walk = walk_segments(&segments, segments.len(), &graph.complete);
    drop(segments);
    finish_walk(
        graph,
        walk,
        output,
        RelationshipLaneRejectionReason::Fork { divergence_seq: 1 },
    );
}

fn finish_walk(
    graph: LaneGraph,
    walk: SegmentWalk,
    output: &mut RelationshipLaneReduction,
    fallback: RelationshipLaneRejectionReason,
) {
    for (event_id, event) in graph.complete {
        if walk.accepted.contains(&event_id) {
            output.accepted.push(event);
        } else {
            output.rejected.push(RejectedRelationshipEvent {
                event_id,
                reason: walk.reasons.get(&event_id).copied().unwrap_or(fallback),
            });
        }
    }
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

    // ADR 0065: the cutoff is the earliest segment holding a selected head; earlier segments
    // count as an unfrozen lane's would (a holder lacking the events between two segments keeps
    // what a holder of the whole history keeps), and nothing after the cutoff counts.
    let segments = segments(&graph.complete);
    let segment_of = |id: RelationshipEventId| {
        segments.iter().position(|segment| {
            segment
                .members
                .iter()
                .any(|event| event.unsigned.event_id == id)
        })
    };
    let cutoff = selected_heads
        .iter()
        .filter_map(|head| segment_of(*head))
        .min()
        .unwrap_or(0);
    let mut walk = walk_segments(&segments, cutoff, &graph.complete);
    if let Some(segment) = segments.get(cutoff)
        && !walk.ended
        && !overlaps(segment.root, walk.reached)
    {
        let heads: Vec<_> = selected_heads
            .iter()
            .copied()
            .filter(|head| segment_of(*head) == Some(cutoff))
            .collect();
        walk.accepted
            .extend(segment_prefix(&heads, &graph.complete));
    }
    drop(segments);
    finish_walk(
        graph,
        walk,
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

/// [`follows`], with ADR 0065's rate rule: an epoch closed before its last slot opens the next
/// one only under another manifest (a manifest change is the one reason to close early), so a
/// device cannot churn epochs.
fn opens_after(previous: &RelationshipEventIdBody, next: &RelationshipEventIdBody) -> bool {
    follows(previous, next)
        && !(previous.closes_lane_epoch()
            && previous.lane_seq < RELATIONSHIP_LANE_EVENTS_U32
            && previous.author_manifest_id == next.author_manifest_id)
}

const RELATIONSHIP_LANE_EVENTS_U32: u32 = hub_core::limits::RELATIONSHIP_LANE_EVENTS as u32;

fn path_to_root(
    head: RelationshipEventId,
    events: &BTreeMap<RelationshipEventId, SignedRelationshipEvent>,
) -> Option<Vec<RelationshipEventId>> {
    let mut reversed = Vec::new();
    let mut current = head;
    for _ in 0..=events.len() {
        let event = events.get(&current)?;
        reversed.push(current);
        match event.unsigned.id_body.lane_predecessor() {
            Some(previous) if events.contains_key(&previous) => current = previous,
            // The lane's first event, or a closing event the carrier starts at (ADR 0065):
            // the reduction already admitted it as a start.
            Some(_) if event.unsigned.id_body.closes_lane_epoch() => {
                reversed.reverse();
                return Some(reversed);
            }
            Some(_) => return None,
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

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{
        bounded::{BoundedBytes, BoundedVec},
        ids::FriendRequestId,
        relationship::{
            RelationshipContactRemoved, RelationshipEventIdExtensions, RelationshipEventUnsigned,
            derive_relationship_event_id,
        },
        relationship_smt::{
            RelationshipLaneHead, RelationshipLaneMap, derive_relationship_lane_map_key,
        },
        wire::{Ed25519Signature, RelationshipEventKind, WireVersion},
    };

    #[test]
    fn relationship_lane_guessed_cutoff_cannot_admit_a_later_event() {
        let peer = AccountId::from_bytes([2; 32]);
        let accepted = RelationshipEventId::from_bytes([4; 32]);
        let event = |lane_seq, previous_event_id| {
            let body = RelationshipContactRemoved {
                version: WireVersion::new(),
                request_id: FriendRequestId::from_bytes([5; 16]),
                peer_account: peer,
                accepted_event_id: accepted,
                ext: Default::default(),
            };
            let id_body = RelationshipEventIdBody {
                version: WireVersion::new(),
                account_id: AccountId::from_bytes([1; 32]),
                peer_account: peer,
                author_device_id: DeviceId::from_bytes([3; 32]),
                author_device_generation: 1,
                author_manifest_id: ManifestId::from_bytes([6; 32]),
                lane_seq,
                previous_event_id,
                causal_parents: BoundedVec::new(vec![accepted]).unwrap(),
                created_at_ms: u64::from(lane_seq),
                event_kind: RelationshipEventKind::CONTACT_REMOVED,
                event_body: BoundedBytes::new(encode_canonical_body(&body).unwrap()).unwrap(),
                ext: RelationshipEventIdExtensions::at(accepted, 0, None),
            };
            SignedRelationshipEvent {
                version: WireVersion::new(),
                unsigned: RelationshipEventUnsigned {
                    version: WireVersion::new(),
                    event_id: derive_relationship_event_id(&id_body).unwrap(),
                    id_body,
                },
                // At this stage the reducer is given an already validated lane graph.
                device_signature: Ed25519Signature::from_bytes([7; 64]),
            }
        };
        let first = event(1, None);
        let later = event(2, Some(first.unsigned.event_id));
        let selector = RelationshipLaneSelector::of(&first);
        let removal = GovernanceOpId::from_bytes([8; 32]);
        let opening = |event: &SignedRelationshipEvent| {
            let lane_head = RelationshipLaneHead {
                version: WireVersion::new(),
                account_id: selector.event_account,
                peer_account: selector.peer_account,
                device_id: selector.device_id,
                device_generation: selector.device_generation,
                incarnation: selector.incarnation,
                lane_seq: event.unsigned.id_body.lane_seq,
                event_id: event.unsigned.event_id,
            };
            let map = RelationshipLaneMap::from_heads(std::slice::from_ref(&lane_head)).unwrap();
            let map_key = derive_relationship_lane_map_key(&lane_head.key_body()).unwrap();
            (
                map.root(),
                RelationshipLaneFreezeOpening {
                    version: WireVersion::new(),
                    revoke_governance_op_id: removal,
                    map_key,
                    proof: map.opening(map_key).unwrap(),
                    lane_head,
                },
            )
        };
        let (root, original) = opening(&first);
        let (_, guessed) = opening(&later);
        let freeze = FreezeConstraint {
            governance_op_id: removal,
            frozen_seq: 0,
            frozen_head: None,
            relationship_lane_map_root: root,
            room_lane_map_root: None,
            revoked_at_ms: 1,
        };
        let reduce = |openings: &[RelationshipLaneFreezeOpening]| {
            let graph = LaneGraph {
                complete: [&first, &later]
                    .into_iter()
                    .map(|event| (event.unsigned.event_id, event.clone()))
                    .collect(),
            };
            let mut result =
                RelationshipLaneReduction::from_test(selector, Vec::new(), vec![removal], 2, true);
            reduce_frozen(
                selector,
                graph,
                std::slice::from_ref(&freeze),
                &[],
                openings,
                &mut result,
            );
            result
        };
        let without_proof = reduce(&[]);
        assert!(without_proof.accepted().is_empty());
        assert_eq!(without_proof.buffered.len(), 2);
        let guessed = reduce(&[guessed]);
        assert!(guessed.accepted().is_empty());
        assert_eq!(guessed.rejected.len(), 2);
        assert!(
            guessed
                .rejected
                .iter()
                .all(|event| event.reason == RelationshipLaneRejectionReason::InvalidFreezeOpening)
        );
        let proved = reduce(&[original]);
        assert_eq!(proved.accepted(), std::slice::from_ref(&first));
        assert_eq!(
            proved.rejected,
            vec![RejectedRelationshipEvent {
                event_id: later.unsigned.event_id,
                reason: RelationshipLaneRejectionReason::FreezeExcluded,
            }]
        );
    }
}
