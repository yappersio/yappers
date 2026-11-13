use std::collections::{BTreeMap, BTreeSet, VecDeque};

use hub_core::{
    ids::{AccountId, DeviceId, FriendRequestId, OperationId, RelationshipEventId},
    view::ContactView,
    wire::{ContactState, WireVersion},
};

use crate::{
    relationship_pair::{
        AcceptedPairRelationshipEvent, PublicRelationshipEventKind, RelationshipPairReduction,
    },
    relationship_private::{
        AcceptedPrivateRelationshipPolicy, PrivateRelationshipOverflowPolicy,
        PrivateRelationshipPolicyKind, PrivateRelationshipPolicyReduction,
    },
};

pub const MAX_RELATIONSHIP_CONTACT_PROJECTION_TRAVERSAL_STEPS: usize = 1_000_000;

/// US-05: how long after this account ignored a request from an account that account's new
/// requests are filed silently with the ignored one (see [`project_relationship_contact`]).
pub const IGNORE_COOLDOWN_MS: u64 = 7 * 24 * 60 * 60 * 1_000;

#[derive(Clone, Copy)]
pub struct RelationshipContactProjectionInput<'a> {
    pub public_pair: &'a RelationshipPairReduction,
    pub private_policies: &'a PrivateRelationshipPolicyReduction,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct DeniedRelationshipLane {
    pub event_account: AccountId,
    pub peer_account: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct DeniedRelationshipDirection {
    pub event_account: AccountId,
    pub peer_account: AccountId,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelationshipContactProjection {
    local_account: AccountId,
    peer_account: AccountId,
    contact: Option<ContactView>,
    pending_inbound: bool,
    denied_lanes: Vec<DeniedRelationshipLane>,
    denied_directions: Vec<DeniedRelationshipDirection>,
}

impl RelationshipContactProjection {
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

    /// Whether an unresolved inbound request survives the same projection, even when an outgoing request wins the display.
    #[must_use]
    pub fn pending_inbound(&self) -> bool {
        self.pending_inbound
    }

    #[must_use]
    pub fn denied_lanes(&self) -> &[DeniedRelationshipLane] {
        &self.denied_lanes
    }

    #[must_use]
    pub fn denied_directions(&self) -> &[DeniedRelationshipDirection] {
        &self.denied_directions
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RelationshipContactProjectionError {
    #[error("public and private relationship reductions belong to different account pairs")]
    PairMismatch,
    #[error("relationship contact projection traversal exceeds deterministic limit: {limit}")]
    TraversalLimit { limit: usize },
    #[error("relationship contact projection produced an invalid canonical view")]
    InvalidContactView,
    #[error("accepted private relationship policy graph is cyclic")]
    InvalidPrivatePolicyGraph,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum NodeId {
    Public(RelationshipEventId),
    Private(OperationId),
}

impl NodeId {
    fn bytes(self) -> [u8; 32] {
        match self {
            Self::Public(id) => *id.as_bytes(),
            Self::Private(id) => *id.as_bytes(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct RequestKey {
    request_id: FriendRequestId,
    requester: AccountId,
}

#[derive(Clone, Copy)]
enum RequestEvent {
    Pending {
        requested: RelationshipEventId,
    },
    Ignored {
        operation_id: OperationId,
        requested: RelationshipEventId,
    },
    Accepted {
        event_id: RelationshipEventId,
        requested: RelationshipEventId,
    },
    Closed {
        node: NodeId,
        requested: RelationshipEventId,
    },
}

impl RequestEvent {
    fn node(self) -> NodeId {
        match self {
            Self::Pending { requested } => NodeId::Public(requested),
            Self::Ignored { operation_id, .. } => NodeId::Private(operation_id),
            Self::Accepted { event_id, .. } => NodeId::Public(event_id),
            Self::Closed { node, .. } => node,
        }
    }

    fn requested(self) -> RelationshipEventId {
        match self {
            Self::Pending { requested }
            | Self::Ignored { requested, .. }
            | Self::Accepted { requested, .. }
            | Self::Closed { requested, .. } => requested,
        }
    }

    fn precedence(self) -> u8 {
        match self {
            Self::Pending { .. } => 1,
            Self::Ignored { .. } => 2,
            Self::Accepted { .. } => 3,
            Self::Closed { .. } => 4,
        }
    }

    /// How the contact ranks the requests of a pair (test 0.0.1 #62): an acceptance first, then
    /// a request still waiting, and an ignored request last, so a new request that arrives after
    /// an ignore shows as pending instead of hiding behind the old ignored one. Within one
    /// request [`Self::precedence`] still lets its ignore close it. A new request inside an
    /// ignore's cooldown is no candidate at all ([`ignore_cooldown_end`]).
    fn contact_rank(self) -> u8 {
        match self {
            Self::Accepted { .. } => 3,
            Self::Pending { .. } => 2,
            Self::Ignored { .. } | Self::Closed { .. } => 1,
        }
    }
}

/// US-05: until when the peer's new requests are filed silently with its ignored one: the
/// latest ignore, by its signed time, plus [`IGNORE_COOLDOWN_MS`], of every live ignore policy
/// of a request the peer made -- not inert, and not taken off the Ignored list by this
/// account's own expire of it. What a later closure of the ignored request selected does not
/// matter (F1): the peer withdrawing it and sending again keeps the hold. A pending request the
/// peer made before that end is no candidate: no pending row, no notification, no slot of the
/// pending window.
fn ignore_cooldown_end(
    peer_account: AccountId,
    public: &BTreeMap<RelationshipEventId, &AcceptedPairRelationshipEvent>,
    private: &BTreeMap<OperationId, &AcceptedPrivateRelationshipPolicy>,
    inert: &BTreeSet<NodeId>,
) -> Option<u64> {
    let live = |policy: &&&AcceptedPrivateRelationshipPolicy| {
        !inert.contains(&NodeId::Private(policy.operation_id))
    };
    let removed: BTreeSet<OperationId> = private
        .values()
        .filter(live)
        .filter(|policy| policy.kind == PrivateRelationshipPolicyKind::Expire)
        .filter_map(|policy| policy.operation_reference)
        .collect();
    private
        .values()
        .filter(live)
        .filter(|policy| {
            policy.kind == PrivateRelationshipPolicyKind::Ignore
                && !removed.contains(&policy.operation_id)
                && policy
                    .relationship_reference
                    .and_then(|requested| public.get(&requested))
                    .is_some_and(|request| request.event_account == peer_account)
        })
        .map(|policy| policy.created_at_ms.saturating_add(IGNORE_COOLDOWN_MS))
        .max()
}

pub fn project_relationship_contact(
    input: RelationshipContactProjectionInput<'_>,
) -> Result<RelationshipContactProjection, RelationshipContactProjectionError> {
    validate_input(&input)?;
    let local_account = input.public_pair.local_account();
    let peer_account = input.public_pair.peer_account();
    let (denied_lanes, denied_directions) = collect_denials(input.private_policies);
    let public: BTreeMap<_, _> = input
        .public_pair
        .accepted()
        .iter()
        .map(|event| (event.event_id, event))
        .collect();
    let private: BTreeMap<_, _> = input
        .private_policies
        .accepted()
        .iter()
        .map(|policy| (policy.operation_id, policy))
        .collect();
    let parents = collect_parents(&public, &private);
    let mut inert = initial_inert_nodes(&public, &denied_lanes, &denied_directions);
    propagate_inert(&parents, &private, &mut inert);

    let mut traversal_steps = 0_usize;
    let (contact, pending_inbound) =
        match winning_active_block(&private, &parents, &inert, &mut traversal_steps)? {
            Some(block) => (
                Some(ContactView {
                    version: WireVersion::new(),
                    peer_account,
                    state: ContactState::BLOCKED,
                    request_id: None,
                    requested: None,
                    accepted: None,
                    private_policy_operation_id: Some(block),
                }),
                false,
            ),
            None => project_request_contact(
                peer_account,
                input.public_pair,
                &public,
                &private,
                &parents,
                &inert,
                &mut traversal_steps,
            )?,
        };
    if let Some(view) = &contact {
        view.validate_shape()
            .map_err(|_| RelationshipContactProjectionError::InvalidContactView)?;
    }

    Ok(RelationshipContactProjection {
        local_account,
        peer_account,
        contact,
        pending_inbound,
        denied_lanes,
        denied_directions,
    })
}

fn validate_input(
    input: &RelationshipContactProjectionInput<'_>,
) -> Result<(), RelationshipContactProjectionError> {
    if (
        input.public_pair.local_account(),
        input.public_pair.peer_account(),
    ) != (
        input.private_policies.local_account(),
        input.private_policies.peer_account(),
    ) {
        return Err(RelationshipContactProjectionError::PairMismatch);
    }
    Ok(())
}

fn collect_denials(
    policies: &PrivateRelationshipPolicyReduction,
) -> (
    Vec<DeniedRelationshipLane>,
    Vec<DeniedRelationshipDirection>,
) {
    let mut lanes = BTreeSet::new();
    let mut directions = BTreeSet::new();
    for policy in policies.accepted() {
        match &policy.overflow {
            Some(PrivateRelationshipOverflowPolicy::Lane(body)) => {
                lanes.insert(DeniedRelationshipLane {
                    event_account: body.event_account,
                    peer_account: body.peer_account,
                    device_id: body.device_id,
                    device_generation: body.device_generation,
                });
            }
            Some(PrivateRelationshipOverflowPolicy::Selector(body)) => {
                directions.insert(DeniedRelationshipDirection {
                    event_account: body.event_account,
                    peer_account: body.peer_account,
                });
            }
            None => {}
        }
    }
    (
        lanes.into_iter().collect(),
        directions.into_iter().collect(),
    )
}

fn collect_parents(
    public: &BTreeMap<RelationshipEventId, &AcceptedPairRelationshipEvent>,
    private: &BTreeMap<OperationId, &AcceptedPrivateRelationshipPolicy>,
) -> BTreeMap<NodeId, Vec<NodeId>> {
    let mut parents = BTreeMap::new();
    for event in public.values() {
        parents.insert(
            NodeId::Public(event.event_id),
            event
                .causal_parents
                .iter()
                .copied()
                .map(NodeId::Public)
                .collect(),
        );
    }
    for policy in private.values() {
        let mut policy_parents = policy
            .operation_parents
            .iter()
            .copied()
            .map(NodeId::Private)
            .chain(
                policy
                    .relationship_parents
                    .iter()
                    .copied()
                    .map(NodeId::Public),
            )
            .collect::<Vec<_>>();
        if let Some(previous) = policy.source_policy_parent_id {
            policy_parents.push(NodeId::Private(previous));
        }
        policy_parents.sort_unstable();
        policy_parents.dedup();
        parents.insert(NodeId::Private(policy.operation_id), policy_parents);
    }
    parents
}

fn initial_inert_nodes(
    public: &BTreeMap<RelationshipEventId, &AcceptedPairRelationshipEvent>,
    denied_lanes: &[DeniedRelationshipLane],
    denied_directions: &[DeniedRelationshipDirection],
) -> BTreeSet<NodeId> {
    let lane_index: BTreeSet<_> = denied_lanes.iter().copied().collect();
    let direction_index: BTreeSet<_> = denied_directions.iter().copied().collect();
    public
        .values()
        .filter(|event| {
            direction_index.contains(&DeniedRelationshipDirection {
                event_account: event.event_account,
                peer_account: event_author_peer(event),
            }) || lane_index.contains(&DeniedRelationshipLane {
                event_account: event.event_account,
                peer_account: event_author_peer(event),
                device_id: event.author_device_id,
                device_generation: event.author_device_generation,
            })
        })
        .map(|event| NodeId::Public(event.event_id))
        .collect()
}

fn event_author_peer(event: &AcceptedPairRelationshipEvent) -> AccountId {
    event.peer_account
}

fn propagate_inert(
    parents: &BTreeMap<NodeId, Vec<NodeId>>,
    private: &BTreeMap<OperationId, &AcceptedPrivateRelationshipPolicy>,
    inert: &mut BTreeSet<NodeId>,
) {
    let mut dependents = BTreeMap::<NodeId, Vec<NodeId>>::new();
    for (node, node_parents) in parents {
        for parent in node_parents {
            dependents.entry(*parent).or_default().push(*node);
        }
    }
    let mut pending: VecDeque<_> = inert.iter().copied().collect();
    while let Some(node) = pending.pop_front() {
        if let Some(children) = dependents.get(&node) {
            for child in children {
                let child_is_relationship_authority = match child {
                    NodeId::Public(_) => true,
                    NodeId::Private(operation_id) => {
                        private.get(operation_id).is_some_and(|policy| {
                            matches!(
                                policy.kind,
                                PrivateRelationshipPolicyKind::Ignore
                                    | PrivateRelationshipPolicyKind::Expire
                            )
                        })
                    }
                };
                if child_is_relationship_authority && inert.insert(*child) {
                    pending.push_back(*child);
                }
            }
        }
    }
}

fn winning_active_block(
    private: &BTreeMap<OperationId, &AcceptedPrivateRelationshipPolicy>,
    parents: &BTreeMap<NodeId, Vec<NodeId>>,
    inert: &BTreeSet<NodeId>,
    traversal_steps: &mut usize,
) -> Result<Option<OperationId>, RelationshipContactProjectionError> {
    let blocks: BTreeSet<_> = private
        .values()
        .filter(|policy| {
            !inert.contains(&NodeId::Private(policy.operation_id))
                && matches!(policy.kind, PrivateRelationshipPolicyKind::Block)
        })
        .map(|policy| policy.operation_id)
        .collect();
    let ancestors = block_ancestors(private, parents, traversal_steps)?;
    let unblocked: BTreeSet<_> = private
        .values()
        .filter(|policy| {
            !inert.contains(&NodeId::Private(policy.operation_id))
                && policy.kind == PrivateRelationshipPolicyKind::Unblock
        })
        .filter_map(|policy| policy.operation_reference)
        .collect();
    let winner = blocks
        .difference(&ancestors)
        .filter(|block| !unblocked.contains(block))
        .copied()
        .max_by_key(|block| (*block, private[block].request_id));
    Ok(winner)
}

fn block_ancestors(
    private: &BTreeMap<OperationId, &AcceptedPrivateRelationshipPolicy>,
    parents: &BTreeMap<NodeId, Vec<NodeId>>,
    traversal_steps: &mut usize,
) -> Result<BTreeSet<OperationId>, RelationshipContactProjectionError> {
    let mut indegree: BTreeMap<_, _> = private.keys().copied().map(|id| (id, 0_usize)).collect();
    let mut children = BTreeMap::<OperationId, Vec<OperationId>>::new();
    for operation_id in private.keys() {
        let node = NodeId::Private(*operation_id);
        for parent in parents.get(&node).into_iter().flatten() {
            let NodeId::Private(parent_id) = parent else {
                continue;
            };
            if private.contains_key(parent_id) {
                children.entry(*parent_id).or_default().push(*operation_id);
                indegree
                    .entry(*operation_id)
                    .and_modify(|count| *count += 1);
                bump_traversal(traversal_steps)?;
            }
        }
    }
    let mut ready: BTreeSet<_> = indegree
        .iter()
        .filter_map(|(operation_id, count)| (*count == 0).then_some(*operation_id))
        .collect();
    let mut order = Vec::with_capacity(private.len());
    while let Some(operation_id) = ready.pop_first() {
        order.push(operation_id);
        for child in children.get(&operation_id).into_iter().flatten() {
            let count = indegree
                .get_mut(child)
                .expect("private child has an indegree entry");
            *count -= 1;
            if *count == 0 {
                ready.insert(*child);
            }
        }
    }
    if order.len() != private.len() {
        return Err(RelationshipContactProjectionError::InvalidPrivatePolicyGraph);
    }

    let mut has_block_descendant = BTreeMap::<OperationId, bool>::new();
    for operation_id in order.into_iter().rev() {
        let has_descendant = children
            .get(&operation_id)
            .into_iter()
            .flatten()
            .any(|child| {
                matches!(private[child].kind, PrivateRelationshipPolicyKind::Block)
                    || has_block_descendant.get(child).copied().unwrap_or(false)
            });
        has_block_descendant.insert(operation_id, has_descendant);
    }
    Ok(private
        .values()
        .filter(|policy| {
            matches!(policy.kind, PrivateRelationshipPolicyKind::Block)
                && has_block_descendant
                    .get(&policy.operation_id)
                    .copied()
                    .unwrap_or(false)
        })
        .map(|policy| policy.operation_id)
        .collect())
}

fn project_request_contact(
    peer_account: AccountId,
    public_pair: &RelationshipPairReduction,
    public: &BTreeMap<RelationshipEventId, &AcceptedPairRelationshipEvent>,
    private: &BTreeMap<OperationId, &AcceptedPrivateRelationshipPolicy>,
    parents: &BTreeMap<NodeId, Vec<NodeId>>,
    inert: &BTreeSet<NodeId>,
    traversal_steps: &mut usize,
) -> Result<(Option<ContactView>, bool), RelationshipContactProjectionError> {
    let mut requests = BTreeMap::<RequestKey, Vec<RequestEvent>>::new();
    for event in public.values() {
        if inert.contains(&NodeId::Public(event.event_id)) {
            continue;
        }
        match event.kind {
            PublicRelationshipEventKind::Requested => requests
                .entry(RequestKey {
                    request_id: event.request_id,
                    requester: event.event_account,
                })
                .or_default()
                .push(RequestEvent::Pending {
                    requested: event.event_id,
                }),
            PublicRelationshipEventKind::Accepted => {
                let Some(requested) = event.referenced_event_id else {
                    continue;
                };
                let Some(request) = public.get(&requested) else {
                    continue;
                };
                requests
                    .entry(RequestKey {
                        request_id: event.request_id,
                        requester: request.event_account,
                    })
                    .or_default()
                    .push(RequestEvent::Accepted {
                        event_id: event.event_id,
                        requested,
                    });
            }
            PublicRelationshipEventKind::Withdrawn => {
                let Some(requested) = event.referenced_event_id else {
                    continue;
                };
                let Some(request) = public.get(&requested) else {
                    continue;
                };
                requests
                    .entry(RequestKey {
                        request_id: event.request_id,
                        requester: request.event_account,
                    })
                    .or_default()
                    .push(RequestEvent::Closed {
                        node: NodeId::Public(event.event_id),
                        requested,
                    });
            }
            PublicRelationshipEventKind::Removed => {
                let Some(accepted) = event.referenced_event_id else {
                    continue;
                };
                let Some(requested) = public
                    .get(&accepted)
                    .and_then(|accepted| accepted.referenced_event_id)
                else {
                    continue;
                };
                let Some(request) = public.get(&requested) else {
                    continue;
                };
                requests
                    .entry(RequestKey {
                        request_id: event.request_id,
                        requester: request.event_account,
                    })
                    .or_default()
                    .push(RequestEvent::Closed {
                        node: NodeId::Public(event.event_id),
                        requested,
                    });
            }
        }
    }
    for policy in private.values() {
        if inert.contains(&NodeId::Private(policy.operation_id)) {
            continue;
        }
        let Some(requested) = policy.relationship_reference else {
            continue;
        };
        let (Some(request_id), Some(request)) = (policy.request_id, public.get(&requested)) else {
            continue;
        };
        let key = RequestKey {
            request_id,
            requester: request.event_account,
        };
        if policy.kind == PrivateRelationshipPolicyKind::Ignore {
            requests
                .entry(key)
                .or_default()
                .push(RequestEvent::Ignored {
                    operation_id: policy.operation_id,
                    requested,
                });
        } else if policy.kind == PrivateRelationshipPolicyKind::Expire {
            requests.entry(key).or_default().push(RequestEvent::Closed {
                node: NodeId::Private(policy.operation_id),
                requested,
            });
        }
    }
    // Plan slice S40b: a block closes every request whose requested event is
    // in its causal past, the way blocking ends a friendship, and unblocking
    // never reopens one: an exact unblock leaves no contact for what the
    // block saw, and only a later request starts a relationship again.
    for policy in private.values() {
        let node = NodeId::Private(policy.operation_id);
        if policy.kind != PrivateRelationshipPolicyKind::Block || inert.contains(&node) {
            continue;
        }
        for requested in requested_ancestors(node, public, parents, inert, traversal_steps)? {
            let request = public[&requested];
            requests
                .entry(RequestKey {
                    request_id: request.request_id,
                    requester: request.event_account,
                })
                .or_default()
                .push(RequestEvent::Closed { node, requested });
        }
    }

    let cooldown_end = ignore_cooldown_end(peer_account, public, private, inert);
    let mut candidates = Vec::new();
    for (key, events) in requests {
        // A public closure is terminal for its request, whatever the causality: the pair
        // reduction's definition of closed decides (security finding #3).
        if public_pair.is_request_closed(key.request_id, key.requester) {
            continue;
        }
        let key_nodes = events
            .iter()
            .map(|event| event.node())
            .collect::<BTreeSet<_>>();
        let frontier = frontier_nodes(
            key_nodes.iter().copied(),
            parents,
            Some(&key_nodes),
            traversal_steps,
        )?;
        let Some(precedence) = events
            .iter()
            .filter(|event| frontier.contains(&event.node()))
            .map(|event| event.precedence())
            .max()
        else {
            continue;
        };
        let selected = events
            .iter()
            .copied()
            .filter(|event| frontier.contains(&event.node()) && event.precedence() == precedence)
            .max_by_key(|event| request_event_tuple(*event, key));
        let Some(selected) = selected else {
            continue;
        };
        let filed_with_ignore = matches!(selected, RequestEvent::Pending { .. })
            && key.requester == peer_account
            && cooldown_end.is_some_and(|end| {
                public
                    .get(&selected.requested())
                    .is_some_and(|request| request.created_at_ms < end)
            });
        if filed_with_ignore {
            continue;
        }
        let Some(view) = request_view(peer_account, key, selected, public) else {
            continue;
        };
        let tuple = (
            selected.contact_rank(),
            selected.node().bytes(),
            selected.requested(),
            key,
        );
        candidates.push((tuple, selected.node(), view));
    }
    let rank = candidates.iter().map(|(tuple, _, _)| tuple.0).max();
    candidates.retain(|(tuple, _, _)| Some(tuple.0) == rank);
    let frontier = frontier_nodes(
        candidates.iter().map(|(_, node, _)| *node),
        parents,
        None,
        traversal_steps,
    )?;
    let candidates = candidates
        .into_iter()
        .filter(|(_, node, _)| frontier.contains(node))
        .collect::<Vec<_>>();
    let pending_inbound = candidates.iter().any(|(_, _, view)| {
        view.state == ContactState::PENDING
            && view
                .requested
                .as_ref()
                .is_some_and(|requested| requested.event_account == peer_account)
    });
    let contact = candidates
        .into_iter()
        .max_by_key(|(tuple, _, _)| *tuple)
        .map(|(_, _, view)| view);
    Ok((contact, pending_inbound))
}

fn request_event_tuple(
    event: RequestEvent,
    key: RequestKey,
) -> ([u8; 32], RelationshipEventId, FriendRequestId, AccountId) {
    (
        event.node().bytes(),
        event.requested(),
        key.request_id,
        key.requester,
    )
}

fn request_view(
    peer_account: AccountId,
    key: RequestKey,
    event: RequestEvent,
    public: &BTreeMap<RelationshipEventId, &AcceptedPairRelationshipEvent>,
) -> Option<ContactView> {
    match event {
        RequestEvent::Pending { requested } => Some(ContactView {
            version: WireVersion::new(),
            peer_account,
            state: ContactState::PENDING,
            request_id: Some(key.request_id),
            requested: Some(public.get(&requested)?.provenance.clone()),
            accepted: None,
            private_policy_operation_id: None,
        }),
        RequestEvent::Ignored {
            operation_id,
            requested,
        } => Some(ContactView {
            version: WireVersion::new(),
            peer_account,
            state: ContactState::IGNORED,
            request_id: Some(key.request_id),
            requested: Some(public.get(&requested)?.provenance.clone()),
            accepted: None,
            private_policy_operation_id: Some(operation_id),
        }),
        RequestEvent::Accepted {
            event_id,
            requested,
        } => Some(ContactView {
            version: WireVersion::new(),
            peer_account,
            state: ContactState::ACCEPTED,
            request_id: Some(key.request_id),
            requested: Some(public.get(&requested)?.provenance.clone()),
            accepted: Some(public.get(&event_id)?.provenance.clone()),
            private_policy_operation_id: None,
        }),
        RequestEvent::Closed { .. } => None,
    }
}

/// The candidates no other candidate has in its causal past. One walk from all of them with a
/// shared visited set (VB-2), bounded by the nodes and edges walked; with `within` (one
/// request's nodes), the walk stays inside it.
fn frontier_nodes(
    candidates: impl Iterator<Item = NodeId>,
    parents: &BTreeMap<NodeId, Vec<NodeId>>,
    within: Option<&BTreeSet<NodeId>>,
    traversal_steps: &mut usize,
) -> Result<BTreeSet<NodeId>, RelationshipContactProjectionError> {
    let candidates: BTreeSet<_> = candidates.collect();
    let mut ancestors = BTreeSet::new();
    let mut visited = BTreeSet::new();
    let mut pending = candidates
        .iter()
        .filter_map(|candidate| parents.get(candidate))
        .flatten()
        .copied()
        .collect::<Vec<_>>();
    while let Some(node) = pending.pop() {
        if within.is_some_and(|within| !within.contains(&node)) || !visited.insert(node) {
            continue;
        }
        bump_traversal(traversal_steps)?;
        if candidates.contains(&node) {
            ancestors.insert(node);
        }
        if let Some(node_parents) = parents.get(&node) {
            pending.extend(node_parents.iter().copied());
        }
    }
    Ok(candidates.difference(&ancestors).copied().collect())
}

/// Every live `Requested` public event in the causal past of `node`, a
/// block, reached through its parents: its relationship parents, its
/// operation parents and its source's earlier policy.
fn requested_ancestors(
    node: NodeId,
    public: &BTreeMap<RelationshipEventId, &AcceptedPairRelationshipEvent>,
    parents: &BTreeMap<NodeId, Vec<NodeId>>,
    inert: &BTreeSet<NodeId>,
    traversal_steps: &mut usize,
) -> Result<BTreeSet<RelationshipEventId>, RelationshipContactProjectionError> {
    let mut requested = BTreeSet::new();
    let mut pending = parents.get(&node).cloned().unwrap_or_default();
    let mut visited = BTreeSet::new();
    while let Some(ancestor) = pending.pop() {
        if !visited.insert(ancestor) {
            continue;
        }
        bump_traversal(traversal_steps)?;
        if let NodeId::Public(event_id) = ancestor
            && !inert.contains(&ancestor)
            && public
                .get(&event_id)
                .is_some_and(|event| event.kind == PublicRelationshipEventKind::Requested)
        {
            requested.insert(event_id);
        }
        if let Some(ancestor_parents) = parents.get(&ancestor) {
            pending.extend(ancestor_parents.iter().copied());
        }
    }
    Ok(requested)
}

fn bump_traversal(traversal_steps: &mut usize) -> Result<(), RelationshipContactProjectionError> {
    *traversal_steps = traversal_steps.saturating_add(1);
    if *traversal_steps > MAX_RELATIONSHIP_CONTACT_PROJECTION_TRAVERSAL_STEPS {
        return Err(RelationshipContactProjectionError::TraversalLimit {
            limit: MAX_RELATIONSHIP_CONTACT_PROJECTION_TRAVERSAL_STEPS,
        });
    }
    Ok(())
}
