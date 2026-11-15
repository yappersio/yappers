//! A governance checkpoint recomputed (P-SPACE-CHECKPOINTS section 2): what
//! a checkpoint written at a set of heads commits to, from the records of
//! its scope in their causal past alone.
//!
//! - **Covered**: the heads' causal past in the scope. Each chain's records
//!   there run from its first, so the covered frontier is every chain with
//!   its highest covered sequence, and "is R covered" is `R.seq <=
//!   covered[R.chain]`.
//! - **State**: the current-state rows of the governance those records make
//!   alone, judged with no record future-dated, so every device holding them
//!   computes the same rows whatever else it holds or when.
//! - **Stubs**: of the covered records, those a device may prune (D4): a
//!   setting, a role update or a mailbox route some other covered record of
//!   each subject it writes had seen. Each stub keeps its id, chain and
//!   sequence and the newest losses in its causal past, which answer "is a
//!   loss in this pruned head's past" once it is gone (section 5).
//!
//! The recomputation builds an evaluator of the covered records: O(covered
//! records), once per checkpoint, kept with its record ([`super::graph`]).
//! The checkpoints it holds are judged without recomputing their own.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use hub_core::{
    governance_checkpoint::{
        CheckpointEntry, CheckpointList, CheckpointStubCommitment, checkpoint_pages,
        checkpoint_root,
    },
    ids::{AccountId, RoomChannelId, RoomOperationId},
    limits::{GOVERNANCE_CHECKPOINT_DUE_BYTES, GOVERNANCE_CHECKPOINT_DUE_RECORDS},
    room_scope::RoomScopeIdBody,
    room_scoped_control::{
        DecodedRoomScopedControlAction as Action, RoomGovernanceCheckpointAction,
    },
};

use super::{
    GovernanceEvaluator, GovernanceInput,
    graph::{Frontier, Graph, NodeId, Watch},
    rules::Ctx,
    stub::GovernanceStub,
    subject::{SubjectId, checkpoint_subject},
};

/// The tags of the covered and stub entries.
const COVERED_CHAIN: u8 = 1;

/// What a checkpoint at one position commits to, recomputed, and how much
/// it covers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckpointDigest {
    /// How many covered records, and how many bytes of their bodies: what
    /// says whether a checkpoint is due.
    pub covered_records: u64,
    pub covered_bytes: u64,
    pub covered_chains: u32,
    pub covered_root: [u8; 32],
    pub state_rows: u32,
    pub state_root: [u8; 32],
    pub stub_count: u32,
    pub stub_root: [u8; 32],
}

/// A digest's stored length: two counters and three commitments.
const DIGEST_BYTES: usize = 8 + 8 + 3 * (4 + 32);

impl CheckpointDigest {
    /// The digest as the governance checkpoints table stores it.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(DIGEST_BYTES);
        bytes.extend_from_slice(&self.covered_records.to_be_bytes());
        bytes.extend_from_slice(&self.covered_bytes.to_be_bytes());
        for (count, root) in [
            (self.covered_chains, &self.covered_root),
            (self.state_rows, &self.state_root),
            (self.stub_count, &self.stub_root),
        ] {
            bytes.extend_from_slice(&count.to_be_bytes());
            bytes.extend_from_slice(root);
        }
        bytes
    }

    /// A stored digest; `None` for bytes that are not one.
    #[must_use]
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != DIGEST_BYTES {
            return None;
        }
        let u64_at = |at: usize| Some(u64::from_be_bytes(bytes.get(at..at + 8)?.try_into().ok()?));
        let u32_at = |at: usize| Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
        let root_at = |at: usize| -> Option<[u8; 32]> { bytes.get(at..at + 32)?.try_into().ok() };
        Some(Self {
            covered_records: u64_at(0)?,
            covered_bytes: u64_at(8)?,
            covered_chains: u32_at(16)?,
            covered_root: root_at(20)?,
            state_rows: u32_at(52)?,
            state_root: root_at(56)?,
            stub_count: u32_at(88)?,
            stub_root: root_at(92)?,
        })
    }

    /// Whether `checkpoint` commits to exactly this.
    #[must_use]
    pub fn matches(&self, checkpoint: &RoomGovernanceCheckpointAction) -> bool {
        checkpoint.covered_chains == self.covered_chains
            && checkpoint.covered_root == self.covered_root
            && checkpoint.state_rows == self.state_rows
            && checkpoint.state_root == self.state_root
            && checkpoint.stub_count == self.stub_count
            && checkpoint.stub_root == self.stub_root
    }
}

/// Every record of `scope` in the causal past of `roots`, `roots` included
/// when `with_roots`.
// Preserve the stored-record closure API used by state/lines.
pub(super) fn covered(graph: &Graph, roots: &[NodeId], with_roots: bool) -> BTreeSet<NodeId> {
    covered_with_stubs(graph, roots, with_roots).0
}

fn covered_with_stubs(
    graph: &Graph,
    roots: &[NodeId],
    with_roots: bool,
) -> (BTreeSet<NodeId>, BTreeSet<RoomOperationId>) {
    let mut covered = BTreeSet::new();
    let mut stub_ids = BTreeSet::new();
    let mut stack: Vec<NodeId> = if with_roots {
        roots.to_vec()
    } else {
        roots
            .iter()
            .flat_map(|root| graph.walk_edges(*root))
            .collect()
    };
    // A checkpoint's own direct stub parents also belong to its past.
    for root in roots {
        for (id, _) in graph.stub_edges_by_id(*root) {
            retain_stub_evidence(graph, id, &mut stub_ids, &mut stack);
        }
    }
    while let Some(node) = stack.pop() {
        if covered.insert(node) {
            stack.extend(graph.walk_edges(node));
            for (id, _) in graph.stub_edges_by_id(node) {
                retain_stub_evidence(graph, id, &mut stub_ids, &mut stack);
            }
        }
    }
    (covered, stub_ids)
}

/// Import only explicitly named evidence. Neither a numerical chain prefix
/// nor another checkpoint's frontier proves this stub's exact causal past.
fn retain_stub_evidence(
    graph: &Graph,
    id: RoomOperationId,
    stub_ids: &mut BTreeSet<RoomOperationId>,
    stack: &mut Vec<NodeId>,
) {
    let Some(stub) = graph.stubs.get(&id) else {
        return;
    };
    if !stub_ids.insert(id) {
        return;
    }
    stack.extend(
        stub.newest_losses
            .iter()
            .filter_map(|loss| graph.get(*loss)),
    );
}

fn stored_stub(graph: &Graph, id: RoomOperationId) -> Option<GovernanceStub> {
    let stub = graph.stubs.get(&id)?;
    let chain = &graph.chains[stub.chain];
    Some(GovernanceStub {
        scope: chain.scope,
        account: chain.account,
        device: chain.device,
        generation: chain.generation,
        seq: stub.seq,
        depth: stub.depth,
        body_bytes: stub.body_bytes,
        created_at_ms: stub.created_at_ms,
        newest_losses: stub.newest_losses.clone(),
    })
}

/// seed() restores evidence this device previously derived/verified, as
/// SC2 requires. An ORIGINAL-matching digest plus its explicit, resolving,
/// covered-root-matching frontier preserves that EXISTING boundary. A
/// digest alone, current-state rows or a lazily inferred frontier cannot.
/// This never treats the whole checkpoint frontier as a stub's own past.
pub(super) fn restored_boundary_matches(
    graph: &Graph,
    node: NodeId,
    action: &RoomGovernanceCheckpointAction,
) -> bool {
    let record = &graph.nodes[node];
    record.restored_checkpoint_frontier
        && record
            .digest
            .get()
            .is_some_and(|digest| digest.matches(action))
        && covered_frontier_matches(graph, node)
}

pub(super) fn unresolved_stub(graph: &Graph, node: NodeId) -> Option<RoomOperationId> {
    let (nodes, ids) = covered_with_stubs(graph, &[node], false);
    let (_, judged_ids) = judged_from(graph, &nodes, &ids);
    judged_ids.into_iter().next()
}

/// The checkpoint record `node`'s digest: its causal past in its scope.
pub(super) fn of_record(graph: &Graph, node: NodeId) -> &CheckpointDigest {
    graph.nodes[node].digest.get_or_init(|| {
        #[cfg(test)]
        graph
            .digest_replays
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        #[cfg(test)]
        let started = std::time::Instant::now();
        graph.checkpoint_frontier(node);
        let record = &graph.nodes[node];
        let (covered, stub_ids) = covered_with_stubs(graph, &[node], false);
        let digest = digest(graph, record.body().scope, &covered, &stub_ids);
        #[cfg(test)]
        graph.digest_replay_nanos.fetch_add(
            started.elapsed().as_nanos() as u64,
            std::sync::atomic::Ordering::Relaxed,
        );
        digest
    })
}

/// The digest of a checkpoint written in `scope` with `heads`, the stored
/// records it would name as parents: what an author commits to.
fn at_heads(graph: &Graph, scope: RoomScopeIdBody, heads: &[NodeId]) -> CheckpointDigest {
    let roots: Vec<NodeId> = heads
        .iter()
        .copied()
        .filter(|head| graph.nodes[*head].body().scope == scope)
        .collect();
    let (covered, stub_ids) = covered_with_stubs(graph, &roots, true);
    digest(graph, scope, &covered, &stub_ids)
}

/// `covered` and every record they rest on in any scope, however
/// indirectly: what the governance at a channel checkpoint's frontier is
/// judged from, since a channel's records rest on the Space's (slice SC5).
/// For a Space checkpoint, `covered` itself.
fn judged_from(
    graph: &Graph,
    covered: &BTreeSet<NodeId>,
    covered_stubs: &BTreeSet<RoomOperationId>,
) -> (BTreeSet<NodeId>, BTreeSet<RoomOperationId>) {
    let mut judged = BTreeSet::new();
    let mut stub_ids = BTreeSet::new();
    let mut stack: Vec<NodeId> = covered.iter().copied().collect();
    for id in covered_stubs {
        retain_stub_evidence(graph, *id, &mut stub_ids, &mut stack);
    }
    while let Some(node) = stack.pop() {
        if !judged.insert(node) {
            continue;
        }
        let record = &graph.nodes[node];
        let mut named = record.parents();
        named.extend(record.named());
        for id in named {
            if let Some(node) = graph.get(id) {
                stack.push(node);
            } else {
                retain_stub_evidence(graph, id, &mut stub_ids, &mut stack);
            }
        }
    }
    (judged, stub_ids)
}

/// Counts and the covered frontier need no governance replay.
fn coverage(
    graph: &Graph,
    covered: &BTreeSet<NodeId>,
    covered_stubs: &BTreeSet<RoomOperationId>,
) -> (u64, u64, u32, [u8; 32]) {
    let mut tops: BTreeMap<usize, u64> = BTreeMap::new();
    let mut covered_bytes = 0_u64;
    for node in covered {
        let record = &graph.nodes[*node];
        let top = tops.entry(record.chain).or_default();
        *top = (*top).max(record.seq());
        let length = record.body().operation_body.as_slice().len();
        covered_bytes = covered_bytes.saturating_add(u64::try_from(length).unwrap_or(u64::MAX));
    }
    for id in covered_stubs {
        let stub = &graph.stubs[id];
        let top = tops.entry(stub.chain).or_default();
        *top = (*top).max(stub.seq);
        covered_bytes = covered_bytes.saturating_add(u64::from(stub.body_bytes));
    }
    let covered_entries: Vec<Vec<u8>> = tops
        .iter()
        .map(|(chain, top)| {
            CheckpointEntry::new(COVERED_CHAIN)
                .id(graph.chains[*chain].chain_ref.as_bytes())
                .u64(*top)
                .into_bytes()
        })
        .collect();

    let (chains, root) = commit(CheckpointList::Covered, covered_entries);
    let records = (covered.len() as u64).saturating_add(covered_stubs.len() as u64);
    (records, covered_bytes, chains, root)
}

/// What a checkpoint's own causal past covers, measured once and kept.
#[derive(Clone, Debug)]
pub(super) struct Coverage {
    pub(super) records: u64,
    pub(super) bytes: u64,
    pub(super) chains: u32,
    pub(super) root: [u8; 32],
    /// The checkpoints of this record's scope in its own causal past, by id,
    /// ascending; `None` when the walk met a stub or the counts came from a
    /// restored boundary: then the pairwise walk decides.
    pub(super) seen: Option<Vec<RoomOperationId>>,
}

/// Measures `node`'s own causal past and the checkpoints in it.
fn measure_coverage(graph: &Graph, node: NodeId) -> Coverage {
    #[cfg(test)]
    graph
        .coverage_walks
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let (covered, stubs) = covered_with_stubs(graph, &[node], false);
    #[cfg(test)]
    graph.coverage_walk_visits.fetch_add(
        (covered.len() as u64).saturating_add(stubs.len() as u64),
        std::sync::atomic::Ordering::Relaxed,
    );
    let (records, bytes, chains, root) = coverage(graph, &covered, &stubs);
    let seen = stubs.is_empty().then(|| {
        let scope = graph.nodes[node].body().scope;
        let mut seen: Vec<RoomOperationId> = covered
            .iter()
            .filter_map(|member| {
                let record = &graph.nodes[*member];
                (matches!(record.action, Action::GovernanceCheckpoint(_))
                    && record.body().scope == scope)
                    .then(|| record.id())
            })
            .collect();
        seen.sort_unstable();
        seen
    });
    Coverage {
        records,
        bytes,
        chains,
        root,
        seen,
    }
}

/// Measures `node`'s own causal past, taking a restored boundary's counts
/// when this device verified it before; kept once measured.
pub(super) fn coverage_of(
    graph: &Graph,
    node: NodeId,
    action: &RoomGovernanceCheckpointAction,
) -> Coverage {
    if let Some(coverage) = graph.nodes[node].coverage.get() {
        return coverage.clone();
    }
    let coverage = if restored_boundary_matches(graph, node, action) {
        let digest = graph.nodes[node]
            .digest
            .get()
            .expect("verified restored boundary");
        Coverage {
            records: digest.covered_records,
            bytes: digest.covered_bytes,
            chains: digest.covered_chains,
            root: digest.covered_root,
            seen: None,
        }
    } else {
        measure_coverage(graph, node)
    };
    let _ = graph.nodes[node].coverage.set(coverage.clone());
    coverage
}

/// Whether `coverage` lies a due number of records or bytes above `base`.
pub(super) fn due(coverage: &Coverage, base: (u64, u64)) -> bool {
    coverage.records.saturating_sub(base.0) >= GOVERNANCE_CHECKPOINT_DUE_RECORDS
        || coverage.bytes.saturating_sub(base.1) >= GOVERNANCE_CHECKPOINT_DUE_BYTES
}

/// Whether the covered roots equal the action's.
pub(super) fn precheck(
    coverage: &Coverage,
    action: &RoomGovernanceCheckpointAction,
) -> Option<crate::ScopedRejectReason> {
    if coverage.chains != action.covered_chains || coverage.root != action.covered_root {
        Some(crate::ScopedRejectReason::CheckpointMismatch)
    } else {
        None
    }
}

/// The two record and byte coverage bases over `checkpoints`: the greatest
/// over those whose author is `author`, whatever their verdict, and the
/// greatest over those with effect. Only the first can make a checkpoint of
/// `author` `Reject`; another member's effective checkpoint can only make it
/// `NoEffect`, and one without effect raises neither.
pub(super) fn due_bases(
    graph: &Graph,
    checkpoints: impl IntoIterator<Item = NodeId>,
    author: AccountId,
) -> ((u64, u64), (u64, u64)) {
    let mut own = (0, 0);
    let mut effective = (0, 0);
    for node in checkpoints {
        let record = &graph.nodes[node];
        let counts = covered_counts(graph, node);
        if record.author() == author {
            own = (own.0.max(counts.0), own.1.max(counts.1));
        }
        if record.verdict.is_effective() {
            effective = (effective.0.max(counts.0), effective.1.max(counts.1));
        }
    }
    (own, effective)
}

/// How many records and bytes `node`'s own causal past covers, from its
/// judgment, its digest, or measured now without replaying its governance.
pub(super) fn covered_counts(graph: &Graph, node: NodeId) -> (u64, u64) {
    if let Some(coverage) = graph.nodes[node].coverage.get() {
        return (coverage.records, coverage.bytes);
    }
    if let Some(digest) = graph.nodes[node].digest.get() {
        return (digest.covered_records, digest.covered_bytes);
    }
    let coverage = measure_coverage(graph, node);
    let counts = (coverage.records, coverage.bytes);
    let _ = graph.nodes[node].coverage.set(coverage);
    counts
}

/// How many checkpoint digests a graph keeps by covered root.
const CHECKPOINT_DIGEST_CACHE: usize = 16;

fn digest(
    graph: &Graph,
    scope: RoomScopeIdBody,
    covered: &BTreeSet<NodeId>,
    covered_stubs: &BTreeSet<RoomOperationId>,
) -> CheckpointDigest {
    let (covered_records, covered_bytes, covered_chains, covered_root) =
        coverage(graph, covered, covered_stubs);
    // The same covered records give the same digest: reuse one already made.
    let mut cache = graph
        .checkpoint_digests
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    if let Some((_, digest)) = cache.iter().find(|(root, _)| *root == covered_root) {
        return digest.clone();
    }
    drop(cache);

    let mut evaluator = GovernanceEvaluator::new(scope.room_id, u64::MAX);
    evaluator.graph.nested = true;
    let (judged, judged_stubs) = judged_from(graph, covered, covered_stubs);
    evaluator.seed_stubs(
        judged_stubs
            .iter()
            .filter_map(|id| Some((*id, stored_stub(graph, *id)?)))
            .collect(),
    );
    // Transfer the original evidence's matching loss/checkpoint frontiers,
    // never a cached state row or an unrelated checkpoint's authority.
    evaluator.seed(
        judged
            .iter()
            .filter_map(|node| {
                let record = &graph.nodes[*node];
                let frontier = record
                    .frontier
                    .as_ref()
                    .or_else(|| record.checkpoint_frontier.get())?;
                Some((record.id(), frontier.public.clone()))
            })
            .collect(),
        BTreeMap::new(),
    );
    evaluator.insert(
        judged
            .iter()
            .map(|node| GovernanceInput {
                operation: Arc::clone(&graph.nodes[*node].operation),
                header: graph.nodes[*node].header.clone(),
            })
            .collect(),
    );
    let state = evaluator.state();
    let state_entries = match scope.channel_id {
        Some(channel_id) => state.channel_checkpoint_entries(channel_id),
        None => state.space_checkpoint_entries(),
    };
    let stub_entries = stubs(&evaluator.graph, &evaluator, scope, &state);

    let (state_rows, state_root) = commit(CheckpointList::State, state_entries);
    let (stub_count, stub_root) = commit(CheckpointList::Stubs, stub_entries);
    let digest = CheckpointDigest {
        covered_records,
        covered_bytes,
        covered_chains,
        covered_root,
        state_rows,
        state_root,
        stub_count,
        stub_root,
    };
    cache = graph
        .checkpoint_digests
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    cache.push_front((covered_root, digest.clone()));
    cache.truncate(CHECKPOINT_DIGEST_CACHE);
    digest
}

/// A list's entry count and root.
fn commit(list: CheckpointList, entries: Vec<Vec<u8>>) -> (u32, [u8; 32]) {
    let count = u32::try_from(entries.len()).unwrap_or(u32::MAX);
    (count, checkpoint_root(list, &checkpoint_pages(entries)))
}

pub(super) fn covered_frontier_matches(graph: &Graph, node: NodeId) -> bool {
    let Some(digest) = graph.nodes[node].digest.get() else {
        return false;
    };
    let frontier = graph.checkpoint_frontier(node);
    let entries = graph
        .frontier_tops(frontier)
        .into_iter()
        .map(|(chain, (seq, _))| {
            CheckpointEntry::new(COVERED_CHAIN)
                .id(graph.chains[chain].chain_ref.as_bytes())
                .u64(seq)
                .into_bytes()
        })
        .collect();
    let (chains, root) = commit(CheckpointList::Covered, entries);
    chains == digest.covered_chains && root == digest.covered_root
}

/// Whether a covered record is one a device may prune once superseded: a
/// setting or a role update. Everything a verdict on kept
/// content may still need -- incarnations, denials, losses and their
/// statements, grants, roles' definitions, invites, the genesis and the
/// chain of ownership -- is kept whole.
fn replaceable(action: &Action) -> bool {
    matches!(
        action,
        Action::SpaceUpdated(_)
            | Action::SpaceAvatarSet(_)
            | Action::SpaceJoinPolicySet(_)
            | Action::SpaceInfrastructureSet(_)
            | Action::SpaceHistoryPolicySet(_)
            | Action::CategoryUpdated(_)
            | Action::ChannelUpdated(_)
            | Action::ChannelPlacementSet(_)
            | Action::WordFilterSet(_)
            | Action::WordFilterEntriesSet(_)
            | Action::RoleUpdated(_)
    )
}

/// The stubs of the records of `scope` in `graph`, the covered set and what
/// it rests on, that a device may prune: replaceable and, in every subject
/// it writes, seen by another record of that subject. Each keeps its id,
/// chain, sequence and the newest losses in its causal past. `state` is the
/// evaluator's state, already built for the digest.
fn stubs(
    graph: &Graph,
    evaluator: &GovernanceEvaluator,
    scope: RoomScopeIdBody,
    state: &super::GovernanceState,
) -> Vec<Vec<u8>> {
    let ctx = Ctx::new(graph, &evaluator.cuts, u64::MAX);
    let group = state.space_kind() == Some(hub_core::room_scoped_control::SpaceKind::GROUP);
    let mut entries = Vec::new();
    // A subsequent checkpoint commits the same eligible stub entries whether
    // their ORIGINAL signed bodies are still held or already absent.
    for (id, stub) in &graph.stubs {
        if graph.chains[stub.chain].scope == scope {
            let committed = CheckpointStubCommitment {
                operation: *id,
                chain: *graph.chains[stub.chain].chain_ref.as_bytes(),
                seq: stub.seq,
                newest_losses: stub.newest_losses.clone(),
                depth: stub.depth,
                body_bytes: stub.body_bytes,
            };
            entries.push(committed.to_entry());
        }
    }
    for (node, record) in graph.nodes.iter().enumerate() {
        if record.removed || record.body().scope != scope || !replaceable(&record.action) {
            continue;
        }
        // GROUP invitations bind policy at issuance, including policies later
        // dominated by another write. A stub cannot preserve that policy value.
        if group && matches!(record.action, Action::SpaceJoinPolicySet(_)) {
            continue;
        }
        let superseded = record.header.writes.as_slice().iter().all(|write| {
            let subject = SubjectId::of(&write.subject);
            ctx.subject(subject)
                .iter()
                .any(|other| ctx.dominates(*other, subject, node))
        });
        if !superseded {
            continue;
        }
        let Ok(body_bytes) = u32::try_from(record.body().operation_body.as_slice().len()) else {
            continue;
        };
        let committed = CheckpointStubCommitment {
            operation: record.id(),
            chain: *graph.chains[record.chain].chain_ref.as_bytes(),
            seq: record.seq(),
            newest_losses: graph.newest_loss_ids(node),
            depth: record.depth,
            body_bytes,
        };
        entries.push(committed.to_entry());
    }
    entries
}

impl GovernanceEvaluator {
    /// What a checkpoint written now in `scope`, naming `heads` -- the scope's
    /// current heads -- as its parents, commits to (P-SPACE-CHECKPOINTS
    /// section 3): `None` when a head is not stored here. Missing exact
    /// ORIGINAL ancestry fails closed before a checkpoint can be authored.
    #[must_use]
    pub fn checkpoint_digest_at(
        &self,
        scope: RoomScopeIdBody,
        heads: &[RoomOperationId],
    ) -> Option<CheckpointDigest> {
        let nodes: Vec<NodeId> = heads
            .iter()
            .map(|head| self.graph.get(*head))
            .collect::<Option<_>>()?;
        let (covered, ids) = covered_with_stubs(&self.graph, &nodes, true);
        let (_, judged_ids) = judged_from(&self.graph, &covered, &ids);
        if !judged_ids.is_empty() {
            return None;
        }
        Some(at_heads(&self.graph, scope, &nodes))
    }

    /// Temporary implementation readiness, not a trust decision: cadence can
    /// count stubs already, but authoring must wait for full digest/seed parity.
    /// A channel also depends on its Space's authority history. Other channels
    /// do not block an unrelated scope. No scan of historical records is needed.
    #[must_use]
    pub fn checkpoint_authoring_ready(&self, channel: Option<RoomChannelId>) -> bool {
        self.graph.stub_counts.get(&None).copied().unwrap_or(0) == 0
            && channel.is_none_or(|channel| {
                self.graph
                    .stub_counts
                    .get(&Some(channel))
                    .copied()
                    .unwrap_or(0)
                    == 0
            })
    }

    /// The previous checkpoint a checkpoint of the Space's scope (`channel`
    /// `None`) or of `channel`'s authority scope written by `author` now
    /// names, when one is due (P-SPACE-CHECKPOINTS section 3, slice SC5):
    /// `Some(None)` for the scope's first, `None` while fewer than
    /// `GOVERNANCE_CHECKPOINT_DUE_RECORDS` records and
    /// `GOVERNANCE_CHECKPOINT_DUE_BYTES` lie above the component-wise greatest
    /// coverage of the effective checkpoints and the checkpoints `author`
    /// wrote, whatever their verdict. Only the author's own checkpoints can
    /// make a checkpoint not due (`Reject`); another member's effective
    /// checkpoint can only make it `NoEffect`. O(1) but for the scope's
    /// checkpoints, never a scan of its records.
    #[must_use]
    pub fn checkpoint_due(
        &self,
        channel: Option<RoomChannelId>,
        author: AccountId,
    ) -> Option<Option<RoomOperationId>> {
        // Seeded originals remain part of the record and byte counts: a stub
        // keeps its original's measured body length.
        let (records, bytes) = self.graph.totals.get(&channel).copied().unwrap_or_default();
        let subject = SubjectId::of(&checkpoint_subject(channel));
        let checkpoints = self.graph.bucket(Watch::Subject(subject)).iter().copied();
        let (own, effective) = due_bases(&self.graph, checkpoints, author);
        let base_records = own.0.max(effective.0);
        let base_bytes = own.1.max(effective.1);
        let due = records.saturating_sub(base_records) >= GOVERNANCE_CHECKPOINT_DUE_RECORDS
            || bytes.saturating_sub(base_bytes) >= GOVERNANCE_CHECKPOINT_DUE_BYTES;
        due.then(|| {
            self.newest_checkpoint(channel)
                .map(|(operation_id, _)| operation_id)
        })
    }

    /// The newest effective checkpoint of the Space's scope (`channel`
    /// `None`) or of `channel`'s, and its digest: of those with effect, the
    /// one covering the most, then the greatest id -- a later checkpoint
    /// covers all an earlier one does and more.
    #[must_use]
    pub fn newest_checkpoint(
        &self,
        channel: Option<RoomChannelId>,
    ) -> Option<(RoomOperationId, &CheckpointDigest)> {
        let subject = SubjectId::of(&checkpoint_subject(channel));
        self.graph
            .bucket(Watch::Subject(subject))
            .iter()
            .filter(|node| self.graph.nodes[**node].verdict.is_effective())
            .filter_map(|node| {
                let record = &self.graph.nodes[*node];
                Some((record.id(), record.digest.get()?))
            })
            .max_by_key(|(operation_id, digest)| (digest.covered_records, *operation_id))
    }

    /// The stored checkpoint `operation_id`'s digest, once its judgment
    /// recomputed it or a load handed it in ([`Self::seed`]): what the
    /// governance checkpoints table keeps.
    #[must_use]
    pub fn checkpoint_digest(&self, operation_id: RoomOperationId) -> Option<&CheckpointDigest> {
        let node = self.graph.get(operation_id)?;
        self.graph.nodes[node].digest.get()
    }

    /// Hands in what this device derived and verified before
    /// (P-SPACE-CHECKPOINTS slice SC2) -- loss frontiers and checkpoint
    /// digests, from the governance tables -- so the records inserted next
    /// take them instead of walking their causal pasts again. A frontier
    /// that does not resolve against the stored records is derived anew.
    pub fn seed(
        &mut self,
        frontiers: BTreeMap<RoomOperationId, Frontier>,
        digests: BTreeMap<RoomOperationId, CheckpointDigest>,
    ) {
        self.graph.seeded_frontiers.extend(frontiers);
        self.graph.seeded_digests.extend(digests);
    }
}

#[cfg(test)]
impl GovernanceEvaluator {
    /// The records and frontier memory of the nested evaluator a kept digest
    /// would hold for `operation_id`, built and dropped: the N6 memory check.
    pub(crate) fn digest_kept_measurement(
        &self,
        operation_id: RoomOperationId,
    ) -> Option<(usize, super::FrontierMeasurement)> {
        let node = self.graph.get(operation_id)?;
        match &self.graph.nodes[node].action {
            Action::GovernanceCheckpoint(_) => {}
            _ => return None,
        }
        let scope = self.graph.nodes[node].body().scope;
        let (covered, stubs) = covered_with_stubs(&self.graph, &[node], false);
        let (judged, judged_stubs) = judged_from(&self.graph, &covered, &stubs);
        let mut evaluator = GovernanceEvaluator::new(scope.room_id, u64::MAX);
        evaluator.graph.nested = true;
        evaluator.seed_stubs(
            judged_stubs
                .iter()
                .filter_map(|id| Some((*id, stored_stub(&self.graph, *id)?)))
                .collect(),
        );
        evaluator.seed(
            judged
                .iter()
                .filter_map(|node| {
                    let record = &self.graph.nodes[*node];
                    let frontier = record
                        .frontier
                        .as_ref()
                        .or_else(|| record.checkpoint_frontier.get())?;
                    Some((record.id(), frontier.public.clone()))
                })
                .collect(),
            BTreeMap::new(),
        );
        evaluator.insert(
            judged
                .iter()
                .map(|node| {
                    let record = &self.graph.nodes[*node];
                    GovernanceInput {
                        operation: Arc::clone(&record.operation),
                        header: record.header.clone(),
                    }
                })
                .collect(),
        );
        Some((evaluator.len(), evaluator.frontier_measurement()))
    }
}
