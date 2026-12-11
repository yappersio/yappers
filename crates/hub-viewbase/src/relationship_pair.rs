use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    codec::decode_canonical_body,
    ids::{AccountId, DeviceId, FriendRequestId, RelationshipEventId},
    relationship::{
        RelationshipContactAccepted, RelationshipContactRemoved, RelationshipRequestWithdrawn,
    },
    view::{ContactView, RelationshipEventProvenance, TrustedRelationshipLaneHead},
    wire::{ContactState, RelationshipEventKind, WireVersion},
};

use crate::relationship_direction::RelationshipDirectionReduction;
mod history;

/// bound: live -- one pair's live lanes (newest two epochs each) and what live requests pin;
/// pruning drops settled epochs, superseded requests and frozen lanes of removed generations
/// whole (ADR 0065), so friend cycles and device removals never fill it.
pub const MAX_RELATIONSHIP_PAIR_EVENTS: usize = 4_096;
/// bound: live -- one pair's live lanes (newest two epochs each) and what live requests pin;
/// pruning drops settled epochs, superseded requests and frozen lanes of removed generations
/// whole (ADR 0065), so friend cycles and device removals never fill it.
pub const MAX_RELATIONSHIP_PAIR_CAUSAL_EDGES: usize = 135_168;
/// bound: live -- one pair's live lanes (newest two epochs each) and what live requests pin;
/// pruning drops settled epochs, superseded requests and frozen lanes of removed generations
/// whole (ADR 0065), so friend cycles and device removals never fill it.
pub const MAX_RELATIONSHIP_PAIR_TRAVERSAL_STEPS: usize = 1_000_000;

#[derive(Clone, Copy)]
pub struct RelationshipPairInput<'a> {
    pub local_account: AccountId,
    pub peer_account: AccountId,
    pub local_direction: &'a RelationshipDirectionReduction,
    pub peer_direction: &'a RelationshipDirectionReduction,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PublicRelationshipEventKind {
    Requested,
    Accepted,
    Withdrawn,
    Removed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcceptedPairRelationshipEvent {
    pub event_id: RelationshipEventId,
    pub event_account: AccountId,
    pub peer_account: AccountId,
    pub author_device_id: DeviceId,
    pub author_device_generation: u32,
    pub kind: PublicRelationshipEventKind,
    pub request_id: FriendRequestId,
    pub referenced_event_id: Option<RelationshipEventId>,
    pub causal_parents: Vec<RelationshipEventId>,
    pub provenance: RelationshipEventProvenance,
    /// The signed creation time of the event, by its author device's clock.
    pub created_at_ms: u64,
    /// For a request node: what its author held newest of the same requester's earlier request
    /// (rule 2.1). A request node it names is renewed (one logical request continues); a closure
    /// (withdrawal or removal) it names ended the earlier request, and this one starts anew.
    pub supersedes: Option<RelationshipEventId>,
    /// L11: the relationship incarnation the event or request node belongs to.
    pub incarnation: RelationshipEventId,
}

impl AcceptedPairRelationshipEvent {
    /// The lane the event's author writes in for its incarnation.
    #[must_use]
    pub fn lane_selector(&self) -> crate::relationship_lane::RelationshipLaneSelector {
        crate::relationship_lane::RelationshipLaneSelector {
            event_account: self.event_account,
            peer_account: self.peer_account,
            device_id: self.author_device_id,
            device_generation: self.author_device_generation,
            incarnation: self.incarnation,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelationshipPairBufferReason {
    MissingParent { event_id: RelationshipEventId },
    ParentBuffered { event_id: RelationshipEventId },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RelationshipPairRejectionReason {
    InvalidSelectedBody,
    ParentRejected {
        event_id: RelationshipEventId,
    },
    WrongReferencedKind {
        event_id: RelationshipEventId,
    },
    RequestMismatch {
        event_id: RelationshipEventId,
    },
    AuthorDirectionMismatch {
        event_id: RelationshipEventId,
    },
    /// The acceptance names a request a public closure ended and no closure of it saw this
    /// acceptance; `event_id` is the smallest closure of the request.
    RequestClosed {
        event_id: RelationshipEventId,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BufferedPairRelationshipEvent {
    pub event_id: RelationshipEventId,
    pub reason: RelationshipPairBufferReason,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RejectedPairRelationshipEvent {
    pub event_id: RelationshipEventId,
    pub reason: RelationshipPairRejectionReason,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelationshipPairReduction {
    local_account: AccountId,
    peer_account: AccountId,
    contact: Option<ContactView>,
    relationship_heads: Vec<TrustedRelationshipLaneHead>,
    accepted: Vec<AcceptedPairRelationshipEvent>,
    buffered: Vec<BufferedPairRelationshipEvent>,
    rejected: Vec<RejectedPairRelationshipEvent>,
    /// The requests a public closure ended, as (request id, requester), sorted: the one
    /// definition of "closed" the pair reduction and the contact projection share.
    closed_requests: Vec<(FriendRequestId, AccountId)>,
    /// REL-22: whether the local account wrote anything here its direction admitted -- a lane
    /// event or a request node, current or historical -- or its direction was denied.
    local_wrote: bool,
}

impl RelationshipPairReduction {
    /// Whether a public closure (`Withdrawn` or `Removed`) ended the request `request_id` made by
    /// `requester`. Such a request stays closed whatever the causality (security finding #3).
    #[must_use]
    pub fn is_request_closed(&self, request_id: FriendRequestId, requester: AccountId) -> bool {
        self.closed_requests
            .binary_search(&(request_id, requester))
            .is_ok()
    }

    /// REL-22: whether the local account wrote anything in this pair (see the field).
    #[must_use]
    pub fn local_wrote(&self) -> bool {
        self.local_wrote
    }

    #[must_use]
    pub fn local_account(&self) -> AccountId {
        self.local_account
    }

    #[must_use]
    pub fn peer_account(&self) -> AccountId {
        self.peer_account
    }

    #[must_use]
    pub fn contact(&self) -> Option<&ContactView> {
        self.contact.as_ref()
    }

    #[must_use]
    pub fn relationship_heads(&self) -> &[TrustedRelationshipLaneHead] {
        &self.relationship_heads
    }

    /// Lane heads plus requested nodes not yet covered by an accepted public successor, each with
    /// the incarnation it belongs to (L11).
    fn frontier_by_incarnation(
        &self,
    ) -> BTreeMap<RelationshipEventId, BTreeSet<RelationshipEventId>> {
        let covered = self
            .accepted
            .iter()
            .flat_map(|event| event.causal_parents.iter().copied())
            .collect::<BTreeSet<_>>();
        let mut frontier = BTreeMap::<RelationshipEventId, BTreeSet<RelationshipEventId>>::new();
        for head in &self.relationship_heads {
            frontier
                .entry(head.incarnation)
                .or_default()
                .insert(head.event_id);
        }
        for event in self.accepted.iter().filter(|event| {
            event.kind == PublicRelationshipEventKind::Requested
                && !covered.contains(&event.event_id)
        }) {
            frontier
                .entry(event.incarnation)
                .or_default()
                .insert(event.event_id);
        }
        frontier
    }

    /// L11: the incarnations whose every request node a public closure ended -- withdrawn, or
    /// accepted and the acceptance removed -- so nothing of them is live, whatever another
    /// incarnation of the pair holds.
    #[must_use]
    pub fn ended_incarnations(&self) -> BTreeSet<RelationshipEventId> {
        let mut ended = BTreeMap::<RelationshipEventId, bool>::new();
        for event in self
            .accepted
            .iter()
            .filter(|event| event.kind == PublicRelationshipEventKind::Requested)
        {
            let closed = self.is_request_closed(event.request_id, event.event_account);
            ended
                .entry(event.incarnation)
                .and_modify(|all| *all &= closed)
                .or_insert(closed);
        }
        ended
            .into_iter()
            .filter_map(|(incarnation, all)| all.then_some(incarnation))
            .collect()
    }

    /// L11: what the pair's next RETIRE names: the incarnations it retires -- every incarnation
    /// the pair holds when `whole_pair` (the pair ended: every lane's and every request node's,
    /// covered or not, REL-2), else only its ended ones -- at most
    /// [`hub_core::limits::RELATIONSHIP_RETIRED_INCARNATIONS`] of them and no more than fit 32
    /// relationship parents, with their part of the pair's frontier, sorted. Empty when there
    /// is nothing to retire.
    #[must_use]
    pub fn next_retirement(
        &self,
        whole_pair: bool,
    ) -> (Vec<RelationshipEventId>, Vec<RelationshipEventId>) {
        let ended = (!whole_pair).then(|| self.ended_incarnations());
        let mut held = self.frontier_by_incarnation();
        for event in &self.accepted {
            held.entry(event.incarnation).or_default();
        }
        let mut incarnations = Vec::new();
        let mut heads = BTreeSet::new();
        for (incarnation, part) in held {
            if ended
                .as_ref()
                .is_some_and(|ended| !ended.contains(&incarnation))
            {
                continue;
            }
            if incarnations.len() == hub_core::limits::RELATIONSHIP_RETIRED_INCARNATIONS
                || heads.len() + part.len() > hub_core::limits::RELATIONSHIP_CAUSAL_PARENTS
            {
                break;
            }
            incarnations.push(incarnation);
            heads.extend(part);
        }
        (incarnations, heads.into_iter().collect())
    }

    #[must_use]
    pub fn accepted(&self) -> &[AcceptedPairRelationshipEvent] {
        &self.accepted
    }

    #[must_use]
    pub fn accepted_event(
        &self,
        event_id: RelationshipEventId,
    ) -> Option<&AcceptedPairRelationshipEvent> {
        self.accepted
            .binary_search_by_key(&event_id, |event| event.event_id)
            .ok()
            .map(|index| &self.accepted[index])
    }

    #[must_use]
    pub fn buffered(&self) -> &[BufferedPairRelationshipEvent] {
        &self.buffered
    }

    #[must_use]
    pub fn buffered_event(
        &self,
        event_id: RelationshipEventId,
    ) -> Option<&BufferedPairRelationshipEvent> {
        self.buffered
            .binary_search_by_key(&event_id, |event| event.event_id)
            .ok()
            .map(|index| &self.buffered[index])
    }

    #[must_use]
    pub fn rejected(&self) -> &[RejectedPairRelationshipEvent] {
        &self.rejected
    }

    #[must_use]
    pub fn rejected_event(
        &self,
        event_id: RelationshipEventId,
    ) -> Option<&RejectedPairRelationshipEvent> {
        self.rejected
            .binary_search_by_key(&event_id, |event| event.event_id)
            .ok()
            .map(|index| &self.rejected[index])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RelationshipPairReduceError {
    #[error("relationship pair accounts must differ")]
    InvalidPair,
    #[error("relationship direction does not match the requested account pair")]
    DirectionMismatch,
    #[error("relationship pair contains conflicting copies of one accepted event")]
    DuplicateEventConflict,
    #[error("relationship pair event count exceeds limit: {actual} > {limit}")]
    EventLimit { actual: usize, limit: usize },
    #[error("relationship pair causal edge count exceeds limit: {actual} > {limit}")]
    CausalEdgeLimit { actual: usize, limit: usize },
    #[error("relationship pair traversal exceeds deterministic limit: {limit}")]
    TraversalLimit { limit: usize },
    #[error("relationship direction contains invalid trusted head ordering")]
    InvalidHeadSet,
    #[error("relationship contact projection produced an invalid canonical view")]
    InvalidContactView,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PublicBody {
    Requested {
        request_id: FriendRequestId,
    },
    Accepted {
        request_id: FriendRequestId,
        requested: RelationshipEventId,
    },
    Withdrawn {
        request_id: FriendRequestId,
        requested: RelationshipEventId,
    },
    Removed {
        request_id: FriendRequestId,
        accepted: RelationshipEventId,
    },
}

impl PublicBody {
    fn kind(self) -> PublicRelationshipEventKind {
        match self {
            Self::Requested { .. } => PublicRelationshipEventKind::Requested,
            Self::Accepted { .. } => PublicRelationshipEventKind::Accepted,
            Self::Withdrawn { .. } => PublicRelationshipEventKind::Withdrawn,
            Self::Removed { .. } => PublicRelationshipEventKind::Removed,
        }
    }

    fn selected_reference(self) -> Option<RelationshipEventId> {
        match self {
            Self::Requested { .. } => None,
            Self::Accepted { requested, .. } | Self::Withdrawn { requested, .. } => Some(requested),
            Self::Removed { accepted, .. } => Some(accepted),
        }
    }

    fn request_id(self) -> FriendRequestId {
        match self {
            Self::Requested { request_id }
            | Self::Accepted { request_id, .. }
            | Self::Withdrawn { request_id, .. }
            | Self::Removed { request_id, .. } => request_id,
        }
    }
}

/// A lane position: `((epoch, lane_seq), lane predecessor)` (ADR 0065).
type LanePosition = ((u32, u32), Option<RelationshipEventId>);

/// The lane position of each event that is a link of its lane with no effect on the pair: a
/// kind this build does not know (P-FORWARD-COMPAT), and an epoch's closing event (ADR 0065).
/// No edge waits on one, and no event may select one.
type UnknownLinks = BTreeMap<RelationshipEventId, LanePosition>;

#[derive(Clone)]
struct IndexedEvent {
    accepted: AcceptedPairRelationshipEvent,
    body: PublicBody,
    edges: Vec<RelationshipEventId>,
    sequence_predecessor: Option<RelationshipEventId>,
    lane: Option<LanePosition>,
    request_authorized: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EventStatus {
    Pending,
    Accepted,
    Buffered(RelationshipPairBufferReason),
    Rejected(RelationshipPairRejectionReason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct RequestKey {
    request_id: FriendRequestId,
    requester: AccountId,
}

#[derive(Clone, Copy)]
enum RequestEvent {
    Pending {
        event_id: RelationshipEventId,
    },
    Accepted {
        event_id: RelationshipEventId,
        requested: RelationshipEventId,
    },
    Closed {
        event_id: RelationshipEventId,
    },
}

impl RequestEvent {
    fn event_id(self) -> RelationshipEventId {
        match self {
            Self::Pending { event_id }
            | Self::Accepted { event_id, .. }
            | Self::Closed { event_id } => event_id,
        }
    }

    fn precedence(self) -> u8 {
        match self {
            Self::Pending { .. } => 1,
            Self::Accepted { .. } => 3,
            Self::Closed { .. } => 4,
        }
    }
}

pub fn reduce_relationship_pair(
    input: RelationshipPairInput<'_>,
) -> Result<RelationshipPairReduction, RelationshipPairReduceError> {
    validate_input(&input)?;
    let (mut events, mut traversal_steps) = collect_events(&input)?;
    let edge_count = events
        .values()
        .try_fold(0_usize, |total, event| total.checked_add(event.edges.len()))
        .unwrap_or(usize::MAX);
    if edge_count > MAX_RELATIONSHIP_PAIR_CAUSAL_EDGES {
        return Err(RelationshipPairReduceError::CausalEdgeLimit {
            actual: edge_count,
            limit: MAX_RELATIONSHIP_PAIR_CAUSAL_EDGES,
        });
    }

    let mut statuses: BTreeMap<_, _> = events
        .keys()
        .copied()
        .map(|event_id| (event_id, EventStatus::Pending))
        .collect();
    validate_all(&events, &mut statuses);
    let (closed, renewed) = refuse_reopened_requests(&events, &mut statuses, &mut traversal_steps)?;
    let contact = project_contact(
        input.peer_account,
        &events,
        &statuses,
        &closed,
        &renewed,
        &mut traversal_steps,
    )?;
    let relationship_heads = collect_heads(&input)?;

    let accepted = statuses
        .iter()
        .filter(|(_, status)| **status == EventStatus::Accepted)
        .map(|(event_id, _)| events[event_id].accepted.clone())
        .collect();
    let buffered = statuses
        .iter()
        .filter_map(|(event_id, status)| match status {
            EventStatus::Buffered(reason) => Some(BufferedPairRelationshipEvent {
                event_id: *event_id,
                reason: *reason,
            }),
            _ => None,
        })
        .collect();
    let rejected = statuses
        .iter()
        .filter_map(|(event_id, status)| match status {
            EventStatus::Rejected(reason) => Some(RejectedPairRelationshipEvent {
                event_id: *event_id,
                reason: *reason,
            }),
            _ => None,
        })
        .collect();

    events.clear();
    let local = input.local_direction;
    let local_wrote = local.denied()
        || !local.accepted().is_empty()
        || !local.accepted_requests().is_empty()
        || !local.historical_requests().is_empty();
    Ok(RelationshipPairReduction {
        local_wrote,
        local_account: input.local_account,
        peer_account: input.peer_account,
        contact,
        relationship_heads,
        accepted,
        buffered,
        rejected,
        closed_requests: closed
            .into_iter()
            .map(|key| (key.request_id, key.requester))
            .collect(),
    })
}

fn validate_input(input: &RelationshipPairInput<'_>) -> Result<(), RelationshipPairReduceError> {
    if input.local_account == input.peer_account {
        return Err(RelationshipPairReduceError::InvalidPair);
    }
    if (
        input.local_direction.event_account(),
        input.local_direction.peer_account(),
    ) != (input.local_account, input.peer_account)
        || (
            input.peer_direction.event_account(),
            input.peer_direction.peer_account(),
        ) != (input.peer_account, input.local_account)
    {
        return Err(RelationshipPairReduceError::DirectionMismatch);
    }
    Ok(())
}

fn collect_events(
    input: &RelationshipPairInput<'_>,
) -> Result<(BTreeMap<RelationshipEventId, IndexedEvent>, usize), RelationshipPairReduceError> {
    let actual = input
        .local_direction
        .accepted()
        .len()
        .saturating_add(input.peer_direction.accepted().len())
        .saturating_add(input.local_direction.accepted_requests().len())
        .saturating_add(input.peer_direction.accepted_requests().len());
    let actual = actual
        .saturating_add(input.local_direction.historical_requests().len())
        .saturating_add(input.peer_direction.historical_requests().len());
    if actual > MAX_RELATIONSHIP_PAIR_EVENTS {
        return Err(RelationshipPairReduceError::EventLimit {
            actual,
            limit: MAX_RELATIONSHIP_PAIR_EVENTS,
        });
    }
    let unknown: UnknownLinks = input
        .local_direction
        .accepted()
        .iter()
        .chain(input.peer_direction.accepted())
        .map(|accepted| &accepted.event().unsigned)
        .filter(|event| !event.id_body.event_kind.is_known() || event.id_body.closes_lane_epoch())
        .map(|event| {
            let body = &event.id_body;
            (
                event.event_id,
                (body.lane_position(), body.lane_predecessor()),
            )
        })
        .collect();
    // ADR 0065: a closing event passes its lane's order through: an edge to it is an edge to
    // the event it closed at, so the pair reads the epochs as one continuous history.
    let closings: BTreeMap<_, _> = input
        .local_direction
        .accepted()
        .iter()
        .chain(input.peer_direction.accepted())
        .map(|accepted| &accepted.event().unsigned)
        .filter(|event| event.id_body.closes_lane_epoch())
        .map(|event| (event.event_id, event.id_body.lane_predecessor()))
        .collect();
    // A closing event whose earlier history this holder lacks starts its lane here: the edge
    // stays on it, and as a link it waits on nothing.
    let held: BTreeSet<_> = input
        .local_direction
        .accepted()
        .iter()
        .chain(input.peer_direction.accepted())
        .map(|accepted| accepted.event().unsigned.event_id)
        .collect();
    let through_closings = |mut edge: RelationshipEventId| {
        for _ in 0..=closings.len() {
            match closings.get(&edge) {
                Some(Some(previous)) if held.contains(previous) => edge = *previous,
                _ => break,
            }
        }
        edge
    };
    let mut events = BTreeMap::<RelationshipEventId, IndexedEvent>::new();
    for accepted in input
        .local_direction
        .accepted()
        .iter()
        .chain(input.peer_direction.accepted())
    {
        let event = accepted.event();
        if unknown.contains_key(&event.unsigned.event_id) {
            continue;
        }
        let body =
            decode_public_body(event).ok_or(RelationshipPairReduceError::DuplicateEventConflict)?;
        let mut edges = event.unsigned.id_body.causal_parents.as_slice().to_vec();
        if let Some(previous) = event.unsigned.id_body.previous_event_id {
            edges.push(previous);
        }
        for edge in &mut edges {
            *edge = through_closings(*edge);
        }
        edges.retain(|edge| !unknown.contains_key(edge));
        edges.sort_unstable();
        edges.dedup();
        let candidate = IndexedEvent {
            lane: Some((
                event.unsigned.id_body.lane_position(),
                event.unsigned.id_body.lane_predecessor(),
            )),
            request_authorized: true,
            sequence_predecessor: event
                .unsigned
                .id_body
                .lane_predecessor()
                .map(through_closings)
                .filter(|previous| {
                    !event
                        .unsigned
                        .id_body
                        .causal_parents
                        .as_slice()
                        .contains(previous)
                }),
            accepted: AcceptedPairRelationshipEvent {
                event_id: event.unsigned.event_id,
                event_account: event.unsigned.id_body.account_id,
                peer_account: event.unsigned.id_body.peer_account,
                author_device_id: event.unsigned.id_body.author_device_id,
                author_device_generation: event.unsigned.id_body.author_device_generation,
                kind: body.kind(),
                request_id: body.request_id(),
                referenced_event_id: body.selected_reference(),
                causal_parents: edges.clone(),
                provenance: accepted.provenance().clone(),
                created_at_ms: event.unsigned.id_body.created_at_ms,
                supersedes: None,
                incarnation: event.unsigned.id_body.incarnation(),
            },
            body,
            edges,
        };
        match events.get(&event.unsigned.event_id) {
            Some(existing)
                if existing.accepted != candidate.accepted
                    || existing.body != candidate.body
                    || existing.edges != candidate.edges =>
            {
                return Err(RelationshipPairReduceError::DuplicateEventConflict);
            }
            Some(_) => {}
            None => {
                events.insert(event.unsigned.event_id, candidate);
            }
        }
    }
    for node in input
        .local_direction
        .accepted_requests()
        .iter()
        .chain(input.peer_direction.accepted_requests())
    {
        let candidate = IndexedEvent {
            lane: None,
            request_authorized: true,
            sequence_predecessor: None,
            accepted: node.clone(),
            body: PublicBody::Requested {
                request_id: node.request_id,
            },
            edges: Vec::new(),
        };
        if let Some(existing) = events.get(&node.event_id) {
            if existing.accepted != candidate.accepted
                || existing.body != candidate.body
                || existing.edges != candidate.edges
            {
                return Err(RelationshipPairReduceError::DuplicateEventConflict);
            }
        } else {
            events.insert(node.event_id, candidate);
        }
    }
    let mut steps = 0;
    history::restore(input, &mut events, &unknown, &mut steps)?;
    Ok((events, steps))
}

fn decode_public_body(
    event: &hub_core::relationship::SignedRelationshipEvent,
) -> Option<PublicBody> {
    let id_body = &event.unsigned.id_body;
    let bytes = id_body.event_body.as_slice();
    if id_body.event_kind == RelationshipEventKind::CONTACT_ACCEPTED {
        decode_canonical_body::<RelationshipContactAccepted>(bytes)
            .ok()
            .map(|body| PublicBody::Accepted {
                request_id: body.request_id,
                requested: body.requested_event_id,
            })
    } else if id_body.event_kind == RelationshipEventKind::REQUEST_WITHDRAWN {
        decode_canonical_body::<RelationshipRequestWithdrawn>(bytes)
            .ok()
            .map(|body| PublicBody::Withdrawn {
                request_id: body.request_id,
                requested: body.requested_event_id,
            })
    } else if id_body.event_kind == RelationshipEventKind::CONTACT_REMOVED {
        decode_canonical_body::<RelationshipContactRemoved>(bytes)
            .ok()
            .map(|body| PublicBody::Removed {
                request_id: body.request_id,
                accepted: body.accepted_event_id,
            })
    } else {
        None
    }
}

fn validate_all(
    events: &BTreeMap<RelationshipEventId, IndexedEvent>,
    statuses: &mut BTreeMap<RelationshipEventId, EventStatus>,
) {
    loop {
        let mut changed = false;
        for (event_id, event) in events {
            if statuses[event_id] != EventStatus::Pending {
                continue;
            }
            let status = validate_event(event, events, statuses);
            if status != EventStatus::Pending {
                statuses.insert(*event_id, status);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    for (event_id, status) in statuses.iter_mut() {
        if *status == EventStatus::Pending {
            let parent = events[event_id].edges.first().copied().unwrap_or(*event_id);
            *status = EventStatus::Buffered(RelationshipPairBufferReason::ParentBuffered {
                event_id: parent,
            });
        }
    }
}

fn validate_event(
    event: &IndexedEvent,
    events: &BTreeMap<RelationshipEventId, IndexedEvent>,
    statuses: &BTreeMap<RelationshipEventId, EventStatus>,
) -> EventStatus {
    if !event.request_authorized {
        return EventStatus::Rejected(RelationshipPairRejectionReason::InvalidSelectedBody);
    }
    for parent_id in &event.edges {
        let Some(parent) = events.get(parent_id) else {
            return EventStatus::Buffered(RelationshipPairBufferReason::MissingParent {
                event_id: *parent_id,
            });
        };
        // Lane reduction already authenticated this predecessor. Its other
        // request's unresolved consent must not authorize or delay this pair.
        if event.sequence_predecessor == Some(*parent_id)
            && parent.body.request_id() != event.body.request_id()
        {
            continue;
        }
        match statuses[parent_id] {
            EventStatus::Pending => return EventStatus::Pending,
            EventStatus::Buffered(_) => {
                return EventStatus::Buffered(RelationshipPairBufferReason::ParentBuffered {
                    event_id: *parent_id,
                });
            }
            EventStatus::Rejected(_) => {
                return EventStatus::Rejected(RelationshipPairRejectionReason::ParentRejected {
                    event_id: *parent_id,
                });
            }
            EventStatus::Accepted => {}
        }
    }
    if let Some(reference) = event.body.selected_reference() {
        // Every selected reference is a causal parent, so one absent here is an event of a kind
        // this build does not know, which no known event may select.
        let Some(target) = events.get(&reference) else {
            return EventStatus::Rejected(RelationshipPairRejectionReason::WrongReferencedKind {
                event_id: reference,
            });
        };
        if let Err(reason) = validate_selected_reference(event, reference, target) {
            return EventStatus::Rejected(reason);
        }
    }
    EventStatus::Accepted
}

fn validate_selected_reference(
    event: &IndexedEvent,
    reference: RelationshipEventId,
    target: &IndexedEvent,
) -> Result<(), RelationshipPairRejectionReason> {
    let author = event.accepted.event_account;
    let target_author = target.accepted.event_account;
    let wrong_kind = || RelationshipPairRejectionReason::WrongReferencedKind {
        event_id: reference,
    };
    let mismatch = || RelationshipPairRejectionReason::RequestMismatch {
        event_id: reference,
    };
    let direction = || RelationshipPairRejectionReason::AuthorDirectionMismatch {
        event_id: reference,
    };
    // L11 (REL-1): an answer continues the incarnation of what it answers -- an acceptance or
    // withdrawal its request node's, a removal its acceptance's. One claiming another is no
    // answer to it: the honest side would continue the false claim, and a RETIRE of that claim
    // would leave the answered request behind. The target is held whenever this runs, so pruned
    // and unpruned holders judge alike.
    if !matches!(event.body, PublicBody::Requested { .. })
        && event.accepted.incarnation != target.accepted.incarnation
    {
        return Err(mismatch());
    }
    match event.body {
        PublicBody::Accepted {
            request_id,
            requested,
        } => match target.body {
            PublicBody::Requested {
                request_id: target_request,
            } if requested == reference => {
                if request_id != target_request {
                    Err(mismatch())
                } else if author == target_author {
                    Err(direction())
                } else {
                    Ok(())
                }
            }
            _ => Err(wrong_kind()),
        },
        PublicBody::Withdrawn {
            request_id,
            requested,
        } => match target.body {
            PublicBody::Requested {
                request_id: target_request,
            } if requested == reference => {
                if request_id != target_request {
                    Err(mismatch())
                } else if author != target_author {
                    Err(direction())
                } else {
                    Ok(())
                }
            }
            _ => Err(wrong_kind()),
        },
        PublicBody::Removed {
            request_id,
            accepted,
        } => match target.body {
            PublicBody::Accepted {
                request_id: target_request,
                ..
            } if accepted == reference => {
                if request_id != target_request {
                    Err(mismatch())
                } else {
                    Ok(())
                }
            }
            _ => Err(wrong_kind()),
        },
        PublicBody::Requested { .. } => Ok(()),
    }
}

/// The request an accepted event belongs to: its request id and the account that requested it.
fn request_key(
    event: &IndexedEvent,
    events: &BTreeMap<RelationshipEventId, IndexedEvent>,
) -> RequestKey {
    let request_id = event.body.request_id();
    let requested = match event.body {
        PublicBody::Requested { .. } => {
            return RequestKey {
                request_id,
                requester: event.accepted.event_account,
            };
        }
        PublicBody::Accepted { requested, .. } | PublicBody::Withdrawn { requested, .. } => {
            requested
        }
        PublicBody::Removed { accepted, .. } => {
            let PublicBody::Accepted { requested, .. } = events[&accepted].body else {
                unreachable!("validated removal references acceptance")
            };
            requested
        }
    };
    RequestKey {
        request_id,
        requester: events[&requested].accepted.event_account,
    }
}

/// A public closure (`Withdrawn` or `Removed`) is terminal for its request, whatever the
/// causality: an acceptance that no closure of its request saw cannot reopen it and is refused,
/// with everything resting on it. A new relationship needs a new request.
///
/// Rule 2.1 (renewal): a request node naming an earlier node of the same requester continues
/// that request -- one logical request of several nodes, as a lagging sibling or a resent
/// request makes. An acceptance of any of its nodes counts, a closure of any of them closes all
/// of them, and only its newest nodes are pending. So a request made without knowing of a
/// friendship never voids it, and a closure can never be dodged by accepting an older node. A
/// request node naming a closure instead starts a new request after the one that closure ended.
///
/// The closures are those validation accepted before this pass, so refusing an acceptance (and
/// what rests on it) never changes which requests are closed. Returns the closed requests and
/// the renewed ones (no longer pending on their own).
fn refuse_reopened_requests(
    events: &BTreeMap<RelationshipEventId, IndexedEvent>,
    statuses: &mut BTreeMap<RelationshipEventId, EventStatus>,
    traversal_steps: &mut usize,
) -> Result<(BTreeSet<RequestKey>, BTreeSet<RequestKey>), RelationshipPairReduceError> {
    // Renewal links: each key to the logical request (the smallest key of its renewal group).
    let mut links = Vec::new();
    let mut renewed = BTreeSet::new();
    for (event_id, status) in statuses.iter() {
        let event = &events[event_id];
        if *status != EventStatus::Accepted
            || event.body.kind() != PublicRelationshipEventKind::Requested
        {
            continue;
        }
        let Some(named) = event.accepted.supersedes else {
            continue;
        };
        if let Some(target) = events.get(&named)
            && statuses.get(&named) == Some(&EventStatus::Accepted)
            && target.body.kind() == PublicRelationshipEventKind::Requested
            && target.accepted.event_account == event.accepted.event_account
        {
            let older = request_key(target, events);
            renewed.insert(older);
            links.push((older, request_key(event, events)));
        }
    }
    let group = renewal_groups(&links);
    let logical = |key: RequestKey| group.get(&key).copied().unwrap_or(key);
    let mut closures = BTreeMap::<RequestKey, Vec<RelationshipEventId>>::new();
    let mut acceptances = BTreeMap::<RequestKey, Vec<RelationshipEventId>>::new();
    let mut key_events = BTreeMap::<RequestKey, BTreeSet<RelationshipEventId>>::new();
    for (event_id, status) in statuses.iter() {
        if *status != EventStatus::Accepted {
            continue;
        }
        let event = &events[event_id];
        let key = logical(request_key(event, events));
        key_events.entry(key).or_default().insert(*event_id);
        match event.body {
            PublicBody::Withdrawn { .. } | PublicBody::Removed { .. } => {
                closures.entry(key).or_default().push(*event_id);
            }
            PublicBody::Accepted { .. } => acceptances.entry(key).or_default().push(*event_id),
            PublicBody::Requested { .. } => {}
        }
    }
    for closure_ids in closures.values_mut() {
        closure_ids.sort_unstable();
        closure_ids.dedup();
    }
    let mut refused = Vec::new();
    for (key, closure_ids) in &closures {
        let Some(key_acceptances) = acceptances.get(key) else {
            continue;
        };
        let seen = causal_closure(closure_ids, events, key_events.get(key), traversal_steps)?;
        // Statuses iterate in id order, so the first closure is the smallest.
        let first_closure = closure_ids[0];
        refused.extend(
            key_acceptances
                .iter()
                .filter(|acceptance| !seen.contains(acceptance))
                .map(|acceptance| (*acceptance, first_closure)),
        );
    }
    // Every key of a closed logical request is closed.
    let closed: BTreeSet<_> = key_events
        .keys()
        .chain(group.keys())
        .copied()
        .filter(|key| closures.contains_key(&logical(*key)))
        .chain(closures.keys().copied())
        .collect();
    if refused.is_empty() {
        return Ok((closed, renewed));
    }
    let refused_ids = refused
        .iter()
        .map(|(acceptance, _)| *acceptance)
        .collect::<Vec<_>>();
    for (acceptance, closure) in refused {
        statuses.insert(
            acceptance,
            EventStatus::Rejected(RelationshipPairRejectionReason::RequestClosed {
                event_id: closure,
            }),
        );
    }
    // One worklist over the children of what was refused, never a pass per hop (VB-2).
    let mut children = BTreeMap::<RelationshipEventId, Vec<RelationshipEventId>>::new();
    for (event_id, event) in events {
        for parent in &event.edges {
            children.entry(*parent).or_default().push(*event_id);
        }
    }
    let mut pending = refused_ids;
    while let Some(parent) = pending.pop() {
        for child in children.get(&parent).into_iter().flatten() {
            if statuses[child] != EventStatus::Accepted {
                continue;
            }
            if let Some(rejected) = rejected_parent(&events[child], events, statuses) {
                statuses.insert(
                    *child,
                    EventStatus::Rejected(RelationshipPairRejectionReason::ParentRejected {
                        event_id: rejected,
                    }),
                );
                pending.push(*child);
            }
        }
    }
    Ok((closed, renewed))
}

/// Each key named in `links` to its renewal group's smallest key (union by smallest root).
fn renewal_groups(links: &[(RequestKey, RequestKey)]) -> BTreeMap<RequestKey, RequestKey> {
    let mut root = BTreeMap::<RequestKey, RequestKey>::new();
    fn find(root: &mut BTreeMap<RequestKey, RequestKey>, key: RequestKey) -> RequestKey {
        let mut current = key;
        while let Some(next) = root.get(&current).copied().filter(|next| *next != current) {
            current = next;
        }
        // Path compression keeps every lookup short.
        let mut walk = key;
        while let Some(next) = root.get(&walk).copied().filter(|next| *next != walk) {
            root.insert(walk, current);
            walk = next;
        }
        current
    }
    for (left, right) in links {
        root.entry(*left).or_insert(*left);
        root.entry(*right).or_insert(*right);
        let (a, b) = (find(&mut root, *left), find(&mut root, *right));
        let (small, large) = if a <= b { (a, b) } else { (b, a) };
        root.insert(large, small);
    }
    let keys: Vec<_> = root.keys().copied().collect();
    keys.into_iter()
        .map(|key| (key, find(&mut root, key)))
        .collect()
}

/// The first rejected parent `validate_event` would refuse `event` for.
fn rejected_parent(
    event: &IndexedEvent,
    events: &BTreeMap<RelationshipEventId, IndexedEvent>,
    statuses: &BTreeMap<RelationshipEventId, EventStatus>,
) -> Option<RelationshipEventId> {
    event.edges.iter().copied().find(|parent_id| {
        let other_request_predecessor = event.sequence_predecessor == Some(*parent_id)
            && events
                .get(parent_id)
                .is_some_and(|parent| parent.body.request_id() != event.body.request_id());
        !other_request_predecessor
            && matches!(statuses.get(parent_id), Some(EventStatus::Rejected(_)))
    })
}

/// `starts` and every event in their causal past reached through `within`, one request's
/// events, so the work is bounded by that request's events (VB-2).
fn causal_closure(
    starts: &[RelationshipEventId],
    events: &BTreeMap<RelationshipEventId, IndexedEvent>,
    within: Option<&BTreeSet<RelationshipEventId>>,
    traversal_steps: &mut usize,
) -> Result<BTreeSet<RelationshipEventId>, RelationshipPairReduceError> {
    let mut seen = BTreeSet::new();
    let mut pending = starts.to_vec();
    while let Some(current) = pending.pop() {
        if within.is_some_and(|within| !within.contains(&current)) || !seen.insert(current) {
            continue;
        }
        *traversal_steps = traversal_steps.saturating_add(1);
        if *traversal_steps > MAX_RELATIONSHIP_PAIR_TRAVERSAL_STEPS {
            return Err(RelationshipPairReduceError::TraversalLimit {
                limit: MAX_RELATIONSHIP_PAIR_TRAVERSAL_STEPS,
            });
        }
        if let Some(event) = events.get(&current) {
            pending.extend(event.edges.iter().copied());
        }
    }
    Ok(seen)
}

fn project_contact(
    peer_account: AccountId,
    events: &BTreeMap<RelationshipEventId, IndexedEvent>,
    statuses: &BTreeMap<RelationshipEventId, EventStatus>,
    closed: &BTreeSet<RequestKey>,
    renewed: &BTreeSet<RequestKey>,
    traversal_steps: &mut usize,
) -> Result<Option<ContactView>, RelationshipPairReduceError> {
    let mut requests = BTreeMap::<RequestKey, Vec<RequestEvent>>::new();
    for (event_id, status) in statuses {
        if *status != EventStatus::Accepted {
            continue;
        }
        let event = &events[event_id];
        let key = request_key(event, events);
        if closed.contains(&key) {
            continue;
        }
        let request_event = match event.body {
            // A renewed node is pending only through the node renewing it.
            PublicBody::Requested { .. } if renewed.contains(&key) => continue,
            PublicBody::Requested { .. } => RequestEvent::Pending {
                event_id: *event_id,
            },
            PublicBody::Accepted { requested, .. } => RequestEvent::Accepted {
                event_id: *event_id,
                requested,
            },
            PublicBody::Withdrawn { .. } | PublicBody::Removed { .. } => RequestEvent::Closed {
                event_id: *event_id,
            },
        };
        requests.entry(key).or_default().push(request_event);
    }

    let mut candidates = Vec::new();
    for (key, request_events) in requests {
        let key_events = request_events
            .iter()
            .map(|event| event.event_id())
            .collect::<BTreeSet<_>>();
        let frontier = frontier_ids(
            key_events.iter().copied(),
            events,
            Some(&key_events),
            traversal_steps,
        )?;
        let Some(precedence) = request_events
            .iter()
            .filter(|event| frontier.contains(&event.event_id()))
            .map(|event| event.precedence())
            .max()
        else {
            continue;
        };
        let event = request_events
            .iter()
            .copied()
            .filter(|event| {
                frontier.contains(&event.event_id()) && event.precedence() == precedence
            })
            .max_by_key(|event| request_event_tuple(*event, key))
            .expect("precedence class is nonempty");
        let Some(view) = request_view(peer_account, key.request_id, event, events) else {
            continue;
        };
        let (primary, requested, request_id, requester) = request_event_tuple(event, key);
        // As the contact projection ranks them: within one precedence the newest signed
        // request shows (L11: two live incarnations both accepted pick the same one).
        let created_at = events
            .get(&requested)
            .map_or(0, |request| request.accepted.created_at_ms);
        let tuple = (
            precedence.min(3),
            created_at,
            primary,
            requested,
            request_id,
            requester,
        );
        candidates.push((tuple, view));
    }
    let precedence = candidates.iter().map(|(tuple, _)| tuple.0).max();
    candidates.retain(|(tuple, _)| Some(tuple.0) == precedence);
    let frontier = frontier_ids(
        candidates.iter().map(|(tuple, _)| tuple.2),
        events,
        None,
        traversal_steps,
    )?;
    let contact = candidates
        .into_iter()
        .filter(|(tuple, _)| frontier.contains(&tuple.2))
        .max_by_key(|(tuple, _)| *tuple)
        .map(|(_, view)| view);
    if let Some(contact) = &contact {
        contact
            .validate_shape()
            .map_err(|_| RelationshipPairReduceError::InvalidContactView)?;
    }
    Ok(contact)
}

fn request_event_tuple(
    event: RequestEvent,
    key: RequestKey,
) -> (
    RelationshipEventId,
    RelationshipEventId,
    FriendRequestId,
    AccountId,
) {
    match event {
        RequestEvent::Accepted {
            event_id,
            requested,
        } => (event_id, requested, key.request_id, key.requester),
        RequestEvent::Pending { event_id } | RequestEvent::Closed { event_id } => {
            (event_id, event_id, key.request_id, key.requester)
        }
    }
}

fn request_view(
    peer_account: AccountId,
    request_id: FriendRequestId,
    event: RequestEvent,
    events: &BTreeMap<RelationshipEventId, IndexedEvent>,
) -> Option<ContactView> {
    match event {
        RequestEvent::Pending { event_id } => Some(ContactView {
            version: WireVersion::new(),
            peer_account,
            state: ContactState::PENDING,
            request_id: Some(request_id),
            requested: Some(events[&event_id].accepted.provenance.clone()),
            accepted: None,
            private_policy_operation_id: None,
        }),
        RequestEvent::Accepted {
            event_id,
            requested,
        } => Some(ContactView {
            version: WireVersion::new(),
            peer_account,
            state: ContactState::ACCEPTED,
            request_id: Some(request_id),
            requested: Some(events[&requested].accepted.provenance.clone()),
            accepted: Some(events[&event_id].accepted.provenance.clone()),
            private_policy_operation_id: None,
        }),
        RequestEvent::Closed { .. } => None,
    }
}

/// The candidates no other candidate has in its causal past. One walk from all of them with a
/// shared visited set (VB-2): the work is bounded by the events and edges walked, never by
/// candidates times history. With `within` (one request's events), the walk stays inside it.
fn frontier_ids(
    candidates: impl Iterator<Item = RelationshipEventId>,
    events: &BTreeMap<RelationshipEventId, IndexedEvent>,
    within: Option<&BTreeSet<RelationshipEventId>>,
    traversal_steps: &mut usize,
) -> Result<BTreeSet<RelationshipEventId>, RelationshipPairReduceError> {
    let candidates: BTreeSet<_> = candidates.collect();
    let mut ancestors = BTreeSet::new();
    let mut visited = BTreeSet::new();
    let mut pending = candidates
        .iter()
        .filter_map(|candidate| events.get(candidate))
        .flat_map(|event| event.edges.iter().copied())
        .collect::<Vec<_>>();
    while let Some(current) = pending.pop() {
        if within.is_some_and(|within| !within.contains(&current)) || !visited.insert(current) {
            continue;
        }
        *traversal_steps = traversal_steps.saturating_add(1);
        if *traversal_steps > MAX_RELATIONSHIP_PAIR_TRAVERSAL_STEPS {
            return Err(RelationshipPairReduceError::TraversalLimit {
                limit: MAX_RELATIONSHIP_PAIR_TRAVERSAL_STEPS,
            });
        }
        if candidates.contains(&current) {
            ancestors.insert(current);
        }
        if let Some(event) = events.get(&current) {
            pending.extend(event.edges.iter().copied());
        }
    }
    Ok(candidates.difference(&ancestors).copied().collect())
}

fn collect_heads(
    input: &RelationshipPairInput<'_>,
) -> Result<Vec<TrustedRelationshipLaneHead>, RelationshipPairReduceError> {
    let mut heads: Vec<_> = input
        .local_direction
        .heads()
        .iter()
        .chain(input.peer_direction.heads())
        .cloned()
        .collect();
    heads.sort_by_key(TrustedRelationshipLaneHead::lane_key);
    if !heads
        .windows(2)
        .all(|pair| pair[0].lane_key() < pair[1].lane_key())
    {
        return Err(RelationshipPairReduceError::InvalidHeadSet);
    }
    Ok(heads)
}

#[cfg(test)]
mod tests;
