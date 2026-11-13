use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    codec::{CanonicalWireError, decode_canonical_body},
    ids::{AccountId, DeviceId, FriendRequestId, OperationId, RelationshipEventId},
    relationship_policy::{
        ContactBlocked, ContactUnblocked, PrivateRelationshipPolicyPayload,
        RelationshipLaneOverflowed, RelationshipRetired, RelationshipSelectorOverflowed,
        RequestExpired, RequestIgnored,
    },
    wire::{DeviceOperationKind, PrivateRelationshipPolicyCode},
};

use crate::{
    relationship_pair::{PublicRelationshipEventKind, RelationshipPairReduction},
    source::AcceptedSourceOperation,
};

pub const MAX_PRIVATE_RELATIONSHIP_POLICIES: usize = 4_096;
pub const MAX_PRIVATE_RELATIONSHIP_POLICY_EDGES: usize = 262_144;
pub const MAX_PRIVATE_RELATIONSHIP_POLICY_TRAVERSAL_STEPS: usize = 1_000_000;
pub const MAX_UNSCOPED_PRIVATE_POLICY_REJECTIONS: usize = 4_096;

#[derive(Clone, Copy)]
pub struct PrivateRelationshipPolicyInput<'a> {
    pub local_account: AccountId,
    pub peer_account: AccountId,
    pub source_operations: &'a [&'a AcceptedSourceOperation],
    pub public_pair: &'a RelationshipPairReduction,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrivateRelationshipPolicyKind {
    Ignore,
    Block,
    Unblock,
    Expire,
    LaneOverflow,
    SelectorOverflow,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrivateRelationshipOverflowPolicy {
    Lane(RelationshipLaneOverflowed),
    Selector(RelationshipSelectorOverflowed),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcceptedPrivateRelationshipPolicy {
    pub operation_id: OperationId,
    /// The signed creation time of the policy's operation, by its author device's clock.
    pub created_at_ms: u64,
    pub kind: PrivateRelationshipPolicyKind,
    pub request_id: Option<FriendRequestId>,
    pub relationship_reference: Option<RelationshipEventId>,
    pub operation_reference: Option<OperationId>,
    pub overflow: Option<PrivateRelationshipOverflowPolicy>,
    pub operation_parents: Vec<OperationId>,
    pub relationship_parents: Vec<RelationshipEventId>,
    pub source_policy_parent_id: Option<OperationId>,
}

/// A structurally admitted RETIRE, kept outside the contact policy DAG.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrivateRelationshipRetirement {
    pub operation_id: OperationId,
    pub peer_account: AccountId,
    pub relationship_parents: Vec<RelationshipEventId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrivateRelationshipPolicyBufferReason {
    MissingOperationParent { operation_id: OperationId },
    OperationParentBuffered { operation_id: OperationId },
    MissingRelationshipParent { event_id: RelationshipEventId },
    RelationshipParentBuffered { event_id: RelationshipEventId },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PrivateRelationshipPolicyRejectionReason {
    WrongAccount,
    WrongPeer,
    InvalidPayload,
    SelfOperationParent,
    OperationParentRejected { operation_id: OperationId },
    RelationshipParentRejected { event_id: RelationshipEventId },
    WrongReferencedKind { event_id: RelationshipEventId },
    WrongReferencedAuthor { event_id: RelationshipEventId },
    RequestMismatch,
    WrongOperationReference { operation_id: OperationId },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BufferedPrivateRelationshipPolicy {
    pub operation_id: OperationId,
    pub reason: PrivateRelationshipPolicyBufferReason,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RejectedPrivateRelationshipPolicy {
    pub operation_id: OperationId,
    pub reason: PrivateRelationshipPolicyRejectionReason,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrivateRelationshipPolicyReduction {
    local_account: AccountId,
    peer_account: AccountId,
    accepted: Vec<AcceptedPrivateRelationshipPolicy>,
    retirements: Vec<PrivateRelationshipRetirement>,
    buffered: Vec<BufferedPrivateRelationshipPolicy>,
    rejected: Vec<RejectedPrivateRelationshipPolicy>,
    unscoped_rejected: Vec<RejectedPrivateRelationshipPolicy>,
    unscoped_rejection_overflowed: bool,
}

impl PrivateRelationshipPolicyReduction {
    #[must_use]
    pub fn local_account(&self) -> AccountId {
        self.local_account
    }

    #[must_use]
    pub fn peer_account(&self) -> AccountId {
        self.peer_account
    }

    #[must_use]
    pub fn accepted(&self) -> &[AcceptedPrivateRelationshipPolicy] {
        &self.accepted
    }

    #[must_use]
    pub fn retirements(&self) -> &[PrivateRelationshipRetirement] {
        &self.retirements
    }

    #[must_use]
    pub fn buffered(&self) -> &[BufferedPrivateRelationshipPolicy] {
        &self.buffered
    }

    #[must_use]
    pub fn rejected(&self) -> &[RejectedPrivateRelationshipPolicy] {
        &self.rejected
    }

    /// Malformed policies whose peer cannot be decoded safely.
    #[must_use]
    pub fn unscoped_rejected(&self) -> &[RejectedPrivateRelationshipPolicy] {
        &self.unscoped_rejected
    }

    #[must_use]
    pub fn unscoped_rejection_overflowed(&self) -> bool {
        self.unscoped_rejection_overflowed
    }

    /// Every block of the peer this reduction accepts, each with the signed time it was made
    /// and, once an accepted unblock names it, the signed time of the earliest such unblock:
    /// when the local account blocked the peer, by its own devices' clocks. In block order.
    #[must_use]
    pub fn block_intervals(&self) -> Vec<BlockInterval> {
        let mut unblocked: BTreeMap<OperationId, u64> = BTreeMap::new();
        for policy in &self.accepted {
            if policy.kind == PrivateRelationshipPolicyKind::Unblock
                && let Some(block) = policy.operation_reference
            {
                unblocked
                    .entry(block)
                    .and_modify(|at| *at = (*at).min(policy.created_at_ms))
                    .or_insert(policy.created_at_ms);
            }
        }
        let mut intervals: Vec<BlockInterval> = self
            .accepted
            .iter()
            .filter(|policy| policy.kind == PrivateRelationshipPolicyKind::Block)
            .map(|policy| BlockInterval {
                block_operation_id: policy.operation_id,
                blocked_at_ms: policy.created_at_ms,
                unblocked_at_ms: unblocked.get(&policy.operation_id).copied(),
            })
            .collect();
        intervals.sort_by_key(|interval| (interval.blocked_at_ms, interval.block_operation_id));
        intervals
    }
}

/// One block of a peer as the local account's signed policies tell it (swarm finding,
/// 2026-10-11): from the block's signed time to the signed time of the unblock that lifted it,
/// or still standing. A message the peer wrote inside it is never shown, not even after the
/// unblock, as on Discord.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockInterval {
    pub block_operation_id: OperationId,
    pub blocked_at_ms: u64,
    pub unblocked_at_ms: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PrivateRelationshipPolicyReduceError {
    #[error("private relationship policy accounts must differ")]
    InvalidPair,
    #[error("public relationship reduction belongs to another account pair")]
    PublicPairMismatch,
    #[error("private relationship policy operation count exceeds limit: {actual} > {limit}")]
    OperationLimit { actual: usize, limit: usize },
    #[error("private relationship policy edge count exceeds limit: {actual} > {limit}")]
    EdgeLimit { actual: usize, limit: usize },
    #[error("private relationship policy traversal exceeds deterministic limit: {limit}")]
    TraversalLimit { limit: usize },
    #[error("private relationship policy input contains conflicting copies of one operation")]
    DuplicateOperationConflict,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum PolicyBody {
    Ignore(RequestIgnored),
    Block(ContactBlocked),
    Unblock(ContactUnblocked),
    Expire(RequestExpired),
    LaneOverflow(RelationshipLaneOverflowed),
    SelectorOverflow(RelationshipSelectorOverflowed),
    Retire(RelationshipRetired),
}

impl PolicyBody {
    fn concerns_pair(&self, local_account: AccountId, peer_account: AccountId) -> bool {
        match self {
            Self::Ignore(body) => body.peer_account == peer_account,
            Self::Block(body) => body.peer_account == peer_account,
            Self::Unblock(body) => body.peer_account == peer_account,
            Self::Expire(body) => body.peer_account == peer_account,
            Self::Retire(body) => body.peer_account == peer_account,
            Self::LaneOverflow(body) => {
                (body.event_account, body.peer_account) == (local_account, peer_account)
                    || (body.event_account, body.peer_account) == (peer_account, local_account)
            }
            Self::SelectorOverflow(body) => {
                (body.event_account, body.peer_account) == (local_account, peer_account)
                    || (body.event_account, body.peer_account) == (peer_account, local_account)
            }
        }
    }

    /// The one peer this policy concerns, if it concerns one of `local_account`'s pairs.
    fn peer(&self, local_account: AccountId) -> Option<AccountId> {
        let peer = match self {
            Self::Ignore(body) => body.peer_account,
            Self::Block(body) => body.peer_account,
            Self::Unblock(body) => body.peer_account,
            Self::Expire(body) => body.peer_account,
            Self::Retire(body) => body.peer_account,
            Self::LaneOverflow(body) => {
                other_account(local_account, body.event_account, body.peer_account)?
            }
            Self::SelectorOverflow(body) => {
                other_account(local_account, body.event_account, body.peer_account)?
            }
        };
        (peer != local_account).then_some(peer)
    }

    fn summary(
        &self,
        operation_id: OperationId,
        created_at_ms: u64,
        operation_parents: &[OperationId],
        relationship_parents: &[RelationshipEventId],
        source_policy_parent_id: Option<OperationId>,
    ) -> Option<AcceptedPrivateRelationshipPolicy> {
        let (kind, request_id, relationship_reference, operation_reference, overflow) = match self {
            Self::Retire(_) => return None,
            Self::Ignore(body) => (
                PrivateRelationshipPolicyKind::Ignore,
                Some(body.request_id),
                Some(body.requested_event_id),
                None,
                None,
            ),
            Self::Block(body) => (
                PrivateRelationshipPolicyKind::Block,
                body.request_id,
                None,
                None,
                None,
            ),
            Self::Unblock(body) => (
                PrivateRelationshipPolicyKind::Unblock,
                None,
                None,
                Some(body.blocked_operation_id),
                None,
            ),
            Self::Expire(body) => (
                PrivateRelationshipPolicyKind::Expire,
                Some(body.request_id),
                Some(body.requested_event_id),
                body.ignored_operation_id,
                None,
            ),
            Self::LaneOverflow(body) => (
                PrivateRelationshipPolicyKind::LaneOverflow,
                None,
                None,
                None,
                Some(PrivateRelationshipOverflowPolicy::Lane(body.clone())),
            ),
            Self::SelectorOverflow(body) => (
                PrivateRelationshipPolicyKind::SelectorOverflow,
                None,
                None,
                None,
                Some(PrivateRelationshipOverflowPolicy::Selector(body.clone())),
            ),
        };
        Some(AcceptedPrivateRelationshipPolicy {
            operation_id,
            created_at_ms,
            kind,
            request_id,
            relationship_reference,
            operation_reference,
            overflow,
            operation_parents: operation_parents.to_vec(),
            relationship_parents: relationship_parents.to_vec(),
            source_policy_parent_id,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Candidate {
    operation_id: OperationId,
    created_at_ms: u64,
    operation_parents: Vec<OperationId>,
    relationship_parents: Vec<RelationshipEventId>,
    body: PolicyBody,
    source_device_id: DeviceId,
    source_device_generation: u32,
    source_seq: u64,
    initial_rejection: Option<PrivateRelationshipPolicyRejectionReason>,
}

struct CandidateCollection {
    candidates: BTreeMap<OperationId, Candidate>,
    parent_statuses: BTreeMap<OperationId, Status>,
    unscoped_rejections: Vec<RejectedPrivateRelationshipPolicy>,
    unscoped_rejection_overflowed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    Pending,
    Visiting,
    Accepted,
    Buffered(PrivateRelationshipPolicyBufferReason),
    Rejected(PrivateRelationshipPolicyRejectionReason),
}

/// Plan slice S40c: every account `local_account`'s accepted source
/// operations name in a block policy, whatever else stands between the two.
/// An account blocked with no request between them has no relationship
/// document to reduce, so the account view reduces these pairs too, and the
/// block shows as a contact however it came about.
#[must_use]
pub fn blocked_policy_peers(
    local_account: AccountId,
    source_operations: &[&AcceptedSourceOperation],
) -> BTreeSet<AccountId> {
    source_operations
        .iter()
        .filter_map(
            |accepted| match decode_candidate(local_account, accepted.operation()) {
                Some(Ok(Candidate {
                    body: PolicyBody::Block(body),
                    ..
                })) if body.peer_account != local_account => Some(body.peer_account),
                _ => None,
            },
        )
        .collect()
}

/// VB-5: `local_account`'s private relationship policies among `source_operations`, each decoded
/// once and grouped by the peer it concerns, so an account view reduces each pair over its own
/// policies instead of scanning every operation once per pair. A policy that concerns no pair
/// is left out; one resting on another pair's policy finds no parent and does not stand.
#[must_use]
pub fn group_private_policies_by_peer<'a>(
    local_account: AccountId,
    source_operations: &[&'a AcceptedSourceOperation],
) -> BTreeMap<AccountId, Vec<&'a AcceptedSourceOperation>> {
    let mut grouped = BTreeMap::<AccountId, Vec<&'a AcceptedSourceOperation>>::new();
    for accepted in source_operations {
        if let Some(Ok(candidate)) = decode_candidate(local_account, accepted.operation())
            && let Some(peer) = candidate.body.peer(local_account)
        {
            grouped.entry(peer).or_default().push(*accepted);
        }
    }
    grouped
}

/// The account of the (`event_account`, `peer_account`) pair other than `local_account`, when the
/// pair is one of `local_account`'s.
fn other_account(
    local_account: AccountId,
    event_account: AccountId,
    peer_account: AccountId,
) -> Option<AccountId> {
    if event_account == local_account {
        Some(peer_account)
    } else if peer_account == local_account {
        Some(event_account)
    } else {
        None
    }
}

pub fn reduce_private_relationship_policies(
    input: PrivateRelationshipPolicyInput<'_>,
) -> Result<PrivateRelationshipPolicyReduction, PrivateRelationshipPolicyReduceError> {
    validate_input(&input)?;
    let collection = collect_candidates(&input)?;
    let candidates = collection.candidates;
    let target_operations: BTreeSet<_> = candidates.keys().copied().collect();
    enforce_edge_limit(&candidates)?;
    let mut statuses = collection.parent_statuses;
    statuses.extend(candidates.iter().map(|(operation_id, candidate)| {
        (
            *operation_id,
            candidate
                .initial_rejection
                .map_or(Status::Pending, Status::Rejected),
        )
    }));

    let mut traversal_steps = 0_usize;
    for operation_id in target_operations.iter().copied() {
        evaluate_stack_safe(
            operation_id,
            &candidates,
            &input,
            &mut statuses,
            &mut traversal_steps,
        )?;
    }

    let source_policy_parents = source_policy_parents(&candidates, &statuses);
    let accepted = statuses
        .iter()
        .filter(|(operation_id, status)| {
            target_operations.contains(operation_id) && **status == Status::Accepted
        })
        .filter_map(|(operation_id, _)| {
            let candidate = &candidates[operation_id];
            candidate.body.summary(
                *operation_id,
                candidate.created_at_ms,
                &candidate.operation_parents,
                &candidate.relationship_parents,
                source_policy_parents.get(operation_id).copied(),
            )
        })
        .collect();
    let retirements = statuses
        .iter()
        .filter_map(|(operation_id, status)| {
            if *status != Status::Accepted || !target_operations.contains(operation_id) {
                return None;
            }
            let candidate = &candidates[operation_id];
            let PolicyBody::Retire(body) = &candidate.body else {
                return None;
            };
            Some(PrivateRelationshipRetirement {
                operation_id: *operation_id,
                peer_account: body.peer_account,
                relationship_parents: candidate.relationship_parents.clone(),
            })
        })
        .collect();
    let buffered = statuses
        .iter()
        .filter_map(|(operation_id, status)| match status {
            Status::Buffered(reason) if target_operations.contains(operation_id) => {
                Some(BufferedPrivateRelationshipPolicy {
                    operation_id: *operation_id,
                    reason: *reason,
                })
            }
            Status::Visiting if target_operations.contains(operation_id) => {
                Some(BufferedPrivateRelationshipPolicy {
                    operation_id: *operation_id,
                    reason: PrivateRelationshipPolicyBufferReason::OperationParentBuffered {
                        operation_id: *operation_id,
                    },
                })
            }
            _ => None,
        })
        .collect();
    let rejected = statuses
        .iter()
        .filter_map(|(operation_id, status)| match status {
            Status::Rejected(reason) if target_operations.contains(operation_id) => {
                Some(RejectedPrivateRelationshipPolicy {
                    operation_id: *operation_id,
                    reason: *reason,
                })
            }
            _ => None,
        })
        .collect();

    Ok(PrivateRelationshipPolicyReduction {
        local_account: input.local_account,
        peer_account: input.peer_account,
        accepted,
        retirements,
        buffered,
        rejected,
        unscoped_rejected: collection.unscoped_rejections,
        unscoped_rejection_overflowed: collection.unscoped_rejection_overflowed,
    })
}

fn source_policy_parents(
    candidates: &BTreeMap<OperationId, Candidate>,
    statuses: &BTreeMap<OperationId, Status>,
) -> BTreeMap<OperationId, OperationId> {
    let mut ordered = statuses
        .iter()
        .filter(|(id, status)| {
            **status == Status::Accepted && !matches!(candidates[id].body, PolicyBody::Retire(_))
        })
        .map(|(operation_id, _)| {
            let candidate = &candidates[operation_id];
            (
                candidate.source_device_id,
                candidate.source_device_generation,
                candidate.source_seq,
                *operation_id,
            )
        })
        .collect::<Vec<_>>();
    ordered.sort_unstable();

    let mut last_by_source = BTreeMap::<(DeviceId, u32), OperationId>::new();
    let mut parents = BTreeMap::new();
    for (device_id, generation, _seq, operation_id) in ordered {
        if let Some(parent) = last_by_source.insert((device_id, generation), operation_id) {
            parents.insert(operation_id, parent);
        }
    }
    parents
}

fn validate_input(
    input: &PrivateRelationshipPolicyInput<'_>,
) -> Result<(), PrivateRelationshipPolicyReduceError> {
    if input.local_account == input.peer_account {
        return Err(PrivateRelationshipPolicyReduceError::InvalidPair);
    }
    if (
        input.public_pair.local_account(),
        input.public_pair.peer_account(),
    ) != (input.local_account, input.peer_account)
    {
        return Err(PrivateRelationshipPolicyReduceError::PublicPairMismatch);
    }
    Ok(())
}

fn collect_candidates(
    input: &PrivateRelationshipPolicyInput<'_>,
) -> Result<CandidateCollection, PrivateRelationshipPolicyReduceError> {
    let mut candidates = BTreeMap::new();
    let mut unscoped_rejections = BTreeMap::new();
    let mut unscoped_rejection_overflowed = false;
    for accepted in input.source_operations {
        let operation = accepted.operation();
        let Some(decoded) = decode_candidate(input.local_account, operation) else {
            continue;
        };
        match decoded {
            Ok(candidate)
                if candidate
                    .body
                    .concerns_pair(input.local_account, input.peer_account) =>
            {
                insert_candidate(&mut candidates, candidate)?;
                if candidates.len() > MAX_PRIVATE_RELATIONSHIP_POLICIES {
                    return Err(PrivateRelationshipPolicyReduceError::OperationLimit {
                        actual: candidates.len(),
                        limit: MAX_PRIVATE_RELATIONSHIP_POLICIES,
                    });
                }
            }
            Ok(_) => {}
            Err(reason) => {
                unscoped_rejections.insert(operation.unsigned.operation_id, reason);
                if unscoped_rejections.len() > MAX_UNSCOPED_PRIVATE_POLICY_REJECTIONS {
                    unscoped_rejections.pop_last();
                    unscoped_rejection_overflowed = true;
                }
            }
        }
    }
    let required_parent_ids: BTreeSet<_> = candidates
        .values()
        .flat_map(|candidate| candidate.operation_parents.iter().copied())
        .filter(|parent_id| !candidates.contains_key(parent_id))
        .collect();
    let mut parent_statuses = BTreeMap::new();
    for accepted in input.source_operations {
        let operation = accepted.operation();
        let parent_id = operation.unsigned.operation_id;
        if !required_parent_ids.contains(&parent_id) {
            continue;
        }
        let status = match decode_candidate(input.local_account, operation) {
            Some(Ok(candidate))
                if candidate
                    .body
                    .concerns_pair(input.local_account, input.peer_account) =>
            {
                Status::Rejected(
                    PrivateRelationshipPolicyRejectionReason::WrongOperationReference {
                        operation_id: parent_id,
                    },
                )
            }
            Some(Ok(_)) => Status::Rejected(PrivateRelationshipPolicyRejectionReason::WrongPeer),
            Some(Err(reason)) => Status::Rejected(reason),
            None => Status::Rejected(
                PrivateRelationshipPolicyRejectionReason::WrongOperationReference {
                    operation_id: parent_id,
                },
            ),
        };
        parent_statuses.insert(parent_id, status);
    }

    Ok(CandidateCollection {
        candidates,
        parent_statuses,
        unscoped_rejections: unscoped_rejections
            .into_iter()
            .map(|(operation_id, reason)| RejectedPrivateRelationshipPolicy {
                operation_id,
                reason,
            })
            .collect(),
        unscoped_rejection_overflowed,
    })
}

fn insert_candidate(
    candidates: &mut BTreeMap<OperationId, Candidate>,
    candidate: Candidate,
) -> Result<(), PrivateRelationshipPolicyReduceError> {
    match candidates.get(&candidate.operation_id) {
        Some(existing) if existing != &candidate => {
            Err(PrivateRelationshipPolicyReduceError::DuplicateOperationConflict)
        }
        Some(_) => Ok(()),
        None => {
            candidates.insert(candidate.operation_id, candidate);
            Ok(())
        }
    }
}

fn decode_candidate(
    local_account: AccountId,
    operation: &hub_core::governance::SignedOp,
) -> Option<Result<Candidate, PrivateRelationshipPolicyRejectionReason>> {
    let id_body = &operation.unsigned.id_body;
    if id_body.carrier_kind != DeviceOperationKind::DOMAIN_OPERATION {
        return None;
    }
    if id_body.schema_version != 1 || id_body.account_id != local_account {
        return None;
    }
    let payload =
        match decode_canonical_body::<PrivateRelationshipPolicyPayload>(id_body.payload.as_slice())
        {
            Ok(payload) => payload,
            Err(CanonicalWireError::Unknown(_)) => return None,
            Err(_) => {
                return Some(Err(
                    PrivateRelationshipPolicyRejectionReason::InvalidPayload,
                ));
            }
        };
    let body = match decode_policy_body(&payload) {
        Ok(body) => body,
        Err(reason) => return Some(Err(reason)),
    };
    let initial_rejection = payload
        .operation_parents
        .as_slice()
        .contains(&operation.unsigned.operation_id)
        .then_some(PrivateRelationshipPolicyRejectionReason::SelfOperationParent);
    Some(Ok(Candidate {
        operation_id: operation.unsigned.operation_id,
        created_at_ms: id_body.created_at_ms,
        operation_parents: payload.operation_parents.into_inner(),
        relationship_parents: payload.relationship_parents.into_inner(),
        body,
        source_device_id: id_body.author_device_id,
        source_device_generation: id_body.author_device_generation,
        source_seq: id_body.source_seq,
        initial_rejection,
    }))
}

fn decode_policy_body(
    payload: &PrivateRelationshipPolicyPayload,
) -> Result<PolicyBody, PrivateRelationshipPolicyRejectionReason> {
    let bytes = payload.body.as_slice();
    let invalid = |_| PrivateRelationshipPolicyRejectionReason::InvalidPayload;
    if payload.policy_kind == PrivateRelationshipPolicyCode::IGNORE {
        decode_canonical_body(bytes)
            .map(PolicyBody::Ignore)
            .map_err(invalid)
    } else if payload.policy_kind == PrivateRelationshipPolicyCode::BLOCK {
        decode_canonical_body(bytes)
            .map(PolicyBody::Block)
            .map_err(invalid)
    } else if payload.policy_kind == PrivateRelationshipPolicyCode::UNBLOCK {
        decode_canonical_body(bytes)
            .map(PolicyBody::Unblock)
            .map_err(invalid)
    } else if payload.policy_kind == PrivateRelationshipPolicyCode::EXPIRE {
        decode_canonical_body(bytes)
            .map(PolicyBody::Expire)
            .map_err(invalid)
    } else if payload.policy_kind == PrivateRelationshipPolicyCode::LANE_OVERFLOW {
        decode_canonical_body(bytes)
            .map(PolicyBody::LaneOverflow)
            .map_err(invalid)
    } else if payload.policy_kind == PrivateRelationshipPolicyCode::SELECTOR_OVERFLOW {
        decode_canonical_body(bytes)
            .map(PolicyBody::SelectorOverflow)
            .map_err(invalid)
    } else if payload.policy_kind == PrivateRelationshipPolicyCode::RETIRE {
        decode_canonical_body(bytes)
            .map(PolicyBody::Retire)
            .map_err(invalid)
    } else {
        Err(PrivateRelationshipPolicyRejectionReason::InvalidPayload)
    }
}

fn enforce_edge_limit(
    candidates: &BTreeMap<OperationId, Candidate>,
) -> Result<(), PrivateRelationshipPolicyReduceError> {
    let actual = candidates.values().fold(0_usize, |total, candidate| {
        total
            .saturating_add(candidate.operation_parents.len())
            .saturating_add(candidate.relationship_parents.len())
    });
    if actual > MAX_PRIVATE_RELATIONSHIP_POLICY_EDGES {
        return Err(PrivateRelationshipPolicyReduceError::EdgeLimit {
            actual,
            limit: MAX_PRIVATE_RELATIONSHIP_POLICY_EDGES,
        });
    }
    Ok(())
}

fn evaluate_stack_safe(
    operation_id: OperationId,
    candidates: &BTreeMap<OperationId, Candidate>,
    input: &PrivateRelationshipPolicyInput<'_>,
    statuses: &mut BTreeMap<OperationId, Status>,
    traversal_steps: &mut usize,
) -> Result<Status, PrivateRelationshipPolicyReduceError> {
    if statuses.get(&operation_id) != Some(&Status::Pending) {
        return Ok(statuses[&operation_id]);
    }
    let mut stack = vec![(operation_id, 0_usize)];
    statuses.insert(operation_id, Status::Visiting);

    while let Some((current_id, parent_index)) = stack.last().copied() {
        bump_traversal(traversal_steps)?;
        let candidate = &candidates[&current_id];
        // VB-1: a block stands on its own account's checks alone (its source operation is
        // already the account's, verified). Its parents only tell which requests it closes, so a
        // missing or buffered parent -- a request whose device was removed, an ignore of it --
        // never makes the block disappear.
        // Retirement stays no contact policy parent, a check on the account's own operations.
        if matches!(candidate.body, PolicyBody::Block(_)) {
            let retirement_parent = candidate.operation_parents.iter().copied().find(|parent| {
                candidates
                    .get(parent)
                    .is_some_and(|parent| matches!(parent.body, PolicyBody::Retire(_)))
            });
            statuses.insert(
                current_id,
                retirement_parent.map_or(Status::Accepted, |operation_id| {
                    Status::Rejected(
                        PrivateRelationshipPolicyRejectionReason::WrongOperationReference {
                            operation_id,
                        },
                    )
                }),
            );
            stack.pop();
            continue;
        }
        if let Some(parent_id) = candidate.operation_parents.get(parent_index).copied() {
            // Retirement is source evidence, never a contact policy parent.
            if candidates
                .get(&parent_id)
                .is_some_and(|parent| matches!(parent.body, PolicyBody::Retire(_)))
            {
                statuses.insert(
                    current_id,
                    Status::Rejected(
                        PrivateRelationshipPolicyRejectionReason::WrongOperationReference {
                            operation_id: parent_id,
                        },
                    ),
                );
                stack.pop();
                continue;
            }
            match statuses.get(&parent_id).copied() {
                Some(Status::Accepted) => {
                    if let Some(frame) = stack.last_mut() {
                        frame.1 += 1;
                    }
                }
                Some(Status::Rejected(_)) => {
                    statuses.insert(
                        current_id,
                        Status::Rejected(
                            PrivateRelationshipPolicyRejectionReason::OperationParentRejected {
                                operation_id: parent_id,
                            },
                        ),
                    );
                    stack.pop();
                }
                Some(Status::Buffered(_)) | Some(Status::Visiting) => {
                    statuses.insert(
                        current_id,
                        Status::Buffered(
                            PrivateRelationshipPolicyBufferReason::OperationParentBuffered {
                                operation_id: parent_id,
                            },
                        ),
                    );
                    stack.pop();
                }
                Some(Status::Pending) => {
                    statuses.insert(parent_id, Status::Visiting);
                    stack.push((parent_id, 0));
                }
                None => {
                    statuses.insert(
                        current_id,
                        Status::Buffered(
                            PrivateRelationshipPolicyBufferReason::MissingOperationParent {
                                operation_id: parent_id,
                            },
                        ),
                    );
                    stack.pop();
                }
            }
            continue;
        }

        let mut result = validate_relationship_parents(candidate, input);
        if result == Status::Accepted {
            result = validate_selected_body(candidate, candidates, input, statuses);
        }
        statuses.insert(current_id, result);
        stack.pop();
    }
    Ok(statuses[&operation_id])
}

fn bump_traversal(traversal_steps: &mut usize) -> Result<(), PrivateRelationshipPolicyReduceError> {
    *traversal_steps = traversal_steps.saturating_add(1);
    if *traversal_steps > MAX_PRIVATE_RELATIONSHIP_POLICY_TRAVERSAL_STEPS {
        return Err(PrivateRelationshipPolicyReduceError::TraversalLimit {
            limit: MAX_PRIVATE_RELATIONSHIP_POLICY_TRAVERSAL_STEPS,
        });
    }
    Ok(())
}

fn validate_relationship_parents(
    candidate: &Candidate,
    input: &PrivateRelationshipPolicyInput<'_>,
) -> Status {
    for event_id in &candidate.relationship_parents {
        if input.public_pair.accepted_event(*event_id).is_some() {
            continue;
        }
        if input.public_pair.rejected_event(*event_id).is_some() {
            return Status::Rejected(
                PrivateRelationshipPolicyRejectionReason::RelationshipParentRejected {
                    event_id: *event_id,
                },
            );
        }
        if input.public_pair.buffered_event(*event_id).is_some() {
            return Status::Buffered(
                PrivateRelationshipPolicyBufferReason::RelationshipParentBuffered {
                    event_id: *event_id,
                },
            );
        }
        return Status::Buffered(
            PrivateRelationshipPolicyBufferReason::MissingRelationshipParent {
                event_id: *event_id,
            },
        );
    }
    Status::Accepted
}

fn validate_selected_body(
    candidate: &Candidate,
    candidates: &BTreeMap<OperationId, Candidate>,
    input: &PrivateRelationshipPolicyInput<'_>,
    statuses: &BTreeMap<OperationId, Status>,
) -> Status {
    match &candidate.body {
        PolicyBody::Ignore(body) => validate_requested_reference(
            body.request_id,
            body.requested_event_id,
            input.peer_account,
            input.public_pair,
        ),
        // Accepted before its parents are walked (VB-1); never reached.
        PolicyBody::Block(_) => Status::Accepted,
        PolicyBody::Unblock(body) => match candidates.get(&body.blocked_operation_id) {
            Some(parent)
                if statuses.get(&body.blocked_operation_id) == Some(&Status::Accepted)
                    && matches!(parent.body, PolicyBody::Block(_)) =>
            {
                Status::Accepted
            }
            _ => Status::Rejected(
                PrivateRelationshipPolicyRejectionReason::WrongOperationReference {
                    operation_id: body.blocked_operation_id,
                },
            ),
        },
        PolicyBody::Expire(body) => {
            let requested = validate_requested_reference(
                body.request_id,
                body.requested_event_id,
                input.peer_account,
                input.public_pair,
            );
            if requested != Status::Accepted {
                return requested;
            }
            match body.ignored_operation_id {
                None => Status::Accepted,
                Some(operation_id) => match candidates.get(&operation_id) {
                    Some(parent)
                        if statuses.get(&operation_id) == Some(&Status::Accepted)
                            && matches!(
                                &parent.body,
                                PolicyBody::Ignore(ignore)
                                    if ignore.request_id == body.request_id
                                        && ignore.requested_event_id == body.requested_event_id
                            ) =>
                    {
                        Status::Accepted
                    }
                    _ => Status::Rejected(
                        PrivateRelationshipPolicyRejectionReason::WrongOperationReference {
                            operation_id,
                        },
                    ),
                },
            }
        }
        PolicyBody::LaneOverflow(_) | PolicyBody::SelectorOverflow(_) | PolicyBody::Retire(_) => {
            Status::Accepted
        }
    }
}

fn validate_requested_reference(
    request_id: FriendRequestId,
    event_id: RelationshipEventId,
    peer_account: AccountId,
    pair: &RelationshipPairReduction,
) -> Status {
    let Some(event) = pair.accepted_event(event_id) else {
        return Status::Buffered(
            PrivateRelationshipPolicyBufferReason::MissingRelationshipParent { event_id },
        );
    };
    if event.kind != PublicRelationshipEventKind::Requested {
        return Status::Rejected(
            PrivateRelationshipPolicyRejectionReason::WrongReferencedKind { event_id },
        );
    }
    if event.event_account != peer_account {
        return Status::Rejected(
            PrivateRelationshipPolicyRejectionReason::WrongReferencedAuthor { event_id },
        );
    }
    if event.request_id != request_id {
        return Status::Rejected(PrivateRelationshipPolicyRejectionReason::RequestMismatch);
    }
    Status::Accepted
}
