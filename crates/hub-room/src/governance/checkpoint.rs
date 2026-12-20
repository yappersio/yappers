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
//!   setting or a mailbox route some other covered record of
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
        CheckpointEntry, CheckpointList, CheckpointStubCommitment, checkpoint_set_root,
    },
    ids::{AccountId, ChainRef, RoomChannelId, RoomOperationId},
    limits::{GOVERNANCE_CHECKPOINT_DUE_BYTES, GOVERNANCE_CHECKPOINT_DUE_RECORDS},
    room_scope::RoomScopeIdBody,
    room_scoped_control::{
        DecodedRoomScopedControlAction as Action, RoomGovernanceCheckpointAction,
    },
};

use super::{
    GovernanceEvaluator, GovernanceInput, InsertReport,
    graph::{Derived, Frontier, Graph, NodeId, Watch},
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
        previous_operation_id: stub.previous,
        depth: stub.depth,
        body_bytes: stub.body_bytes,
        created_at_ms: stub.created_at_ms,
        newest_losses: stub.newest_losses.clone(),
        frontier: stub.frontier.clone(),
        writes: stub
            .writes
            .values()
            .map(|(subject, clock)| (*subject, clock.clone()))
            .collect(),
        ext: hub_core::governance_checkpoint::CheckpointStubExtensions {
            epoch: stub.epoch,
            root_id: stub.root_id,
            root_epoch: stub.root_epoch,
            opens_creation_bucket: stub.opens_creation_bucket.then_some(true),
            ..Default::default()
        },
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

/// The lowest-id stub a checkpoint's judgment rests on, from the kept
/// [`Coverage`] its due check already measured: no walk is repeated per
/// judgment. A graph with no stubs answers at once; a coverage taken from a
/// restored boundary (or a record no checkpoint coverage covers) falls back
/// to the full walk, which stays as the test oracle.
pub(super) fn unresolved_stub(graph: &Graph, node: NodeId) -> Option<RoomOperationId> {
    #[cfg(test)]
    let started = std::time::Instant::now();
    if graph.stubs.is_empty() {
        return None;
    }
    let kept = graph.nodes[node]
        .coverage
        .get()
        .and_then(|coverage| match coverage.stub {
            CoverageStub::Known(stub) => Some(stub),
            CoverageStub::Unknown => None,
        });
    let answer = match kept {
        Some(stub) => stub,
        None => unresolved_stub_walk(graph, node),
    };
    #[cfg(test)]
    {
        use std::sync::atomic::Ordering::Relaxed;
        if kept.is_some() && cross_check_unresolved_stubs() {
            assert_eq!(
                answer,
                unresolved_stub_walk(graph, node),
                "the kept unresolved-stub answer differs for {node}"
            );
        }
        graph
            .stub_check_nanos
            .fetch_add(started.elapsed().as_nanos() as u64, Relaxed);
    }
    answer
}

/// The full covered-past and judged-set walks, kept as the oracle.
fn unresolved_stub_walk(graph: &Graph, node: NodeId) -> Option<RoomOperationId> {
    #[cfg(test)]
    let started = std::time::Instant::now();
    let (nodes, ids) = covered_with_stubs(graph, &[node], false);
    #[cfg(test)]
    let covered = started.elapsed();
    let (_, judged_ids) = judged_from(graph, &nodes, &ids);
    #[cfg(test)]
    {
        use std::sync::atomic::Ordering::Relaxed;
        graph
            .stub_covered_nanos
            .fetch_add(covered.as_nanos() as u64, Relaxed);
        graph.stub_judged_nanos.fetch_add(
            started.elapsed().saturating_sub(covered).as_nanos() as u64,
            Relaxed,
        );
    }
    judged_ids.into_iter().next()
}

/// The checkpoint record `node`'s digest, recomputed from its causal past
/// in its scope and kept with the record (ADR 0068): what a device checks a
/// checkpoint's roots against before it uses it. No verdict reads it. `None`
/// while the recomputation would need a replay the replay credit does not
/// cover: the next use asks again. The `now_ms` is the evaluator's clock, which only decides
/// how long a digest evaluator kept for the next checkpoint may live.
pub(super) fn verify(graph: &Graph, node: NodeId, now_ms: u64) -> Option<&CheckpointDigest> {
    let record = &graph.nodes[node];
    if let Some(digest) = record.digest.get() {
        return Some(digest);
    }
    // A nested replay judges no checkpoint digest, and a record that is not
    // present has no causal past to recompute yet.
    if graph.nested
        || !record.is_present()
        || !matches!(record.action, Action::GovernanceCheckpoint(_))
    {
        return None;
    }
    #[cfg(test)]
    let started = std::time::Instant::now();
    let coverage = record
        .coverage
        .get()
        .cloned()
        .unwrap_or_else(|| measure_coverage_kept(graph, node));
    let digest = digest_of_checkpoint(graph, node, &coverage, now_ms)?;
    // The covered frontier, kept for the boundary rows a stored digest
    // writes.
    #[cfg(test)]
    let frontier_started = std::time::Instant::now();
    graph.checkpoint_frontier(node);
    #[cfg(test)]
    graph.digest_frontier_nanos.fetch_add(
        frontier_started.elapsed().as_nanos() as u64,
        std::sync::atomic::Ordering::Relaxed,
    );
    #[cfg(test)]
    {
        use std::sync::atomic::Ordering::Relaxed;
        graph.digest_replays.fetch_add(1, Relaxed);
        graph
            .digest_replay_nanos
            .fetch_add(started.elapsed().as_nanos() as u64, Relaxed);
    }
    let _ = record.digest.set(digest);
    record.digest.get()
}

/// Whether `node`, a checkpoint, commits to the roots this device
/// recomputed for it: `None` while not recomputed (see [`verify`]).
pub(super) fn verified(graph: &Graph, node: NodeId, now_ms: u64) -> Option<bool> {
    let Action::GovernanceCheckpoint(checkpoint) = &graph.nodes[node].action else {
        return Some(false);
    };
    Some(verify(graph, node, now_ms)?.matches(checkpoint))
}

/// Whether `node`'s digest is already recomputed here and its roots match:
/// what the drafter and the newest checkpoint read, without recomputing.
fn known_verified(graph: &Graph, node: NodeId) -> bool {
    let record = &graph.nodes[node];
    match &record.action {
        Action::GovernanceCheckpoint(checkpoint) => record
            .digest
            .get()
            .is_some_and(|digest| digest.matches(checkpoint)),
        _ => false,
    }
}

/// How many records of replay each stored record pays for (ADR 0068): every
/// replay from scratch spends its covered records from a credit the stored
/// records fill. All of them together then cost at most twice the history
/// stored, however many checkpoints arrive.
pub(super) const CHECKPOINT_REPLAY_CREDIT_PER_RECORD: u64 = 2;

/// Adds the replay credit `stored` new records pay for.
pub(super) fn add_replay_credit(graph: &Graph, stored: usize) {
    graph.replay_credit.fetch_add(
        CHECKPOINT_REPLAY_CREDIT_PER_RECORD.saturating_mul(stored as u64),
        std::sync::atomic::Ordering::Relaxed,
    );
}

/// Spends `records` of replay credit: false, spending nothing, when less is
/// left.
fn take_replay_credit(graph: &Graph, records: u64) -> bool {
    graph
        .replay_credit
        .fetch_update(
            std::sync::atomic::Ordering::Relaxed,
            std::sync::atomic::Ordering::Relaxed,
            |credit| credit.checked_sub(records),
        )
        .is_ok()
}

/// Which checkpoint a digest written at some heads names as `previous`: the
/// newest effective one in the covered set, or the caller's declared one.
#[derive(Clone, Copy)]
enum PreviousCheckpoint {
    Discover,
    Named(Option<RoomOperationId>),
}

/// The digest of a checkpoint written in `scope` with `heads`, the stored
/// records it would name as parents: what an author commits to. Authoring
/// reuses one already made for the same covered root but never keeps a
/// nested evaluator, since no checkpoint record exists to key it by.
fn at_heads(
    graph: &Graph,
    scope: RoomScopeIdBody,
    heads: &[NodeId],
    previous: PreviousCheckpoint,
) -> CheckpointDigest {
    let roots: Vec<NodeId> = heads
        .iter()
        .copied()
        .filter(|head| graph.nodes[*head].body().scope == scope)
        .collect();
    let (covered, stub_ids) = covered_with_stubs(graph, &roots, true);
    let (tops, records, bytes, chains, root) = coverage(graph, &covered, &stub_ids);
    let coverage = Coverage {
        records,
        bytes,
        chains,
        root,
        tops,
        seen: None,
        stub: CoverageStub::Unknown,
    };
    let previous = match previous {
        PreviousCheckpoint::Discover => previous_checkpoint_in(graph, scope, &covered),
        PreviousCheckpoint::Named(previous) => previous,
    };
    if let Some(digest) = cached_digest(graph, &coverage, previous) {
        return digest;
    }
    if let Some(digest) = digest_from_live(
        graph,
        scope,
        false,
        true,
        &coverage,
        &roots,
        previous,
        || (covered.clone(), stub_ids.clone()),
    ) {
        cache_digest(graph, &coverage, previous, &digest);
        return digest;
    }
    #[cfg(test)]
    graph
        .authoring_fresh_builds
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let digest = digest_fresh(graph, scope, &covered, &stub_ids, previous);
    cache_digest(graph, &coverage, previous, &digest);
    digest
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
) -> (BTreeMap<ChainRef, u64>, u64, u64, u32, [u8; 32]) {
    let mut tops: BTreeMap<ChainRef, u64> = BTreeMap::new();
    let mut covered_bytes = 0_u64;
    for node in covered {
        let record = &graph.nodes[*node];
        let top = tops
            .entry(graph.chains[record.chain].chain_ref)
            .or_default();
        *top = (*top).max(record.seq());
        let length = record.body().operation_body.as_slice().len();
        covered_bytes = covered_bytes.saturating_add(u64::try_from(length).unwrap_or(u64::MAX));
    }
    for id in covered_stubs {
        let stub = &graph.stubs[id];
        let top = tops.entry(graph.chains[stub.chain].chain_ref).or_default();
        *top = (*top).max(stub.seq);
        covered_bytes = covered_bytes.saturating_add(u64::from(stub.body_bytes));
    }
    let (chains, root) = covered_commit(&tops);
    let records = (covered.len() as u64).saturating_add(covered_stubs.len() as u64);
    (tops, records, covered_bytes, chains, root)
}

/// The covered frontier and root of per-chain tops.
fn covered_commit(tops: &BTreeMap<ChainRef, u64>) -> (u32, [u8; 32]) {
    let covered_entries: Vec<Vec<u8>> = tops
        .iter()
        .map(|(chain, top)| {
            CheckpointEntry::new(COVERED_CHAIN)
                .id(chain.as_bytes())
                .u64(*top)
                .into_bytes()
        })
        .collect();
    commit(CheckpointList::Covered, covered_entries)
}

/// What a checkpoint's own causal past covers, measured once and kept.
#[derive(Clone, Debug)]
pub(super) struct Coverage {
    pub(super) records: u64,
    pub(super) bytes: u64,
    pub(super) chains: u32,
    pub(super) root: [u8; 32],
    /// Each covered chain to its highest covered sequence: whether a record is
    /// covered is a chain-and-sequence lookup. The stub delta weighs the
    /// previous checkpoint's covered records by it. Keyed by chain reference,
    /// because a digest's nested evaluator indexes chains differently from the
    /// graph whose coverage it was measured on.
    pub(super) tops: BTreeMap<ChainRef, u64>,
    /// The checkpoints of this record's scope in its own causal past, by id,
    /// ascending; `None` when the walk met a stub or the counts came from a
    /// restored boundary: then the pairwise walk decides.
    pub(super) seen: Option<Vec<RoomOperationId>>,
    /// The lowest-id stub the recorded judgment rests on.
    pub(super) stub: CoverageStub,
}

/// Whether [`Coverage`] measured the stub its judgment rests on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CoverageStub {
    /// The counts came from a restored boundary, measured without a walk.
    Unknown,
    /// The walk ran; its answer, none when it met no stub.
    Known(Option<RoomOperationId>),
}

/// The lowest-id stub among the same-scope stubs the covered walk met and
/// the ones its covered records reach in any scope (see
/// [`super::graph::Graph`]'s fixed per-record answer).
fn covered_stub(
    graph: &Graph,
    covered: &BTreeSet<NodeId>,
    covered_stubs: &BTreeSet<RoomOperationId>,
) -> Option<RoomOperationId> {
    let mut least = covered_stubs.iter().next().copied();
    for node in covered {
        if let Some(stub) = graph.stub_reach.get(&graph.nodes[*node].id())
            && least.is_none_or(|current| *stub < current)
        {
            least = Some(*stub);
        }
    }
    least
}

/// Measures `node`'s own causal past and the checkpoints in it: the oracle.
#[cfg(test)]
fn measure_coverage(graph: &Graph, node: NodeId) -> Coverage {
    measure_coverage_full(graph, node, false)
}

/// Measures `node`'s own causal past, keeping the walk as its scope's last
/// coverage when `keep` and it met no stub.
fn measure_coverage_full(graph: &Graph, node: NodeId, keep: bool) -> Coverage {
    #[cfg(test)]
    let _site = super::graph::ancestry_site("coverage");
    #[cfg(test)]
    let started = std::time::Instant::now();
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
    let (tops, records, bytes, chains, root) = coverage(graph, &covered, &stubs);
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
    let stub = CoverageStub::Known(if graph.stubs.is_empty() {
        None
    } else {
        covered_stub(graph, &covered, &stubs)
    });
    #[cfg(test)]
    graph.coverage_nanos.fetch_add(
        started.elapsed().as_nanos() as u64,
        std::sync::atomic::Ordering::Relaxed,
    );
    let coverage = Coverage {
        records,
        bytes,
        chains,
        root,
        tops: tops.clone(),
        seen,
        stub,
    };
    if keep && graph.stubs.is_empty() && stubs.is_empty() {
        keep_coverage(graph, node, &covered, &coverage.tops, &coverage);
    }
    coverage
}

/// Measures `node`'s own causal past from the last measured checkpoint of its
/// scope when that checkpoint lies in it; a full walk otherwise. The kept
/// covered set is closed under `walk_edges`, so stopping at its bits visits
/// only the delta, forks included.
fn measure_coverage_kept(graph: &Graph, node: NodeId) -> Coverage {
    if let Some((coverage, _)) = incremental_coverage(graph, node) {
        #[cfg(test)]
        if cross_check_incremental_coverage() {
            let oracle = measure_coverage(graph, node);
            assert_eq!(
                coverage.records, oracle.records,
                "incremental covered records for {node}"
            );
            assert_eq!(
                coverage.bytes, oracle.bytes,
                "incremental covered bytes for {node}"
            );
            assert_eq!(
                coverage.chains, oracle.chains,
                "incremental covered chains for {node}"
            );
            assert_eq!(
                coverage.root, oracle.root,
                "incremental covered root for {node}"
            );
            assert_eq!(coverage.seen, oracle.seen, "incremental seen for {node}");
            assert_eq!(coverage.stub, oracle.stub, "incremental stub for {node}");
        }
        return coverage;
    }
    measure_coverage_full(graph, node, true)
}

/// A dense set of record numbers, one bit each: a checkpoint's covered set.
#[derive(Clone, Debug, Default)]
pub(super) struct NodeBits {
    words: Vec<u64>,
}

impl NodeBits {
    fn contains(&self, node: NodeId) -> bool {
        self.words
            .get(node / 64)
            .is_some_and(|word| word & (1 << (node % 64)) != 0)
    }

    fn insert(&mut self, node: NodeId) {
        let word = node / 64;
        if self.words.len() <= word {
            self.words.resize(word + 1, 0);
        }
        self.words[word] |= 1 << (node % 64);
    }

    fn of(nodes: &BTreeSet<NodeId>) -> Self {
        let mut bits = Self::default();
        for node in nodes {
            bits.insert(*node);
        }
        bits
    }

    #[cfg(test)]
    pub(super) fn bytes(&self) -> usize {
        self.words.capacity() * std::mem::size_of::<u64>()
    }
}

/// The last checkpoint coverage measured in one scope: the covered set and
/// what a later checkpoint extending it adds to.
pub(super) struct KeptCoverage {
    pub(super) checkpoint: RoomOperationId,
    pub(super) covered: NodeBits,
    pub(super) tops: BTreeMap<ChainRef, u64>,
    pub(super) records: u64,
    pub(super) bytes: u64,
    pub(super) seen: Vec<RoomOperationId>,
}

/// The kept coverage of the checkpoint whose covered past `node` extends, and
/// the records `node`'s walk added: `None` when this graph holds a stub, no
/// measurement for the scope, or the kept checkpoint is not in `node`'s past.
fn incremental_coverage(graph: &Graph, node: NodeId) -> Option<(Coverage, BTreeSet<NodeId>)> {
    #[cfg(test)]
    let _site = super::graph::ancestry_site("coverage");
    if !graph.stubs.is_empty() {
        return None;
    }
    let record = &graph.nodes[node];
    if !matches!(record.action, Action::GovernanceCheckpoint(_)) {
        return None;
    }
    #[cfg(test)]
    let started = std::time::Instant::now();
    let scope = record.body().scope.channel_id;
    let mut kept_map = graph
        .kept_coverage
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    let kept = kept_map.get_mut(&scope)?;
    let checkpoint = graph.get(kept.checkpoint)?;
    if !graph.nodes[checkpoint].is_present() {
        return None;
    }
    let mut delta = BTreeSet::new();
    let mut reached = false;
    let mut stack: Vec<NodeId> = graph.walk_edges(node).collect();
    while let Some(current) = stack.pop() {
        if current == checkpoint {
            reached = true;
            delta.insert(current);
            continue;
        }
        if kept.covered.contains(current) {
            continue;
        }
        if !delta.insert(current) {
            continue;
        }
        stack.extend(graph.walk_edges(current));
    }
    if !reached {
        return None;
    }
    let body_scope = record.body().scope;
    let mut tops = kept.tops.clone();
    let mut bytes = kept.bytes;
    let mut seen = kept.seen.clone();
    seen.push(kept.checkpoint);
    for current in &delta {
        let member = &graph.nodes[*current];
        let top = tops
            .entry(graph.chains[member.chain].chain_ref)
            .or_default();
        *top = (*top).max(member.seq());
        let length = member.body().operation_body.as_slice().len();
        bytes = bytes.saturating_add(u64::try_from(length).unwrap_or(u64::MAX));
        if matches!(member.action, Action::GovernanceCheckpoint(_))
            && member.body().scope == body_scope
        {
            seen.push(member.id());
        }
    }
    seen.sort_unstable();
    seen.dedup();
    let records = kept.records.saturating_add(delta.len() as u64);
    let (chains, root) = covered_commit(&tops);
    let coverage = Coverage {
        records,
        bytes,
        chains,
        root,
        tops: tops.clone(),
        seen: Some(seen.clone()),
        stub: CoverageStub::Known(None),
    };
    #[cfg(test)]
    let frontier_started = std::time::Instant::now();
    extend_checkpoint_frontier(graph, node, checkpoint, &delta);
    #[cfg(test)]
    graph.incremental_frontier_nanos.fetch_add(
        frontier_started.elapsed().as_nanos() as u64,
        std::sync::atomic::Ordering::Relaxed,
    );
    #[cfg(test)]
    {
        use std::sync::atomic::Ordering::Relaxed;
        graph.incremental_coverage_walks.fetch_add(1, Relaxed);
        graph
            .incremental_coverage_visits
            .fetch_add(delta.len() as u64, Relaxed);
        graph
            .incremental_coverage_nanos
            .fetch_add(started.elapsed().as_nanos() as u64, Relaxed);
    }
    for current in &delta {
        kept.covered.insert(*current);
    }
    kept.tops = tops;
    kept.records = records;
    kept.bytes = bytes;
    kept.seen = seen;
    kept.checkpoint = record.id();
    Some((coverage, delta))
}

/// Builds `node`'s checkpoint frontier from the kept checkpoint's derived
/// frontier and the delta: a maximum stays unless a delta record (or the
/// kept checkpoint) names it as its previous operation, and every delta
/// record is a maximum unless another delta names it so. A kept frontier
/// not derived yet, or trimmed, is derived first; falls back to deriving the
/// whole past when the kept frontier was restored, or the graph holds a stub.
fn extend_checkpoint_frontier(
    graph: &Graph,
    node: NodeId,
    checkpoint: NodeId,
    delta: &BTreeSet<NodeId>,
) {
    if graph.nodes[node].checkpoint_frontier.get().is_some() {
        return;
    }
    // The kept checkpoint's own frontier, derived now if no check of its
    // roots has derived it yet (ADR 0068: those run after the batch judges).
    let kept = (!graph.nodes[checkpoint].restored_checkpoint_frontier)
        .then(|| graph.checkpoint_frontier(checkpoint))
        .filter(|kept| kept.stubbed.is_empty() && kept.partial_of.is_none());
    let Some(kept) = kept else {
        let _ = graph.checkpoint_frontier(node);
        return;
    };
    let shadowed: BTreeSet<RoomOperationId> = delta
        .iter()
        .filter_map(|member| graph.nodes[*member].body().previous_operation_id)
        .collect();
    let mut maxima: BTreeMap<usize, Vec<NodeId>> = BTreeMap::new();
    for (chain, nodes) in &kept.maxima {
        let kept: Vec<NodeId> = nodes
            .iter()
            .copied()
            .filter(|member| !shadowed.contains(&graph.nodes[*member].id()))
            .collect();
        if !kept.is_empty() {
            maxima.insert(*chain, kept);
        }
    }
    for member in delta {
        let record = &graph.nodes[*member];
        if !shadowed.contains(&record.id()) {
            maxima.entry(record.chain).or_default().push(*member);
        }
    }
    let mut public: BTreeMap<hub_core::ids::ChainRef, Vec<RoomOperationId>> = BTreeMap::new();
    for (chain, nodes) in &mut maxima {
        nodes.sort_unstable_by_key(|member| graph.nodes[*member].id());
        public.insert(
            graph.chains[*chain].chain_ref,
            nodes
                .iter()
                .map(|member| graph.nodes[*member].id())
                .collect(),
        );
    }
    let derived = Derived {
        public: Frontier::from_chains(public),
        maxima,
        stubbed: BTreeMap::new(),
        partial_of: None,
        incomplete: false,
    };
    #[cfg(test)]
    if cross_check_incremental_frontiers() {
        let fresh = graph.derive_frontier(node);
        assert_eq!(
            derived.public, fresh.public,
            "an extended checkpoint frontier differs for {node}"
        );
        assert_eq!(
            graph.frontier_tops(&derived),
            graph.frontier_tops(&fresh),
            "an extended checkpoint frontier's tops differ for {node}"
        );
    }
    if graph.nodes[node].checkpoint_frontier.set(derived).is_ok() {
        graph
            .checkpoint_frontiers_derived
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        graph
            .checkpoint_frontier_index
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .insert(node);
        #[cfg(test)]
        graph
            .incremental_frontier_extensions
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Keeps a full walk's covered set as its scope's last coverage, unless the
/// scope's kept coverage already holds more records: a flood's or an old
/// checkpoint's walk must not cost the next honest checkpoint its shorter
/// delta.
fn keep_coverage(
    graph: &Graph,
    node: NodeId,
    covered: &BTreeSet<NodeId>,
    tops: &BTreeMap<ChainRef, u64>,
    coverage: &Coverage,
) {
    let scope = graph.nodes[node].body().scope.channel_id;
    let mut kept = graph
        .kept_coverage
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    if kept
        .get(&scope)
        .is_some_and(|existing| existing.records >= coverage.records)
    {
        return;
    }
    kept.insert(
        scope,
        KeptCoverage {
            checkpoint: graph.nodes[node].id(),
            covered: NodeBits::of(covered),
            tops: tops.clone(),
            records: coverage.records,
            bytes: coverage.bytes,
            seen: coverage.seen.clone().unwrap_or_default(),
        },
    );
}

/// Measures `node`'s own causal past, taking a restored boundary's counts
/// when this device verified it before; kept once measured.
pub(super) fn coverage_of(
    graph: &Graph,
    node: NodeId,
    action: &RoomGovernanceCheckpointAction,
) -> Coverage {
    #[cfg(test)]
    let _site = super::graph::ancestry_site("coverage");
    if let Some(coverage) = graph.nodes[node].coverage.get() {
        return coverage.clone();
    }
    let coverage = if restored_boundary_matches(graph, node, action) {
        let digest = graph.nodes[node]
            .digest
            .get()
            .expect("verified restored boundary");
        let tops = graph
            .frontier_tops(graph.checkpoint_frontier(node))
            .into_iter()
            .map(|(chain, (seq, _))| (graph.chains[chain].chain_ref, seq))
            .collect();
        Coverage {
            records: digest.covered_records,
            bytes: digest.covered_bytes,
            chains: digest.covered_chains,
            root: digest.covered_root,
            tops,
            seen: None,
            stub: CoverageStub::Unknown,
        }
    } else {
        measure_coverage_kept(graph, node)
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

/// The `GOVERNANCE_RULES_VERSION` this build writes and judges checkpoints by.
pub(super) fn rules_version() -> u16 {
    #[cfg(test)]
    if let Some(trial) = TRIAL_RULES_VERSION.with(std::cell::Cell::get) {
        return trial;
    }
    hub_core::room_scoped_control::GOVERNANCE_RULES_VERSION
}

#[cfg(test)]
thread_local! {
    static TRIAL_RULES_VERSION: std::cell::Cell<Option<u16>> = const { std::cell::Cell::new(None) };
}

/// Test-only: runs `run` as a build of checkpoint version `version` would.
#[cfg(test)]
pub(crate) fn with_rules_version<T>(version: u16, run: impl FnOnce() -> T) -> T {
    TRIAL_RULES_VERSION.with(|trial| trial.set(Some(version)));
    let result = run();
    TRIAL_RULES_VERSION.with(|trial| trial.set(None));
    result
}

/// The record and byte coverage base over `checkpoints` that a checkpoint of
/// `author`'s account must lie a due number above: the greatest over those
/// its account wrote, whatever their verdict (ADR 0068). Another member's
/// checkpoint raises no base: its effect says nothing about its roots. Nor
/// does a record this build cannot apply whose header only names the
/// checkpoint subject: it is no checkpoint.
pub(super) fn own_base(
    graph: &Graph,
    checkpoints: impl IntoIterator<Item = NodeId>,
    author: AccountId,
) -> (u64, u64) {
    let mut own = (0, 0);
    for node in checkpoints {
        let record = &graph.nodes[node];
        if record.author() == author && matches!(record.action, Action::GovernanceCheckpoint(_)) {
            let counts = covered_counts(graph, node);
            own = (own.0.max(counts.0), own.1.max(counts.1));
        }
    }
    own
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
    let coverage = measure_coverage_kept(graph, node);
    let counts = (coverage.records, coverage.bytes);
    let _ = graph.nodes[node].coverage.set(coverage);
    counts
}

/// How long a digest evaluator kept for the next checkpoint of its scope may
/// go unused before it is dropped.
pub(super) const KEPT_DIGEST_IDLE_MS: u64 = 60_000;

/// How many checkpoint digests a graph keeps by covered root.
const CHECKPOINT_DIGEST_CACHE: usize = 16;

/// The one nested evaluator the last digest left for the next checkpoint of
/// its scope to extend (P-SPACE-CHECKPOINTS N6): one copy of the covered
/// governance, extended in place instead of replayed. Keyed by the checkpoint
/// it was built for, so a later checkpoint that had seen it covers all of it.
pub(super) struct KeptDigest {
    pub(super) checkpoint: RoomOperationId,
    pub(super) scope: RoomScopeIdBody,
    /// The covered chains' tops of the checkpoint it was built for: what a
    /// checkpoint that had not seen it must cover at least to extend it.
    pub(super) tops: BTreeMap<ChainRef, u64>,
    pub(super) evaluator: GovernanceEvaluator,
    /// The evaluator clock at its last digest; only decides when it is freed.
    pub(super) last_used_ms: u64,
}

/// Whether `coverage`'s root names exactly one covered set, so a digest
/// kept by it may answer for another checkpoint (opus-governance HIGH). The
/// root commits each chain's highest covered sequence only: on a linear
/// chain that is the whole prefix below it, but two branches of a forked
/// chain share it, and a digest of one branch must never answer for the
/// other. A chain once forked stays forked, so a digest kept while every
/// covered chain was linear was made for this very set.
fn root_names_one_set(graph: &Graph, coverage: &Coverage) -> bool {
    coverage.tops.keys().all(|chain| !graph.chain_forked(chain))
}

/// One already-made digest for `coverage`'s root and `previous`, if the
/// graph holds one and the root names one covered set.
fn cached_digest(
    graph: &Graph,
    coverage: &Coverage,
    previous: Option<RoomOperationId>,
) -> Option<CheckpointDigest> {
    if !root_names_one_set(graph, coverage) {
        return None;
    }
    let root = coverage.root;
    let cache = graph
        .checkpoint_digests
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    cache
        .iter()
        .find(|(covered_root, cached_previous, _)| {
            *covered_root == root && *cached_previous == previous
        })
        .map(|(_, _, digest)| digest.clone())
}

/// Keeps `digest` by its covered root and previous checkpoint, the most recent
/// first, when the root names one covered set.
fn cache_digest(
    graph: &Graph,
    coverage: &Coverage,
    previous: Option<RoomOperationId>,
    digest: &CheckpointDigest,
) {
    if !root_names_one_set(graph, coverage) {
        return;
    }
    let root = coverage.root;
    let mut cache = graph
        .checkpoint_digests
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    cache.push_front((root, previous, digest.clone()));
    cache.truncate(CHECKPOINT_DIGEST_CACHE);
}

/// The digest from the live state tracker when this checkpoint covers every
/// present record of its scope, no record is future-dated or deferred, and no
/// stub stands in for history: the normal live case, where the live state is
/// the covered state. `None` leaves the nested replay or kept evaluator to
/// answer. `measured` says the coverage came from a walk over this graph, not
/// from a restored boundary.
#[expect(
    clippy::too_many_arguments,
    reason = "The live digest binds coverage, its roots and the previous checkpoint the stub delta subtracts."
)]
fn digest_from_live(
    graph: &Graph,
    scope: RoomScopeIdBody,
    checkpoint_present: bool,
    measured: bool,
    coverage: &Coverage,
    roots: &[NodeId],
    previous: Option<RoomOperationId>,
    _covered: impl FnOnce() -> (BTreeSet<NodeId>, BTreeSet<RoomOperationId>),
) -> Option<CheckpointDigest> {
    #[cfg(test)]
    if !live_digest_fast_path() {
        return None;
    }
    if graph.nested || !graph.live_state_ready || !graph.stubs.is_empty() || !measured {
        return None;
    }
    // A channel checkpoint's rows read the Space's records (a role deletion,
    // a kick of a granter), while its replay judges only the Space records
    // its covered channel records name. Take the live state only when the
    // channel heads' anchors name every present Space head; otherwise a peer
    // replaying the checkpoint would judge an older Space.
    if scope.channel_id.is_some() && !graph.space_anchor_covers_present(roots.iter().copied()) {
        return None;
    }
    let state = graph.live_state.as_ref()?;
    // Only the checkpoint itself may have become present since the snapshot;
    // any other added or removed record makes the live state a different set.
    let present_delta = if checkpoint_present { 1 } else { 0 };
    if graph.present_revision != graph.live_state_revision.wrapping_add(present_delta) {
        return None;
    }
    let (present, _) = graph
        .totals
        .get(&scope.channel_id)
        .copied()
        .unwrap_or_default();
    let covered_records = coverage.records.checked_add(present_delta)?;
    if covered_records != present {
        return None;
    }
    let digest = digest_from_state(graph, graph, scope, coverage, state, previous);
    #[cfg(test)]
    {
        use std::sync::atomic::Ordering::Relaxed;
        graph.live_digest_uses.fetch_add(1, Relaxed);
        if cross_check_live_digests() {
            let (covered, covered_stubs) = _covered();
            let fresh = digest_fresh(graph, scope, &covered, &covered_stubs, previous);
            assert_eq!(digest, fresh, "the live digest differs from a fresh replay");
        }
    }
    Some(digest)
}

/// Whether `graph` holds a GROUP Space genesis: the stub eligibility of a
/// join policy differs there.
fn graph_is_group(graph: &Graph) -> bool {
    graph.nodes.iter().any(|record| {
        matches!(
            &record.action,
            Action::SpaceCreated(created)
                if created.genesis.space_kind
                    == hub_core::room_scoped_control::SpaceKind::GROUP
        )
    })
}

/// A checkpoint's digest from the cheapest source that has it: one already
/// made for its covered root, the live state, the kept evaluator extended,
/// else a replay from scratch, kept for its successors. Only the replay
/// spends the replay credit, its covered records; `None`, before any work,
/// when the credit does not cover it. Once a digest is made, the stub delta
/// the record commits is kept too, with the unpruned set its successor's
/// delta weighs.
fn digest_of_checkpoint(
    graph: &Graph,
    node: NodeId,
    coverage: &Coverage,
    now_ms: u64,
) -> Option<CheckpointDigest> {
    let previous = match &graph.nodes[node].action {
        Action::GovernanceCheckpoint(checkpoint) => checkpoint.previous,
        _ => None,
    };
    let scope = graph.nodes[node].body().scope;
    let keep_stub_delta = || {
        graph.nodes[node].stub_delta.get_or_init(|| {
            let (entries, open) = stubs(graph, scope, graph_is_group(graph), coverage, previous);
            let _ = graph.nodes[node].stub_open.set(open);
            entries
        });
    };
    if let Some(digest) = cached_digest(graph, coverage, previous) {
        keep_stub_delta();
        return Some(digest);
    }
    let roots: Vec<NodeId> = graph.nodes[node]
        .parents()
        .into_iter()
        .filter_map(|parent| graph.get(parent))
        .filter(|parent| graph.nodes[*parent].body().scope == scope)
        .collect();
    if let Some(digest) = digest_from_live(
        graph,
        scope,
        true,
        coverage.seen.is_some(),
        coverage,
        &roots,
        previous,
        || covered_with_stubs(graph, &[node], false),
    ) {
        keep_stub_delta();
        cache_digest(graph, coverage, previous, &digest);
        return Some(digest);
    }
    if let Some(digest) = extend_digest(graph, node, coverage, now_ms, previous) {
        keep_stub_delta();
        cache_digest(graph, coverage, previous, &digest);
        return Some(digest);
    }
    if !take_replay_credit(graph, coverage.records) {
        return None;
    }
    keep_stub_delta();
    #[cfg(test)]
    graph
        .digest_fresh_builds
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let (covered, covered_stubs) = covered_with_stubs(graph, &[node], false);
    #[cfg(test)]
    graph.digest_replayed_records.fetch_add(
        (covered.len() as u64).saturating_add(covered_stubs.len() as u64),
        std::sync::atomic::Ordering::Relaxed,
    );
    let (evaluator, digest, report) =
        replay(graph, scope, &covered, &covered_stubs, coverage, previous);
    // A capped replay left records deferred: its state is not the checkpoint's
    // past, so do not keep it for a later extension.
    if report.capped == 0 {
        keep_digest(graph, node, coverage, now_ms, evaluator);
    }
    cache_digest(graph, coverage, previous, &digest);
    Some(digest)
}

/// Extends the kept evaluator when the new checkpoint covers all it holds
/// and the scopes agree, inserting only the records it lacks; `None` when it
/// must be replayed instead.
fn extend_digest(
    graph: &Graph,
    node: NodeId,
    coverage: &Coverage,
    now_ms: u64,
    previous: Option<RoomOperationId>,
) -> Option<CheckpointDigest> {
    // A nested replay has no future checkpoints and judges no stored digest.
    if graph.nested {
        return None;
    }
    let seen = coverage.seen.as_ref()?;
    let scope = graph.nodes[node].body().scope;
    let mut guard = graph
        .last_digest
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    let kept = guard.as_deref_mut()?;
    // The new checkpoint covers all the kept evaluator holds when it had seen
    // the checkpoint that evaluator was built for, or when every chain the
    // kept one covers is linear and covered here at least as high (ADR
    // 0068): a concurrent checkpoint over a later frontier extends it too.
    let contains = seen.binary_search(&kept.checkpoint).is_ok()
        || kept.tops.iter().all(|(chain, top)| {
            !graph.chain_forked(chain) && coverage.tops.get(chain).is_some_and(|own| own >= top)
        });
    if kept.scope != scope || !contains {
        return None;
    }
    let added = extension_records(graph, kept, node)?;
    #[cfg(test)]
    let nested_before = kept
        .evaluator
        .graph
        .coverage_nanos
        .load(std::sync::atomic::Ordering::Relaxed);
    #[cfg(test)]
    let insert_started = std::time::Instant::now();
    kept.evaluator
        .seed(frontier_seeds(graph, added.iter()), BTreeMap::new());
    let report = kept.evaluator.insert(
        added
            .iter()
            .map(|node| governance_input(graph, *node))
            .collect(),
    );
    #[cfg(test)]
    {
        use std::sync::atomic::Ordering::Relaxed;
        graph
            .digest_extension_insert_nanos
            .fetch_add(insert_started.elapsed().as_nanos() as u64, Relaxed);
        graph.digest_nested_coverage_nanos.fetch_add(
            kept.evaluator
                .graph
                .coverage_nanos
                .load(Relaxed)
                .saturating_sub(nested_before),
            Relaxed,
        );
    }
    // A fresh replay defers nothing here; keep both paths capped or neither.
    // An extension that capped is not the new checkpoint's past, so drop it
    // and let the caller replay fresh.
    if report.capped != 0 {
        *guard = None;
        return None;
    }
    kept.checkpoint = graph.nodes[node].id();
    kept.tops.clone_from(&coverage.tops);
    kept.last_used_ms = now_ms;
    let digest = digest_of_evaluator(graph, &mut kept.evaluator, scope, coverage, previous);
    #[cfg(test)]
    {
        use std::sync::atomic::Ordering::Relaxed;
        graph.digest_extensions.fetch_add(1, Relaxed);
        graph
            .digest_extended_records
            .fetch_add(added.len() as u64, Relaxed);
        if cross_check_extended_digests() {
            let (covered, covered_stubs) = covered_with_stubs(graph, &[node], false);
            let fresh = digest_fresh(graph, scope, &covered, &covered_stubs, previous);
            assert_eq!(
                digest, fresh,
                "an extended digest differs from a fresh replay for {node}"
            );
        }
    }
    Some(digest)
}

/// The records to insert into the kept evaluator for `node`'s digest: the
/// walk from its same-scope edges through parents and named records of any
/// scope, stopping at every record the kept evaluator already holds. The kept
/// set is closed under those edges, so only new records are visited. `None`
/// when the walk meets a stub, which only a fresh replay resolves.
fn extension_records(graph: &Graph, kept: &KeptDigest, node: NodeId) -> Option<BTreeSet<NodeId>> {
    let mut added = BTreeSet::new();
    let mut stack: Vec<NodeId> = graph.walk_edges(node).collect();
    while let Some(current) = stack.pop() {
        if kept
            .evaluator
            .graph
            .get(graph.nodes[current].id())
            .is_some()
        {
            continue;
        }
        if !added.insert(current) {
            continue;
        }
        let record = &graph.nodes[current];
        let mut named = record.parents();
        named.extend(record.named());
        for id in named {
            if let Some(next) = graph.get(id) {
                stack.push(next);
            } else if graph.stubs.contains_key(&id) {
                return None;
            }
        }
    }
    Some(added)
}

/// Replays a digest from scratch, the fallback and the oracle, with the
/// evaluator it built.
fn replay(
    graph: &Graph,
    scope: RoomScopeIdBody,
    covered: &BTreeSet<NodeId>,
    covered_stubs: &BTreeSet<RoomOperationId>,
    coverage: &Coverage,
    previous: Option<RoomOperationId>,
) -> (GovernanceEvaluator, CheckpointDigest, InsertReport) {
    let (mut evaluator, report) = replay_evaluator(graph, scope, covered, covered_stubs);
    let digest = digest_of_evaluator(graph, &mut evaluator, scope, coverage, previous);
    (evaluator, digest, report)
}

/// The nested evaluator of `covered` and everything it rests on in any
/// scope, with the original evidence the digest transfers.
fn replay_evaluator(
    graph: &Graph,
    scope: RoomScopeIdBody,
    covered: &BTreeSet<NodeId>,
    covered_stubs: &BTreeSet<RoomOperationId>,
) -> (GovernanceEvaluator, InsertReport) {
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
    evaluator.seed(frontier_seeds(graph, judged.iter()), BTreeMap::new());
    #[cfg(test)]
    let nested_before = evaluator
        .graph
        .coverage_nanos
        .load(std::sync::atomic::Ordering::Relaxed);
    #[cfg(test)]
    let insert_started = std::time::Instant::now();
    let report = evaluator.insert(
        judged
            .iter()
            .map(|node| governance_input(graph, *node))
            .collect(),
    );
    #[cfg(test)]
    {
        use std::sync::atomic::Ordering::Relaxed;
        graph
            .digest_replay_insert_nanos
            .fetch_add(insert_started.elapsed().as_nanos() as u64, Relaxed);
        graph.digest_nested_coverage_nanos.fetch_add(
            evaluator
                .graph
                .coverage_nanos
                .load(Relaxed)
                .saturating_sub(nested_before),
            Relaxed,
        );
    }
    (evaluator, report)
}

/// The frontiers `nodes` already hold, by id, to seed a nested evaluator.
fn frontier_seeds<'a>(
    graph: &'a Graph,
    nodes: impl IntoIterator<Item = &'a NodeId>,
) -> BTreeMap<RoomOperationId, Frontier> {
    nodes
        .into_iter()
        .filter_map(|node| {
            let record = &graph.nodes[*node];
            let frontier = record
                .frontier
                .as_ref()
                .or_else(|| record.checkpoint_frontier.get())?;
            Some((record.id(), frontier.public.clone()))
        })
        .collect()
}

/// One record of the outer graph as a nested evaluator takes it.
fn governance_input(graph: &Graph, node: NodeId) -> GovernanceInput {
    let record = &graph.nodes[node];
    GovernanceInput {
        operation: Arc::clone(&record.operation),
        header: record.header.clone(),
    }
}

/// Keeps `evaluator` for the next checkpoint of `scope` to extend,
/// remembering when this digest last used it.
fn keep_digest(
    graph: &Graph,
    node: NodeId,
    coverage: &Coverage,
    now_ms: u64,
    evaluator: GovernanceEvaluator,
) {
    let record = &graph.nodes[node];
    *graph
        .last_digest
        .lock()
        .unwrap_or_else(|poison| poison.into_inner()) = Some(Box::new(KeptDigest {
        checkpoint: record.id(),
        scope: record.body().scope,
        tops: coverage.tops.clone(),
        evaluator,
        last_used_ms: now_ms,
    }));
}

/// A digest replayed from scratch, without keeping its evaluator: the
/// fallback and the test oracle.
fn digest_fresh(
    graph: &Graph,
    scope: RoomScopeIdBody,
    covered: &BTreeSet<NodeId>,
    covered_stubs: &BTreeSet<RoomOperationId>,
    previous: Option<RoomOperationId>,
) -> CheckpointDigest {
    let (tops, records, bytes, chains, root) = coverage(graph, covered, covered_stubs);
    let coverage = Coverage {
        records,
        bytes,
        chains,
        root,
        tops,
        seen: None,
        stub: CoverageStub::Unknown,
    };
    replay(graph, scope, covered, covered_stubs, &coverage, previous).1
}

/// The digest of a nested evaluator's state, through `current_state`.
fn digest_of_evaluator(
    graph: &Graph,
    evaluator: &mut GovernanceEvaluator,
    scope: RoomScopeIdBody,
    coverage: &Coverage,
    previous: Option<RoomOperationId>,
) -> CheckpointDigest {
    #[cfg(test)]
    let started = std::time::Instant::now();
    let state = evaluator.current_state();
    #[cfg(test)]
    graph.digest_current_state_nanos.fetch_add(
        started.elapsed().as_nanos() as u64,
        std::sync::atomic::Ordering::Relaxed,
    );
    // The stubs are weighed on the outer graph, which keeps each previous
    // checkpoint's unpruned set: the nested one judges no checkpoint digest
    // and would weigh the whole covered history again (round 8, W1b).
    digest_from_state(graph, graph, scope, coverage, &state, previous)
}

/// The digest of an evaluator's `state`, its stubs weighed on `stub_graph`
/// (the oracle passes the nested replay's graph), with the counters on
/// `graph`.
fn digest_from_state(
    stub_graph: &Graph,
    graph: &Graph,
    scope: RoomScopeIdBody,
    coverage: &Coverage,
    state: &super::GovernanceState,
    previous: Option<RoomOperationId>,
) -> CheckpointDigest {
    #[cfg(not(test))]
    let _ = graph;
    #[cfg(test)]
    let rows_started = std::time::Instant::now();
    // A Space's rows are committed as its state's tracker kept them, one
    // key at a time (round 11); a channel's are committed whole.
    let channel_entries = scope
        .channel_id
        .map(|channel_id| state.channel_checkpoint_entries(channel_id));
    #[cfg(test)]
    graph.digest_row_encode_nanos.fetch_add(
        rows_started.elapsed().as_nanos() as u64,
        std::sync::atomic::Ordering::Relaxed,
    );
    #[cfg(test)]
    let stubs_started = std::time::Instant::now();
    let group = state.space_kind() == Some(hub_core::room_scoped_control::SpaceKind::GROUP);
    let (stub_entries, _) = stubs(stub_graph, scope, group, coverage, previous);
    #[cfg(test)]
    graph.digest_stubs_nanos.fetch_add(
        stubs_started.elapsed().as_nanos() as u64,
        std::sync::atomic::Ordering::Relaxed,
    );

    #[cfg(test)]
    let state_commit_started = std::time::Instant::now();
    let (state_rows, state_root) = match channel_entries {
        Some(entries) => commit(CheckpointList::State, entries),
        None => state.space_rows_commitment(),
    };
    #[cfg(test)]
    graph.digest_state_commit_nanos.fetch_add(
        state_commit_started.elapsed().as_nanos() as u64,
        std::sync::atomic::Ordering::Relaxed,
    );
    #[cfg(test)]
    let stub_commit_started = std::time::Instant::now();
    let (stub_count, stub_root) = commit(CheckpointList::Stubs, stub_entries);
    #[cfg(test)]
    graph.digest_stub_commit_nanos.fetch_add(
        stub_commit_started.elapsed().as_nanos() as u64,
        std::sync::atomic::Ordering::Relaxed,
    );
    CheckpointDigest {
        covered_records: coverage.records,
        covered_bytes: coverage.bytes,
        covered_chains: coverage.chains,
        covered_root: coverage.root,
        state_rows,
        state_root,
        stub_count,
        stub_root,
    }
}

#[cfg(test)]
thread_local! {
    /// Test-only: every extended digest is also replayed from scratch and
    /// compared, so every checkpoint test is an oracle. On by default; the
    /// scale measurement turns it off.
    static CROSS_CHECK_EXTENDED_DIGESTS: std::cell::Cell<bool> =
        const { std::cell::Cell::new(true) };
    /// Test-only: every unresolved-stub answer read from a kept `Coverage` is
    /// also walked again and compared. On by default; the scale measurement
    /// turns it off.
    static CROSS_CHECK_UNRESOLVED_STUBS: std::cell::Cell<bool> =
        const { std::cell::Cell::new(true) };
    /// Test-only: every coverage measured incrementally is also measured by
    /// the full walk and compared field by field. On by default; the scale
    /// measurement turns it off.
    static CROSS_CHECK_INCREMENTAL_COVERAGE: std::cell::Cell<bool> =
        const { std::cell::Cell::new(true) };
    /// Test-only: every checkpoint frontier extended from a kept one is also
    /// derived from scratch and compared. On by default; the scale
    /// measurement turns it off.
    static CROSS_CHECK_INCREMENTAL_FRONTIERS: std::cell::Cell<bool> =
        const { std::cell::Cell::new(true) };
    /// Test-only: every stub delta is also computed as the old cumulative list
    /// at this checkpoint less the cumulative list at its previous one, and
    /// compared. On by default; the scale measurement turns it off.
    static CROSS_CHECK_STUB_DELTA: std::cell::Cell<bool> =
        const { std::cell::Cell::new(true) };
    /// Test-only: every digest taken from the live state is also replayed from
    /// scratch and compared. On by default; the scale measurement turns it off.
    static CROSS_CHECK_LIVE_DIGESTS: std::cell::Cell<bool> =
        const { std::cell::Cell::new(true) };
    /// Test-only: the live-state digest fast path itself, so the measurement
    /// can take its before numbers from the same build.
    static LIVE_DIGEST_FAST_PATH: std::cell::Cell<bool> =
        const { std::cell::Cell::new(true) };
}

#[cfg(test)]
fn cross_check_extended_digests() -> bool {
    CROSS_CHECK_EXTENDED_DIGESTS.with(std::cell::Cell::get)
}

#[cfg(test)]
fn cross_check_unresolved_stubs() -> bool {
    CROSS_CHECK_UNRESOLVED_STUBS.with(std::cell::Cell::get)
}

#[cfg(test)]
fn cross_check_incremental_coverage() -> bool {
    CROSS_CHECK_INCREMENTAL_COVERAGE.with(std::cell::Cell::get)
}

#[cfg(test)]
pub(super) fn cross_check_incremental_frontiers() -> bool {
    CROSS_CHECK_INCREMENTAL_FRONTIERS.with(std::cell::Cell::get)
}

#[cfg(test)]
fn cross_check_stub_delta() -> bool {
    CROSS_CHECK_STUB_DELTA.with(std::cell::Cell::get)
}

#[cfg(test)]
pub(super) fn cross_check_live_digests() -> bool {
    CROSS_CHECK_LIVE_DIGESTS.with(std::cell::Cell::get)
}

#[cfg(test)]
fn live_digest_fast_path() -> bool {
    LIVE_DIGEST_FAST_PATH.with(std::cell::Cell::get)
}

#[cfg(test)]
thread_local! {
    /// Test-only: every kept Space row set is compared with the whole
    /// state's rows committed afresh (round 11). On by default; the growth
    /// measurements turn it off.
    static CROSS_CHECK_SPACE_ROWS: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

/// Test-only: whether the kept Space rows are compared with the whole set.
#[cfg(test)]
pub(super) fn cross_check_space_rows() -> bool {
    CROSS_CHECK_SPACE_ROWS.with(std::cell::Cell::get)
}

/// Test-only guard that restores the Space-row cross-check on drop.
#[cfg(test)]
pub(crate) struct SpaceRowsCrossCheckGuard(bool);

#[cfg(test)]
impl Drop for SpaceRowsCrossCheckGuard {
    fn drop(&mut self) {
        CROSS_CHECK_SPACE_ROWS.with(|flag| flag.set(self.0));
    }
}

/// Test-only: turns the Space-row cross-check off while the guard lives.
#[cfg(test)]
pub(crate) fn without_space_rows_cross_check() -> SpaceRowsCrossCheckGuard {
    CROSS_CHECK_SPACE_ROWS.with(|flag| SpaceRowsCrossCheckGuard(flag.replace(false)))
}

/// Test-only guard that restores the extended-digest cross-check on drop.
#[cfg(test)]
pub(crate) struct DigestCrossCheckGuard(bool);

#[cfg(test)]
impl Drop for DigestCrossCheckGuard {
    fn drop(&mut self) {
        CROSS_CHECK_EXTENDED_DIGESTS.with(|flag| flag.set(self.0));
    }
}

/// Test-only: turns the extended-digest cross-check off while the guard
/// lives.
#[cfg(test)]
pub(crate) fn without_digest_cross_check() -> DigestCrossCheckGuard {
    CROSS_CHECK_EXTENDED_DIGESTS.with(|flag| DigestCrossCheckGuard(flag.replace(false)))
}

/// Test-only guard that restores the unresolved-stub cross-check on drop.
#[cfg(test)]
pub(crate) struct StubCrossCheckGuard(bool);

#[cfg(test)]
impl Drop for StubCrossCheckGuard {
    fn drop(&mut self) {
        CROSS_CHECK_UNRESOLVED_STUBS.with(|flag| flag.set(self.0));
    }
}

/// Test-only: turns the unresolved-stub cross-check off while the guard
/// lives.
#[cfg(test)]
pub(crate) fn without_stub_cross_check() -> StubCrossCheckGuard {
    CROSS_CHECK_UNRESOLVED_STUBS.with(|flag| StubCrossCheckGuard(flag.replace(false)))
}

/// Test-only guard that restores the incremental-coverage cross-check on drop.
#[cfg(test)]
pub(crate) struct CoverageCrossCheckGuard(bool);

#[cfg(test)]
impl Drop for CoverageCrossCheckGuard {
    fn drop(&mut self) {
        CROSS_CHECK_INCREMENTAL_COVERAGE.with(|flag| flag.set(self.0));
    }
}

/// Test-only: turns the incremental-coverage cross-check off while the guard
/// lives.
#[cfg(test)]
pub(crate) fn without_coverage_cross_check() -> CoverageCrossCheckGuard {
    CROSS_CHECK_INCREMENTAL_COVERAGE.with(|flag| CoverageCrossCheckGuard(flag.replace(false)))
}

/// Test-only guard that restores the incremental-frontier cross-check on
/// drop.
#[cfg(test)]
pub(crate) struct FrontierCrossCheckGuard(bool);

#[cfg(test)]
impl Drop for FrontierCrossCheckGuard {
    fn drop(&mut self) {
        CROSS_CHECK_INCREMENTAL_FRONTIERS.with(|flag| flag.set(self.0));
    }
}

/// Test-only: turns the incremental-frontier cross-check off while the guard
/// lives.
#[cfg(test)]
pub(crate) fn without_frontier_cross_check() -> FrontierCrossCheckGuard {
    CROSS_CHECK_INCREMENTAL_FRONTIERS.with(|flag| FrontierCrossCheckGuard(flag.replace(false)))
}

/// Test-only guard that restores the stub-delta cross-check on drop.
#[cfg(test)]
pub(crate) struct StubDeltaCrossCheckGuard(bool);

#[cfg(test)]
impl Drop for StubDeltaCrossCheckGuard {
    fn drop(&mut self) {
        CROSS_CHECK_STUB_DELTA.with(|flag| flag.set(self.0));
    }
}

/// Test-only: turns the stub-delta cross-check off while the guard lives.
#[cfg(test)]
pub(crate) fn without_stub_delta_cross_check() -> StubDeltaCrossCheckGuard {
    CROSS_CHECK_STUB_DELTA.with(|flag| StubDeltaCrossCheckGuard(flag.replace(false)))
}

/// Test-only guard that restores the live-digest cross-check on drop.
#[cfg(test)]
pub(crate) struct LiveDigestCrossCheckGuard(bool);

#[cfg(test)]
impl Drop for LiveDigestCrossCheckGuard {
    fn drop(&mut self) {
        CROSS_CHECK_LIVE_DIGESTS.with(|flag| flag.set(self.0));
    }
}

/// Test-only: turns the live-digest cross-check off while the guard lives.
#[cfg(test)]
pub(crate) fn without_live_digest_cross_check() -> LiveDigestCrossCheckGuard {
    CROSS_CHECK_LIVE_DIGESTS.with(|flag| LiveDigestCrossCheckGuard(flag.replace(false)))
}

/// Test-only guard that restores the live-digest fast path on drop.
#[cfg(test)]
pub(crate) struct LiveDigestFastPathGuard(bool);

#[cfg(test)]
impl Drop for LiveDigestFastPathGuard {
    fn drop(&mut self) {
        LIVE_DIGEST_FAST_PATH.with(|flag| flag.set(self.0));
    }
}

/// Test-only: turns the live-state digest fast path off while the guard
/// lives, so the same build can measure the replay it replaces.
#[cfg(test)]
pub(crate) fn without_live_digest_fast_path() -> LiveDigestFastPathGuard {
    LIVE_DIGEST_FAST_PATH.with(|flag| LiveDigestFastPathGuard(flag.replace(false)))
}

/// Test-only: the full-walk oracle for [`unresolved_stub`].
#[cfg(test)]
pub(super) fn unresolved_stub_oracle(graph: &Graph, node: NodeId) -> Option<RoomOperationId> {
    unresolved_stub_walk(graph, node)
}

/// A list's distinct entry count and root.
fn commit(list: CheckpointList, entries: Vec<Vec<u8>>) -> (u32, [u8; 32]) {
    checkpoint_set_root(list, entries.iter().map(Vec::as_slice))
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
/// setting. Everything a verdict on kept content may still need --
/// incarnations, denials, losses (a role update, which
/// may take bits a later update's reduction and the role's `had` read, among
/// them: opus-governance M3), grants, roles' definitions, invites, the
/// genesis and the chain of ownership -- is kept whole. So is an app pin: the
/// epoch and mode rules judge a later pin by the pin it had seen, which may be
/// one another pin superseded (plan slice S1).
pub(crate) fn replaceable(action: &Action) -> bool {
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
            | Action::AutoModSet(_)
            | Action::AutoModLinkDomainsSet(_)
    )
}

/// Each subject a replaceable record of `scope` writes, with those records:
/// the candidates the cumulative stub set weighs.
fn replaceable_writes(
    graph: &Graph,
    scope: RoomScopeIdBody,
) -> BTreeMap<SubjectId, BTreeSet<NodeId>> {
    let mut subjects: BTreeMap<SubjectId, BTreeSet<NodeId>> = BTreeMap::new();
    for (node, record) in graph.nodes.iter().enumerate() {
        if record.removed || record.body().scope != scope || !replaceable(&record.action) {
            continue;
        }
        for write in record.header.writes.as_slice() {
            subjects
                .entry(SubjectId::of(&write.subject))
                .or_default()
                .insert(node);
        }
    }
    subjects
}

/// Whether `node` lies in the covered set `tops` names: its chain is covered
/// to at least its sequence.
fn covered_by(graph: &Graph, node: NodeId, tops: &BTreeMap<ChainRef, u64>) -> bool {
    let record = &graph.nodes[node];
    tops.get(&graph.chains[record.chain].chain_ref)
        .is_some_and(|top| record.seq() <= *top)
}

/// The candidates of `subject` that another record in `present` dominates. A
/// record is dominated when any other present record of the subject has seen
/// it: that record's clock holds its dot and its clock does not hold that
/// record's. The records, by descending depth, that no earlier one dominates
/// are the maxima of the present writes. A maximum answers "yes" for every
/// record it dominates, but `dominates` is not transitive across a chain's
/// own later write and ties at one depth follow the bucket's arrival order, so
/// a maximum's "no" is not the answer: a candidate no maximum dominates is
/// decided against every present record, as the pairwise oracle decides it.
fn dominated_writes(
    graph: &Graph,
    subject: SubjectId,
    candidates: &BTreeSet<NodeId>,
    present: &[NodeId],
) -> BTreeSet<NodeId> {
    let mut present = present.to_vec();
    present.sort_unstable_by_key(|node| std::cmp::Reverse(graph.nodes[*node].depth));
    let mut maxima: Vec<NodeId> = Vec::new();
    for node in &present {
        if !maxima
            .iter()
            .any(|maximal| super::subject::dominates(graph, *maximal, subject, *node))
        {
            maxima.push(*node);
        }
    }
    candidates
        .iter()
        .copied()
        .filter(|node| {
            maxima
                .iter()
                .any(|maximal| super::subject::dominates(graph, *maximal, subject, *node))
                || present
                    .iter()
                    .any(|other| super::subject::dominates(graph, *other, subject, *node))
        })
        .collect()
}

/// The covered frontier of `node`, a checkpoint: its measured coverage's tops,
/// or its verified frontier when the coverage came from a restored boundary.
fn checkpoint_tops(graph: &Graph, node: NodeId) -> BTreeMap<ChainRef, u64> {
    if let Some(coverage) = graph.nodes[node].coverage.get() {
        return coverage.tops.clone();
    }
    graph
        .frontier_tops(graph.checkpoint_frontier(node))
        .into_iter()
        .map(|(chain, (seq, _))| (graph.chains[chain].chain_ref, seq))
        .collect()
}

/// The newest effective checkpoint of `scope` in `covered`, by covered
/// records then id: the previous checkpoint a checkpoint at these heads names.
fn previous_checkpoint_in(
    graph: &Graph,
    scope: RoomScopeIdBody,
    covered: &BTreeSet<NodeId>,
) -> Option<RoomOperationId> {
    covered
        .iter()
        .filter_map(|node| {
            let record = &graph.nodes[*node];
            if !matches!(record.action, Action::GovernanceCheckpoint(_))
                || record.body().scope != scope
                || !record.verdict.is_effective()
            {
                return None;
            }
            let (records, _) = covered_counts(graph, *node);
            Some((records, record.id()))
        })
        .max()
        .map(|(_, id)| id)
}

/// The union of the stub deltas the checkpoint `previous` and its own
/// `previous` chain committed, when every one was computed here: what a new
/// checkpoint's delta subtracts. `None` asks the test oracle to derive the
/// previous set from the current graph.
fn committed_stub_union(
    graph: &Graph,
    previous: Option<RoomOperationId>,
) -> Option<BTreeSet<Vec<u8>>> {
    let mut union = BTreeSet::new();
    let mut current = previous;
    let mut visited = BTreeSet::new();
    while let Some(id) = current {
        if !visited.insert(id) {
            return None;
        }
        let node = graph.get(id)?;
        let delta = graph.nodes[node].stub_delta.get()?;
        union.extend(delta.iter().cloned());
        current = match &graph.nodes[node].action {
            Action::GovernanceCheckpoint(checkpoint) => checkpoint.previous,
            _ => return None,
        };
    }
    Some(union)
}

/// The stubs of the records of `scope` that were prunable at this checkpoint:
/// replaceable and, in every subject they write, seen by another record
/// covered there, less those the `previous` checkpoint's committed delta
/// chain already includes. Every covered replaceable record is weighed, not
/// only the newly covered ones: a record already covered can become
/// dominated when a missing record arrives. Each entry keeps its id, chain,
/// sequence, newest losses and causal frontier. Also returns the covered
/// replaceable records left unpruned, which the next checkpoint weighs.
///
/// When `previous` kept its unpruned set (`stub_open`), only that set and
/// what this checkpoint newly covers are weighed (round 8, W1b): the records
/// the previous chain committed are exactly the covered ones outside it, so
/// the cost follows the new records and the current heads, not the history.
fn stubs(
    graph: &Graph,
    scope: RoomScopeIdBody,
    group: bool,
    coverage: &Coverage,
    previous: Option<RoomOperationId>,
) -> (Vec<Vec<u8>>, Vec<RoomOperationId>) {
    let kept = match previous.map(|id| graph.get(id)) {
        None => Some((Vec::new(), BTreeMap::new())),
        Some(Some(node)) => graph.nodes[node]
            .stub_open
            .get()
            .map(|open| (open.clone(), checkpoint_tops(graph, node))),
        Some(None) => None,
    };
    let result = match kept {
        Some((open, previous_tops)) => {
            stubs_since(graph, scope, group, coverage, &open, &previous_tops)
        }
        None => stubs_over_history(graph, scope, group, coverage, previous),
    };
    #[cfg(test)]
    if cross_check_stub_delta() {
        let previous_entries = previous_stub_entries(graph, scope, group, previous);
        let oracle = stubs_oracle(graph, scope, group, &coverage.tops);
        let expected: BTreeSet<Vec<u8>> = oracle
            .into_iter()
            .filter(|entry| !previous_entries.contains(entry))
            .collect();
        let actual: BTreeSet<Vec<u8>> = result.0.iter().cloned().collect();
        assert_eq!(
            actual, expected,
            "the stub delta differs from the cumulative list less the previous checkpoint's"
        );
    }
    result
}

/// The entries the `previous` checkpoint's delta chain committed, or its
/// cumulative list when a delta along it was not computed here.
fn previous_stub_entries(
    graph: &Graph,
    scope: RoomScopeIdBody,
    group: bool,
    previous: Option<RoomOperationId>,
) -> BTreeSet<Vec<u8>> {
    match committed_stub_union(graph, previous) {
        Some(entries) => entries,
        None => previous
            .and_then(|id| graph.get(id))
            .map(|node| stubs_oracle(graph, scope, group, &checkpoint_tops(graph, node)))
            .unwrap_or_default()
            .into_iter()
            .collect(),
    }
}

/// [`stubs`] from the previous checkpoint's unpruned set `open` and covered
/// `previous_tops`: those records and the replaceable ones each chain holds
/// above its previous top are the candidates, and they with the kept
/// writers of their subjects are the present writes.
fn stubs_since(
    graph: &Graph,
    scope: RoomScopeIdBody,
    group: bool,
    coverage: &Coverage,
    open: &[RoomOperationId],
    previous_tops: &BTreeMap<ChainRef, u64>,
) -> (Vec<Vec<u8>>, Vec<RoomOperationId>) {
    let mut unpruned: BTreeSet<NodeId> = open
        .iter()
        .filter_map(|id| graph.get(*id))
        .filter(|node| !graph.nodes[*node].removed)
        .collect();
    for (chain_ref, top) in &coverage.tops {
        let Some(chain) = graph.chain_index(chain_ref) else {
            continue;
        };
        let Some(by_seq) = graph.replaceable_by_chain.get(&chain) else {
            continue;
        };
        let floor = previous_tops.get(chain_ref).copied().unwrap_or(0);
        if floor >= *top {
            continue;
        }
        for nodes in by_seq.range(floor + 1..=*top).map(|(_, nodes)| nodes) {
            unpruned.extend(nodes.iter().copied().filter(|node| {
                !graph.nodes[*node].removed && graph.nodes[*node].body().scope == scope
            }));
        }
    }
    let mut present: BTreeMap<SubjectId, Vec<NodeId>> = BTreeMap::new();
    for node in &unpruned {
        for write in graph.nodes[*node].header.writes.as_slice() {
            present
                .entry(SubjectId::of(&write.subject))
                .or_default()
                .push(*node);
        }
    }
    let subjects: Vec<SubjectId> = present.keys().copied().collect();
    for subject in subjects {
        let kept = graph
            .kept_writers
            .get(&subject)
            .into_iter()
            .flatten()
            .copied()
            .filter(|node| {
                let record = &graph.nodes[*node];
                !record.removed
                    && record.body().scope == scope
                    && covered_by(graph, *node, &coverage.tops)
            });
        present.entry(subject).or_default().extend(kept);
    }
    let candidates: BTreeSet<NodeId> = unpruned
        .iter()
        .copied()
        .filter(|node| {
            !(group && matches!(graph.nodes[*node].action, Action::SpaceJoinPolicySet(_)))
        })
        .collect();
    let (entries, pruned) = stub_entries(graph, &candidates, &present, &BTreeSet::new());
    let open = unpruned
        .into_iter()
        .filter(|node| !pruned.contains(node))
        .map(|node| graph.nodes[node].id())
        .collect();
    (entries, open)
}

/// [`stubs`] by scanning every stored record: when the previous checkpoint
/// kept no unpruned set (a restored boundary, or a delta not computed here).
fn stubs_over_history(
    graph: &Graph,
    scope: RoomScopeIdBody,
    group: bool,
    coverage: &Coverage,
    previous: Option<RoomOperationId>,
) -> (Vec<Vec<u8>>, Vec<RoomOperationId>) {
    let previous_entries = previous_stub_entries(graph, scope, group, previous);
    // A record the previous checkpoint already committed cannot change its
    // own eligibility, and an older record cannot see a newer dot: only the
    // records since that checkpoint can be new stubs or new dominators.
    let committed: BTreeSet<RoomOperationId> = previous_entries
        .iter()
        .filter_map(|entry| {
            entry
                .get(1..33)?
                .try_into()
                .ok()
                .map(RoomOperationId::from_bytes)
        })
        .collect();
    let mut unpruned: BTreeSet<NodeId> = BTreeSet::new();
    let mut present: BTreeMap<SubjectId, Vec<NodeId>> = BTreeMap::new();
    for (node, record) in graph.nodes.iter().enumerate() {
        if record.removed
            || record.body().scope != scope
            || !covered_by(graph, node, &coverage.tops)
            || committed.contains(&record.id())
        {
            continue;
        }
        for write in record.header.writes.as_slice() {
            present
                .entry(SubjectId::of(&write.subject))
                .or_default()
                .push(node);
        }
        if replaceable(&record.action) {
            unpruned.insert(node);
        }
    }
    // GROUP invitations bind policy at issuance, including policies later
    // dominated by another write. A stub cannot preserve that policy value.
    let candidates: BTreeSet<NodeId> = unpruned
        .iter()
        .copied()
        .filter(|node| {
            !(group && matches!(graph.nodes[*node].action, Action::SpaceJoinPolicySet(_)))
        })
        .collect();
    let (entries, pruned) = stub_entries(graph, &candidates, &present, &previous_entries);
    let open = unpruned
        .into_iter()
        .filter(|node| !pruned.contains(node))
        .map(|node| graph.nodes[node].id())
        .collect();
    (entries, open)
}

/// The entries of the `candidates` every subject they write has seen
/// superseded among `present`, less those `previous_entries` holds, and the
/// candidates pruned.
fn stub_entries(
    graph: &Graph,
    candidates: &BTreeSet<NodeId>,
    present: &BTreeMap<SubjectId, Vec<NodeId>>,
    previous_entries: &BTreeSet<Vec<u8>>,
) -> (Vec<Vec<u8>>, BTreeSet<NodeId>) {
    let mut writes: BTreeMap<SubjectId, BTreeSet<NodeId>> = BTreeMap::new();
    for candidate in candidates {
        for write in graph.nodes[*candidate].header.writes.as_slice() {
            writes
                .entry(SubjectId::of(&write.subject))
                .or_default()
                .insert(*candidate);
        }
    }
    let mut dominated: BTreeMap<SubjectId, BTreeSet<NodeId>> = BTreeMap::new();
    for (subject, candidates) in &writes {
        dominated.insert(
            *subject,
            dominated_writes(
                graph,
                *subject,
                candidates,
                present.get(subject).map_or(&[], Vec::as_slice),
            ),
        );
    }
    let mut entries = Vec::new();
    let mut pruned = BTreeSet::new();
    for candidate in candidates {
        let record = &graph.nodes[*candidate];
        let superseded = record.header.writes.as_slice().iter().all(|write| {
            let subject = SubjectId::of(&write.subject);
            dominated
                .get(&subject)
                .is_some_and(|taken| taken.contains(candidate))
        });
        if !superseded {
            continue;
        }
        let Ok(body_bytes) = u32::try_from(record.body().operation_body.as_slice().len()) else {
            continue;
        };
        let stored = graph.stub_of(*candidate);
        let committed = CheckpointStubCommitment {
            operation: record.id(),
            chain: *graph.chains[record.chain].chain_ref.as_bytes(),
            seq: record.seq(),
            previous: record.body().previous_operation_id,
            newest_losses: graph.newest_loss_ids(*candidate),
            frontier: stored.frontier.clone(),
            depth: record.depth,
            body_bytes,
            write_clocks: stored.write_clocks_digest(),
            ext: stored.ext.clone(),
        };
        let entry = committed.to_entry();
        pruned.insert(*candidate);
        if !previous_entries.contains(&entry) {
            entries.push(entry);
        }
    }
    (entries, pruned)
}

/// The old cumulative stub list over the records `tops` covers, kept as the
/// The cumulative stub set at `tops`: every eligible replaceable record and
/// every existing stub of the scope. The delta's fallback and its oracle.
fn stubs_oracle(
    graph: &Graph,
    scope: RoomScopeIdBody,
    group: bool,
    tops: &BTreeMap<ChainRef, u64>,
) -> Vec<Vec<u8>> {
    let writes = replaceable_writes(graph, scope);
    let mut dominated: BTreeMap<SubjectId, BTreeSet<NodeId>> = BTreeMap::new();
    for (subject, candidates) in &writes {
        let candidates: BTreeSet<NodeId> = candidates
            .iter()
            .copied()
            .filter(|node| covered_by(graph, *node, tops))
            .collect();
        let present: Vec<NodeId> = graph
            .bucket(Watch::Subject(*subject))
            .iter()
            .copied()
            .filter(|node| covered_by(graph, *node, tops))
            .collect();
        dominated.insert(
            *subject,
            dominated_writes(graph, *subject, &candidates, &present),
        );
    }
    let mut entries = Vec::new();
    for (id, stub) in &graph.stubs {
        if graph.chains[stub.chain].scope == scope
            && tops
                .get(&graph.chains[stub.chain].chain_ref)
                .is_some_and(|top| stub.seq <= *top)
        {
            let Some(stored) = stored_stub(graph, *id) else {
                continue;
            };
            let committed = CheckpointStubCommitment {
                operation: *id,
                chain: *graph.chains[stub.chain].chain_ref.as_bytes(),
                seq: stub.seq,
                previous: stub.previous,
                newest_losses: stub.newest_losses.clone(),
                frontier: stored.frontier.clone(),
                depth: stub.depth,
                body_bytes: stub.body_bytes,
                write_clocks: stored.write_clocks_digest(),
                ext: stored.ext.clone(),
            };
            entries.push(committed.to_entry());
        }
    }
    for (node, record) in graph.nodes.iter().enumerate() {
        if record.removed
            || record.body().scope != scope
            || !replaceable(&record.action)
            || !covered_by(graph, node, tops)
        {
            continue;
        }
        if group && matches!(record.action, Action::SpaceJoinPolicySet(_)) {
            continue;
        }
        let superseded = record.header.writes.as_slice().iter().all(|write| {
            let subject = SubjectId::of(&write.subject);
            dominated
                .get(&subject)
                .is_some_and(|taken| taken.contains(&node))
        });
        if !superseded {
            continue;
        }
        let Ok(body_bytes) = u32::try_from(record.body().operation_body.as_slice().len()) else {
            continue;
        };
        let stored = graph.stub_of(node);
        let committed = CheckpointStubCommitment {
            operation: record.id(),
            chain: *graph.chains[record.chain].chain_ref.as_bytes(),
            seq: record.seq(),
            previous: record.body().previous_operation_id,
            newest_losses: graph.newest_loss_ids(node),
            frontier: stored.frontier.clone(),
            depth: record.depth,
            body_bytes,
            write_clocks: stored.write_clocks_digest(),
            ext: stored.ext.clone(),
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
        self.checkpoint_digest_at_with(scope, heads, PreviousCheckpoint::Discover)
    }

    /// The digest of a checkpoint written with `heads` that will name
    /// `previous`: the caller declares it, so the stub delta is the one the
    /// signed record will commit even when a different checkpoint is newest
    /// in the covered set.
    #[must_use]
    pub fn checkpoint_digest_at_naming(
        &self,
        scope: RoomScopeIdBody,
        heads: &[RoomOperationId],
        previous: Option<RoomOperationId>,
    ) -> Option<CheckpointDigest> {
        self.checkpoint_digest_at_with(scope, heads, PreviousCheckpoint::Named(previous))
    }

    fn checkpoint_digest_at_with(
        &self,
        scope: RoomScopeIdBody,
        heads: &[RoomOperationId],
        previous: PreviousCheckpoint,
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
        Some(at_heads(&self.graph, scope, &nodes, previous))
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
    /// coverage of the checkpoints `author` wrote, whatever their verdict, and
    /// of the effective ones whose roots this device verified (ADR 0068): a
    /// checkpoint with a wrong root delays no honest one. O(1) but for the
    /// scope's checkpoints, never a scan of its records.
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
        let checkpoints = self.graph.bucket(Watch::Subject(subject));
        let own = own_base(&self.graph, checkpoints.iter().copied(), author);
        let verified = checkpoints
            .iter()
            .filter(|node| {
                self.graph.nodes[**node].verdict.is_effective()
                    && known_verified(&self.graph, **node)
            })
            .map(|node| covered_counts(&self.graph, *node))
            .fold((0, 0), |base, counts| {
                (base.0.max(counts.0), base.1.max(counts.1))
            });
        let base_records = own.0.max(verified.0);
        let base_bytes = own.1.max(verified.1);
        let due = records.saturating_sub(base_records) >= GOVERNANCE_CHECKPOINT_DUE_RECORDS
            || bytes.saturating_sub(base_bytes) >= GOVERNANCE_CHECKPOINT_DUE_BYTES;
        due.then(|| self.newest_checkpoint_in_scope_heads(channel, author))
    }

    /// The checkpoint a new one of `channel`'s scope by `author` names as its
    /// `previous`: of the effective ones in the causal past of every present
    /// head of its scope -- so it is in the new record's past on every peer
    /// --, those whose roots this device verified and those of `author`'s
    /// own account (which the new one must not skip, ADR 0068), the one
    /// covering the most, then the greatest id.
    fn newest_checkpoint_in_scope_heads(
        &self,
        channel: Option<RoomChannelId>,
        author: AccountId,
    ) -> Option<RoomOperationId> {
        let heads: Vec<NodeId> = match channel {
            None => self.graph.space_heads.iter().copied().collect(),
            Some(channel) => self
                .graph
                .channel_heads
                .get(&channel)
                .into_iter()
                .flatten()
                .copied()
                .collect(),
        };
        let subject = SubjectId::of(&checkpoint_subject(channel));
        self.graph
            .bucket(Watch::Subject(subject))
            .iter()
            .filter(|node| {
                let record = &self.graph.nodes[**node];
                record.verdict.is_effective()
                    && (record.author() == author || known_verified(&self.graph, **node))
            })
            .filter(|node| {
                heads
                    .iter()
                    .all(|head| *head == **node || self.graph.in_past(*head, **node))
            })
            .map(|node| {
                let (records, _) = covered_counts(&self.graph, *node);
                (records, self.graph.nodes[*node].id())
            })
            .max()
            .map(|(_, operation_id)| operation_id)
    }

    /// The newest effective checkpoint of the Space's scope (`channel`
    /// `None`) or of `channel`'s whose roots this device verified (ADR
    /// 0068), and its digest: of those, the one covering the most, then the
    /// greatest id -- a later checkpoint covers all an earlier one does and
    /// more. Recomputes nothing.
    #[must_use]
    pub fn newest_checkpoint(
        &self,
        channel: Option<RoomChannelId>,
    ) -> Option<(RoomOperationId, &CheckpointDigest)> {
        let subject = SubjectId::of(&checkpoint_subject(channel));
        self.graph
            .bucket(Watch::Subject(subject))
            .iter()
            .filter(|node| {
                self.graph.nodes[**node].verdict.is_effective()
                    && known_verified(&self.graph, **node)
            })
            .filter_map(|node| {
                let record = &self.graph.nodes[*node];
                Some((record.id(), record.digest.get()?))
            })
            .max_by_key(|(operation_id, digest)| (digest.covered_records, *operation_id))
    }

    /// The effective checkpoint `operation_id`'s digest when its roots equal
    /// this device's recomputation (ADR 0068), recomputed now when that is
    /// cheap or the replay credit covers it: what an attestation states.
    /// `None` for any other record, a root that differs, and one not
    /// recomputed yet.
    #[must_use]
    pub fn verified_checkpoint(&self, operation_id: RoomOperationId) -> Option<&CheckpointDigest> {
        let node = self.graph.get(operation_id)?;
        if !self.graph.nodes[node].verdict.is_effective()
            || verified(&self.graph, node, self.now_ms) != Some(true)
        {
            return None;
        }
        self.graph.nodes[node].digest.get()
    }

    /// Whether the checkpoint `operation_id` commits to the roots this device
    /// recomputes for it, recomputing now when that is cheap or the replay
    /// credit covers it; `None` for a record that is not a stored checkpoint,
    /// and while not recomputed.
    #[must_use]
    pub fn verify_checkpoint(&self, operation_id: RoomOperationId) -> Option<bool> {
        let node = self.graph.get(operation_id)?;
        if !matches!(
            self.graph.nodes[node].action,
            Action::GovernanceCheckpoint(_)
        ) {
            return None;
        }
        verified(&self.graph, node, self.now_ms)
    }

    /// Recomputes, in ascending coverage, the digests of the effective
    /// checkpoints among `nodes` this device has none of yet, as far as the
    /// cheap paths and the replay credit go: an insert's attempt, so the
    /// honest flow has its digests at arrival. No verdict reads them.
    pub(super) fn verify_judged_checkpoints(&self, nodes: impl IntoIterator<Item = NodeId>) {
        if self.graph.nested {
            return;
        }
        let mut judged: Vec<(u64, RoomOperationId, NodeId)> = nodes
            .into_iter()
            .filter(|node| {
                let record = &self.graph.nodes[*node];
                matches!(record.action, Action::GovernanceCheckpoint(_))
                    && record.verdict.is_effective()
                    && record.digest.get().is_none()
            })
            .map(|node| {
                let (records, _) = covered_counts(&self.graph, node);
                (records, self.graph.nodes[node].id(), node)
            })
            .collect();
        judged.sort_unstable();
        judged.dedup();
        for (_, _, node) in judged {
            let _ = verify(&self.graph, node, self.now_ms);
        }
    }

    /// The stored checkpoint `operation_id`'s digest, once this device
    /// recomputed it ([`Self::verify_checkpoint`]) or a load handed it in
    /// ([`Self::seed`]): what the governance checkpoints table keeps. Whether
    /// it matches the record's roots is [`Self::verify_checkpoint`]'s answer.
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
        self.graph.live_state_ready = false;
    }
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct KeptDigestMeasurement {
    /// How many records the kept evaluator holds, for context only.
    pub(crate) records: usize,
    /// Estimated bytes of its graph structures, excluding the signed
    /// operation bodies every nested record shares with the live graph.
    pub(crate) graph_bytes: usize,
    /// Estimated bytes of its loss and checkpoint frontiers.
    pub(crate) frontier_bytes: usize,
    /// Bytes of its checkpoint state rows.
    pub(crate) state_bytes: usize,
}

#[cfg(test)]
impl KeptDigestMeasurement {
    pub(crate) fn total_bytes(&self) -> usize {
        self.graph_bytes + self.frontier_bytes + self.state_bytes
    }
}

#[cfg(test)]
impl GovernanceEvaluator {
    /// The digest the checking path computed for `operation_id`: the kept
    /// path when it could extend, else a replay.
    pub(crate) fn checkpoint_digest_kept(
        &self,
        operation_id: RoomOperationId,
    ) -> Option<CheckpointDigest> {
        let node = self.graph.get(operation_id)?;
        verify(&self.graph, node, self.now_ms).cloned()
    }

    /// The same digest replayed from scratch, the oracle.
    pub(crate) fn checkpoint_digest_fresh(
        &self,
        operation_id: RoomOperationId,
    ) -> Option<CheckpointDigest> {
        let node = self.graph.get(operation_id)?;
        let Action::GovernanceCheckpoint(checkpoint) = &self.graph.nodes[node].action else {
            return None;
        };
        let scope = self.graph.nodes[node].body().scope;
        let (covered, stubs) = covered_with_stubs(&self.graph, &[node], false);
        Some(digest_fresh(
            &self.graph,
            scope,
            &covered,
            &stubs,
            checkpoint.previous,
        ))
    }

    /// The same digest built through `state()` instead of `current_state()`,
    /// the oracle for the incremental state read.
    pub(crate) fn checkpoint_digest_from_full_state(
        &self,
        operation_id: RoomOperationId,
    ) -> Option<CheckpointDigest> {
        let node = self.graph.get(operation_id)?;
        let Action::GovernanceCheckpoint(checkpoint) = &self.graph.nodes[node].action else {
            return None;
        };
        let scope = self.graph.nodes[node].body().scope;
        let coverage = self.graph.nodes[node]
            .coverage
            .get()
            .cloned()
            .unwrap_or_else(|| measure_coverage(&self.graph, node));
        let (covered, stubs) = covered_with_stubs(&self.graph, &[node], false);
        let (evaluator, _) = replay_evaluator(&self.graph, scope, &covered, &stubs);
        let state = evaluator.state();
        Some(digest_from_state(
            &evaluator.graph,
            &self.graph,
            scope,
            &coverage,
            &state,
            checkpoint.previous,
        ))
    }

    /// The old cumulative stub list at `operation_id`'s checkpoint: the test
    /// oracle for the delta the record commits.
    pub(crate) fn checkpoint_stub_entries(
        &self,
        operation_id: RoomOperationId,
    ) -> Option<Vec<Vec<u8>>> {
        let node = self.graph.get(operation_id)?;
        match &self.graph.nodes[node].action {
            Action::GovernanceCheckpoint(_) => {}
            _ => return None,
        }
        let scope = self.graph.nodes[node].body().scope;
        let group =
            self.state().space_kind() == Some(hub_core::room_scoped_control::SpaceKind::GROUP);
        Some(stubs_oracle(
            &self.graph,
            scope,
            group,
            &checkpoint_tops(&self.graph, node),
        ))
    }

    /// The kept digest evaluator's judgment profile since it was built, for
    /// the P1 measurement.
    pub(crate) fn kept_digest_profile(&self) -> Option<String> {
        let guard = self
            .graph
            .last_digest
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let nested = &guard.as_deref()?.evaluator;
        let measured = nested.measurements();
        Some(format!(
            "judgments {}, skips {}, judgment {:.1} ms, settle {:.1} ms, cut refresh {:.1} ms, \
             propagate {:.1} ms, state {:.1} ms, trim {:.1} ms, store {:.1} ms, mark {:.1} ms;              parts {:?}; record parts {:?}; kinds {:?}",
            nested.judgments(),
            nested.unseen_skips(),
            measured.judgment_nanos as f64 / 1e6,
            measured.settle_nanos as f64 / 1e6,
            measured.cut_refresh_nanos as f64 / 1e6,
            measured.propagate_nanos as f64 / 1e6,
            measured.insert_state_nanos as f64 / 1e6,
            measured.trim_nanos as f64 / 1e6,
            measured.store_nanos as f64 / 1e6,
            measured.mark_nanos as f64 / 1e6,
            nested.tracker.as_ref().map(|tracker| tracker
                .part_nanos()
                .map(|(nanos, count)| (nanos / 1_000_000, count))),
            nested.tracker.as_ref().map(|tracker| tracker
                .record_nanos()
                .into_iter()
                .map(|(kind, (nanos, count))| (kind, nanos / 1_000_000, count))
                .collect::<Vec<_>>()),
            nested.judgment_kinds()
        ))
    }

    /// Whether a digest evaluator is being kept for the next checkpoint.
    pub(crate) fn has_kept_digest(&self) -> bool {
        self.graph
            .last_digest
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .is_some()
    }

    /// The unresolved-stub answer the judgment path reads, for the equality
    /// test.
    pub(crate) fn unresolved_stub_kept(
        &self,
        operation_id: RoomOperationId,
    ) -> Option<Option<RoomOperationId>> {
        let node = self.graph.get(operation_id)?;
        Some(unresolved_stub(&self.graph, node))
    }

    /// What a checkpoint's kept coverage recorded for its unresolved-stub
    /// answer: whether the walk ran, and the stub it met. For the equality
    /// test.
    pub(crate) fn checkpoint_coverage_stub(
        &self,
        operation_id: RoomOperationId,
    ) -> Option<(bool, Option<RoomOperationId>)> {
        let node = self.graph.get(operation_id)?;
        self.graph.nodes[node]
            .coverage
            .get()
            .map(|coverage| match coverage.stub {
                CoverageStub::Unknown => (false, None),
                CoverageStub::Known(stub) => (true, stub),
            })
    }

    /// The full-walk unresolved-stub oracle, for the equality test.
    pub(crate) fn unresolved_stub_oracle(
        &self,
        operation_id: RoomOperationId,
    ) -> Option<Option<RoomOperationId>> {
        let node = self.graph.get(operation_id)?;
        Some(unresolved_stub_oracle(&self.graph, node))
    }

    /// The records and bytes of the nested evaluator the last digest kept:
    /// the N6 memory check. Bytes exclude the `Arc`-shared signed bodies.
    pub(crate) fn kept_digest_measurement(&self) -> Option<KeptDigestMeasurement> {
        let mut guard = self
            .graph
            .last_digest
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let kept = guard.as_deref_mut()?;
        let scope = kept.scope;
        let state = kept.evaluator.current_state();
        let state_bytes = match scope.channel_id {
            Some(channel_id) => state.channel_checkpoint_entries(channel_id),
            None => state.space_checkpoint_entries(),
        }
        .iter()
        .map(Vec::len)
        .sum();
        Some(KeptDigestMeasurement {
            records: kept.evaluator.len(),
            graph_bytes: kept.evaluator.graph.estimated_bytes(),
            frontier_bytes: kept.evaluator.frontier_measurement().bytes,
            state_bytes,
        })
    }

    /// Estimated bytes of the live graph's own structures, excluding the
    /// `Arc`-shared signed bodies: what the kept digest's graph is a copy of.
    pub(crate) fn live_graph_bytes(&self) -> usize {
        self.graph.estimated_bytes()
    }

    /// The present records' operation-body bytes: the live history's signed
    /// payload, shared by `Arc` with every nested evaluator.
    pub(crate) fn live_body_bytes(&self) -> usize {
        self.graph
            .nodes
            .iter()
            .filter(|record| record.is_present())
            .map(|record| record.body().operation_body.as_slice().len())
            .sum()
    }

    /// A record's two self-denial lists, by operation id, for the A3 test.
    pub(crate) fn self_denials_of(
        &self,
        operation_id: RoomOperationId,
    ) -> Option<(Vec<RoomOperationId>, Vec<RoomOperationId>)> {
        let node = self.graph.get(operation_id)?;
        let record = &self.graph.nodes[node];
        Some((
            record
                .self_leaves_seen
                .iter()
                .map(|node| self.graph.nodes[*node].id())
                .collect(),
            record
                .self_denials_seen
                .iter()
                .map(|node| self.graph.nodes[*node].id())
                .collect(),
        ))
    }

    /// How many self-denial entries the per-record lists hold, for the A3
    /// growth measurement.
    pub(crate) fn self_denial_entries(&self) -> usize {
        self.graph
            .nodes
            .iter()
            .map(|record| record.self_leaves_seen.len() + record.self_denials_seen.len())
            .sum()
    }

    /// Estimated bytes of the per-record self-denial lists, for A3.
    pub(crate) fn self_denial_bytes(&self) -> usize {
        self.graph
            .nodes
            .iter()
            .map(|record| {
                (record.self_leaves_seen.capacity() + record.self_denials_seen.capacity())
                    * std::mem::size_of::<NodeId>()
            })
            .sum()
    }

    /// Estimated bytes of every scope's kept checkpoint coverage: the one-bit
    /// covered set, its chain tops and its checkpoint list.
    pub(crate) fn kept_coverage_bytes(&self) -> usize {
        let used = |coverage: &KeptCoverage| {
            coverage.covered.bytes()
                + coverage.tops.len() * std::mem::size_of::<(ChainRef, u64)>()
                + coverage.seen.capacity() * std::mem::size_of::<RoomOperationId>()
                + std::mem::size_of::<KeptCoverage>()
        };
        self.graph
            .kept_coverage
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .values()
            .map(used)
            .sum()
    }

    /// How many scopes keep a measured checkpoint coverage, for the P3 trim
    /// test.
    pub(crate) fn kept_coverage_scopes(&self) -> usize {
        self.graph
            .kept_coverage
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .len()
    }
}
