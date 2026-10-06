//! The record store the governance evaluator reads (ADR 0055 plan slice
//! S46k): records numbered densely as they arrive, their device chains,
//! which of them are structurally present, and the frontiers walked from a
//! loss's causal past (errata E2, E3 and E11).

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, OnceLock},
};

use hub_core::{
    ids::{AccountId, ChainRef, ChannelKeyEpochId, DeviceId, RoomChannelId, RoomOperationId},
    room_scope::RoomScopeIdBody,
    room_scoped_control::DecodedRoomScopedControlAction,
    room_scoped_governance::{
        GovernanceHeader, RoomScopedChainRefIdBody, decode_governance_record,
        derive_room_scoped_chain_ref,
    },
    room_scoped_operation::{
        RoomScopedAnchor, RoomScopedOperationIdBody, SignedRoomScopedOperation,
    },
    wire::WireVersion,
};

use super::{
    GovernanceRejectReason, GovernanceVerdict, GovernanceWait,
    checkpoint::CheckpointDigest,
    subject::{self, SubjectId},
};
use crate::ScopedRejectReason;

/// A record's dense number: its place in arrival order, among the records
/// a compaction kept ([`Graph::compact`]).
pub(super) type NodeId = usize;

/// What a judgment reads: one record by id, or the bucket of every present
/// record writing one subject or one family of subjects. A record whose
/// presence or verdict changes re-judges its readers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Watch {
    Id(RoomOperationId),
    Subject(SubjectId),
    /// Every `ASSIGN(incarnation, *)`.
    AssignOf(RoomOperationId),
    /// Every `ASSIGN(*, role)`.
    RoleHolders(RoomOperationId),
    /// Every `RECORD(*, channel, account)`.
    RecordsFor(RoomChannelId, AccountId),
    /// Every `DEVICE(account, *, *)`.
    DevicesOf(AccountId),
    /// Every `ACCESS(channel, *)`.
    AccessOf(RoomChannelId),
    /// Every `EPOCH(*, epoch)`.
    EpochId(ChannelKeyEpochId),
    /// Every record this build cannot apply whose unknown part is critical
    /// (P-FORWARD-COMPAT slice 4).
    CriticalUnknown,
}

/// Whether a stored record is present (see the parent module's
/// documentation).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Presence {
    /// Waiting for these records to be stored and present.
    Waiting(Vec<RoomOperationId>),
    Present,
    /// Structurally invalid: never present.
    Refused(GovernanceRejectReason),
}

/// One stored record.
pub(super) struct Node {
    pub(super) operation: Arc<SignedRoomScopedOperation>,
    pub(super) header: GovernanceHeader,
    pub(super) action: DecodedRoomScopedControlAction,
    /// Whether the record is a loss that states nothing in channels, and
    /// the Space-scope heads a channel-scope record was written under
    /// (P-SPACE-AUTHZ).
    pub(super) statement_free: bool,
    pub(super) anchor: Option<RoomScopedAnchor>,
    pub(super) chain: usize,
    pub(super) presence: Presence,
    /// `up[k]` is the chain operation `2^k` positions below this one.
    pub(super) up: Vec<NodeId>,
    /// One more than the deepest record it depends on -- a parent, or a
    /// record its header names in any scope: judging in this order judges
    /// those first.
    pub(super) depth: u32,
    pub(super) frontier: Option<Derived>,
    pub(super) verdict: GovernanceVerdict,
    /// Whether the record was removed ([`Graph::remove`]): its slot stays,
    /// reached by no index, until the next compaction drops it.
    pub(super) removed: bool,
    /// A checkpoint's recomputation at its causal frontier, once a judgment
    /// asked for it (P-SPACE-CHECKPOINTS): fixed, since its past is.
    pub(super) digest: OnceLock<CheckpointDigest>,
}

impl Node {
    pub(super) fn id(&self) -> RoomOperationId {
        self.operation.unsigned.operation_id
    }

    pub(super) fn body(&self) -> &RoomScopedOperationIdBody {
        &self.operation.unsigned.id_body
    }

    pub(super) fn author(&self) -> AccountId {
        self.body().author_account_id
    }

    pub(super) fn seq(&self) -> u64 {
        self.body().author_seq
    }

    pub(super) fn channel(&self) -> Option<RoomChannelId> {
        self.body().scope.channel_id
    }

    pub(super) fn is_present(&self) -> bool {
        self.presence == Presence::Present
    }

    /// The previous operation and causal parents, each once.
    pub(super) fn parents(&self) -> Vec<RoomOperationId> {
        let body = self.body();
        let mut parents = body.causal_parents.as_slice().to_vec();
        parents.extend(body.previous_operation_id);
        parents.sort_unstable();
        parents.dedup();
        parents
    }

    /// Every other record the header names: superseded and seen heads, then
    /// the named authority, and the Space heads a channel-scope record's
    /// anchor names. The genesis names itself as its authority, which it
    /// does not wait for.
    pub(super) fn named(&self) -> Vec<RoomOperationId> {
        let header = &self.header;
        let mut named: Vec<RoomOperationId> = header
            .writes
            .as_slice()
            .iter()
            .flat_map(|write| write.supersedes.as_slice().iter().copied())
            .collect();
        for read in header.reads.as_slice() {
            named.extend(read.seen.as_slice().iter().copied());
        }
        named.extend(header.authority.as_slice().iter().copied());
        named.extend(self.anchor_heads());
        named.retain(|named| *named != self.id());
        named.sort_unstable();
        named.dedup();
        named
    }
}

impl Node {
    /// The Space heads the record's anchor names: a channel-scope record's
    /// alone, since a Space record's parents are its anchor.
    pub(super) fn anchor_heads(&self) -> impl Iterator<Item = RoomOperationId> + '_ {
        self.anchor
            .as_ref()
            .filter(|_| self.channel().is_some())
            .into_iter()
            .flat_map(|anchor| anchor.space.as_slice().iter().copied())
    }
}

/// One device chain: a scope, an account, a device and a generation.
pub(super) struct Chain {
    pub(super) chain_ref: ChainRef,
    pub(super) account: AccountId,
    pub(super) device: DeviceId,
    pub(super) generation: u32,
    pub(super) scope: RoomScopeIdBody,
    /// Every present record of the chain.
    pub(super) nodes: Vec<NodeId>,
}

/// A loss's or channel record's frontier (ADR 0055 design section 3.1.7, errata E2
/// and E3): every chain its causal past in its own scope holds, to every
/// maximal operation of that chain there. A record lies inside it exactly
/// when it is an ancestor-or-self of one of those operations. Derived once,
/// from signed parents every device holds, so it is the same on every
/// device.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Frontier {
    maxima: BTreeMap<ChainRef, Vec<RoomOperationId>>,
}

impl Frontier {
    /// Every chain the frontier holds, with its maximal operations in
    /// ascending id order.
    pub fn chains(&self) -> impl Iterator<Item = (&ChainRef, &[RoomOperationId])> {
        self.maxima
            .iter()
            .map(|(chain, maxima)| (chain, maxima.as_slice()))
    }

    /// One chain's maximal operations, none when the frontier does not hold
    /// it.
    #[must_use]
    pub fn maxima(&self, chain: &ChainRef) -> &[RoomOperationId] {
        self.maxima.get(chain).map_or(&[], Vec::as_slice)
    }

    /// The frontier holding `chains`, each with its maximal operations, as
    /// the governance frontiers table stored them (P-SPACE-CHECKPOINTS
    /// slice SC2).
    #[must_use]
    pub fn from_chains(chains: impl IntoIterator<Item = (ChainRef, Vec<RoomOperationId>)>) -> Self {
        let mut maxima: BTreeMap<ChainRef, Vec<RoomOperationId>> = BTreeMap::new();
        for (chain, mut operations) in chains {
            operations.sort_unstable();
            operations.dedup();
            maxima.insert(chain, operations);
        }
        Self { maxima }
    }
}

/// A [`Frontier`] with the evaluator's own index of it: each chain's maximal
/// operations by record number.
pub(super) struct Derived {
    pub(super) public: Frontier,
    pub(super) maxima: BTreeMap<usize, Vec<NodeId>>,
}

/// Every stored record, indexed.
#[derive(Default)]
pub(super) struct Graph {
    pub(super) nodes: Vec<Node>,
    pub(super) by_id: BTreeMap<RoomOperationId, NodeId>,
    pub(super) chains: Vec<Chain>,
    chain_by_ref: BTreeMap<ChainRef, usize>,
    /// Each record id to the stored records waiting for it to be present.
    waiting: BTreeMap<RoomOperationId, Vec<NodeId>>,
    /// Each record id to every stored record naming it: as a parent, in its
    /// header or in its action.
    pub(super) namers: BTreeMap<RoomOperationId, Vec<NodeId>>,
    /// Each bucket to its present records, in arrival order.
    buckets: BTreeMap<Watch, Vec<NodeId>>,
    /// Whether this graph is a checkpoint's recomputation: the checkpoints it
    /// holds are judged without recomputing their own (P-SPACE-CHECKPOINTS).
    pub(super) nested: bool,
    /// Frontiers and checkpoint digests derived before, by record, taken by
    /// the record as it is stored or becomes present (SC2).
    pub(super) seeded_frontiers: BTreeMap<RoomOperationId, Frontier>,
    pub(super) seeded_digests: BTreeMap<RoomOperationId, CheckpointDigest>,
    /// Each governance scope -- the Space's (`None`) or a channel's -- to how
    /// many present records it holds and how many bytes of bodies: what says
    /// whether a checkpoint is due, kept as records come and go.
    pub(super) totals: BTreeMap<Option<RoomChannelId>, (u64, u64)>,
}

impl Graph {
    pub(super) fn get(&self, operation_id: RoomOperationId) -> Option<NodeId> {
        self.by_id.get(&operation_id).copied()
    }

    /// A bucket's present records.
    pub(super) fn bucket(&self, watch: Watch) -> &[NodeId] {
        self.buckets.get(&watch).map_or(&[], Vec::as_slice)
    }

    /// The chain `operation` belongs to, once one of its records is stored.
    pub(super) fn chain_of(&self, operation: &SignedRoomScopedOperation) -> Option<usize> {
        let chain_ref = chain_ref(&operation.unsigned.id_body)?;
        self.chain_by_ref.get(&chain_ref).copied()
    }

    /// Stores a record as waiting; `None` when its chain reference does not
    /// derive.
    pub(super) fn add(
        &mut self,
        operation: Arc<SignedRoomScopedOperation>,
        header: GovernanceHeader,
        action: DecodedRoomScopedControlAction,
    ) -> Option<NodeId> {
        let body = &operation.unsigned.id_body;
        let chain_ref = chain_ref(body)?;
        let chain = match self.chain_by_ref.get(&chain_ref) {
            Some(chain) => *chain,
            None => {
                self.chains.push(Chain {
                    chain_ref,
                    account: body.author_account_id,
                    device: body.author_device_id,
                    generation: body.author_device_generation,
                    scope: body.scope,
                    nodes: Vec::new(),
                });
                let chain = self.chains.len() - 1;
                self.chain_by_ref.insert(chain_ref, chain);
                chain
            }
        };
        let node = self.nodes.len();
        let operation_id = operation.unsigned.operation_id;
        let control = decode_governance_record(&operation)
            .ok()
            .map(|record| record.action);
        let statement_free = control
            .as_ref()
            .is_some_and(|control| control.is_statement_free());
        let anchor = control.and_then(|control| control.ext.anchor);
        self.nodes.push(Node {
            operation,
            header,
            action,
            statement_free,
            anchor,
            chain,
            presence: Presence::Waiting(Vec::new()),
            up: Vec::new(),
            depth: 0,
            frontier: None,
            verdict: GovernanceVerdict::Pending(GovernanceWait::Missing(Vec::new())),
            removed: false,
            digest: self
                .seeded_digests
                .remove(&operation_id)
                .map_or_else(OnceLock::new, OnceLock::from),
        });
        self.by_id.insert(operation_id, node);
        for id in self.references(node) {
            self.namers.entry(id).or_default().push(node);
        }
        Some(node)
    }

    /// Every record `node` names, each once: as a parent, in its header or
    /// in its action.
    fn references(&self, node: NodeId) -> Vec<RoomOperationId> {
        let record = &self.nodes[node];
        let mut named = record.parents();
        named.extend(record.named());
        named.extend(subject::action_references(&record.action));
        named.sort_unstable();
        named.dedup();
        named
    }

    /// `roots` and every stored record naming one of them, however
    /// indirectly: what cannot stay stored once they go.
    pub(super) fn namer_closure(
        &self,
        roots: impl IntoIterator<Item = NodeId>,
    ) -> BTreeSet<NodeId> {
        let mut closure = BTreeSet::new();
        let mut stack: Vec<NodeId> = roots.into_iter().collect();
        while let Some(node) = stack.pop() {
            if !closure.insert(node) {
                continue;
            }
            let namers = self
                .namers
                .get(&self.nodes[node].id())
                .into_iter()
                .flatten();
            stack.extend(namers.copied().filter(|namer| !closure.contains(namer)));
        }
        closure
    }

    /// Takes `node` out of every index -- its id, its chain, its buckets, the
    /// records it names and waits for -- as if it never arrived. Its slot
    /// stays, reached by nothing. Every record naming it must go with it
    /// ([`Graph::namer_closure`]): no frontier, jump table or presence of a
    /// record staying reads it.
    pub(super) fn remove(&mut self, node: NodeId) {
        let operation_id = self.nodes[node].id();
        self.by_id.remove(&operation_id);
        if self.nodes[node].is_present() {
            self.count(node, false);
            let chain = self.nodes[node].chain;
            self.chains[chain].nodes.retain(|other| *other != node);
            for watch in self.touched(node) {
                if let Some(bucket) = self.buckets.get_mut(&watch) {
                    bucket.retain(|other| *other != node);
                    if bucket.is_empty() {
                        self.buckets.remove(&watch);
                    }
                }
            }
        }
        self.waiting.retain(|_, waiters| {
            waiters.retain(|waiter| *waiter != node);
            !waiters.is_empty()
        });
        self.waiting.remove(&operation_id);
        for id in self.references(node) {
            if let Some(namers) = self.namers.get_mut(&id) {
                namers.retain(|namer| *namer != node);
                if namers.is_empty() {
                    self.namers.remove(&id);
                }
            }
        }
        self.namers.remove(&operation_id);
        let record = &mut self.nodes[node];
        record.removed = true;
        record.presence = Presence::Waiting(Vec::new());
        record.up = Vec::new();
        record.frontier = None;
        record.verdict = GovernanceVerdict::Pending(GovernanceWait::Missing(Vec::new()));
    }

    /// How many slots removed records hold ([`Graph::remove`]).
    pub(super) fn removed_slots(&self) -> usize {
        self.nodes.len() - self.by_id.len()
    }

    /// Drops every removed record's slot, with its operation, header and
    /// action, numbering the others again in the same order. Returns each old
    /// number's new one, `None` for a slot dropped: what every index outside
    /// the graph renumbers by.
    pub(super) fn compact(&mut self) -> Vec<Option<NodeId>> {
        let mut map = Vec::with_capacity(self.nodes.len());
        let mut next = 0;
        for record in &self.nodes {
            if record.removed {
                map.push(None);
            } else {
                map.push(Some(next));
                next += 1;
            }
        }
        let renumber = |nodes: &mut Vec<NodeId>| {
            *nodes = nodes
                .iter()
                .filter_map(|node| map.get(*node).copied().flatten())
                .collect();
        };
        let mut kept = Vec::with_capacity(next);
        for mut record in std::mem::take(&mut self.nodes) {
            if record.removed {
                continue;
            }
            renumber(&mut record.up);
            if let Some(frontier) = &mut record.frontier {
                for maxima in frontier.maxima.values_mut() {
                    renumber(maxima);
                }
            }
            kept.push(record);
        }
        self.nodes = kept;
        self.by_id
            .retain(|_, node| match map.get(*node).copied().flatten() {
                Some(renumbered) => {
                    *node = renumbered;
                    true
                }
                None => false,
            });
        for chain in &mut self.chains {
            renumber(&mut chain.nodes);
        }
        for nodes in self
            .waiting
            .values_mut()
            .chain(self.namers.values_mut())
            .chain(self.buckets.values_mut())
        {
            renumber(nodes);
        }
        map
    }

    /// Makes present every record of `added`, and every record waiting on
    /// one, that can be. Returns every record whose presence changed.
    pub(super) fn settle(&mut self, added: &[NodeId]) -> Vec<NodeId> {
        let mut changed = Vec::new();
        let mut queue: Vec<NodeId> = added.iter().rev().copied().collect();
        while let Some(node) = queue.pop() {
            if !self.try_present(node) {
                continue;
            }
            changed.push(node);
            if !self.nodes[node].is_present() {
                continue;
            }
            let operation_id = self.nodes[node].id();
            if let Some(waiters) = self.waiting.remove(&operation_id) {
                queue.extend(waiters.into_iter().rev());
            }
        }
        changed
    }

    /// Checks a waiting record once more; whether its presence changed,
    /// what it waits for included.
    fn try_present(&mut self, node: NodeId) -> bool {
        if !matches!(self.nodes[node].presence, Presence::Waiting(_)) {
            return false;
        }
        match self.check(node) {
            Ok(()) => {
                self.make_present(node);
                true
            }
            Err(Presence::Waiting(missing)) => {
                for id in &missing {
                    let waiters = self.waiting.entry(*id).or_default();
                    if !waiters.contains(&node) {
                        waiters.push(node);
                    }
                }
                let waiting = Presence::Waiting(missing);
                let changed = self.nodes[node].presence != waiting;
                self.nodes[node].presence = waiting;
                changed
            }
            Err(refused) => {
                self.nodes[node].presence = refused;
                true
            }
        }
    }

    /// Whether a record can be present: `Err(Waiting)` names what it waits
    /// for, `Err(Refused)` why it never can be.
    fn check(&self, node: NodeId) -> Result<(), Presence> {
        let refused = |reason| Err(Presence::Refused(reason));
        let record = &self.nodes[node];
        let body = record.body();
        let mut missing = Vec::new();
        match (body.author_seq, body.previous_operation_id) {
            (0, _) | (1, Some(_)) => return refused(GovernanceRejectReason::ChainGap),
            (_, None) if body.author_seq > 1 => {
                return refused(GovernanceRejectReason::ChainGap);
            }
            (_, Some(previous)) => match self.get(previous) {
                Some(parent) if self.nodes[parent].is_present() => {
                    let parent = &self.nodes[parent];
                    if parent.chain != record.chain || parent.seq() + 1 != body.author_seq {
                        return refused(GovernanceRejectReason::ChainGap);
                    }
                }
                _ => missing.push(previous),
            },
            (_, None) => {}
        }
        for parent_id in body.causal_parents.as_slice() {
            match self.get(*parent_id) {
                Some(parent) if self.nodes[parent].is_present() => {
                    if self.nodes[parent].body().scope != body.scope {
                        return refused(GovernanceRejectReason::Rule(
                            ScopedRejectReason::CrossScopeDependency,
                        ));
                    }
                }
                _ => missing.push(*parent_id),
            }
        }
        let mut named = record.named();
        named.extend(subject::subject_references(&record.action));
        for named_id in named {
            let present = self
                .get(named_id)
                .is_some_and(|named| self.nodes[named].is_present());
            if !present {
                missing.push(named_id);
            }
        }
        if !missing.is_empty() {
            missing.sort_unstable();
            missing.dedup();
            return Err(Presence::Waiting(missing));
        }
        subject::check_subjects(self, node).map_err(Presence::Refused)?;
        subject::check_clocks(self, node, self.chains[record.chain].chain_ref)
            .map_err(Presence::Refused)?;
        if !self.anchor_covers_parents(node) {
            return refused(GovernanceRejectReason::InvalidAnchor);
        }
        Ok(())
    }

    /// Whether a channel-scope record's anchor holds the anchor of every
    /// parent it names in its scope (P-SPACE-AUTHZ rule 3): each of that
    /// anchor's heads is one of its own, or lies in one's causal past. A
    /// record of another scope, and one whose parents name no anchor, holds
    /// them all.
    fn anchor_covers_parents(&self, node: NodeId) -> bool {
        let record = &self.nodes[node];
        if record.channel().is_none() {
            return true;
        }
        let own: Vec<NodeId> = record
            .anchor_heads()
            .filter_map(|head| self.get(head))
            .collect();
        record
            .parents()
            .into_iter()
            .filter_map(|parent| self.get(parent))
            .flat_map(|parent| self.nodes[parent].anchor_heads().collect::<Vec<_>>())
            .all(|required| {
                self.get(required).is_some_and(|required| {
                    own.iter()
                        .any(|head| *head == required || self.reaches(*head, required))
                })
            })
    }

    /// Makes a checked record present: its jump table, depth, buckets and,
    /// for a loss or channel record, its frontier.
    fn make_present(&mut self, node: NodeId) {
        let previous = self.nodes[node]
            .body()
            .previous_operation_id
            .and_then(|previous| self.get(previous));
        let mut up = Vec::new();
        if let Some(previous) = previous {
            up.push(previous);
            let mut level = 0;
            while let Some(next) = self.nodes[up[level]].up.get(level).copied() {
                up.push(next);
                level += 1;
            }
        }
        let mut depends = self.nodes[node].parents();
        depends.extend(self.nodes[node].named());
        let depth = depends
            .iter()
            .filter_map(|parent| self.get(*parent))
            .map(|parent| self.nodes[parent].depth + 1)
            .max()
            .unwrap_or(0);
        let chain = self.nodes[node].chain;
        self.nodes[node].up = up;
        self.nodes[node].depth = depth;
        self.nodes[node].presence = Presence::Present;
        self.chains[chain].nodes.push(node);
        self.count(node, true);
        for watch in self.touched(node) {
            self.buckets.entry(watch).or_default().push(node);
        }
        if subject::is_loss(&self.nodes[node].action) {
            let seeded = self
                .seeded_frontiers
                .remove(&self.nodes[node].id())
                .and_then(|frontier| self.resolve_frontier(frontier));
            let frontier = seeded.unwrap_or_else(|| self.derive_frontier(node));
            self.nodes[node].frontier = Some(frontier);
        }
    }

    /// Counts a present record in, or out of, its scope's totals.
    fn count(&mut self, node: NodeId, add: bool) {
        let record = &self.nodes[node];
        let bytes = u64::try_from(record.body().operation_body.as_slice().len()).unwrap_or(0);
        let totals = self.totals.entry(record.channel()).or_default();
        if add {
            totals.0 += 1;
            totals.1 = totals.1.saturating_add(bytes);
        } else {
            totals.0 = totals.0.saturating_sub(1);
            totals.1 = totals.1.saturating_sub(bytes);
        }
    }

    /// A frontier derived before, indexed against the stored records:
    /// `None` when one of its chains or maximal records is not stored.
    fn resolve_frontier(&self, frontier: Frontier) -> Option<Derived> {
        let mut maxima: BTreeMap<usize, Vec<NodeId>> = BTreeMap::new();
        for (chain, operations) in &frontier.maxima {
            let chain = *self.chain_by_ref.get(chain)?;
            let nodes = operations
                .iter()
                .map(|operation| self.get(*operation))
                .collect::<Option<Vec<NodeId>>>()?;
            maxima.insert(chain, nodes);
        }
        Some(Derived {
            public: frontier,
            maxima,
        })
    }

    /// The buckets a present record writes into: its written subjects and
    /// their families, and for a critical record this build cannot apply,
    /// [`Watch::CriticalUnknown`].
    pub(super) fn touched(&self, node: NodeId) -> Vec<Watch> {
        let record = &self.nodes[node];
        let mut touched = Vec::new();
        for write in record.header.writes.as_slice() {
            let subject = SubjectId::of(&write.subject);
            touched.push(Watch::Subject(subject));
            touched.extend(subject.families());
        }
        if let DecodedRoomScopedControlAction::Unknown(unknown) = record.action
            && unknown.is_critical()
        {
            touched.push(Watch::CriticalUnknown);
        }
        touched
    }

    /// The records a record's causal past continues through in its own
    /// scope: its previous operation, its causal parents and every record
    /// its header names there.
    pub(super) fn walk_edges(&self, node: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let record = &self.nodes[node];
        let scope = record.body().scope;
        let mut ids = record.parents();
        ids.extend(record.named());
        ids.into_iter()
            .filter_map(move |id| self.get(id))
            .filter(move |other| self.nodes[*other].body().scope == scope)
    }

    /// Walks a present record's causal past in its own scope once and keeps
    /// every chain's maximal operations there.
    fn derive_frontier(&self, node: NodeId) -> Derived {
        let mut visited = BTreeSet::new();
        let mut stack: Vec<NodeId> = self.walk_edges(node).collect();
        let mut past = Vec::new();
        while let Some(current) = stack.pop() {
            if !visited.insert(current) {
                continue;
            }
            past.push(current);
            stack.extend(self.walk_edges(current));
        }
        let shadowed: BTreeSet<NodeId> = past
            .iter()
            .filter_map(|current| self.nodes[*current].up.first().copied())
            .collect();
        let mut maxima: BTreeMap<usize, Vec<NodeId>> = BTreeMap::new();
        for current in past {
            if !shadowed.contains(&current) {
                maxima
                    .entry(self.nodes[current].chain)
                    .or_default()
                    .push(current);
            }
        }
        let mut public = BTreeMap::new();
        for (chain, nodes) in &mut maxima {
            nodes.sort_unstable_by_key(|node| self.nodes[*node].id());
            let ids = nodes.iter().map(|node| self.nodes[*node].id()).collect();
            public.insert(self.chains[*chain].chain_ref, ids);
        }
        Derived {
            public: Frontier { maxima: public },
            maxima,
        }
    }

    /// Whether `node` lies inside `frontier`: an ancestor-or-self of one of
    /// its chain's maximal operations there.
    pub(super) fn contains(&self, frontier: &Derived, node: NodeId) -> bool {
        let record = &self.nodes[node];
        let Some(maxima) = frontier.maxima.get(&record.chain) else {
            return false;
        };
        let seq = record.seq();
        maxima.iter().any(|maximal| {
            let top = self.nodes[*maximal].seq();
            top >= seq && self.ancestor(*maximal, top - seq) == Some(node)
        })
    }

    /// The chain operation `steps` positions below `node`.
    fn ancestor(&self, node: NodeId, mut steps: u64) -> Option<NodeId> {
        let mut current = node;
        let mut level = 0;
        while steps > 0 {
            if steps & 1 == 1 {
                current = *self.nodes[current].up.get(level)?;
            }
            steps >>= 1;
            level += 1;
        }
        Some(current)
    }

    /// Whether `other` lies in `node`'s causal past in its own scope, walking
    /// only records deeper than `other`: one no deeper never rests on it
    /// (P-SPACE-AUTHZ, an anchor's past).
    pub(super) fn reaches(&self, node: NodeId, other: NodeId) -> bool {
        let floor = self.nodes[other].depth;
        let mut visited = BTreeSet::new();
        let mut stack: Vec<NodeId> = self.walk_edges(node).collect();
        while let Some(current) = stack.pop() {
            if current == other {
                return true;
            }
            if self.nodes[current].depth > floor && visited.insert(current) {
                stack.extend(self.walk_edges(current));
            }
        }
        false
    }

    /// Whether `other` lies in `node`'s causal past in its own scope: the
    /// fallback for a truncated clock that omits `other`'s chain (erratum
    /// E10), which walks until it meets `other` or runs out.
    pub(super) fn in_past(&self, node: NodeId, other: NodeId) -> bool {
        let mut visited = BTreeSet::new();
        let mut stack: Vec<NodeId> = self.walk_edges(node).collect();
        while let Some(current) = stack.pop() {
            if current == other {
                return true;
            }
            if visited.insert(current) {
                stack.extend(self.walk_edges(current));
            }
        }
        false
    }
}

/// The chain reference of an operation's device chain in its scope.
fn chain_ref(body: &RoomScopedOperationIdBody) -> Option<ChainRef> {
    derive_room_scoped_chain_ref(&RoomScopedChainRefIdBody {
        version: WireVersion::new(),
        scope: body.scope,
        account_id: body.author_account_id,
        device_id: body.author_device_id,
        device_generation: body.author_device_generation,
    })
    .ok()
}
