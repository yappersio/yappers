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
        let valid = match verified.get(&id) {
            Some(valid) => *valid,
            None => {
                let covered = closure_of(nodes, first.parents(), max_steps, steps)?;
                let mut sub = BTreeMap::new();
                for covered_id in &covered {
                    sub.insert(*covered_id, Node::clone(node(nodes, covered_id)?));
                }
                // The checkpoint states the chained count and digest, so it is checked the way
                // every holder reduces, even under the test oracle.
                #[cfg(test)]
                let oracle = KEEP_EVERYTHING_ORACLE.replace(false);
                let reduction = reduce_with_checkpoints::<F>(
                    &sub,
                    BTreeMap::new(),
                    max_steps,
                    steps,
                    verified,
                );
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
        let closed = above.iter().filter(|above_id| **above_id != id).all(|above_id| {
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

/// Why no checkpoint can be written over a governance set.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum GovernanceCheckpointError {
    #[error("governance holds no accepted operation to checkpoint")]
    Empty,
    #[error("governance accepted count exceeds u32")]
    CountOverflow,
    #[error("the checkpoint's device table does not fit its bounds")]
    TableTooLarge,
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
    let fits = |payload: &GovernanceCheckpointPayload| {
        encode_canonical_body(payload).is_ok_and(|bytes| bytes.len() <= CHECKPOINT_PART_BYTES)
    };
    let mut parts = Vec::new();
    let mut run = Vec::new();
    for device in table {
        run.push(device);
        if !fits(&part(run.clone(), true)?) {
            let device = run.pop().ok_or(GovernanceCheckpointError::TableTooLarge)?;
            if run.is_empty() {
                // One device's generations alone exceed a part.
                return Err(GovernanceCheckpointError::TableTooLarge);
            }
            parts.push(part(std::mem::take(&mut run), true)?);
            run.push(device);
        }
    }
    parts.push(part(run, false)?);
    Ok(parts)
}

/// What one checkpoint part may encode to, leaving room in the action payload budget.
const CHECKPOINT_PART_BYTES: usize = hub_core::limits::GOVERNANCE_ACTION_PAYLOAD_BYTES - 1_024;
