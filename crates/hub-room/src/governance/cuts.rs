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
fn self_loss_key(graph: &Graph, node: NodeId) -> Option<(u8, AccountId, RoomOperationId)> {
    graph.self_loss_key(node)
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
    /// Each source key to the losses that take it (see [`taken_keys`]).
    takers: BTreeMap<SourceKey, BTreeSet<NodeId>>,
    /// Each source key to the losses that stand on it (see [`offered_keys`]).
    standers: BTreeMap<SourceKey, BTreeSet<NodeId>>,
    /// Each loss's keys in `takers` and `standers`, to take it out again.
    keys: BTreeMap<NodeId, (Vec<SourceKey>, Vec<SourceKey>)>,
    /// A subject's self-losses grouped by (kind, subject, incarnation):
    /// leaves of itself, or cutoffs naming its own leave. They share one
    /// rank key, so their cut edges form a star around the least id instead
    /// of a clique (OWN-7).
    self_groups: BTreeMap<(u8, AccountId, RoomOperationId), Vec<NodeId>>,
    /// Each self-loss to its group key.
    self_group_of: BTreeMap<NodeId, (u8, AccountId, RoomOperationId)>,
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
        let mut groups_changed = BTreeSet::new();
        for node in &new {
            if let Some(key) = self_loss_key(graph, *node) {
                self.self_groups.entry(key).or_default().push(*node);
                self.self_group_of.insert(*node, key);
                groups_changed.insert(key);
            }
        }
        for node in &new {
            let taken = taken_keys(graph, *node);
            let offered = offered_keys(graph, *node);
            for key in &taken {
                self.takers.entry(*key).or_default().insert(*node);
            }
            for key in &offered {
                self.standers.entry(*key).or_default().insert(*node);
            }
            self.keys.insert(*node, (taken, offered));
        }
        for node in &touched {
            // Only a loss standing on a key this one takes, or taking a key
            // it stands on, can share an edge with it.
            let (taken, offered) = self.keys.get(node).cloned().unwrap_or_default();
            let mut others = BTreeSet::new();
            for key in &taken {
                others.extend(self.standers.get(key).into_iter().flatten().copied());
            }
            for key in &offered {
                others.extend(self.takers.get(key).into_iter().flatten().copied());
            }
            for other in others {
                if other == *node || (touched.contains(&other) && other < *node) {
                    continue;
                }
                // One subject's self-losses share one key; their star is
                // built once below instead of a clique here (OWN-7).
                if let (Some(ours), Some(theirs)) =
                    (self.self_group_of.get(node), self.self_group_of.get(&other))
                    && ours == theirs
                {
                    continue;
                }
                #[cfg(test)]
                {
                    self.checks += 1;
                }
                if cuts(graph, *node, other) {
                    self.connect(*node, other);
                }
                if cuts(graph, other, *node) {
                    self.connect(other, *node);
                }
            }
        }
        for key in groups_changed {
            self.connect_self_group(graph, key);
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
        let mut groups_changed = BTreeSet::new();
        for node in removed {
            if !self.losses.remove(node) {
                continue;
            }
            self.rankable.remove(node);
            if let Some(key) = self.self_group_of.remove(node)
                && let Some(members) = self.self_groups.get_mut(&key)
            {
                members.retain(|member| *member != *node);
                if members.is_empty() {
                    self.self_groups.remove(&key);
                } else {
                    groups_changed.insert(key);
                }
            }
            if let Some((taken, offered)) = self.keys.remove(node) {
                for key in taken {
                    if let Some(losses) = self.takers.get_mut(&key) {
                        losses.remove(node);
                    }
                }
                for key in offered {
                    if let Some(losses) = self.standers.get_mut(&key) {
                        losses.remove(node);
                    }
                }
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
        for key in groups_changed {
            self.connect_self_group(graph, key);
        }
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
        for index in [&mut self.takers, &mut self.standers] {
            for losses in index.values_mut() {
                *losses = set(losses);
            }
        }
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
        for members in self.self_groups.values_mut() {
            *members = members.iter().filter_map(new).collect();
        }
        self.self_groups.retain(|_, members| !members.is_empty());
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

    /// Connects one self-loss group as a star around its least operation id:
    /// every member cuts and is cut by that one when the pair is concurrent,
    /// so ranking keeps the same outcome without a clique of edges.
    fn connect_self_group(&mut self, graph: &Graph, key: (u8, AccountId, RoomOperationId)) {
        let members = self.self_groups.get(&key).cloned().unwrap_or_default();
        let Some(least) = members
            .iter()
            .copied()
            .min_by_key(|member| graph.nodes[*member].id())
        else {
            return;
        };
        for member in members {
            if member == least {
                continue;
            }
            #[cfg(test)]
            {
                self.checks += 1;
            }
            if cuts(graph, least, member) {
                self.connect(least, member);
            }
            if cuts(graph, member, least) {
                self.connect(member, least);
            }
        }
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
fn takes_source(graph: &Graph, taker: NodeId, cut: NodeId, through_record: bool) -> bool {
    let record = &graph.nodes[cut];
    if matches!(record.action, Action::OwnershipAccepted(_)) {
        return false;
    }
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
    // The incarnation of `account` `cut` stands on, as `stands_on` reads it.
    let incarnation_of = |account: AccountId| {
        let first = graph.get(*authority.first()?)?;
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
    };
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
