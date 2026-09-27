//! The cut graph and loss ranking (ADR 0055 design section 3.1.6, erratum
//! E5): a loss cuts another when it takes a source the other's author
//! names and the other lies outside its frontier. Losses cutting each other
//! form strongly connected components, and inside one the precedence their
//! named authority claims decides which stand.

use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    ids::{AccountId, RoomOperationId},
    room_scoped_control::DecodedRoomScopedControlAction as Action,
};

use super::{
    graph::{Graph, NodeId, Watch},
    subject::SubjectId,
};
use crate::ScopedRejectReason;

/// An author's precedence as a record's named authority claims it (ADR 0055
/// design section 3.1.4): ordered, the owner highest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Precedence {
    Member,
    RoleHolder,
    Admin,
    Owner,
}

/// The precedence `node`'s named authority claims: the owner naming the
/// genesis, an Admin naming an appointment, a role holder naming an
/// assignment, else a member. `owner` is the Space's genesis id and owner.
pub(super) fn named_precedence(
    graph: &Graph,
    node: NodeId,
    owner: Option<(RoomOperationId, AccountId)>,
) -> Precedence {
    let record = &graph.nodes[node];
    let authority = record.header.authority.as_slice();
    if let (Some((genesis, owner)), Some(first)) = (owner, authority.first())
        && *first == genesis
        && record.author() == owner
    {
        return Precedence::Owner;
    }
    let mut precedence = Precedence::Member;
    for named in authority.iter().skip(1) {
        let claimed = match graph.get(*named).map(|named| &graph.nodes[named].action) {
            Some(Action::AdminAppointed(_)) => Precedence::Admin,
            Some(Action::RoleAssigned(_)) => Precedence::RoleHolder,
            _ => Precedence::Member,
        };
        precedence = precedence.max(claimed);
    }
    precedence
}

/// The cut graph of every present loss and channel record, kept
/// incrementally: its edges, its strongly connected components with more
/// than one loss, and the losses ranking suppresses there.
#[derive(Debug, Default)]
pub(super) struct Cuts {
    /// Every loss in the graph.
    losses: BTreeSet<NodeId>,
    /// Each loss to the losses it cuts.
    edges: BTreeMap<NodeId, BTreeSet<NodeId>>,
    /// Each loss to the losses that cut it.
    reverse: BTreeMap<NodeId, BTreeSet<NodeId>>,
    component: BTreeMap<NodeId, usize>,
    /// Each component to its members, in operation id order.
    components: BTreeMap<usize, Vec<NodeId>>,
    suppressed: BTreeMap<NodeId, ScopedRejectReason>,
    next_component: usize,
}

impl Cuts {
    /// Whether `node` and `other` are two losses of one component.
    pub(super) fn same_component(&self, node: NodeId, other: NodeId) -> bool {
        node != other
            && self
                .component
                .get(&node)
                .is_some_and(|component| self.component.get(&other) == Some(component))
    }

    /// Why ranking suppresses `node`, if it does.
    pub(super) fn suppressed(&self, node: NodeId) -> Option<ScopedRejectReason> {
        self.suppressed.get(&node).copied()
    }

    /// The size of `node`'s component, 1 outside every one.
    pub(super) fn size(&self, node: NodeId) -> usize {
        self.component
            .get(&node)
            .and_then(|component| self.components.get(component))
            .map_or(1, Vec::len)
    }

    /// Adds the losses of `added` that just became present, and returns every
    /// loss whose component or suppression may have changed.
    ///
    /// Only pairs with a new loss are checked, each unordered pair once in
    /// both directions, so admitting a loss costs O(losses) checks. A channel
    /// record whose loss arrives only now may cut more than it did, so its
    /// edges are checked again too. Edges are only ever added, so a
    /// component only grows, by merging along a cycle through a new edge:
    /// each loss touched gets the component of what it both reaches and is
    /// reached from, and only such components are ranked again. The result
    /// is the graph's, whatever order its losses arrived in.
    pub(super) fn add(&mut self, graph: &Graph, added: &[NodeId]) -> BTreeSet<NodeId> {
        let new: Vec<NodeId> = added
            .iter()
            .copied()
            .filter(|node| graph.nodes[*node].frontier.is_some() && !self.losses.contains(node))
            .collect();
        if new.is_empty() {
            return BTreeSet::new();
        }
        let mut touched: BTreeSet<NodeId> = new.iter().copied().collect();
        for node in &new {
            let naming = graph
                .namers
                .get(&graph.nodes[*node].id())
                .into_iter()
                .flatten();
            touched.extend(naming.copied().filter(|namer| {
                self.losses.contains(namer)
                    && matches!(graph.nodes[*namer].action, Action::RevocationCutoff(_))
            }));
        }
        self.losses.extend(new.iter().copied());
        for node in &touched {
            let others: Vec<NodeId> = self.losses.iter().copied().collect();
            for other in others {
                if other == *node || (touched.contains(&other) && other < *node) {
                    continue;
                }
                if cuts(graph, *node, other) {
                    self.connect(*node, other);
                }
                if cuts(graph, other, *node) {
                    self.connect(other, *node);
                }
            }
        }
        let owner = genesis(graph);
        let mut changed = BTreeSet::new();
        let mut settled = BTreeSet::new();
        for node in &touched {
            if settled.contains(node) {
                continue;
            }
            let forward = reach(*node, &self.edges);
            let backward = reach(*node, &self.reverse);
            let mut members: Vec<NodeId> = forward.intersection(&backward).copied().collect();
            settled.extend(members.iter().copied());
            if members.len() < 2 {
                continue;
            }
            for member in &members {
                if let Some(old) = self.component.remove(member) {
                    self.components.remove(&old);
                }
                self.suppressed.remove(member);
            }
            members.sort_unstable_by_key(|member| graph.nodes[*member].id());
            let component = self.next_component;
            self.next_component += 1;
            for member in &members {
                self.component.insert(*member, component);
            }
            self.rank(graph, &members, owner);
            changed.extend(members.iter().copied());
            self.components.insert(component, members);
        }
        changed
    }

    fn connect(&mut self, cutter: NodeId, cut: NodeId) {
        self.edges.entry(cutter).or_default().insert(cut);
        self.reverse.entry(cut).or_default().insert(cutter);
    }

    /// Ranks one component, `members` in operation id order (erratum E5).
    fn rank(
        &mut self,
        graph: &Graph,
        members: &[NodeId],
        owner: Option<(RoomOperationId, AccountId)>,
    ) {
        let cutting = |cutter: NodeId, cut: NodeId| {
            self.edges
                .get(&cutter)
                .is_some_and(|targets| targets.contains(&cut))
        };
        let mut suppressed = Vec::new();
        let mut accepted: Vec<NodeId> = Vec::new();
        for precedence in [
            Precedence::Owner,
            Precedence::Admin,
            Precedence::RoleHolder,
            Precedence::Member,
        ] {
            let class: Vec<NodeId> = members
                .iter()
                .copied()
                .filter(|member| named_precedence(graph, *member, owner) == precedence)
                .collect();
            let mut standing = Vec::new();
            for member in class {
                match accepted.iter().find(|cutter| cutting(**cutter, member)) {
                    Some(cutter) => suppressed.push((member, reason(graph, *cutter))),
                    None => standing.push(member),
                }
            }
            for member in &standing {
                match standing
                    .iter()
                    .find(|peer| *peer != member && cutting(**peer, *member))
                {
                    Some(peer) => suppressed.push((*member, reason(graph, *peer))),
                    None => accepted.push(*member),
                }
            }
        }
        self.suppressed.extend(suppressed);
    }
}

/// Every loss `start` reaches along `edges`, itself included.
fn reach(start: NodeId, edges: &BTreeMap<NodeId, BTreeSet<NodeId>>) -> BTreeSet<NodeId> {
    let mut reached = BTreeSet::from([start]);
    let mut stack = vec![start];
    while let Some(node) = stack.pop() {
        for next in edges.get(&node).into_iter().flatten() {
            if reached.insert(*next) {
                stack.push(*next);
            }
        }
    }
    reached
}

/// The Space's genesis id and owner, read off its first present genesis.
fn genesis(graph: &Graph) -> Option<(RoomOperationId, AccountId)> {
    graph
        .bucket(Watch::Subject(SubjectId::Space))
        .iter()
        .find_map(|node| match &graph.nodes[*node].action {
            Action::SpaceCreated(created) => {
                Some((graph.nodes[*node].id(), created.genesis.creator_account_id))
            }
            _ => None,
        })
}

/// Why a loss that `cutter` suppresses has no effect: what `cutter` takes.
fn reason(graph: &Graph, cutter: NodeId) -> ScopedRejectReason {
    let taken = |action: &Action| match action {
        Action::Denial(_) => ScopedRejectReason::AfterDenialCutoff,
        Action::DeviceRevoked(_) => ScopedRejectReason::DeviceRevoked,
        Action::ChannelAccessRevoked(_) => ScopedRejectReason::ChannelAccessRevoked,
        _ => ScopedRejectReason::PermissionRevoked,
    };
    match &graph.nodes[cutter].action {
        Action::RevocationCutoff(record) => graph
            .get(record.revocation_id)
            .map_or(ScopedRejectReason::PermissionRevoked, |loss| {
                taken(&graph.nodes[loss].action)
            }),
        action => taken(action),
    }
}

/// Whether the loss `cutter` takes a source `cut` names and `cut` lies
/// outside its frontier: both in one scope, since a Space-scope loss reaches
/// a channel only through its records there.
fn cuts(graph: &Graph, cutter: NodeId, cut: NodeId) -> bool {
    let (from, to) = (&graph.nodes[cutter], &graph.nodes[cut]);
    if from.body().scope != to.body().scope {
        return false;
    }
    let Some(frontier) = &from.frontier else {
        return false;
    };
    !graph.contains(frontier, cut) && takes_source(graph, &from.action, cut, false)
}

/// Whether a loss of `action`'s kind takes a source the record `cut` names:
/// its author's incarnation, an assignment, appointment or role version,
/// its author's device, or -- only `through_record`, as a channel's record
/// of it -- an access grant.
fn takes_source(graph: &Graph, action: &Action, cut: NodeId, through_record: bool) -> bool {
    let record = &graph.nodes[cut];
    let body = record.body();
    let authority = record.header.authority.as_slice();
    let names_assignment_of = |role_id: RoomOperationId| {
        authority.iter().any(|named| {
            graph.get(*named).is_some_and(|named| {
                matches!(
                    &graph.nodes[named].action,
                    Action::RoleAssigned(assignment) if assignment.role_id == role_id
                )
            })
        })
    };
    match action {
        Action::Denial(denial) => {
            denial.subject_account_id == body.author_account_id
                && denial
                    .grant_operation_id
                    .is_none_or(|membership| authority.first() == Some(&membership))
        }
        Action::RoleUnassigned(unassignment) => {
            authority.contains(&unassignment.assignment_operation_id)
        }
        Action::AdminRemoved(removal) => authority.contains(&removal.appointment_operation_id),
        Action::RoleDeleted(deletion) => names_assignment_of(deletion.role_id),
        Action::RoleUpdated(update) => names_assignment_of(update.role_id),
        Action::DeviceRevoked(loss) => {
            loss.subject_account_id == body.author_account_id
                && loss.device_id == body.author_device_id
                && loss.device_generation == body.author_device_generation
        }
        Action::ChannelAccessRevoked(revocation) => {
            through_record && authority.contains(&revocation.grant_operation_id)
        }
        Action::RevocationCutoff(cutoff) => {
            cutoff.subject_account_id == body.author_account_id
                && graph
                    .get(cutoff.revocation_id)
                    .is_some_and(|loss| takes_source(graph, &graph.nodes[loss].action, cut, true))
        }
        _ => false,
    }
}
