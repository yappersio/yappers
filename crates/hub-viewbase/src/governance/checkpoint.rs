//! Governance checkpoints (`GOVERNANCE_CHECKPOINT`): the seed a pruned closure reduces from,
//! the check a device that holds the covered operations makes (G2), and the choice of the
//! checkpoint a reduction starts from.
//!
//! Determinism: a checkpoint is the base of a reduction only when every accepted operation of
//! the set is covered by it, is it, or descends from it. A device that pruned below the base
//! holds exactly the base and what descends from it, and both devices reduce that part by the
//! same code on the same seed; a device holding the covered operations also checks the seed
//! states what they reduce to. Any other set (an operation concurrent with the checkpoint)
//! reduces as one graph, and no device prunes it.

use super::*;
use hub_core::governance::{
    CheckpointAuthorizationBytes, CheckpointDevice, CheckpointFreeze, CheckpointGeneration,
    CheckpointRestatement, GovernanceCheckpointPayload,
};

const ACCEPTED_DIGEST_DOMAIN: &str = "hub.governance-accepted-digest.v1";

/// What a checkpoint states, decoded for the reducer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Seed<A> {
    pub(super) base_accepted_count: u32,
    pub(super) covered_digest: [u8; 32],
    /// Every generation, from 1 up, of each device with a covered authorization.
    pub(super) devices: BTreeMap<DeviceId, Vec<DeviceGenerationState<A>>>,
    /// The generations a covered removal named.
    pub(super) removed: BTreeMap<DeviceId, BTreeSet<u32>>,
    /// The payload's device table exactly as signed, compared in G2.
    pub(super) table: Vec<CheckpointDevice>,
    /// A part another part follows; only the last part is a checkpoint.
    pub(super) more_parts: bool,
}

/// Checkpoint verdicts by id; a checkpoint's verdict depends only on its covered closure, which
/// its id fixes.
pub(super) type CheckpointVerdicts = BTreeMap<GovernanceOpId, bool>;

pub(super) fn decode_seed<A: Authorization + CanonicalBody>(
    payload: GovernanceCheckpointPayload,
) -> Option<Seed<A>> {
    let mut devices = BTreeMap::new();
    let mut removed = BTreeMap::new();
    for device in payload.devices.as_slice() {
        let mut generations = Vec::new();
        for (index, generation) in device.generations.as_slice().iter().enumerate() {
            let device_generation = u32::try_from(index + 1).ok()?;
            let authorization = match &generation.authorization {
                Some(bytes) => {
                    let authorization: A = decode_canonical_body(bytes.as_slice()).ok()?;
                    if authorization.device_id() != device.device_id
                        || authorization.generation() != device_generation
                    {
                        return None;
                    }
                    Some(authorization)
                }
                None => None,
            };
            generations.push(DeviceGenerationState {
                device_generation,
                authorization_ids: generation.authorization_ids.as_slice().to_vec(),
                selected_authorization_id: generation.selected_authorization_id,
                authorization,
                requires_activation: generation.requires_activation,
                conflicting_authorizations: generation.conflicting_authorizations,
                conflict_resolved: generation.conflict_resolved,
                freezes: generation
                    .freezes
                    .as_slice()
                    .iter()
                    .map(freeze_from_checkpoint)
                    .collect(),
                restatements: generation
                    .restatements
                    .as_slice()
                    .iter()
                    .map(|restatement| FreezeRestatement {
                        freeze: freeze_from_checkpoint(&restatement.freeze),
                        restates: restatement.restates.as_slice().to_vec(),
                    })
                    .collect(),
                activation_id: generation.activation_id,
                pending: false,
                active: false,
            });
        }
        if !generations.is_empty() {
            devices.insert(device.device_id, generations);
        }
        if !device.removed_generations.is_empty() {
            removed.insert(
                device.device_id,
                device
                    .removed_generations
                    .as_slice()
                    .iter()
                    .copied()
                    .collect::<BTreeSet<_>>(),
            );
        }
    }
    Some(Seed {
        base_accepted_count: payload.base_accepted_count,
        covered_digest: payload.covered_digest,
        devices,
        removed,
        more_parts: payload.more_parts,
        table: payload.devices.into_inner(),
    })
}

/// A checkpoint and the parts before it: `first` holds the covered heads as parents, `last` is
/// the checkpoint, and `seed` is the whole table.
pub(super) struct CheckpointGroup<A> {
    pub(super) first: GovernanceOpId,
    pub(super) seed: Arc<Seed<A>>,
}

/// The group the checkpoint `last` closes, walking back through its parts. `None` when `last` is
/// a part, or its parts disagree or overlap.
pub(super) fn checkpoint_group<F: Family>(
    nodes: &BTreeMap<GovernanceOpId, Node<'_, F>>,
    last: GovernanceOpId,
) -> Option<CheckpointGroup<F::Authorization>> {
    let final_seed = nodes.get(&last)?.seed()?;
    if final_seed.more_parts {
        return None;
    }
    let mut chain = vec![(last, Arc::clone(final_seed))];
    let mut current = last;
    loop {
        let node = nodes.get(&current)?;
        let parents = node.parents();
        let [parent] = parents else {
            break;
        };
        let Some(previous) = nodes.get(parent).and_then(|parent| parent.seed()) else {
            break;
        };
        if !previous.more_parts {
            break;
        }
        chain.push((*parent, Arc::clone(previous)));
        current = *parent;
    }
    chain.reverse();
    let first = chain.first()?.0;
    if chain.len() == 1 {
        return Some(CheckpointGroup {
            first,
            seed: Arc::clone(final_seed),
        });
    }
    let mut seed = Seed {
        base_accepted_count: final_seed.base_accepted_count,
        covered_digest: final_seed.covered_digest,
        devices: BTreeMap::new(),
        removed: BTreeMap::new(),
        table: Vec::new(),
        more_parts: false,
    };
    for (_, part) in &chain {
        if part.base_accepted_count != seed.base_accepted_count
            || part.covered_digest != seed.covered_digest
            || part
                .table
                .first()
                .zip(seed.table.last())
                .is_some_and(|(next, previous)| next.device_id <= previous.device_id)
        {
            return None;
        }
        seed.devices
            .extend(part.devices.iter().map(|(id, gens)| (*id, gens.clone())));
        seed.removed
            .extend(part.removed.iter().map(|(id, gens)| (*id, gens.clone())));
        seed.table.extend(part.table.iter().cloned());
    }
    Some(CheckpointGroup {
        first,
        seed: Arc::new(seed),
    })
}

fn freeze_from_checkpoint(freeze: &CheckpointFreeze) -> FreezeConstraint {
    FreezeConstraint {
        governance_op_id: freeze.governance_op_id,
        frozen_seq: freeze.frozen_seq,
        frozen_head: freeze.frozen_head,
        relationship_lane_map_root: freeze.relationship_lane_map_root,
        room_lane_map_root: freeze.room_lane_map_root,
        revoked_at_ms: freeze.revoked_at_ms,
    }
}

fn freeze_to_checkpoint(freeze: &FreezeConstraint) -> CheckpointFreeze {
    CheckpointFreeze {
        governance_op_id: freeze.governance_op_id,
        frozen_seq: freeze.frozen_seq,
        frozen_head: freeze.frozen_head,
        relationship_lane_map_root: freeze.relationship_lane_map_root,
        room_lane_map_root: freeze.room_lane_map_root,
        revoked_at_ms: freeze.revoked_at_ms,
    }
}

/// The device table a checkpoint over a reduction with these devices states.
pub(super) fn checkpoint_table<A: Authorization + CanonicalBody>(
    devices: &[DeviceGovernanceState<A>],
    removed: &BTreeMap<DeviceId, BTreeSet<u32>>,
) -> Option<Vec<CheckpointDevice>> {
    let mut by_device = BTreeMap::<DeviceId, (Vec<CheckpointGeneration>, Vec<u32>)>::new();
    for device in devices {
        let mut generations = Vec::new();
        for (index, state) in device.generations.iter().enumerate() {
            if usize::try_from(state.device_generation).ok()? != index + 1 {
                return None;
            }
            generations.push(CheckpointGeneration {
                authorization_ids: hub_core::governance::GovernanceRefs::new(
                    state.authorization_ids.clone(),
                )
                .ok()?,
                selected_authorization_id: state.selected_authorization_id,
                authorization: match &state.authorization {
                    Some(authorization) => Some(
                        CheckpointAuthorizationBytes::new(
                            encode_canonical_body(authorization).ok()?,
                        )
                        .ok()?,
                    ),
                    None => None,
                },
                requires_activation: state.requires_activation,
                conflicting_authorizations: state.conflicting_authorizations,
                conflict_resolved: state.conflict_resolved,
                freezes: hub_core::bounded::BoundedVec::new(
                    state.freezes.iter().map(freeze_to_checkpoint).collect(),
                )
                .ok()?,
                restatements: hub_core::bounded::BoundedVec::new(
                    state
                        .restatements
                        .iter()
                        .map(|restatement| {
                            Some(CheckpointRestatement {
                                freeze: freeze_to_checkpoint(&restatement.freeze),
                                restates: hub_core::bounded::BoundedVec::new(
                                    restatement.restates.clone(),
                                )
                                .ok()?,
                            })
                        })
                        .collect::<Option<Vec<_>>>()?,
                )
                .ok()?,
                activation_id: state.activation_id,
            });
        }
        by_device.entry(device.device_id).or_default().0 = generations;
    }
    for (device_id, generations) in removed {
        by_device.entry(*device_id).or_default().1 = generations.iter().copied().collect();
    }
    by_device
        .into_iter()
        .filter(|(_, (generations, removed))| !generations.is_empty() || !removed.is_empty())
        .map(|(device_id, (generations, removed))| {
            Some(CheckpointDevice {
                device_id,
                generations: hub_core::bounded::BoundedVec::new(generations).ok()?,
                removed_generations: hub_core::bounded::BoundedVec::new(removed).ok()?,
            })
        })
        .collect()
}

/// The chained commitment to accepted operations: the base's covered digest (zero without a
/// base), then the count and sorted ids of the accepted operations above it.
pub(super) fn chain_digest(base: Option<[u8; 32]>, counted: &[GovernanceOpId]) -> [u8; 32] {
    let mut ids = counted.to_vec();
    ids.sort_unstable();
    let mut hasher = blake3::Hasher::new_derive_key(ACCEPTED_DIGEST_DOMAIN);
    hasher.update(&base.unwrap_or([0; 32]));
    hasher.update(&(ids.len() as u64).to_le_bytes());
    for id in &ids {
        hasher.update(id.as_bytes());
    }
    *hasher.finalize().as_bytes()
}

/// The seed of the checkpoint this graph starts from, if it starts from one.
pub(super) fn base_seed<'n, F: Family>(
    nodes: &'n BTreeMap<GovernanceOpId, Node<'_, F>>,
) -> Option<&'n Seed<F::Authorization>> {
    nodes
        .values()
        .find(|node| node.rootless)
        .and_then(|node| node.seed().map(AsRef::as_ref))
}

/// Every operation in the causal past of `start`, `start` included.
pub(super) fn closure_of<F: Family>(
    nodes: &BTreeMap<GovernanceOpId, Node<'_, F>>,
    start: &[GovernanceOpId],
    max_steps: usize,
    steps: &mut usize,
) -> Result<BTreeSet<GovernanceOpId>, GovernanceReduceError> {
    let mut past = BTreeSet::new();
    let mut pending = start.to_vec();
    while let Some(current) = pending.pop() {
        if !past.insert(current) {
            continue;
        }
        consume_ancestry_step(steps, max_steps)?;
        pending.extend(node(nodes, &current)?.parents().iter().copied());
    }
    Ok(past)
}

/// The most checkpoint verdicts this process keeps across reductions.
///
/// bound: object -- a process cache that is emptied when full; a miss only checks the
/// checkpoint against its covered operations again.
const VERIFIED_CHECKPOINT_CACHE_ENTRIES: usize = 4_096;

/// Checkpoint verdicts across reductions (MAJOR 4): a full-history holder checks each
/// checkpoint against its covered operations once per process, not once per reduction. A
/// verdict depends only on the covered closure, which the checkpoint's id fixes, so it never
/// goes stale. Tests keep one cache per thread so a test's reduction counts stay its own.
#[cfg(not(test))]
static VERIFIED_CHECKPOINTS: std::sync::Mutex<BTreeMap<GovernanceOpId, bool>> =
    std::sync::Mutex::new(BTreeMap::new());

#[cfg(test)]
thread_local! {
    static VERIFIED_CHECKPOINTS: std::cell::RefCell<BTreeMap<GovernanceOpId, bool>> =
        const { std::cell::RefCell::new(BTreeMap::new()) };
}

fn with_verified_checkpoints<R>(f: impl FnOnce(&mut BTreeMap<GovernanceOpId, bool>) -> R) -> R {
    #[cfg(not(test))]
    {
        let mut cache = VERIFIED_CHECKPOINTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        f(&mut cache)
    }
    #[cfg(test)]
    {
        VERIFIED_CHECKPOINTS.with(|cache| f(&mut cache.borrow_mut()))
    }
}

fn cached_verdict(id: GovernanceOpId) -> Option<bool> {
    with_verified_checkpoints(|cache| cache.get(&id).copied())
}

fn cache_verdict(id: GovernanceOpId, valid: bool) {
    with_verified_checkpoints(|cache| {
        if cache.len() >= VERIFIED_CHECKPOINT_CACHE_ENTRIES {
            cache.clear();
        }
        cache.insert(id, valid);
    });
}

/// G2: each accepted checkpoint whose covered operations this set holds must state exactly what
/// they reduce to; otherwise it is rejected. The checkpoint a pruned closure starts from is
/// trusted on its root signature.
pub(super) fn validate_checkpoints<F: Family>(
    nodes: &BTreeMap<GovernanceOpId, Node<'_, F>>,
    statuses: &mut BTreeMap<GovernanceOpId, DagStatus>,
    max_steps: usize,
    steps: &mut usize,
    verified: &mut CheckpointVerdicts,
) -> Result<(), GovernanceReduceError> {
    for id in ordered_ids::<F>(nodes) {
        let current = node(nodes, &id)?;
        if current.seed().is_none_or(|seed| seed.more_parts)
            || !matches!(statuses.get(&id), Some(DagStatus::Accepted))
        {
            continue;
        }
        let Some(group) = checkpoint_group(nodes, id) else {
            statuses.insert(
                id,
                DagStatus::Rejected(GovernanceRejectionReason::InvalidCheckpoint),
            );
            continue;
        };
        let seed = &group.seed;
        let first = node(nodes, &group.first)?;
        if first.rootless
            || first
                .parents()
                .iter()
                .any(|parent| !matches!(statuses.get(parent), Some(DagStatus::Accepted)))
        {
            continue;
        }
        let valid = match verified.get(&id).copied().or_else(|| cached_verdict(id)) {
            Some(valid) => {
                verified.insert(id, valid);
                valid
            }
            None => {
                let sub =
                    covered_graph(nodes, statuses, first.parents(), max_steps, steps, verified)?;
                #[cfg(test)]
                record_covered_operations(sub.len());
                // The checkpoint states the chained count and digest, so it is checked the way
                // every holder reduces, even under the test oracle.
                #[cfg(test)]
                let oracle = KEEP_EVERYTHING_ORACLE.replace(false);
                let reduction =
                    reduce_with_checkpoints::<F>(&sub, BTreeMap::new(), max_steps, steps, verified);
                #[cfg(test)]
                KEEP_EVERYTHING_ORACLE.set(oracle);
                let reduction = reduction?;
                let valid = reduction.rejected.is_empty()
                    && reduction.buffered.is_empty()
                    && reduction.accepted_count == seed.base_accepted_count as usize
                    && reduction.accepted_digest == seed.covered_digest
                    && checkpoint_table(&reduction.devices, &reduction.removed_generations)
                        .is_some_and(|table| table == seed.table);
                verified.insert(id, valid);
                cache_verdict(id, valid);
                valid
            }
        };
        if !valid {
            statuses.insert(
                id,
                DagStatus::Rejected(GovernanceRejectionReason::InvalidCheckpoint),
            );
        }
    }
    Ok(())
}

/// The graph a checkpoint over `heads` is checked against (M1): the causal past of `heads`, cut
/// at the highest nested checkpoint already found valid when everything walked descends from it.
/// That checkpoint's first part then starts the graph (rootless, as on a holder that pruned below
/// it), so each checkpoint is checked against the operations since the one before it and a
/// history with many checkpoints is checked in linear work. A valid checkpoint states exactly
/// what its covered operations reduce to, so the cut graph reduces to the same verdict as the
/// whole past. When the walk reaches a root past the cut (an operation concurrent with the nested
/// checkpoint), the whole past is used.
fn covered_graph<'op, F: Family>(
    nodes: &BTreeMap<GovernanceOpId, Node<'op, F>>,
    statuses: &BTreeMap<GovernanceOpId, DagStatus>,
    heads: &[GovernanceOpId],
    max_steps: usize,
    steps: &mut usize,
    verified: &CheckpointVerdicts,
) -> Result<BTreeMap<GovernanceOpId, Node<'op, F>>, GovernanceReduceError> {
    let height = |id: &GovernanceOpId| node(nodes, id).map(|node| node.body().logical_height);
    let mut walked = BTreeSet::new();
    let mut pending = std::collections::BinaryHeap::new();
    for head in heads {
        pending.push((height(head)?, *head));
    }
    let mut cut = None;
    let mut rooted = false;
    // Highest first: a checkpoint is met before its parts and before what it covers.
    while let Some((_, current)) = pending.pop() {
        if !walked.insert(current) {
            continue;
        }
        consume_ancestry_step(steps, max_steps)?;
        let current_node = node(nodes, &current)?;
        if cut.is_none()
            && current_node.seed().is_some_and(|seed| !seed.more_parts)
            && matches!(statuses.get(&current), Some(DagStatus::Accepted))
            && verified
                .get(&current)
                .copied()
                .or_else(|| cached_verdict(current))
                == Some(true)
            && let Some(group) = checkpoint_group(nodes, current)
        {
            cut = Some(group.first);
        }
        if cut == Some(current) {
            continue;
        }
        let parents = current_node.parents();
        // A root other than the cut: something walked does not descend from the cut.
        rooted |= parents.is_empty();
        if rooted && cut.is_some() {
            break;
        }
        for parent in parents {
            pending.push((height(parent)?, *parent));
        }
    }
    let (walked, cut) = if rooted && cut.is_some() {
        (closure_of(nodes, heads, max_steps, steps)?, None)
    } else {
        (walked, cut)
    };
    let mut sub = BTreeMap::new();
    for id in &walked {
        let mut copy = Node::clone(node(nodes, id)?);
        if cut == Some(*id) {
            copy.rootless = true;
        }
        sub.insert(*id, copy);
    }
    Ok(sub)
}

#[cfg(test)]
thread_local! {
    /// Test counter: operations checkpoint checks reduced (M1).
    pub(crate) static COVERED_OPERATIONS: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn record_covered_operations(count: usize) {
    COVERED_OPERATIONS.with(|counter| counter.set(counter.get() + count));
}

/// Tests only: forget every cached checkpoint verdict of this thread.
#[cfg(test)]
pub(crate) fn forget_checkpoint_verdicts() {
    with_verified_checkpoints(BTreeMap::clear);
}

/// The checkpoint a reduction starts from (its first part's id), its whole seed, and the
/// operations at or above its first part.
pub(super) struct Base<A> {
    pub(super) id: GovernanceOpId,
    pub(super) seed: Arc<Seed<A>>,
    pub(super) above: BTreeSet<GovernanceOpId>,
}

/// The highest accepted checkpoint (the smallest id on a tie) that closes everything below it:
/// every accepted operation is covered by it, is it, or descends from it.
pub(super) fn select_base<F: Family>(
    nodes: &BTreeMap<GovernanceOpId, Node<'_, F>>,
    statuses: &BTreeMap<GovernanceOpId, DagStatus>,
    max_steps: usize,
    steps: &mut usize,
) -> Result<Option<Base<F::Authorization>>, GovernanceReduceError> {
    let accepted = |id: &GovernanceOpId| matches!(statuses.get(id), Some(DagStatus::Accepted));
    let mut candidates = nodes
        .iter()
        .filter(|(id, node)| node.seed().is_some_and(|seed| !seed.more_parts) && accepted(id))
        .map(|(id, node)| (std::cmp::Reverse(node.body().logical_height), *id))
        .collect::<Vec<_>>();
    if candidates.is_empty() {
        return Ok(None);
    }
    candidates.sort_unstable();
    let accepted_count = nodes.keys().filter(|id| accepted(id)).count();
    let mut children = BTreeMap::<GovernanceOpId, Vec<GovernanceOpId>>::new();
    for (id, node) in nodes.iter().filter(|(id, _)| accepted(id)) {
        for parent in node.parents() {
            children.entry(*parent).or_default().push(*id);
        }
    }
    let cuts = Cuts::new(nodes, &accepted, &children);
    for (_, last) in candidates {
        let Some(group) = checkpoint_group(nodes, last) else {
            continue;
        };
        if group
            .first
            .ne(&last)
            .then(|| accepted(&group.first))
            .is_some_and(|accepted| !accepted)
        {
            continue;
        }
        let id = group.first;
        // MAJOR 4: a candidate the accepted graph does not pass through alone is refused in
        // constant time; only one that does is walked, so a set holding many checkpoints that
        // all fail costs one pass, not one pass per checkpoint.
        if !cuts.is_cut(&id) {
            continue;
        }
        let covered = closure_of(nodes, node(nodes, &id)?.parents(), max_steps, steps)?;
        let mut above = BTreeSet::new();
        let mut pending = vec![id];
        while let Some(current) = pending.pop() {
            if !above.insert(current) {
                continue;
            }
            consume_ancestry_step(steps, max_steps)?;
            pending.extend(children.get(&current).into_iter().flatten().copied());
        }
        // Everything above must reach what the checkpoint covers only through it: an operation
        // above that also names a covered parent could not be checked by a holder that pruned.
        let closed = above
            .iter()
            .filter(|above_id| **above_id != id)
            .all(|above_id| {
                nodes
                    .get(above_id)
                    .is_some_and(|node| node.parents().iter().all(|parent| above.contains(parent)))
            });
        if closed && covered.len() + above.len() == accepted_count {
            return Ok(Some(Base {
                id,
                seed: group.seed,
                above,
            }));
        }
    }
    Ok(None)
}

/// Which accepted operations the accepted graph passes through alone, in one pass: in the
/// order by height and id, an operation is a cut when no accepted edge jumps over it and no
/// accepted operation before it is a head. Every operation before a cut is then in its causal
/// past and every operation after it descends from it only through it, which a base needs
/// (`select_base` still checks the one it picks in full).
struct Cuts {
    position: BTreeMap<GovernanceOpId, usize>,
    /// Accepted edges spanning each position (a parent before it, a child after it).
    spanning: Vec<i64>,
    /// Accepted heads strictly before each position.
    heads_before: Vec<usize>,
}

impl Cuts {
    fn new<F: Family>(
        nodes: &BTreeMap<GovernanceOpId, Node<'_, F>>,
        accepted: &impl Fn(&GovernanceOpId) -> bool,
        children: &BTreeMap<GovernanceOpId, Vec<GovernanceOpId>>,
    ) -> Self {
        let mut order = nodes
            .iter()
            .filter(|(id, _)| accepted(id))
            .map(|(id, node)| (node.body().logical_height, *id))
            .collect::<Vec<_>>();
        order.sort_unstable();
        let position = order
            .iter()
            .enumerate()
            .map(|(index, (_, id))| (*id, index))
            .collect::<BTreeMap<_, _>>();
        let mut delta = vec![0_i64; order.len() + 1];
        for (index, (_, id)) in order.iter().enumerate() {
            for parent in nodes.get(id).map(|node| node.parents()).unwrap_or_default() {
                if let Some(&from) = position.get(parent)
                    && from + 1 < index
                {
                    delta[from + 1] += 1;
                    delta[index] -= 1;
                }
            }
        }
        let mut spanning = Vec::with_capacity(order.len());
        let mut heads_before = Vec::with_capacity(order.len());
        let (mut open, mut heads) = (0_i64, 0_usize);
        for (index, (_, id)) in order.iter().enumerate() {
            open += delta[index];
            spanning.push(open);
            heads_before.push(heads);
            if children.get(id).is_none_or(Vec::is_empty) {
                heads += 1;
            }
        }
        Self {
            position,
            spanning,
            heads_before,
        }
    }

    fn is_cut(&self, id: &GovernanceOpId) -> bool {
        self.position
            .get(id)
            .is_some_and(|&index| self.spanning[index] == 0 && self.heads_before[index] == 0)
    }
}

/// Why no checkpoint can be written over a governance set.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum GovernanceCheckpointError {
    #[error("governance holds no accepted operation to checkpoint")]
    Empty,
    #[error("governance accepted count exceeds u32")]
    CountOverflow,
    #[error("the checkpoint's device table does not fit its bounds")]
    TableTooLarge,
    #[error("the checkpoint could not be signed by this account's root")]
    Signing,
}

/// The parts of a checkpoint over all of `complete`'s heads: what its operations reduce to,
/// split so each part fits one operation. Sign the first with
/// `RootSigningKey::sign_governance_checkpoint` over `complete.reduction().governance_heads` at
/// one above their highest logical height, and each next part over the part before it.
pub fn governance_checkpoint_payloads(
    complete: &CompleteGovernance,
) -> Result<Vec<GovernanceCheckpointPayload>, GovernanceCheckpointError> {
    let reduction = complete.reduction();
    if reduction.accepted_count == 0 || reduction.governance_heads.is_empty() {
        return Err(GovernanceCheckpointError::Empty);
    }
    let table = checkpoint_table(&reduction.devices, &reduction.removed_generations)
        .ok_or(GovernanceCheckpointError::TableTooLarge)?;
    let base_accepted_count = u32::try_from(reduction.accepted_count)
        .map_err(|_| GovernanceCheckpointError::CountOverflow)?;
    let part = |devices: Vec<CheckpointDevice>, more_parts: bool| {
        Ok::<_, GovernanceCheckpointError>(GovernanceCheckpointPayload {
            version: WireVersion::new(),
            base_accepted_count,
            covered_digest: reduction.accepted_digest,
            devices: hub_core::bounded::BoundedVec::new(devices)
                .map_err(|_| GovernanceCheckpointError::TableTooLarge)?,
            more_parts,
            ext: Default::default(),
        })
    };
    // A part's size is its fields without devices, the device count's length prefix and each
    // device's own encoding: each device is encoded once, so splitting is linear in the table.
    let empty = encode_canonical_body(&part(Vec::new(), false)?)
        .map_err(|_| GovernanceCheckpointError::TableTooLarge)?
        .len()
        - varint_len(0);
    let size = |count: usize, devices_bytes: usize| empty + varint_len(count) + devices_bytes;
    let mut parts = Vec::new();
    let mut run = Vec::new();
    let mut run_bytes = 0_usize;
    for device in table {
        let device_bytes = postcard::to_allocvec(&device)
            .map_err(|_| GovernanceCheckpointError::TableTooLarge)?
            .len();
        if size(1, device_bytes) > CHECKPOINT_PART_BYTES {
            // One device's generations alone exceed a part.
            return Err(GovernanceCheckpointError::TableTooLarge);
        }
        if size(run.len() + 1, run_bytes + device_bytes) > CHECKPOINT_PART_BYTES {
            parts.push(part(std::mem::take(&mut run), true)?);
            run_bytes = 0;
        }
        run.push(device);
        run_bytes += device_bytes;
    }
    parts.push(part(run, false)?);
    if parts.iter().any(|payload| {
        !encode_canonical_body(payload).is_ok_and(|bytes| bytes.len() <= CHECKPOINT_PART_BYTES)
    }) {
        return Err(GovernanceCheckpointError::TableTooLarge);
    }
    Ok(parts)
}

/// The length of the LEB128 prefix postcard writes for a sequence of `count` items.
fn varint_len(count: usize) -> usize {
    let mut len = 1;
    let mut rest = count >> 7;
    while rest > 0 {
        len += 1;
        rest >>= 7;
    }
    len
}

/// What one checkpoint part may encode to, leaving room in its payload budget.
const CHECKPOINT_PART_BYTES: usize = hub_core::limits::GOVERNANCE_CHECKPOINT_PART_BYTES - 1_024;

/// The fewest governance operations above the current base at which a root holder writes a
/// checkpoint.
///
/// A checkpoint restates every device generation the account ever had (its table), so writing
/// one costs about the table's size. It is due once the operations at or above the current base
/// (every accepted operation without one) reach the larger of this floor and the table's size:
/// each checkpoint is then paid for by at least as many new operations as it restates, so the
/// work over the account's life stays linear in its operations, never one table per event. The
/// count is of operations above the base, not of held ones: a device that cannot prune (a lost
/// device that stays authorized never states it saw the base) still holds everything, and would
/// otherwise checkpoint at every pairing (M1). Sixty-four is about twenty pairing cycles
/// (authorize, activate, remove), so an account that pairs rarely is not checkpointed at every
/// pairing, and what a device stores above its base stays small.
///
/// bound: object -- a write cadence; operations above the base past it are closed by the next
/// pairing or restore, never refused.
pub const GOVERNANCE_CHECKPOINT_CADENCE: usize = 64;

/// Whether a holder of the root should close `complete` with a checkpoint now.
#[must_use]
pub fn governance_checkpoint_due(complete: &CompleteGovernance) -> bool {
    let reduction = complete.reduction();
    if reduction.accepted_count == 0
        || reduction.governance_heads.is_empty()
        || !reduction.buffered.is_empty()
        || reduction.needs_newer_app()
    {
        return false;
    }
    let table = reduction
        .devices
        .iter()
        .map(|device| device.generations.len())
        .sum::<usize>()
        .saturating_add(
            reduction
                .removed_generations
                .values()
                .map(BTreeSet::len)
                .sum::<usize>(),
        );
    let above_base = if reduction.base_checkpoint.is_some() {
        reduction.above_base.len()
    } else {
        reduction.accepted.len()
    };
    above_base >= GOVERNANCE_CHECKPOINT_CADENCE.max(table)
}

/// The signed parts of a checkpoint over all of `complete`'s heads: the first over the heads at
/// one above their highest logical height, each next part over the part before it. The last
/// part is the checkpoint.
pub fn sign_governance_checkpoint(
    root: &hub_crypto::RootSigningKey,
    complete: &CompleteGovernance,
) -> Result<Vec<GovernanceEnvelope>, GovernanceCheckpointError> {
    let reduction = complete.reduction();
    if root.account_id() != reduction.account_id {
        return Err(GovernanceCheckpointError::Signing);
    }
    let payloads = governance_checkpoint_payloads(complete)?;
    let heads = reduction.governance_heads.clone();
    let mut height = reduction
        .accepted
        .iter()
        .filter(|node| heads.contains(&node.governance_op_id))
        .map(|node| node.logical_height)
        .max()
        .ok_or(GovernanceCheckpointError::Empty)?;
    let mut parents = heads;
    let mut parts = Vec::with_capacity(payloads.len());
    for payload in &payloads {
        height = height
            .checked_add(1)
            .ok_or(GovernanceCheckpointError::Signing)?;
        let part = root
            .sign_governance_checkpoint(
                payload,
                hub_core::governance::GovernanceRefs::new(parents)
                    .map_err(|_| GovernanceCheckpointError::Signing)?,
                height,
            )
            .map_err(|_| GovernanceCheckpointError::Signing)?;
        parents = vec![part.unsigned.governance_op_id];
        parts.push(part);
    }
    Ok(parts)
}
