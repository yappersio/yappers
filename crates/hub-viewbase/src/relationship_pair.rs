use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    codec::decode_canonical_body,
    ids::{AccountId, DeviceId, FriendRequestId, RelationshipEventId},
    relationship::{
        RelationshipContactAccepted, RelationshipContactRemoved, RelationshipContactRequested,
        RelationshipRequestWithdrawn,
    },
    view::{ContactView, RelationshipEventProvenance, TrustedRelationshipLaneHead},
    wire::{ContactState, RelationshipEventKind, WireVersion},
};

use crate::relationship_direction::{AcceptedRelationshipEvent, RelationshipDirectionReduction};

pub const MAX_RELATIONSHIP_PAIR_EVENTS: usize = 4_096;
pub const MAX_RELATIONSHIP_PAIR_CAUSAL_EDGES: usize = 135_168;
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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelationshipPairBufferReason {
    MissingParent { event_id: RelationshipEventId },
    ParentBuffered { event_id: RelationshipEventId },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RelationshipPairRejectionReason {
    InvalidSelectedBody,
    ParentRejected { event_id: RelationshipEventId },
    WrongReferencedKind { event_id: RelationshipEventId },
    RequestMismatch { event_id: RelationshipEventId },
    AuthorDirectionMismatch { event_id: RelationshipEventId },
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
}

impl RelationshipPairReduction {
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

#[derive(Clone)]
struct IndexedEvent {
    accepted: AcceptedRelationshipEvent,
    body: PublicBody,
    edges: Vec<RelationshipEventId>,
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
    let mut events = collect_events(&input)?;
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
    let mut traversal_steps = 0_usize;
    let contact = project_contact(input.peer_account, &events, &statuses, &mut traversal_steps)?;
    let relationship_heads = collect_heads(&input)?;

    let accepted = statuses
        .iter()
        .filter(|(_, status)| **status == EventStatus::Accepted)
        .map(|(event_id, _)| AcceptedPairRelationshipEvent {
            event_id: *event_id,
            event_account: events[event_id]
                .accepted
                .event()
                .unsigned
                .id_body
                .account_id,
            peer_account: events[event_id]
                .accepted
                .event()
                .unsigned
                .id_body
                .peer_account,
            author_device_id: events[event_id]
                .accepted
                .event()
                .unsigned
                .id_body
                .author_device_id,
            author_device_generation: events[event_id]
                .accepted
                .event()
                .unsigned
                .id_body
                .author_device_generation,
            kind: events[event_id].body.kind(),
            request_id: events[event_id].body.request_id(),
            referenced_event_id: events[event_id].body.selected_reference(),
            causal_parents: events[event_id].edges.clone(),
            provenance: events[event_id].accepted.provenance().clone(),
        })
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
    Ok(RelationshipPairReduction {
        local_account: input.local_account,
        peer_account: input.peer_account,
        contact,
        relationship_heads,
        accepted,
        buffered,
        rejected,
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
) -> Result<BTreeMap<RelationshipEventId, IndexedEvent>, RelationshipPairReduceError> {
    let actual = input
        .local_direction
        .accepted()
        .len()
        .saturating_add(input.peer_direction.accepted().len());
    if actual > MAX_RELATIONSHIP_PAIR_EVENTS {
        return Err(RelationshipPairReduceError::EventLimit {
            actual,
            limit: MAX_RELATIONSHIP_PAIR_EVENTS,
        });
    }
    let mut events = BTreeMap::<RelationshipEventId, IndexedEvent>::new();
    for accepted in input
        .local_direction
        .accepted()
        .iter()
        .chain(input.peer_direction.accepted())
    {
        let event = accepted.event();
        let body =
            decode_public_body(event).ok_or(RelationshipPairReduceError::DuplicateEventConflict)?;
        let mut edges = event.unsigned.id_body.causal_parents.as_slice().to_vec();
        if let Some(previous) = event.unsigned.id_body.previous_event_id {
            edges.push(previous);
        }
        edges.sort_unstable();
        edges.dedup();
        let candidate = IndexedEvent {
            accepted: accepted.clone(),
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
    Ok(events)
}

fn decode_public_body(
    event: &hub_core::relationship::SignedRelationshipEvent,
) -> Option<PublicBody> {
    let id_body = &event.unsigned.id_body;
    let bytes = id_body.event_body.as_slice();
    if id_body.event_kind == RelationshipEventKind::CONTACT_REQUESTED {
        decode_canonical_body::<RelationshipContactRequested>(bytes)
            .ok()
            .map(|body| PublicBody::Requested {
                request_id: body.request_id,
            })
    } else if id_body.event_kind == RelationshipEventKind::CONTACT_ACCEPTED {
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
    for parent_id in &event.edges {
        let Some(_parent) = events.get(parent_id) else {
            return EventStatus::Buffered(RelationshipPairBufferReason::MissingParent {
                event_id: *parent_id,
            });
        };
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
    if let Some(reference) = event.body.selected_reference()
        && let Err(reason) = validate_selected_reference(event, reference, &events[&reference])
    {
        return EventStatus::Rejected(reason);
    }
    EventStatus::Accepted
}

fn validate_selected_reference(
    event: &IndexedEvent,
    reference: RelationshipEventId,
    target: &IndexedEvent,
) -> Result<(), RelationshipPairRejectionReason> {
    let author = event.accepted.event().unsigned.id_body.account_id;
    let target_author = target.accepted.event().unsigned.id_body.account_id;
    let wrong_kind = || RelationshipPairRejectionReason::WrongReferencedKind {
        event_id: reference,
    };
    let mismatch = || RelationshipPairRejectionReason::RequestMismatch {
        event_id: reference,
    };
    let direction = || RelationshipPairRejectionReason::AuthorDirectionMismatch {
        event_id: reference,
    };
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

fn project_contact(
    peer_account: AccountId,
    events: &BTreeMap<RelationshipEventId, IndexedEvent>,
    statuses: &BTreeMap<RelationshipEventId, EventStatus>,
    traversal_steps: &mut usize,
) -> Result<Option<ContactView>, RelationshipPairReduceError> {
    let mut requests = BTreeMap::<RequestKey, Vec<RequestEvent>>::new();
    for (event_id, status) in statuses {
        if *status != EventStatus::Accepted {
            continue;
        }
        let event = &events[event_id];
        match event.body {
            PublicBody::Requested { request_id } => {
                let requester = event.accepted.event().unsigned.id_body.account_id;
                requests
                    .entry(RequestKey {
                        request_id,
                        requester,
                    })
                    .or_default()
                    .push(RequestEvent::Pending {
                        event_id: *event_id,
                    });
            }
            PublicBody::Accepted {
                request_id,
                requested,
            } => {
                let requester = events[&requested]
                    .accepted
                    .event()
                    .unsigned
                    .id_body
                    .account_id;
                requests
                    .entry(RequestKey {
                        request_id,
                        requester,
                    })
                    .or_default()
                    .push(RequestEvent::Accepted {
                        event_id: *event_id,
                        requested,
                    });
            }
            PublicBody::Withdrawn {
                request_id,
                requested,
            } => {
                let requester = events[&requested]
                    .accepted
                    .event()
                    .unsigned
                    .id_body
                    .account_id;
                requests
                    .entry(RequestKey {
                        request_id,
                        requester,
                    })
                    .or_default()
                    .push(RequestEvent::Closed {
                        event_id: *event_id,
                    });
            }
            PublicBody::Removed {
                request_id,
                accepted,
            } => {
                let PublicBody::Accepted { requested, .. } = events[&accepted].body else {
                    unreachable!("validated removal references acceptance")
                };
                let requester = events[&requested]
                    .accepted
                    .event()
                    .unsigned
                    .id_body
                    .account_id;
                requests
                    .entry(RequestKey {
                        request_id,
                        requester,
                    })
                    .or_default()
                    .push(RequestEvent::Closed {
                        event_id: *event_id,
                    });
            }
        }
    }

    let mut winner: Option<(
        u8,
        RelationshipEventId,
        RelationshipEventId,
        FriendRequestId,
        AccountId,
        ContactView,
    )> = None;
    for (key, request_events) in requests {
        let frontier = frontier_ids(
            request_events.iter().map(|event| event.event_id()),
            events,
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
        let tuple = (precedence.min(3), primary, requested, request_id, requester);
        if winner
            .as_ref()
            .is_none_or(|current| tuple > (current.0, current.1, current.2, current.3, current.4))
        {
            winner = Some((tuple.0, tuple.1, tuple.2, tuple.3, tuple.4, view));
        }
    }
    let contact = winner.map(|entry| entry.5);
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
            requested: Some(events[&event_id].accepted.provenance().clone()),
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
            requested: Some(events[&requested].accepted.provenance().clone()),
            accepted: Some(events[&event_id].accepted.provenance().clone()),
            private_policy_operation_id: None,
        }),
        RequestEvent::Closed { .. } => None,
    }
}

fn frontier_ids(
    candidates: impl Iterator<Item = RelationshipEventId>,
    events: &BTreeMap<RelationshipEventId, IndexedEvent>,
    traversal_steps: &mut usize,
) -> Result<BTreeSet<RelationshipEventId>, RelationshipPairReduceError> {
    let candidates: BTreeSet<_> = candidates.collect();
    let mut ancestors = BTreeSet::new();
    for descendant in &candidates {
        let mut pending = vec![*descendant];
        let mut visited = BTreeSet::new();
        while let Some(current) = pending.pop() {
            if !visited.insert(current) {
                continue;
            }
            *traversal_steps = traversal_steps.saturating_add(1);
            if *traversal_steps > MAX_RELATIONSHIP_PAIR_TRAVERSAL_STEPS {
                return Err(RelationshipPairReduceError::TraversalLimit {
                    limit: MAX_RELATIONSHIP_PAIR_TRAVERSAL_STEPS,
                });
            }
            if current != *descendant && candidates.contains(&current) {
                ancestors.insert(current);
            }
            if let Some(event) = events.get(&current) {
                pending.extend(event.edges.iter().copied());
            }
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
    heads.sort_by_key(|head| {
        (
            head.event_account,
            head.peer_account,
            head.device_id,
            head.device_generation,
        )
    });
    if !heads.windows(2).all(|pair| {
        (
            pair[0].event_account,
            pair[0].peer_account,
            pair[0].device_id,
            pair[0].device_generation,
        ) < (
            pair[1].event_account,
            pair[1].peer_account,
            pair[1].device_id,
            pair[1].device_generation,
        )
    }) {
        return Err(RelationshipPairReduceError::InvalidHeadSet);
    }
    Ok(heads)
}

#[cfg(test)]
mod tests {
    use hub_core::{
        bounded::{BoundedBytes, BoundedVec},
        codec::encode_canonical_body,
        ids::{DeviceId, ManifestId},
        relationship::{
            RelationshipCausalParents, RelationshipEventIdBody, RelationshipEventUnsigned,
            SignedRelationshipEvent, derive_relationship_event_id,
        },
        view::RelationshipEventProvenance,
        wire::{Ed25519Signature, WireVersion},
    };

    use super::*;
    use crate::relationship_direction::{
        AcceptedRelationshipEvent, RelationshipDirectionReduction,
    };

    #[test]
    fn inbound_request_then_matching_acceptance_projects_friendship() {
        let local = account(1);
        let peer = account(2);
        let first_request = requested(peer, local, 1);
        let accepted = accepted(local, peer, &first_request, 2);
        let result = reduce(
            local,
            peer,
            direction(local, peer, vec![accepted.clone()]),
            direction(peer, local, vec![first_request.clone()]),
        );
        let contact = result.contact().unwrap();
        assert_eq!(contact.state, ContactState::ACCEPTED);
        assert_eq!(
            contact.requested.as_ref().unwrap().event_id,
            event_id(&first_request)
        );
        assert_eq!(
            contact.accepted.as_ref().unwrap().event_id,
            event_id(&accepted)
        );
        assert_eq!(result.accepted().len(), 2);
        assert!(result.buffered().is_empty());
        assert!(result.rejected().is_empty());
    }

    #[test]
    fn request_pending_missing_parent_and_wrong_direction_fail_closed() {
        let local = account(1);
        let peer = account(2);
        let first_request = requested(peer, local, 1);
        let pending = reduce(
            local,
            peer,
            direction(local, peer, vec![]),
            direction(peer, local, vec![first_request.clone()]),
        );
        assert_eq!(pending.contact().unwrap().state, ContactState::PENDING);

        let missing_request = requested(peer, local, 9);
        let orphan = accepted(local, peer, &missing_request, 2);
        let missing = reduce(
            local,
            peer,
            direction(local, peer, vec![orphan.clone()]),
            direction(peer, local, vec![]),
        );
        assert!(missing.contact().is_none());
        assert_eq!(
            missing.buffered()[0].reason,
            RelationshipPairBufferReason::MissingParent {
                event_id: event_id(&missing_request)
            }
        );

        let forged = accepted(peer, local, &first_request, 3);
        let rejected = reduce(
            local,
            peer,
            direction(local, peer, vec![]),
            direction(peer, local, vec![first_request.clone(), forged.clone()]),
        );
        assert_eq!(rejected.contact().unwrap().state, ContactState::PENDING);
        assert!(rejected.rejected().iter().any(|event| {
            event.event_id == event_id(&forged)
                && matches!(
                    event.reason,
                    RelationshipPairRejectionReason::AuthorDirectionMismatch { .. }
                )
        }));
    }

    #[test]
    fn withdraw_and_remove_close_only_their_request() {
        let local = account(1);
        let peer = account(2);
        let first = requested(peer, local, 1);
        let withdrawal = withdrawn(peer, local, &first, 2);
        let closed = reduce(
            local,
            peer,
            direction(local, peer, vec![]),
            direction(peer, local, vec![first.clone(), withdrawal]),
        );
        assert!(closed.contact().is_none());

        let second = requested(peer, local, 3);
        let acceptance = accepted(local, peer, &second, 4);
        let removal = removed(peer, local, &acceptance, 5);
        let removed = reduce(
            local,
            peer,
            direction(local, peer, vec![acceptance]),
            direction(peer, local, vec![second, removal]),
        );
        assert!(removed.contact().is_none());
    }

    #[test]
    fn pair_input_permutations_converge() {
        let local = account(1);
        let peer = account(2);
        let request = requested(peer, local, 1);
        let acceptance = accepted(local, peer, &request, 2);
        let baseline = reduce(
            local,
            peer,
            direction(local, peer, vec![acceptance.clone()]),
            direction(peer, local, vec![request.clone()]),
        );
        let permuted = reduce(
            local,
            peer,
            direction(local, peer, vec![acceptance.clone(), acceptance]),
            direction(peer, local, vec![request.clone(), request]),
        );
        assert_eq!(baseline, permuted);
    }

    #[test]
    fn equal_precedence_uses_v1_canonical_event_tuple() {
        let local = account(1);
        let peer = account(2);
        let first = requested(peer, local, 1);
        let second = requested(peer, local, 2);
        let expected = event_id(&first).max(event_id(&second));
        let reduction = reduce(
            local,
            peer,
            direction(local, peer, vec![]),
            direction(peer, local, vec![second, first]),
        );
        assert_eq!(
            reduction
                .contact()
                .unwrap()
                .requested
                .as_ref()
                .unwrap()
                .event_id,
            expected
        );
    }

    fn reduce(
        local: AccountId,
        peer: AccountId,
        local_direction: RelationshipDirectionReduction,
        peer_direction: RelationshipDirectionReduction,
    ) -> RelationshipPairReduction {
        reduce_relationship_pair(RelationshipPairInput {
            local_account: local,
            peer_account: peer,
            local_direction: &local_direction,
            peer_direction: &peer_direction,
        })
        .unwrap()
    }

    fn direction(
        event_account: AccountId,
        peer_account: AccountId,
        events: Vec<SignedRelationshipEvent>,
    ) -> RelationshipDirectionReduction {
        let accepted = events
            .into_iter()
            .map(|event| {
                let provenance = RelationshipEventProvenance {
                    version: WireVersion::new(),
                    event_id: event.unsigned.event_id,
                    event_account,
                    author_manifest_id: event.unsigned.id_body.author_manifest_id,
                    governance_heads: BoundedVec::new(Vec::new()).unwrap(),
                    freeze_governance_ids: BoundedVec::new(Vec::new()).unwrap(),
                };
                AcceptedRelationshipEvent::from_test(event, provenance)
            })
            .collect();
        RelationshipDirectionReduction::from_test(event_account, peer_account, accepted)
    }

    fn requested(author: AccountId, peer: AccountId, marker: u8) -> SignedRelationshipEvent {
        let selected = RelationshipContactRequested {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: FriendRequestId::from_bytes([marker; 16]),
            peer_account: peer,
            display_name: hub_core::bounded::BoundedString::new("Peer".to_owned()).unwrap(),
            avatar_included: false,
        };
        event(
            author,
            peer,
            marker,
            RelationshipEventKind::CONTACT_REQUESTED,
            encode_canonical_body(&selected).unwrap(),
            vec![],
        )
    }

    fn accepted(
        author: AccountId,
        peer: AccountId,
        request: &SignedRelationshipEvent,
        marker: u8,
    ) -> SignedRelationshipEvent {
        let selected = RelationshipContactAccepted {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: request_id(request),
            peer_account: peer,
            requested_event_id: event_id(request),
        };
        event(
            author,
            peer,
            marker,
            RelationshipEventKind::CONTACT_ACCEPTED,
            encode_canonical_body(&selected).unwrap(),
            vec![event_id(request)],
        )
    }

    fn withdrawn(
        author: AccountId,
        peer: AccountId,
        request: &SignedRelationshipEvent,
        marker: u8,
    ) -> SignedRelationshipEvent {
        let selected = RelationshipRequestWithdrawn {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: request_id(request),
            peer_account: peer,
            requested_event_id: event_id(request),
        };
        event(
            author,
            peer,
            marker,
            RelationshipEventKind::REQUEST_WITHDRAWN,
            encode_canonical_body(&selected).unwrap(),
            vec![event_id(request)],
        )
    }

    fn removed(
        author: AccountId,
        peer: AccountId,
        acceptance: &SignedRelationshipEvent,
        marker: u8,
    ) -> SignedRelationshipEvent {
        let selected = RelationshipContactRemoved {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: request_id(acceptance),
            peer_account: peer,
            accepted_event_id: event_id(acceptance),
        };
        event(
            author,
            peer,
            marker,
            RelationshipEventKind::CONTACT_REMOVED,
            encode_canonical_body(&selected).unwrap(),
            vec![event_id(acceptance)],
        )
    }

    fn event(
        author: AccountId,
        peer: AccountId,
        marker: u8,
        kind: RelationshipEventKind,
        body: Vec<u8>,
        parents: Vec<RelationshipEventId>,
    ) -> SignedRelationshipEvent {
        let id_body = RelationshipEventIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: author,
            peer_account: peer,
            author_device_id: DeviceId::from_bytes([marker; 32]),
            author_device_generation: 1,
            author_manifest_id: ManifestId::from_bytes([marker.wrapping_add(10); 32]),
            lane_seq: 1,
            previous_event_id: None,
            causal_parents: RelationshipCausalParents::new(parents).unwrap(),
            created_at_ms: u64::from(marker),
            event_kind: kind,
            event_body: BoundedBytes::new(body).unwrap(),
        };
        let event_id = derive_relationship_event_id(&id_body).unwrap();
        SignedRelationshipEvent {
            version: WireVersion::new(),
            unsigned: RelationshipEventUnsigned {
                version: WireVersion::new(),
                event_id,
                id_body,
            },
            device_signature: Ed25519Signature::from_bytes([marker; 64]),
        }
    }

    fn request_id(event: &SignedRelationshipEvent) -> FriendRequestId {
        let bytes = event.unsigned.id_body.event_body.as_slice();
        if event.unsigned.id_body.event_kind == RelationshipEventKind::CONTACT_REQUESTED {
            decode_canonical_body::<RelationshipContactRequested>(bytes)
                .unwrap()
                .request_id
        } else {
            decode_canonical_body::<RelationshipContactAccepted>(bytes)
                .unwrap()
                .request_id
        }
    }

    fn event_id(event: &SignedRelationshipEvent) -> RelationshipEventId {
        event.unsigned.event_id
    }

    fn account(marker: u8) -> AccountId {
        AccountId::from_bytes([marker; 32])
    }
}
