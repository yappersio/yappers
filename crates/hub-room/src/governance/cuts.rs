//! The cut graph and loss ranking (ADR 0055 design section 3.1.6, erratum
//! E5): a loss cuts another when it takes a source the other's author
//! names and the other lies outside its frontier. Losses cutting each other
//! form strongly connected components, and inside one the precedence their
//! named authority proves decides which stand. Only admitted or held losses
//! are ranked: a record never judged valid -- pending, future-dated or
//! refused -- joins no component, so it cannot suppress a loss that stands.

use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    ids::{AccountId, RoomOperationId},
    room_scoped_control::DecodedRoomScopedControlAction as Action,
};

use super::{
    GovernanceVerdict,
    graph::{Graph, NodeId},
};
use crate::ScopedRejectReason;

/// An author's precedence as a record's named authority proves it (ADR 0055
/// design section 3.1.4): ordered, the owner highest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Precedence {
    Member,
    RoleHolder,
    Admin,
    Owner,
}

/// The precedence `node`'s named authority proves (ADR 0055 design section
/// 3.1.5, check 2): the owner naming the genesis it founded or an effective
/// transfer to it, an Admin naming an effective appointment of the
/// incarnation it names, a role holder naming an assignment, else a member.
/// It reads the named records' current verdicts, so a component ranks again
/// when one of them changes (see [`Cuts::refresh`]).
pub(super) fn named_precedence(graph: &Graph, node: NodeId) -> Precedence {
    let record = &graph.nodes[node];
    let author = record.author();
    let authority = record.header.authority.as_slice();
    let Some(first) = authority.first().and_then(|first| graph.get(*first)) else {
        return Precedence::Member;
    };
    let first_record = &graph.nodes[first];
    let owns = ownership_of(graph, first).filter(|(owner, _)| *owner == author);
    if owns.is_some() && first_record.verdict.is_effective() {
        return Precedence::Owner;
    }
    let incarnation = owns.map_or(first_record.id(), |(_, membership)| membership);
    let mut precedence = Precedence::Member;
    for named in authority.iter().skip(1) {
        let Some(named) = graph.get(*named) else {
            continue;
        };
        let named_record = &graph.nodes[named];
        let claimed = match &named_record.action {
            Action::AdminAppointed(appointment)
                if appointment.subject_account_id == author
                    && appointment.subject_membership_operation_id == incarnation
                    && named_record.verdict.is_effective() =>
            {
                Precedence::Admin
            }
            Action::RoleAssigned(_) => Precedence::RoleHolder,
            _ => Precedence::Member,
        };
        precedence = precedence.max(claimed);
    }
    precedence
}

/// Whether a loss's verdict lets it be ranked: admitted, or held for a
/// channel record.
fn rankable(graph: &Graph, node: NodeId) -> bool {
    let verdict = &graph.nodes[node].verdict;
    verdict.is_admitted() || *verdict == GovernanceVerdict::Held
}

/// Whom an ownership record makes the owner, and under which membership
/// incarnation (plan slice S38): the genesis its founder, under the genesis
/// itself; a transfer its new owner, under the incarnation it names. `None`
/// for any other record.
pub(super) fn ownership_of(graph: &Graph, node: NodeId) -> Option<(AccountId, RoomOperationId)> {
    let record = &graph.nodes[node];
    match &record.action {
        Action::SpaceCreated(created) => Some((created.genesis.creator_account_id, record.id())),
        Action::OwnershipTransferred(transfer) => Some((
            transfer.new_owner_account_id,
            transfer.new_owner_membership_operation_id,
        )),
        _ => None,
    }
}

/// The cut graph of every present loss and channel record, kept
/// incrementally: its edges, its strongly connected components with more
/// than one rankable loss, and the losses ranking suppresses there.
#[derive(Debug, Default)]
pub(super) struct Cuts {
    /// Every loss in the graph.
    losses: BTreeSet<NodeId>,
    /// The losses whose verdict is admitted or held: the only ones a
    /// component holds.
    rankable: BTreeSet<NodeId>,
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
    /// loss whose component or suppression changed.
    ///
    /// Only pairs with a new loss are checked, each unordered pair once in
    /// both directions, so admitting a loss costs O(losses) checks. A channel
    /// record whose loss arrives only now may cut more than it did, so its
    /// edges are checked again too. Edges are only ever added; the
    /// components around every loss touched are found again among the
    /// rankable losses (see [`Cuts::recompute`]). The result is the graph's,
    /// whatever order its losses arrived in.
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
        for node in &new {
            if rankable(graph, *node) {
                self.rankable.insert(*node);
            }
        }
        self.recompute(graph, &touched)
    }

    /// Follows one record's verdict change: a loss that became rankable or
    /// stopped being so, or a record a loss's named authority proves its
    /// precedence through -- the genesis, a transfer, an Admin appointment
    /// -- whose effect decides that precedence. Returns every loss whose
    /// component or suppression changed.
    pub(super) fn refresh(&mut self, graph: &Graph, node: NodeId) -> BTreeSet<NodeId> {
        let mut seeds = BTreeSet::new();
        if self.losses.contains(&node) {
            let now = rankable(graph, node);
            if now != self.rankable.contains(&node) {
                if now {
                    self.rankable.insert(node);
                } else {
                    self.rankable.remove(&node);
                }
                seeds.insert(node);
            }
        }
        let proves = matches!(
            graph.nodes[node].action,
            Action::SpaceCreated(_) | Action::OwnershipTransferred(_) | Action::AdminAppointed(_)
        );
        if proves {
            let naming = graph
                .namers
                .get(&graph.nodes[node].id())
                .into_iter()
                .flatten();
            seeds.extend(
                naming
                    .copied()
                    .filter(|namer| self.component.contains_key(namer)),
            );
        }
        if seeds.is_empty() {
            return BTreeSet::new();
        }
        self.recompute(graph, &seeds)
    }

    /// Takes `removed`, records leaving the graph, out of the cut graph with
    /// their edges, and finds the components around every loss they touched
    /// again. Returns every loss whose component or suppression changed. The
    /// edges between the losses staying never read a removed record: a
    /// record naming one leaves with it.
    pub(super) fn remove(&mut self, graph: &Graph, removed: &BTreeSet<NodeId>) -> BTreeSet<NodeId> {
        let mut seeds = BTreeSet::new();
        for node in removed {
            if !self.losses.remove(node) {
                continue;
            }
            self.rankable.remove(node);
            for cut in self.edges.remove(node).into_iter().flatten() {
                if let Some(cutters) = self.reverse.get_mut(&cut) {
                    cutters.remove(node);
                }
                seeds.insert(cut);
            }
            for cutter in self.reverse.remove(node).into_iter().flatten() {
                if let Some(cuts) = self.edges.get_mut(&cutter) {
                    cuts.remove(node);
                }
                seeds.insert(cutter);
            }
            if let Some(component) = self.component.remove(node)
                && let Some(members) = self.components.get(&component)
            {
                seeds.extend(members.iter().copied());
            }
            self.suppressed.remove(node);
        }
        seeds.retain(|node| !removed.contains(node));
        let emptied: Vec<usize> = self
            .components
            .iter()
            .filter(|(_, members)| members.iter().all(|member| removed.contains(member)))
            .map(|(component, _)| *component)
            .collect();
        for component in emptied {
            self.components.remove(&component);
        }
        if seeds.is_empty() {
            return BTreeSet::new();
        }
        self.recompute(graph, &seeds)
    }

    /// Numbers every loss again after a compaction of the graph: `map` holds
    /// each old number's new one ([`Graph::compact`]). A loss without one was
    /// removed already, so none is left.
    pub(super) fn renumber(&mut self, map: &[Option<NodeId>]) {
        let new = |node: &NodeId| map.get(*node).copied().flatten();
        let set = |nodes: &BTreeSet<NodeId>| -> BTreeSet<NodeId> {
            nodes.iter().filter_map(new).collect()
        };
        self.losses = set(&self.losses);
        self.rankable = set(&self.rankable);
        let edges = |edges: &BTreeMap<NodeId, BTreeSet<NodeId>>| -> BTreeMap<_, _> {
            edges
                .iter()
                .filter_map(|(node, targets)| Some((new(node)?, set(targets))))
                .collect()
        };
        self.edges = edges(&self.edges);
        self.reverse = edges(&self.reverse);
        self.component = self
            .component
            .iter()
            .filter_map(|(node, component)| Some((new(node)?, *component)))
            .collect();
        for members in self.components.values_mut() {
            *members = members.iter().filter_map(new).collect();
        }
        self.suppressed = self
            .suppressed
            .iter()
            .filter_map(|(node, reason)| Some((new(node)?, *reason)))
            .collect();
    }

    /// Finds the components around `seeds` again: every loss the cut graph
    /// connects to one of them, either way, loses its component and
    /// suppression, and each rankable one gets the component of the
    /// rankable losses it both reaches and is reached from through rankable
    /// losses, ranked when it holds more than one. Returns every loss whose
    /// component or suppression changed.
    fn recompute(&mut self, graph: &Graph, seeds: &BTreeSet<NodeId>) -> BTreeSet<NodeId> {
        let mut region = BTreeSet::new();
        let mut stack: Vec<NodeId> = seeds.iter().copied().collect();
        while let Some(node) = stack.pop() {
            if !region.insert(node) {
                continue;
            }
            let neighbours = self.edges.get(&node).into_iter().flatten();
            let neighbours = neighbours.chain(self.reverse.get(&node).into_iter().flatten());
            stack.extend(neighbours.copied().filter(|next| !region.contains(next)));
        }
        let before: BTreeMap<NodeId, (Vec<NodeId>, Option<ScopedRejectReason>)> = region
            .iter()
            .map(|node| (*node, self.standing_of(*node)))
            .collect();
        for node in &region {
            if let Some(old) = self.component.remove(node) {
                self.components.remove(&old);
            }
            self.suppressed.remove(node);
        }
        let mut settled = BTreeSet::new();
        for node in &region {
            if settled.contains(node) || !self.rankable.contains(node) {
                continue;
            }
            let forward = reach(*node, &self.edges, &self.rankable);
            let backward = reach(*node, &self.reverse, &self.rankable);
            let mut members: Vec<NodeId> = forward.intersection(&backward).copied().collect();
            settled.extend(members.iter().copied());
            if members.len() < 2 {
                continue;
            }
            members.sort_unstable_by_key(|member| graph.nodes[*member].id());
            let component = self.next_component;
            self.next_component += 1;
            for member in &members {
                self.component.insert(*member, component);
            }
            self.rank(graph, &members);
            self.components.insert(component, members);
        }
        before
            .into_iter()
            .filter(|(node, standing)| self.standing_of(*node) != *standing)
            .map(|(node, _)| node)
            .collect()
    }

    /// A loss's component, by its members, and its suppression.
    fn standing_of(&self, node: NodeId) -> (Vec<NodeId>, Option<ScopedRejectReason>) {
        let members = self
            .component
            .get(&node)
            .and_then(|component| self.components.get(component))
            .cloned()
            .unwrap_or_default();
        (members, self.suppressed(node))
    }

    fn connect(&mut self, cutter: NodeId, cut: NodeId) {
        self.edges.entry(cutter).or_default().insert(cut);
        self.reverse.entry(cut).or_default().insert(cutter);
    }

    /// Ranks one component, `members` in operation id order (erratum E5).
    fn rank(&mut self, graph: &Graph, members: &[NodeId]) {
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
                .filter(|member| named_precedence(graph, *member) == precedence)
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

/// Every loss of `within` that `start` reaches along `edges` through losses
/// of `within`, itself included.
fn reach(
    start: NodeId,
    edges: &BTreeMap<NodeId, BTreeSet<NodeId>>,
    within: &BTreeSet<NodeId>,
) -> BTreeSet<NodeId> {
    let mut reached = BTreeSet::from([start]);
    let mut stack = vec![start];
    while let Some(node) = stack.pop() {
        for next in edges.get(&node).into_iter().flatten() {
            if within.contains(next) && reached.insert(*next) {
                stack.push(*next);
            }
        }
    }
    reached
}

/// Why a loss that `cutter` suppresses has no effect: what `cutter` takes.
fn reason(graph: &Graph, cutter: NodeId) -> ScopedRejectReason {
    let taken = |action: &Action| match action {
        Action::Denial(_) => ScopedRejectReason::AfterDenialCutoff,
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
    !graph.contains(frontier, cut) && takes_source(graph, cutter, cut, false)
}

/// Whether the denial `denial` races the handover `transfer` makes (plan
/// slice S38): it denies the transfer's new owner, had not seen the
/// incarnation the transfer hands the Space over under, is signed no later
/// than that incarnation's founding record -- as a loss taking an
/// acceptance's invite must be (see `Ctx::takes_at`) -- and is not signed by
/// the transfer's own author, whose ownership the transfer takes. Such a
/// denial races the join the transfer rests on (see `Ctx::join_standing`):
/// it cuts the transfer and does not meet its new owner. Any other denial
/// of the new owner meets it, and never voids a handover it did not race.
pub(super) fn races_handover(graph: &Graph, denial: NodeId, transfer: NodeId) -> bool {
    let (from, to) = (&graph.nodes[denial], &graph.nodes[transfer]);
    let (Action::Denial(denied), Action::OwnershipTransferred(handover)) =
        (&from.action, &to.action)
    else {
        return false;
    };
    let (Some(membership), Some(frontier)) = (
        graph.get(handover.new_owner_membership_operation_id),
        from.frontier.as_ref(),
    ) else {
        return false;
    };
    denied.subject_account_id == handover.new_owner_account_id
        && from.author() != to.author()
        && !graph.contains(frontier, membership)
        && from.body().created_at_ms <= graph.nodes[membership].body().created_at_ms
}

/// Whether the loss `taker` takes a source the record `cut` names: its
/// author's incarnation, an assignment, appointment or role version, its
/// author's device, its author's ownership -- but from another transfer of
/// that ownership, which the conflict order decides instead (plan slice
/// S38) -- or, only `through_record`, as a channel's record of it, an access
/// grant. A denial of a transfer's new owner cuts the transfer only when it
/// races the handover (see [`races_handover`]). Any other denial of the new
/// owner is no cut: only one in the transfer's own causal past counts
/// against it.
fn takes_source(graph: &Graph, taker: NodeId, cut: NodeId, through_record: bool) -> bool {
    let record = &graph.nodes[cut];
    let body = record.body();
    let authority = record.header.authority.as_slice();
    // Whether `cut` stands on `account`'s incarnation `membership`: it names
    // that incarnation first, or the ownership handed over under it.
    let stands_on = |account: AccountId, membership: RoomOperationId| {
        let Some(first) = authority.first() else {
            return false;
        };
        let handed_over = graph
            .get(*first)
            .and_then(|first| ownership_of(graph, first));
        *first == membership || handed_over == Some((account, membership))
    };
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
    match &graph.nodes[taker].action {
        Action::Denial(denial) => {
            let subject = denial.subject_account_id;
            let author_taken = subject == body.author_account_id
                && denial
                    .grant_operation_id
                    .is_none_or(|membership| stands_on(subject, membership));
            author_taken || races_handover(graph, taker, cut)
        }
        Action::RoleUnassigned(unassignment) => {
            authority.contains(&unassignment.assignment_operation_id)
        }
        Action::AdminRemoved(removal) => authority.contains(&removal.appointment_operation_id),
        Action::RoleDeleted(deletion) => names_assignment_of(deletion.role_id),
        Action::RoleUpdated(update) => names_assignment_of(update.role_id),
        Action::ChannelAccessRevoked(revocation) => {
            through_record && authority.contains(&revocation.grant_operation_id)
        }
        Action::OwnershipTransferred(_) => {
            let transfer = &graph.nodes[taker];
            let from = transfer.header.authority.as_slice().first();
            let sibling = matches!(record.action, Action::OwnershipTransferred(_));
            transfer.author() == body.author_account_id
                && from.is_some()
                && authority.first() == from
                && !sibling
        }
        Action::RevocationCutoff(cutoff) => {
            cutoff.subject_account_id == body.author_account_id
                && graph
                    .get(cutoff.revocation_id)
                    .is_some_and(|loss| takes_source(graph, loss, cut, true))
        }
        _ => false,
    }
}
