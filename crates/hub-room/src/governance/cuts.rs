//! The cut graph and loss ranking (ADR 0055 design section 3.1.6, erratum
//! E5): a loss cuts another when it takes a source the other's author
//! names and the other lies outside its frontier. Losses cutting each other
//! form strongly connected components, and inside one the precedence their
//! named authority proves decides which stand. Only admitted or held losses
//! are ranked: a record never judged valid -- pending, future-dated or
//! refused -- joins no component, so it cannot suppress a loss that stands.

use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    ids::{AccountId, RoomOperationId, RoomScopeId},
    room_scoped_control::DecodedRoomScopedControlAction as Action,
};

use super::{
    GovernanceVerdict,
    graph::{Graph, NodeId},
    subject::{SubjectId, dominates},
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
/// 3.1.5, check 2): the owner naming the genesis it founded or its own
/// effective ownership acceptance (ADR 0063), an Admin naming an effective appointment of the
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

/// The key of a self-loss (OWN-7): one subject's leave of itself, or one of
/// its cutoffs naming that same leave. Many forks of one chain share it.
fn self_loss_key(graph: &Graph, node: NodeId) -> Option<GroupKey> {
    graph.self_loss_key(node)
}

/// A self-loss group's key: one subject's leaves of one incarnation, or its
/// cutoffs naming one leave.
type GroupKey = (u8, AccountId, RoomOperationId, RoomScopeId);

/// The losses on one source key, by self-loss group (`None` for a loss in
/// none), so a new loss passes over its own group's members, which never cut
/// it, without visiting them one by one (round 9, OWN-7).
type ByGroup = BTreeMap<Option<GroupKey>, Members>;

/// The losses of one self-loss group on one source key (round 13): those a
/// new loss is narrowed against by chain and sequence, and the rest, which
/// every new loss on the key is checked against.
#[derive(Debug, Default)]
struct Members {
    by_chain: BTreeMap<usize, BTreeSet<(u64, NodeId)>>,
    always: BTreeSet<NodeId>,
}

impl Members {
    /// Adds `node`, kept by its chain and sequence when `place` is given.
    fn insert(&mut self, node: NodeId, place: Option<(usize, u64)>) {
        match place {
            Some((chain, seq)) => {
                self.by_chain.entry(chain).or_default().insert((seq, node));
            }
            None => {
                self.always.insert(node);
            }
        }
    }

    /// Takes `node` out of what [`Members::insert`] put it in.
    fn remove(&mut self, node: NodeId, place: Option<(usize, u64)>) {
        match place {
            Some((chain, seq)) => {
                if let Some(nodes) = self.by_chain.get_mut(&chain) {
                    nodes.remove(&(seq, node));
                    if nodes.is_empty() {
                        self.by_chain.remove(&chain);
                    }
                }
            }
            None => {
                self.always.remove(&node);
            }
        }
    }

    /// Every member.
    fn every(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.always.iter().copied().chain(
            self.by_chain
                .values()
                .flat_map(|nodes| nodes.iter().map(|(_, node)| *node)),
        )
    }
}

/// Whom an ownership record makes the owner, and under which membership
/// incarnation: the genesis its founder, under the genesis itself; an
/// ownership acceptance (ADR 0063) its author, the heir of the offer it
/// names, under the incarnation that offer names. `None` for any other
/// record, an offer included: an offer makes nobody owner.
pub(super) fn ownership_of(graph: &Graph, node: NodeId) -> Option<(AccountId, RoomOperationId)> {
    let record = &graph.nodes[node];
    match &record.action {
        Action::SpaceCreated(created) => Some((created.genesis.creator_account_id, record.id())),
        Action::OwnershipAccepted(_) => {
            let (_, offer) = accepted_offer(graph, node)?;
            (offer.new_owner_account_id == record.author())
                .then_some((record.author(), offer.new_owner_membership_operation_id))
        }
        _ => None,
    }
}

/// The offer the ownership acceptance `node` names, present, and its body.
pub(super) fn accepted_offer(
    graph: &Graph,
    node: NodeId,
) -> Option<(
    NodeId,
    &hub_core::room_scoped_control::RoomOwnershipOfferedAction,
)> {
    let Action::OwnershipAccepted(acceptance) = &graph.nodes[node].action else {
        return None;
    };
    let offer = graph.get(acceptance.offer_operation_id)?;
    match &graph.nodes[offer].action {
        Action::OwnershipOffered(offered) => Some((offer, offered)),
        _ => None,
    }
}

/// The cut graph of every present loss and channel record, kept
/// incrementally: its edges, its strongly connected components with more
/// than one rankable loss, and the losses ranking suppresses there.
#[derive(Debug, Default)]
pub(super) struct Cuts {
    /// The rules' derived per-subject values, kept between judgments and
    /// dropped when a record they read changes (rules lane R1).
    pub(super) memo: super::rules::RuleMemo,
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
    /// Each source key to the losses that take it (see [`taken_keys`]), by
    /// self-loss group.
    takers: BTreeMap<SourceKey, ByGroup>,
    /// Each source key to the losses that stand on it (see [`offered_keys`]),
    /// by self-loss group.
    standers: BTreeMap<SourceKey, ByGroup>,
    /// Each loss's keys in `takers` and `standers`, to take it out again.
    keys: BTreeMap<NodeId, (Vec<SourceKey>, Vec<SourceKey>)>,
    /// Each membership to the denials of a membership naming it, which take
    /// a record standing on it whatever else it had seen (round 13).
    denials_naming: BTreeMap<RoomOperationId, BTreeSet<NodeId>>,
    /// Each self-loss to its group key: one subject's leaves of one
    /// incarnation, or its cutoffs naming one leave. No edge is ever added
    /// between two members.
    self_group_of: BTreeMap<NodeId, GroupKey>,
    /// Every pair of losses checked for a cut, for tests that bound the work.
    #[cfg(test)]
    pub(super) checks: u64,
}

/// What a loss takes, or a record stands on, as the index of the cut graph
/// reads it (deep audit 2026-11-12, M13): a loss can cut a record only
/// through a key the loss takes and the record stands on, so a new loss is
/// checked against those losses only, not every loss.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum SourceKey {
    /// A record by this account.
    Author(AccountId),
    /// A record naming this record in its authority.
    Names(RoomOperationId),
    /// A record naming an assignment of this role in its authority.
    RoleOf(RoomOperationId),
}

/// The keys the loss `taker` takes, a superset of what [`takes_source`]
/// reads for it outside a channel's record.
fn taken_keys(graph: &Graph, taker: NodeId) -> Vec<SourceKey> {
    match &graph.nodes[taker].action {
        Action::Denial(denial) => vec![SourceKey::Author(denial.subject_account_id)],
        Action::RoleUnassigned(unassignment) => {
            vec![SourceKey::Names(unassignment.assignment_operation_id)]
        }
        Action::AdminRemoved(removal) => vec![SourceKey::Names(removal.appointment_operation_id)],
        Action::RoleDeleted(deletion) => vec![SourceKey::RoleOf(deletion.role_id)],
        Action::RoleUpdated(update) => vec![SourceKey::RoleOf(update.role_id)],
        Action::OwnershipAccepted(_) => accepted_offer(graph, taker)
            .map(|(offer, _)| SourceKey::Author(graph.nodes[offer].author()))
            .into_iter()
            .collect(),
        Action::RevocationCutoff(cutoff) => vec![SourceKey::Author(cutoff.subject_account_id)],
        _ => Vec::new(),
    }
}

/// The keys the record `node` stands on: its author, each record its
/// authority names, and the role of each assignment among them.
fn offered_keys(graph: &Graph, node: NodeId) -> Vec<SourceKey> {
    let record = &graph.nodes[node];
    let mut keys = vec![SourceKey::Author(record.author())];
    for named in record.header.authority.as_slice() {
        keys.push(SourceKey::Names(*named));
        if let Some(named) = graph.get(*named)
            && let Action::RoleAssigned(assignment) = &graph.nodes[named].action
        {
            keys.push(SourceKey::RoleOf(assignment.role_id));
        }
    }
    keys.sort_unstable();
    keys.dedup();
    keys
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
        let fresh = touched.clone();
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
        let had_losses = !self.losses.is_empty();
        self.losses.extend(new.iter().copied());
        for node in &new {
            if let Some(key) = self_loss_key(graph, *node) {
                self.self_group_of.insert(*node, key);
            }
        }
        let same_new_group = new
            .first()
            .and_then(|node| self.self_group_of.get(node))
            .is_some_and(|key| {
                new.iter()
                    .all(|node| self.self_group_of.get(node) == Some(key))
            });
        for node in &new {
            let taken = taken_keys(graph, *node);
            let offered = offered_keys(graph, *node);
            let group = self.self_group_of.get(node).copied();
            self.index(graph, *node, group, &taken, &offered, true);
            self.keys.insert(*node, (taken, offered));
        }
        // A first batch of one self-loss group can have no edges among its
        // members, so skip the pair scan entirely.
        if !same_new_group || had_losses {
            for node in &touched {
                // Only a loss standing on a key this one takes, or taking a key
                // it stands on, can share an edge with it.
                let (taken, offered) = self.keys.get(node).cloned().unwrap_or_default();
                // One subject's self-losses of one incarnation never cut each
                // other (ADR 0063 R2), so its own group's members are passed
                // over whole.
                let ours = self.self_group_of.get(node).copied();
                // Round 13: only the losses the indexes leave can share an
                // edge with it, each way (see [`Cuts::cut_by`] and
                // [`Cuts::cutting`]). A pair of two new losses is checked,
                // both ways, by the later of the two (by depth, then number),
                // whose own indexes pass over the earlier one: a whole history
                // arriving in one batch checks no pair from both ends.
                let later = |other: NodeId| {
                    touched.contains(&other)
                        && (graph.nodes[other].depth, other) > (graph.nodes[*node].depth, *node)
                };
                let (cut_by, cutting) = if cut_index() {
                    (
                        self.cut_by(graph, *node, &taken, ours, fresh.contains(node)),
                        self.cutting(graph, *node, &offered, ours, fresh.contains(node)),
                    )
                } else {
                    let every = self.on_keys(&taken, &offered, ours);
                    (every.clone(), every)
                };
                #[cfg(test)]
                if cross_check_cut_index() {
                    for other in self.on_keys(&taken, &offered, ours) {
                        if other == *node || later(other) {
                            continue;
                        }
                        assert!(
                            cut_by.contains(&other) || !cuts(graph, *node, other),
                            "the cut index left out a loss {node} cuts: {other}"
                        );
                        assert!(
                            cutting.contains(&other) || !cuts(graph, other, *node),
                            "the cut index left out a loss cutting {node}: {other}"
                        );
                    }
                }
                for other in cut_by {
                    if other == *node || later(other) {
                        continue;
                    }
                    #[cfg(test)]
                    {
                        self.checks += 1;
                    }
                    if cuts(graph, *node, other) {
                        self.connect(*node, other);
                    }
                }
                for other in cutting {
                    if other == *node || later(other) {
                        continue;
                    }
                    #[cfg(test)]
                    {
                        self.checks += 1;
                    }
                    if cuts(graph, other, *node) {
                        self.connect(other, *node);
                    }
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

    /// Follows a batch of records' verdict changes: a loss that became
    /// rankable or stopped being so, or a record a loss's named authority
    /// proves its precedence through -- the genesis, an ownership acceptance,
    /// an Admin appointment. Every seed is recomputed once, so a batch of
    /// self-losses on one key does not recompute their component per record.
    /// Returns every loss whose component or suppression changed.
    pub(super) fn refresh_many(
        &mut self,
        graph: &Graph,
        nodes: impl IntoIterator<Item = NodeId>,
    ) -> BTreeSet<NodeId> {
        let mut seeds = BTreeSet::new();
        for node in nodes {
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
                Action::SpaceCreated(_) | Action::OwnershipAccepted(_) | Action::AdminAppointed(_)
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
            let group = self.self_group_of.remove(node);
            if let Some((taken, offered)) = self.keys.remove(node) {
                self.index(graph, *node, group, &taken, &offered, false);
            }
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
    pub(super) fn renumber(&mut self, graph: &Graph, map: &[Option<NodeId>]) {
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
        self.keys = self
            .keys
            .iter()
            .filter_map(|(node, keys)| Some((new(node)?, keys.clone())))
            .collect();
        self.self_group_of = self
            .self_group_of
            .iter()
            .filter_map(|(node, key)| Some((new(node)?, *key)))
            .collect();
        // The indexes keep losses by number, chain and sequence: they are
        // built again under the new numbers, from `graph`, already compacted.
        self.takers.clear();
        self.standers.clear();
        self.denials_naming.clear();
        let keys = std::mem::take(&mut self.keys);
        for (node, (taken, offered)) in &keys {
            let group = self.self_group_of.get(node).copied();
            self.index(graph, *node, group, taken, offered, true);
        }
        self.keys = keys;
    }

    /// Adds `node`, a loss of self-loss group `group`, to the indexes under
    /// the keys it takes and stands on, or takes it out (round 13). A record
    /// standing on a key is kept by its chain and sequence, as is a denial of
    /// a membership taking an author (the two a new loss is narrowed
    /// against); every other taker is kept whole.
    fn index(
        &mut self,
        graph: &Graph,
        node: NodeId,
        group: Option<GroupKey>,
        taken: &[SourceKey],
        offered: &[SourceKey],
        add: bool,
    ) {
        let record = &graph.nodes[node];
        let place = (record.chain, record.seq());
        let named = match &record.action {
            Action::Denial(denial) => denial.grant_operation_id,
            _ => None,
        };
        let apply = |index: &mut BTreeMap<SourceKey, ByGroup>, key: SourceKey, place| {
            if add {
                index
                    .entry(key)
                    .or_default()
                    .entry(group)
                    .or_default()
                    .insert(node, place);
            } else if let Some(members) = index
                .get_mut(&key)
                .and_then(|by_group| by_group.get_mut(&group))
            {
                members.remove(node, place);
            }
        };
        for key in taken {
            let narrowed = matches!(key, SourceKey::Author(_)) && named.is_some();
            apply(&mut self.takers, *key, narrowed.then_some(place));
        }
        for key in offered {
            apply(&mut self.standers, *key, Some(place));
        }
        if let Some(membership) = named {
            if add {
                self.denials_naming
                    .entry(membership)
                    .or_default()
                    .insert(node);
            } else if let Some(denials) = self.denials_naming.get_mut(&membership) {
                denials.remove(&node);
                if denials.is_empty() {
                    self.denials_naming.remove(&membership);
                }
            }
        }
    }

    /// Every loss on a key `taken` names as a stander, or on a key `offered`
    /// names as a taker, outside self-loss group `ours`: what a new loss was
    /// checked against before round 13, and the oracle.
    fn on_keys(
        &self,
        taken: &[SourceKey],
        offered: &[SourceKey],
        ours: Option<GroupKey>,
    ) -> BTreeSet<NodeId> {
        let outside = |by_group: &ByGroup| -> Vec<NodeId> {
            by_group
                .iter()
                .filter(|(group, _)| ours.is_none() || **group != ours)
                .flat_map(|(_, members)| members.every())
                .collect()
        };
        let mut others = BTreeSet::new();
        for key in taken {
            others.extend(self.standers.get(key).map(outside).unwrap_or_default());
        }
        for key in offered {
            others.extend(self.takers.get(key).map(outside).unwrap_or_default());
        }
        others
    }

    /// The losses `node` may cut (round 13): those standing on a key it
    /// takes, outside its self-loss group `ours`, that may lie outside its
    /// frontier. A loss cuts only what lies outside its frontier
    /// ([`cuts`]), and on a chain no fork touches the frontier holds every
    /// record up to a sequence ([`Graph::inside_up_to`]), so per chain only
    /// the standers above it are left, and for a `new` loss those below it on
    /// its own chain ([`below`]). A loss without a frontier cuts none.
    fn cut_by(
        &self,
        graph: &Graph,
        node: NodeId,
        taken: &[SourceKey],
        ours: Option<GroupKey>,
        new: bool,
    ) -> BTreeSet<NodeId> {
        let mut found = BTreeSet::new();
        let Some(frontier) = &graph.nodes[node].frontier else {
            return found;
        };
        for key in taken {
            for (group, members) in self.standers.get(key).into_iter().flatten() {
                if ours.is_some() && *group == ours {
                    continue;
                }
                found.extend(members.always.iter().copied());
                for (chain, nodes) in &members.by_chain {
                    let inside = graph
                        .inside_up_to(frontier, *chain)
                        .map_or(0, |(inside, _)| inside);
                    found.extend(span(nodes, inside, below(graph, node, *chain, new)));
                }
            }
        }
        found
    }

    /// The losses that may cut `node` (round 13): those taking a key it
    /// stands on, outside its self-loss group `ours`. A denial of a
    /// membership takes a record of its subject only when the record stands
    /// on that membership, or on an incarnation that had not seen the denial
    /// ([`takes_source`]). So of those, only the denials naming a membership
    /// `node` stands on, and per chain the denials above the member clock of
    /// the incarnation it stands on, are left: on chains no fork touches,
    /// "had seen" is the clock holding the sequence; for a `new` loss, those
    /// below it on its own chain ([`below`]). Every other taker is left
    /// whole.
    fn cutting(
        &self,
        graph: &Graph,
        node: NodeId,
        offered: &[SourceKey],
        ours: Option<GroupKey>,
        new: bool,
    ) -> BTreeSet<NodeId> {
        let mut found = BTreeSet::new();
        let outside =
            |other: &NodeId| ours.is_none() || self.self_group_of.get(other) != ours.as_ref();
        for key in offered {
            let narrowed = match key {
                SourceKey::Author(account) => Some(*account),
                _ => None,
            };
            let incarnation = narrowed.and_then(|account| incarnation_of(graph, node, account));
            let clock = incarnation
                .filter(|incarnation| !graph.chains[graph.nodes[*incarnation].chain].forked)
                .zip(narrowed)
                .and_then(|(incarnation, account)| {
                    super::subject::derived_clock(graph, incarnation, SubjectId::Member(account))
                });
            for (group, members) in self.takers.get(key).into_iter().flatten() {
                if ours.is_some() && *group == ours {
                    continue;
                }
                found.extend(members.always.iter().copied());
                if incarnation.is_none() {
                    continue;
                }
                for (chain, nodes) in &members.by_chain {
                    let held = match clock {
                        Some(clock) if !graph.chains[*chain].forked => {
                            clock.get(&graph.chains[*chain].chain_ref).unwrap_or(0)
                        }
                        _ => 0,
                    };
                    found.extend(span(nodes, held, below(graph, node, *chain, new)));
                }
            }
            if let Some(account) = narrowed {
                for membership in stood_on(graph, node, account) {
                    found.extend(
                        self.denials_naming
                            .get(&membership)
                            .into_iter()
                            .flatten()
                            .copied()
                            .filter(|denial| {
                                outside(denial)
                                    && matches!(&graph.nodes[*denial].action,
                                        Action::Denial(denial) if denial.subject_account_id == account)
                            }),
                    );
                }
            }
        }
        found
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
        for mut members in self.strongly_connected(&region) {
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

    /// The strongly connected components of the rankable region members
    /// (Kosaraju, linear in the region's losses and edges), so a component
    /// of many self-losses costs one pass, not one reach per member.
    fn strongly_connected(&self, region: &BTreeSet<NodeId>) -> Vec<Vec<NodeId>> {
        let nodes: Vec<NodeId> = region
            .iter()
            .copied()
            .filter(|node| self.rankable.contains(node))
            .collect();
        let mut visited = BTreeSet::new();
        let mut order = Vec::with_capacity(nodes.len());
        for start in nodes.iter().copied() {
            if visited.contains(&start) {
                continue;
            }
            let mut stack = vec![(start, false)];
            while let Some((node, expanded)) = stack.pop() {
                if expanded {
                    order.push(node);
                    continue;
                }
                if !visited.insert(node) {
                    continue;
                }
                stack.push((node, true));
                for next in self.edges.get(&node).into_iter().flatten() {
                    if region.contains(next)
                        && self.rankable.contains(next)
                        && !visited.contains(next)
                    {
                        stack.push((*next, false));
                    }
                }
            }
        }
        let mut assigned = BTreeSet::new();
        let mut components = Vec::new();
        for start in order.into_iter().rev() {
            if !assigned.insert(start) {
                continue;
            }
            let mut members = Vec::new();
            let mut stack = vec![start];
            while let Some(node) = stack.pop() {
                members.push(node);
                for next in self.reverse.get(&node).into_iter().flatten() {
                    if region.contains(next)
                        && self.rankable.contains(next)
                        && assigned.insert(*next)
                    {
                        stack.push(*next);
                    }
                }
            }
            components.push(members);
        }
        components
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

/// Whether the loss `taker` takes a source the record `cut` names: its
/// author's incarnation, an assignment, appointment or role version, its
/// author's device, its author's ownership -- but never another offer or
/// acceptance of that ownership, which the handover rules decide instead
/// (ADR 0063) -- or, only `through_record`, as a channel's record of it, an
/// access grant. No loss cuts an ownership acceptance: a kick of the heir
/// the acceptance had not seen meets the new owner instead (ADR 0055 owner
/// decision 91), and only one in the acceptance's own frontier counts
/// against it. Without this, a forged-old kick of the heir "by the old
/// owner" and the acceptance would cut each other and the kick's owner rank
/// would suppress the handover.
/// The sequence on `chain` below which the losses a loss `node` is checked
/// against end (round 13): for a loss `new` in this batch, on its own chain
/// when no fork touches it, its own sequence -- every record above it there
/// was made present with or after it, so is a later new loss, which checks
/// the pair itself ([`Cuts::add`]); otherwise none.
fn below(graph: &Graph, node: NodeId, chain: usize, new: bool) -> Option<u64> {
    let record = &graph.nodes[node];
    (new && record.chain == chain && !graph.chains[chain].forked).then(|| record.seq())
}

/// The members of `nodes` above sequence `from`, and below `below` when
/// given.
fn span(
    nodes: &BTreeSet<(u64, NodeId)>,
    from: u64,
    below: Option<u64>,
) -> impl Iterator<Item = NodeId> + '_ {
    let start = (from.saturating_add(1), 0);
    let end = below.map_or(std::ops::Bound::Unbounded, |seq| {
        std::ops::Bound::Excluded((seq, 0))
    });
    let empty = below.is_some_and(|seq| seq <= start.0);
    (!empty)
        .then(|| nodes.range((std::ops::Bound::Included(start), end)))
        .into_iter()
        .flatten()
        .map(|(_, other)| *other)
}

/// The memberships of `account` the record `cut` stands on: the record its
/// authority names first, and the membership an ownership it names first
/// was handed over under.
fn stood_on(graph: &Graph, cut: NodeId, account: AccountId) -> Vec<RoomOperationId> {
    let Some(first) = graph.nodes[cut].header.authority.as_slice().first() else {
        return Vec::new();
    };
    let mut memberships = vec![*first];
    if let Some((owner, membership)) = graph
        .get(*first)
        .and_then(|first| ownership_of(graph, first))
        && owner == account
    {
        memberships.push(membership);
    }
    memberships
}

/// The incarnation of `account` the record `cut` stands on, as
/// [`stood_on`] reads it: the record founding it, if it is one.
fn incarnation_of(graph: &Graph, cut: NodeId, account: AccountId) -> Option<NodeId> {
    let first = graph.get(*graph.nodes[cut].header.authority.as_slice().first()?)?;
    let founding = match ownership_of(graph, first) {
        Some((owner, membership)) if owner == account => graph.get(membership)?,
        Some(_) => return None,
        None => first,
    };
    let founds = match &graph.nodes[founding].action {
        Action::SpaceCreated(created) => created.genesis.creator_account_id == account,
        Action::TargetInviteAccepted(acceptance) => acceptance.target_account_id == account,
        _ => false,
    };
    founds.then_some(founding)
}

#[cfg(test)]
thread_local! {
    /// Test-only: a new loss is checked against the losses the cut indexes
    /// leave (round 13). Off, against every loss on its keys, as before.
    static CUT_INDEX: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    /// Test-only: every loss on a new loss's keys that the indexes leave out
    /// is checked to share no edge with it. On by default; the growth
    /// measurements turn it off.
    static CROSS_CHECK_CUT_INDEX: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

/// Whether a new loss is checked against the losses the cut indexes leave.
fn cut_index() -> bool {
    #[cfg(test)]
    return CUT_INDEX.with(std::cell::Cell::get);
    #[cfg(not(test))]
    true
}

/// Test-only: whether the losses the cut indexes leave out are checked.
#[cfg(test)]
fn cross_check_cut_index() -> bool {
    CROSS_CHECK_CUT_INDEX.with(std::cell::Cell::get)
}

/// Test-only guard that restores a cut-index flag on drop.
#[cfg(test)]
pub(crate) struct CutIndexGuard(&'static std::thread::LocalKey<std::cell::Cell<bool>>, bool);

#[cfg(test)]
impl Drop for CutIndexGuard {
    fn drop(&mut self) {
        self.0.with(|flag| flag.set(self.1));
    }
}

/// Test-only: a new loss is checked against every loss on its keys while
/// the guard lives.
#[cfg(test)]
pub(crate) fn without_cut_index() -> CutIndexGuard {
    CutIndexGuard(&CUT_INDEX, CUT_INDEX.with(|flag| flag.replace(false)))
}

/// Test-only: the losses the cut indexes leave out are not checked while
/// the guard lives.
#[cfg(test)]
pub(crate) fn without_cut_index_cross_check() -> CutIndexGuard {
    CutIndexGuard(
        &CROSS_CHECK_CUT_INDEX,
        CROSS_CHECK_CUT_INDEX.with(|flag| flag.replace(false)),
    )
}

fn takes_source(graph: &Graph, taker: NodeId, cut: NodeId, through_record: bool) -> bool {
    let record = &graph.nodes[cut];
    if matches!(record.action, Action::OwnershipAccepted(_)) {
        return false;
    }
    let body = record.body();
    let authority = record.header.authority.as_slice();
    // Whether `cut` stands on `account`'s incarnation `membership`.
    let stands_on = |account: AccountId, membership: RoomOperationId| {
        stood_on(graph, cut, account).contains(&membership)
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
    let incarnation_of = |account: AccountId| incarnation_of(graph, cut, account);
    match &graph.nodes[taker].action {
        // A kick or leave takes the incarnation it names and every other one
        // not founded after it -- one its frontier holds (deep audit
        // 2026-11-12, H1) or a concurrent one (`Ctx::concurrent_join`) -- as
        // `Ctx::takers` reads it. So two denials cutting each other's authors
        // through a concurrent incarnation form a component and are ranked,
        // whichever arrives last (adversarial review 2026-11-12, G3).
        Action::Denial(denial) => {
            let subject = denial.subject_account_id;
            let taken = |incarnation: NodeId| {
                !dominates(graph, incarnation, SubjectId::Member(subject), taker)
            };
            subject == body.author_account_id
                && denial.grant_operation_id.is_none_or(|membership| {
                    stands_on(subject, membership) || incarnation_of(subject).is_some_and(taken)
                })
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
        // An acceptance takes its offer's author's ownership of the link the
        // offer hands on, from every record of that author naming the link
        // first, other title records of it aside.
        Action::OwnershipAccepted(_) => {
            let Some((offer, _)) = accepted_offer(graph, taker) else {
                return false;
            };
            let offer = &graph.nodes[offer];
            let from = offer.header.authority.as_slice().first();
            let group = from
                .and_then(|from| graph.get(*from))
                .map(|from| graph.link_group(from))
                .unwrap_or_default();
            offer.author() == body.author_account_id
                && authority.first().is_some_and(|first| {
                    group
                        .iter()
                        .any(|member| graph.nodes[*member].id() == *first)
                })
                && !matches!(record.action, Action::OwnershipOffered(_))
        }
        // One hop only: a record naming a record is refused by rule and gets
        // no frontier (see `Graph::is_frontier_loss`), so the named loss is
        // never itself a record.
        Action::RevocationCutoff(cutoff) => {
            cutoff.subject_account_id == body.author_account_id
                && graph.get(cutoff.revocation_id).is_some_and(|loss| {
                    !matches!(graph.nodes[loss].action, Action::RevocationCutoff(_))
                        && takes_source(graph, loss, cut, true)
                })
        }
        _ => false,
    }
}
