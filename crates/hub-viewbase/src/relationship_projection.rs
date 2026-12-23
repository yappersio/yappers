use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    ids::{AccountId, FriendRequestId, OperationId, RelationshipEventId},
    limits::ALLOWED_CLOCK_SKEW_MS,
    view::ContactView,
    wire::{ContactState, WireVersion},
};

use crate::{
    relationship_pair::{
        AcceptedPairRelationshipEvent, PublicRelationshipEventKind, RelationshipPairReduction,
    },
    relationship_private::{
        AcceptedPrivateRelationshipPolicy, PrivateRelationshipPolicyKind,
        PrivateRelationshipPolicyReduction,
    },
};

/// The fixed part of the traversal guard. Never-brick R8 (2026-11-29): the account's own
/// policies of a pair are not capped, so the guard grows with them (`+ 64 x (policies +
/// edges)`); every walk is linear in the graph, so the guard only stops a bug.
///
/// bound: object -- the fixed part of a work guard that grows with the input; it stops only a bug (R8).
pub const MAX_RELATIONSHIP_CONTACT_PROJECTION_TRAVERSAL_STEPS: usize = 1_000_000;

/// US-05: how long after this account ignored a request from an account that account's new
/// requests are filed silently with the ignored one (see [`project_relationship_contact`]).
pub const IGNORE_COOLDOWN_MS: u64 = 7 * 24 * 60 * 60 * 1_000;

/// Decision 2026-11-22: how long a request may stay unanswered before it is ignored and retired
/// on its own. No ignore of a request is later than this past the request's signed time, so an
/// ignore signed on a clock running ahead counts from there at the latest (CLK-A12).
pub const UNANSWERED_REQUEST_LIFETIME_MS: u64 = 30 * 24 * 60 * 60 * 1_000;

#[derive(Clone, Copy)]
pub struct RelationshipContactProjectionInput<'a> {
    pub public_pair: &'a RelationshipPairReduction,
    pub private_policies: &'a PrivateRelationshipPolicyReduction,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelationshipContactProjection {
    local_account: AccountId,
    peer_account: AccountId,
    contact: Option<ContactView>,
    pending_inbound: bool,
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

/// The signed time at which the pair's current request generation began: after its latest
/// block, unblock, or removal. Those operations end the pair's earlier request state even when
/// they did not name it -- a device was offline while the request or the operation was signed --
/// so a request must be signed after this time, within the shared clock-skew allowance below, to
/// stand. The rule reads signed evidence only, so every device reduces the same history to the
/// same state whatever order it arrived in.
fn request_generation_start(
    public: &BTreeMap<RelationshipEventId, &AcceptedPairRelationshipEvent>,
    private: &BTreeMap<OperationId, &AcceptedPrivateRelationshipPolicy>,
) -> u64 {
    private
        .values()
        .filter(|policy| {
            matches!(
                policy.kind,
                PrivateRelationshipPolicyKind::Block | PrivateRelationshipPolicyKind::Unblock
            )
        })
        .map(|policy| policy.created_at_ms)
        .chain(
            public
                .values()
                .filter(|event| event.kind == PublicRelationshipEventKind::Removed)
                .map(|event| event.created_at_ms),
        )
        .max()
        .unwrap_or(0)
}

/// Whether a request signed at `created_at_ms` belongs to the generation that began at
/// `generation_start`. The times are on different devices' clocks, so the request gets the
/// shared clock-skew allowance: a peer four minutes behind still signed its request after our
/// unblock. A request outside that window, such as one signed twenty minutes earlier, stays in
/// the ended generation. A request node is a mailbox record with no causal parents (its signed
/// body carries only its creation time), so there is no sequence or anchor to compare instead.
fn request_is_after_generation(created_at_ms: u64, generation_start: u64) -> bool {
    created_at_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS) > generation_start
}

/// Whether `requested` is a request of the pair's current generation.
fn request_is_current(
    requested: RelationshipEventId,
    public: &BTreeMap<RelationshipEventId, &AcceptedPairRelationshipEvent>,
    generation_start: u64,
) -> bool {
    public.get(&requested).is_some_and(|request| {
        request.kind == PublicRelationshipEventKind::Requested
            && request_is_after_generation(request.created_at_ms, generation_start)
    })
}

/// US-05: until when the peer's new requests are filed silently with its ignored one: the
/// latest ignore, by its signed time, plus [`IGNORE_COOLDOWN_MS`], of every live ignore policy
/// of a request the peer made -- not inert, not taken off the Ignored list by this account's
/// own expire of it, and not ended by a later block, unblock or removal of the pair. What a
/// later closure of the ignored request selected does not matter (F1): the peer withdrawing it
/// and sending again keeps the hold. A pending request the peer made before that end is no
/// candidate: no pending row, no notification, no slot of the pending window.
fn ignore_cooldown_end(
    peer_account: AccountId,
    public: &BTreeMap<RelationshipEventId, &AcceptedPairRelationshipEvent>,
    private: &BTreeMap<OperationId, &AcceptedPrivateRelationshipPolicy>,
    generation_start: u64,
) -> Option<u64> {
    let removed: BTreeSet<OperationId> = private
        .values()
        .filter(|policy| policy.kind == PrivateRelationshipPolicyKind::Expire)
        .filter_map(|policy| policy.operation_reference)
        .collect();
    private
        .values()
        .filter(|policy| {
            policy.kind == PrivateRelationshipPolicyKind::Ignore
                && policy.created_at_ms > generation_start
                && !removed.contains(&policy.operation_id)
        })
        .filter_map(|policy| {
            let request = policy
                .relationship_reference
                .and_then(|requested| public.get(&requested))
                .filter(|request| request.event_account == peer_account)?;
            // CLK-A12: an ignore signed on a clock running ahead counts from the end of its
            // request's lifetime at the latest, never from years ahead.
            let ignored_at_ms = policy.created_at_ms.min(
                request
                    .created_at_ms
                    .saturating_add(UNANSWERED_REQUEST_LIFETIME_MS),
            );
            Some(ignored_at_ms.saturating_add(IGNORE_COOLDOWN_MS))
        })
        .max()
}

pub fn project_relationship_contact(
    input: RelationshipContactProjectionInput<'_>,
) -> Result<RelationshipContactProjection, RelationshipContactProjectionError> {
    validate_input(&input)?;
    let local_account = input.public_pair.local_account();
    let peer_account = input.public_pair.peer_account();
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

    let private_edges = private
        .keys()
        .filter_map(|id| parents.get(&NodeId::Private(*id)))
        .fold(0_usize, |total, parents| {
            total.saturating_add(parents.len())
        });
    let mut traversal_steps = Steps::new(
        private
            .len()
            .saturating_add(private_edges)
            .saturating_mul(64)
            .saturating_add(MAX_RELATIONSHIP_CONTACT_PROJECTION_TRAVERSAL_STEPS),
    );
    let (contact, pending_inbound) =
        match winning_active_block(&private, &parents, &mut traversal_steps)? {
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

fn winning_active_block(
    private: &BTreeMap<OperationId, &AcceptedPrivateRelationshipPolicy>,
    parents: &BTreeMap<NodeId, Vec<NodeId>>,
    traversal_steps: &mut Steps,
) -> Result<Option<OperationId>, RelationshipContactProjectionError> {
    let blocks: BTreeSet<_> = private
        .values()
        .filter(|policy| matches!(policy.kind, PrivateRelationshipPolicyKind::Block))
        .map(|policy| policy.operation_id)
        .collect();
    let ancestors = block_ancestors(private, parents, traversal_steps)?;
    let unblocked: BTreeSet<_> = private
        .values()
        .filter(|policy| policy.kind == PrivateRelationshipPolicyKind::Unblock)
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
    traversal_steps: &mut Steps,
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
    traversal_steps: &mut Steps,
) -> Result<(Option<ContactView>, bool), RelationshipContactProjectionError> {
    let generation_start = request_generation_start(public, private);
    let mut requests = BTreeMap::<RequestKey, Vec<RequestEvent>>::new();
    for event in public.values() {
        match event.kind {
            PublicRelationshipEventKind::Requested => {
                if !request_is_current(event.event_id, public, generation_start) {
                    continue;
                }
                requests
                    .entry(RequestKey {
                        request_id: event.request_id,
                        requester: event.event_account,
                    })
                    .or_default()
                    .push(RequestEvent::Pending {
                        requested: event.event_id,
                    });
            }
            PublicRelationshipEventKind::Accepted => {
                let Some(requested) = event.referenced_event_id else {
                    continue;
                };
                let Some(request) = public.get(&requested) else {
                    continue;
                };
                if !request_is_current(requested, public, generation_start) {
                    continue;
                }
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
                if !request_is_current(requested, public, generation_start) {
                    continue;
                }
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
                if !request_is_current(requested, public, generation_start) {
                    continue;
                }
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
        let Some(requested) = policy.relationship_reference else {
            continue;
        };
        if !request_is_current(requested, public, generation_start) {
            continue;
        }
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
    let mut current_ancestors = CurrentRequestedAncestors::default();
    for policy in private.values() {
        let node = NodeId::Private(policy.operation_id);
        if policy.kind != PrivateRelationshipPolicyKind::Block {
            continue;
        }
        let closed = current_ancestors.of_parents(
            node,
            public,
            parents,
            generation_start,
            traversal_steps,
        )?;
        for requested in closed.iter().copied() {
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

    let cooldown_end = ignore_cooldown_end(peer_account, public, private, generation_start);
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
        // A renewed request is newer than every row it supersedes: within one contact rank the
        // newest signed request shows, so an old outbound row cannot mask a fresh inbound one.
        let created_at = public
            .get(&selected.requested())
            .map_or(0, |request| request.created_at_ms);
        let tuple = (
            selected.contact_rank(),
            created_at,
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
    traversal_steps: &mut Steps,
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

/// The current `Requested` public events in the causal past of nodes (never-brick R8), each
/// node's set computed once and shared: a block's walk no longer repeats every earlier block's,
/// so a long block/unblock history of one pair costs linear work, not quadratic.
#[derive(Default)]
struct CurrentRequestedAncestors {
    memo: BTreeMap<NodeId, std::rc::Rc<BTreeSet<RelationshipEventId>>>,
}

impl CurrentRequestedAncestors {
    /// Every current request reached through `node`'s parents: its relationship parents, its
    /// operation parents and its source's earlier policy.
    fn of_parents(
        &mut self,
        node: NodeId,
        public: &BTreeMap<RelationshipEventId, &AcceptedPairRelationshipEvent>,
        parents: &BTreeMap<NodeId, Vec<NodeId>>,
        generation_start: u64,
        traversal_steps: &mut Steps,
    ) -> Result<BTreeSet<RelationshipEventId>, RelationshipContactProjectionError> {
        let mut found = BTreeSet::new();
        for parent in parents.get(&node).into_iter().flatten().copied() {
            self.fill(parent, public, parents, generation_start, traversal_steps)?;
            if let Some(set) = self.memo.get(&parent) {
                found.extend(set.iter().copied());
            }
        }
        Ok(found)
    }

    /// Computes the set of `root` and every ancestor not yet held, children after parents.
    fn fill(
        &mut self,
        root: NodeId,
        public: &BTreeMap<RelationshipEventId, &AcceptedPairRelationshipEvent>,
        parents: &BTreeMap<NodeId, Vec<NodeId>>,
        generation_start: u64,
        traversal_steps: &mut Steps,
    ) -> Result<(), RelationshipContactProjectionError> {
        let empty = std::rc::Rc::new(BTreeSet::new());
        let mut stack = vec![(root, false)];
        let mut entered = BTreeSet::new();
        while let Some((node, expanded)) = stack.pop() {
            if self.memo.contains_key(&node) {
                continue;
            }
            let node_parents = parents.get(&node).map_or(&[][..], Vec::as_slice);
            if !expanded {
                // A node met again before it finished is on a cycle; it closes as found so far.
                if !entered.insert(node) {
                    continue;
                }
                bump_traversal(traversal_steps)?;
                stack.push((node, true));
                for parent in node_parents {
                    if !self.memo.contains_key(parent) {
                        bump_traversal(traversal_steps)?;
                        stack.push((*parent, false));
                    }
                }
                continue;
            }
            let own = match node {
                NodeId::Public(event_id)
                    if request_is_current(event_id, public, generation_start) =>
                {
                    Some(event_id)
                }
                _ => None,
            };
            let held: Vec<_> = node_parents
                .iter()
                .filter_map(|parent| self.memo.get(parent))
                .filter(|set| !set.is_empty())
                .cloned()
                .collect();
            let set = match (own, held.as_slice()) {
                (None, []) => empty.clone(),
                (None, [only]) => only.clone(),
                _ => {
                    let mut set: BTreeSet<_> = own.into_iter().collect();
                    for parent in &held {
                        set.extend(parent.iter().copied());
                    }
                    std::rc::Rc::new(set)
                }
            };
            self.memo.insert(node, set);
        }
        Ok(())
    }
}

/// Steps taken against a guard sized from the input.
struct Steps {
    taken: usize,
    limit: usize,
}

impl Steps {
    const fn new(limit: usize) -> Self {
        Self { taken: 0, limit }
    }
}

fn bump_traversal(traversal_steps: &mut Steps) -> Result<(), RelationshipContactProjectionError> {
    traversal_steps.taken = traversal_steps.taken.saturating_add(1);
    if traversal_steps.taken > traversal_steps.limit {
        return Err(RelationshipContactProjectionError::TraversalLimit {
            limit: traversal_steps.limit,
        });
    }
    Ok(())
}
