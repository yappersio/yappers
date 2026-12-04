//! Shared governance engine implementation.

use super::*;

pub(super) fn reduce_semantic_governance<F: Family>(
    _account_id: AccountId,
    nodes: &BTreeMap<GovernanceOpId, Node<'_, F>>,
    statuses: BTreeMap<GovernanceOpId, DagStatus>,
) -> Result<SemanticReduction<F::Authorization>, GovernanceReduceError> {
    reduce_semantic_governance_with_work::<F>(
        _account_id,
        nodes,
        statuses,
        MAX_ANCESTRY_STEPS,
        &mut 0,
    )
}
pub(super) fn reduce_semantic_governance_with_work<F: Family>(
    _account_id: AccountId,
    nodes: &BTreeMap<GovernanceOpId, Node<'_, F>>,
    statuses: BTreeMap<GovernanceOpId, DagStatus>,
    max_steps: usize,
    ancestry_steps: &mut usize,
) -> Result<SemanticReduction<F::Authorization>, GovernanceReduceError> {
    reduce_with_checkpoints::<F>(
        nodes,
        statuses,
        max_steps,
        ancestry_steps,
        &mut BTreeMap::new(),
    )
}

/// The whole reduction. Checkpoints over operations the set holds are checked against them
/// (G2); then, when one checkpoint closes everything below it, the set reduces from that
/// checkpoint's seed exactly as a device that holds only the checkpoint and what is above it
/// does, so both derive the same authority. Otherwise the whole set reduces as one graph and a
/// checkpoint is a link that changes no device state.
pub(super) fn reduce_with_checkpoints<F: Family>(
    nodes: &BTreeMap<GovernanceOpId, Node<'_, F>>,
    mut statuses: BTreeMap<GovernanceOpId, DagStatus>,
    max_steps: usize,
    ancestry_steps: &mut usize,
    verified: &mut CheckpointVerdicts,
) -> Result<SemanticReduction<F::Authorization>, GovernanceReduceError> {
    #[cfg(test)]
    record_reduction();
    reduce_dag::<F>(nodes, &mut statuses)?;
    validate_checkpoints::<F>(nodes, &mut statuses, max_steps, ancestry_steps, verified)?;
    propagate_rejections::<F>(nodes, &mut statuses)?;
    #[cfg(test)]
    let use_base = !KEEP_EVERYTHING_ORACLE.get();
    #[cfg(not(test))]
    let use_base = true;
    if let Some(base) =
        select_base::<F>(nodes, &statuses, max_steps, ancestry_steps)?.filter(|_| use_base)
    {
        return reduce_from_base::<F>(nodes, statuses, base, max_steps, ancestry_steps);
    }
    // A closure that starts from a checkpoint part with no complete checkpoint above it lacks
    // its seed: everything in it waits, never reducing to a different authority.
    if let Some((root, parents)) = nodes
        .iter()
        .find(|(_, node)| node.rootless)
        .map(|(id, node)| (*id, node.body().parents.as_slice().to_vec()))
    {
        for (id, status) in &mut statuses {
            if matches!(status, DagStatus::Accepted) {
                *status = DagStatus::Buffered(if *id == root {
                    parents.clone()
                } else {
                    vec![root]
                });
            }
        }
    }
    let void = validate_device_activations::<F>(nodes, &mut statuses, max_steps, ancestry_steps)?;
    validate_device_signed_links::<F>(nodes, &mut statuses, max_steps, ancestry_steps, &void)?;

    let accepted_ids = ordered_ids::<F>(nodes)
        .into_iter()
        .filter(|id| matches!(statuses.get(id), Some(DagStatus::Accepted)))
        .collect::<Vec<_>>();
    let devices =
        reduce_devices::<F>(&accepted_ids, nodes, max_steps, ancestry_steps, None, &void)?;
    finish_reduction::<F>(
        nodes,
        &statuses,
        &accepted_ids,
        &accepted_ids,
        None,
        devices,
        void,
    )
}

#[cfg(test)]
thread_local! {
    /// Tests only: reduce every set as one graph, checkpoints as links (the oracle the
    /// checkpoint-rooted reduction must equal).
    pub(crate) static KEEP_EVERYTHING_ORACLE: Cell<bool> = const { Cell::new(false) };
}

/// The reduction of `above` (the base checkpoint and everything that descends from it) on top
/// of the base's seed; every other accepted operation is covered by the base.
fn reduce_from_base<F: Family>(
    nodes: &BTreeMap<GovernanceOpId, Node<'_, F>>,
    mut statuses: BTreeMap<GovernanceOpId, DagStatus>,
    base: Base<F::Authorization>,
    max_steps: usize,
    ancestry_steps: &mut usize,
) -> Result<SemanticReduction<F::Authorization>, GovernanceReduceError> {
    let mut above = BTreeMap::new();
    for id in &base.above {
        let mut copy = Node::clone(node(nodes, id)?);
        copy.rootless = *id == base.id;
        if copy.rootless {
            // The reduction above reads the whole table from the node it starts from.
            copy.action = Action::Checkpoint(Arc::clone(&base.seed));
        }
        above.insert(*id, copy);
    }
    let mut above_statuses = base
        .above
        .iter()
        .map(|id| (*id, DagStatus::Accepted))
        .collect::<BTreeMap<_, _>>();
    let void =
        validate_device_activations::<F>(&above, &mut above_statuses, max_steps, ancestry_steps)?;
    validate_device_signed_links::<F>(
        &above,
        &mut above_statuses,
        max_steps,
        ancestry_steps,
        &void,
    )?;
    statuses.extend(
        above_statuses
            .iter()
            .map(|(id, status)| (*id, status.clone())),
    );
    let accepted_above = ordered_ids::<F>(&above)
        .into_iter()
        .filter(|id| matches!(above_statuses.get(id), Some(DagStatus::Accepted)))
        .collect::<Vec<_>>();
    let accepted_ids = ordered_ids::<F>(nodes)
        .into_iter()
        .filter(|id| matches!(statuses.get(id), Some(DagStatus::Accepted)))
        .collect::<Vec<_>>();
    let devices = reduce_devices::<F>(
        &accepted_above,
        &above,
        max_steps,
        ancestry_steps,
        None,
        &void,
    )?;
    let seed = base.seed;
    finish_reduction::<F>(
        nodes,
        &statuses,
        &accepted_ids,
        &accepted_above,
        Some((base.id, &seed)),
        devices,
        void,
    )
}

fn finish_reduction<F: Family>(
    nodes: &BTreeMap<GovernanceOpId, Node<'_, F>>,
    statuses: &BTreeMap<GovernanceOpId, DagStatus>,
    accepted_ids: &[GovernanceOpId],
    counted: &[GovernanceOpId],
    base: Option<(GovernanceOpId, &Seed<F::Authorization>)>,
    devices: Vec<DeviceGovernanceState<F::Authorization>>,
    void: BTreeSet<GovernanceOpId>,
) -> Result<SemanticReduction<F::Authorization>, GovernanceReduceError> {
    let accepted = accepted_ids
        .iter()
        .map(|id| {
            Ok(AcceptedGovernanceNode {
                governance_op_id: *id,
                logical_height: node(nodes, id)?.body().logical_height,
            })
        })
        .collect::<Result<Vec<_>, GovernanceReduceError>>()?;
    let mut removed_generations = base
        .map(|(_, seed)| seed.removed.clone())
        .unwrap_or_default();
    for id in counted {
        if let Action::RevokeWithLanes(payload) = &node(nodes, id)?.action {
            removed_generations
                .entry(payload.device_id)
                .or_default()
                .insert(payload.device_generation);
        }
    }
    let base_unseen_by = match base {
        Some(_) => unseen_generations(nodes, counted, &devices)?,
        None => Vec::new(),
    };
    let prunable_base = base
        .filter(|_| base_unseen_by.is_empty())
        .map(|(base_id, _)| base_id);
    let accepted_count = base
        .map_or(0, |(_, seed)| seed.base_accepted_count as usize)
        .checked_add(counted.len())
        .ok_or(GovernanceReduceError::InternalInvariant)?;
    Ok(SemanticReduction {
        accepted,
        buffered: collect_buffered(statuses),
        rejected: collect_rejected(statuses),
        governance_heads: governance_heads::<F>(accepted_ids, nodes)?,
        devices,
        void_activations: void.into_iter().collect(),
        accepted_count,
        base_checkpoint: base.map(|(id, _)| id),
        prunable_base,
        base_unseen_by,
        above_base: base
            .map(|_| counted.iter().copied().collect())
            .unwrap_or_default(),
        accepted_digest: chain_digest(base.map(|(_, seed)| seed.covered_digest), counted),
        removed_generations,
    })
}

/// The active or pending device generations that have not seen the base checkpoint; the base is
/// prunable once there is none. A generation saw it when it signed an accepted checkpoint seen
/// that descends from the base, or when it was authorized above the base.
/// `above` is the base and the accepted operations that descend from it. A device's checkpoint
/// seen descends from everything that device held when it signed, so once each live generation
/// has one, no operation concurrent with the base that a live device carries can still arrive
/// at a holder that dropped the operations below the base. A lost device that stays authorized
/// keeps everything stored until it is removed.
fn unseen_generations<F: Family>(
    nodes: &BTreeMap<GovernanceOpId, Node<'_, F>>,
    above: &[GovernanceOpId],
    devices: &[DeviceGovernanceState<F::Authorization>],
) -> Result<Vec<(DeviceId, u32)>, GovernanceReduceError> {
    let mut seen = BTreeSet::new();
    for id in above {
        if let Action::CheckpointSeen(payload) = &node(nodes, id)?.action {
            seen.insert((payload.device_id, payload.device_generation));
        }
    }
    let above = above.iter().collect::<BTreeSet<_>>();
    Ok(devices
        .iter()
        .flat_map(|device| {
            device
                .generations
                .iter()
                .filter(|generation| generation.active || generation.pending)
                .filter(|generation| {
                    !seen.contains(&(device.device_id, generation.device_generation))
                        && !generation
                            .selected_authorization_id
                            .is_some_and(|authorization| above.contains(&authorization))
                })
                .map(|generation| (device.device_id, generation.device_generation))
        })
        .collect())
}

/// Rejects every accepted operation that rests on a rejected one, in height order.
fn propagate_rejections<F: Family>(
    nodes: &BTreeMap<GovernanceOpId, Node<'_, F>>,
    statuses: &mut BTreeMap<GovernanceOpId, DagStatus>,
) -> Result<(), GovernanceReduceError> {
    for id in ordered_ids::<F>(nodes) {
        if !matches!(statuses.get(&id), Some(DagStatus::Accepted)) {
            continue;
        }
        if let Some(parent) = node(nodes, &id)?
            .parents()
            .iter()
            .filter(|parent| matches!(statuses.get(parent), Some(DagStatus::Rejected(_))))
            .min()
            .copied()
        {
            statuses.insert(
                id,
                DagStatus::Rejected(GovernanceRejectionReason::InvalidParent { parent }),
            );
        }
    }
    Ok(())
}

pub(super) fn enforce_governance_operation_limit(
    actual: usize,
) -> Result<(), GovernanceReduceError> {
    if actual > MAX_GOVERNANCE_OPERATIONS {
        return Err(GovernanceReduceError::InputLimit {
            actual,
            limit: MAX_GOVERNANCE_OPERATIONS,
        });
    }
    Ok(())
}

pub(super) fn consume_ancestry_step(
    steps: &mut usize,
    max_ancestry_steps: usize,
) -> Result<(), GovernanceReduceError> {
    *steps = steps
        .checked_add(1)
        .ok_or(GovernanceReduceError::AncestryWorkLimit {
            limit: max_ancestry_steps,
        })?;
    if *steps > max_ancestry_steps {
        return Err(GovernanceReduceError::AncestryWorkLimit {
            limit: max_ancestry_steps,
        });
    }
    Ok(())
}

/// Device signatures confer only possession. Authority comes from the selected
/// schema-2 authorization in this node's causal past, before any generation freeze.
/// Returns the accepted activations the whole set voids ([`void_activations`]).
pub(super) fn validate_device_activations<F: Family>(
    nodes: &BTreeMap<GovernanceOpId, Node<'_, F>>,
    statuses: &mut BTreeMap<GovernanceOpId, DagStatus>,
    max_ancestry_steps: usize,
    steps: &mut usize,
) -> Result<BTreeSet<GovernanceOpId>, GovernanceReduceError> {
    let ordered = ordered_ids::<F>(nodes);
    // Activations cannot change authorizations or freezes. Collapse their
    // ancestry to root frontiers and validate each distinct root past/device
    // once. Never scan unrelated root branches to validate an activation.
    let mut root_frontiers = BTreeMap::<GovernanceOpId, Arc<Vec<GovernanceOpId>>>::new();
    let mut selected_cache = BTreeMap::new();
    for id in ordered.iter().copied() {
        if !matches!(statuses.get(&id), Some(DagStatus::Accepted)) {
            continue;
        }
        if let Some(parent) = node(nodes, &id)?
            .parents()
            .iter()
            .find(|parent| matches!(statuses.get(parent), Some(DagStatus::Rejected(_))))
        {
            statuses.insert(
                id,
                DagStatus::Rejected(GovernanceRejectionReason::InvalidParent { parent: *parent }),
            );
            continue;
        }
        let Action::Activate(payload) = &node(nodes, &id)?.action else {
            root_frontiers.insert(id, Arc::new(vec![id]));
            continue;
        };
        let hub_core::governance::GovernanceSigner::Device { signing_public_key } =
            node(nodes, &id)?.signer()
        else {
            statuses.insert(
                id,
                DagStatus::Rejected(GovernanceRejectionReason::InvalidActivation),
            );
            continue;
        };
        let parents = node(nodes, &id)?.parents();
        let parent_frontiers = parents
            .iter()
            .map(|parent| {
                root_frontiers
                    .get(parent)
                    .ok_or(GovernanceReduceError::InternalInvariant)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let frontier = match parent_frontiers.first() {
            Some(first)
                if parent_frontiers
                    .iter()
                    .all(|other| Arc::ptr_eq(first, other)) =>
            {
                Arc::clone(first)
            }
            _ => {
                let roots: BTreeSet<_> = parent_frontiers
                    .iter()
                    .flat_map(|frontier| frontier.iter().copied())
                    .collect();
                Arc::new(roots.into_iter().collect())
            }
        };
        let selected = match selected_cache.entry((frontier, payload.device_id)) {
            std::collections::btree_map::Entry::Occupied(entry) => {
                // Reuse the canonical frontier even when different parent lists
                // reached it, so redundant activation parents need no set union.
                root_frontiers.insert(id, Arc::clone(&entry.key().0));
                // Cache lookup/union work is bounded by the root frontier,
                // never the number of repeated activations below it.
                for _ in entry.key().0.iter() {
                    consume_ancestry_step(steps, max_ancestry_steps)?;
                }
                entry.into_mut()
            }
            std::collections::btree_map::Entry::Vacant(entry) => {
                root_frontiers.insert(id, Arc::clone(&entry.key().0));
                let mut causal = BTreeSet::new();
                let mut pending = entry.key().0.as_ref().clone();
                while let Some(root) = pending.pop() {
                    if !causal.insert(root) {
                        continue;
                    }
                    consume_ancestry_step(steps, max_ancestry_steps)?;
                    for parent in node(nodes, &root)?.parents() {
                        pending.extend(
                            root_frontiers
                                .get(parent)
                                .ok_or(GovernanceReduceError::InternalInvariant)?
                                .iter()
                                .copied(),
                        );
                    }
                }
                let devices = reduce_devices::<F>(
                    &causal.into_iter().collect::<Vec<_>>(),
                    nodes,
                    max_ancestry_steps,
                    steps,
                    Some(payload.device_id),
                    &BTreeSet::new(),
                )?;
                let selected = devices
                    .into_iter()
                    .find(|device| device.device_id == payload.device_id)
                    .and_then(|device| device.generations.into_iter().last());
                entry.insert(selected)
            }
        }
        .as_ref();
        let valid = selected.is_some_and(|generation| {
            generation.device_generation == payload.device_generation
                && !generation.conflicting_authorizations
                && generation.freezes.is_empty()
                && generation.selected_authorization_id == Some(payload.authorization_op_id)
                && generation
                    .authorization
                    .as_ref()
                    .is_some_and(|authorization| authorization.signing_key() == signing_public_key)
                && generation.requires_activation
        });
        if !valid {
            statuses.insert(
                id,
                DagStatus::Rejected(GovernanceRejectionReason::InvalidActivation),
            );
        }
    }
    void_activations::<F>(nodes, statuses, &ordered, max_ancestry_steps, steps)
}

/// `id` and every operation in its causal past.
fn causal_past<F: Family>(
    nodes: &BTreeMap<GovernanceOpId, Node<'_, F>>,
    id: GovernanceOpId,
    max_ancestry_steps: usize,
    steps: &mut usize,
) -> Result<BTreeSet<GovernanceOpId>, GovernanceReduceError> {
    let mut past = BTreeSet::new();
    let mut pending = vec![id];
    while let Some(current) = pending.pop() {
        if !past.insert(current) {
            continue;
        }
        consume_ancestry_step(steps, max_ancestry_steps)?;
        pending.extend(node(nodes, &current)?.parents().iter().copied());
    }
    Ok(past)
}

/// The accepted activations the whole validated set voids (security finding #4). A void
/// activation stays accepted -- closures, heads and manifests never shrink, so every device and
/// friend converges whatever it held first -- but it is never its generation's activation:
/// - one a removal of its device generation anywhere in the set did not see, so a removed device
///   activates nothing below its removal;
/// - one with another activation of its (device, generation, authorization) in its causal past,
///   so a repeat adds nothing.
///
/// Concurrent first activations of one key all stand: none is chosen by id, so a key holder
/// cannot grind a smaller id to evict the honest activation.
fn void_activations<F: Family>(
    nodes: &BTreeMap<GovernanceOpId, Node<'_, F>>,
    statuses: &BTreeMap<GovernanceOpId, DagStatus>,
    ordered: &[GovernanceOpId],
    max_ancestry_steps: usize,
    steps: &mut usize,
) -> Result<BTreeSet<GovernanceOpId>, GovernanceReduceError> {
    let mut activations = BTreeMap::<(DeviceId, u32, GovernanceOpId), Vec<GovernanceOpId>>::new();
    let mut removals = BTreeMap::<(DeviceId, u32), Vec<GovernanceOpId>>::new();
    for id in ordered {
        if !matches!(statuses.get(id), Some(DagStatus::Accepted)) {
            continue;
        }
        match &node(nodes, id)?.action {
            Action::Activate(payload) => activations
                .entry((
                    payload.device_id,
                    payload.device_generation,
                    payload.authorization_op_id,
                ))
                .or_default()
                .push(*id),
            Action::RevokeWithLanes(payload) => removals
                .entry((payload.device_id, payload.device_generation))
                .or_default()
                .push(*id),
            Action::Authorize(_)
            | Action::Checkpoint(_)
            | Action::CheckpointSeen(_)
            | Action::Ignorable => {}
        }
    }
    let mut void = BTreeSet::new();
    // Above a base checkpoint, the covered operations still count: a covered removal of the
    // generation saw none of these activations, and a covered activation of the same
    // authorization is in each one's causal past.
    if let Some(seed) = base_seed::<F>(nodes) {
        for ((device_id, generation, authorization), ids) in &activations {
            let removed = seed
                .removed
                .get(device_id)
                .is_some_and(|removed| removed.contains(generation));
            let repeated = seed
                .devices
                .get(device_id)
                .and_then(|generations| generations.get((*generation as usize).wrapping_sub(1)))
                .is_some_and(|state| {
                    state.activation_id.is_some()
                        && state.selected_authorization_id == Some(*authorization)
                });
            if removed || repeated {
                void.extend(ids.iter().copied());
            }
        }
    }
    let mut removal_pasts = BTreeMap::<GovernanceOpId, BTreeSet<GovernanceOpId>>::new();
    for ((device_id, generation, _), ids) in &activations {
        for removal in removals
            .get(&(*device_id, *generation))
            .into_iter()
            .flatten()
        {
            if !removal_pasts.contains_key(removal) {
                let past = causal_past(nodes, *removal, max_ancestry_steps, steps)?;
                removal_pasts.insert(*removal, past);
            }
            void.extend(
                ids.iter()
                    .filter(|id| !removal_pasts[removal].contains(id))
                    .copied(),
            );
        }
    }
    let mut reachability = Reachability::<F>::new(nodes, max_ancestry_steps);
    reachability.steps = *steps;
    for ids in activations.values().filter(|ids| ids.len() > 1) {
        let first = reachability.roots(ids)?;
        void.extend(ids.iter().filter(|id| !first.contains(id)).copied());
    }
    *steps = reachability.steps;
    Ok(void)
}

pub(super) fn reduce_dag<F: Family>(
    nodes: &BTreeMap<GovernanceOpId, Node<'_, F>>,
    statuses: &mut BTreeMap<GovernanceOpId, DagStatus>,
) -> Result<(), GovernanceReduceError> {
    let all_ids: BTreeSet<_> = nodes.keys().chain(statuses.keys()).copied().collect();
    let ordered_ids = ordered_ids::<F>(nodes);

    for id in ordered_ids {
        let current = node(nodes, &id)?;
        let body = &current.body();
        let parents = current.parents();
        if current.rootless {
            // The checkpoint a pruned closure starts from: its signature and payload were
            // checked, its covered operations are not here.
            statuses.insert(id, DagStatus::Accepted);
            continue;
        }
        if let Some(parent) = parents
            .iter()
            .filter(|parent| matches!(statuses.get(parent), Some(DagStatus::Rejected(_))))
            .min()
        {
            statuses.insert(
                id,
                DagStatus::Rejected(GovernanceRejectionReason::InvalidParent { parent: *parent }),
            );
            continue;
        }

        let mut missing: Vec<_> = body
            .parents
            .as_slice()
            .iter()
            .filter(|parent| !all_ids.contains(parent))
            .copied()
            .collect();
        missing.extend(
            body.parents
                .as_slice()
                .iter()
                .filter(|parent| matches!(statuses.get(parent), Some(DagStatus::Buffered(_))))
                .copied(),
        );
        missing.sort_unstable();
        missing.dedup();
        if !missing.is_empty() {
            statuses.insert(id, DagStatus::Buffered(missing));
            continue;
        }

        let expected = if body.parents.is_empty() {
            Some(0)
        } else {
            body.parents
                .as_slice()
                .iter()
                .filter_map(|parent| nodes.get(parent))
                .map(|parent| parent.body().logical_height)
                .max()
                .and_then(|height| height.checked_add(1))
        };
        let status = match expected {
            Some(expected) if expected != body.logical_height => {
                DagStatus::Rejected(GovernanceRejectionReason::InvalidLogicalHeight {
                    expected,
                    actual: body.logical_height,
                })
            }
            None => DagStatus::Rejected(GovernanceRejectionReason::LogicalHeightOverflow),
            Some(_) => {
                let invalid_parent = body
                    .parents
                    .as_slice()
                    .iter()
                    .find(|parent| !matches!(statuses.get(parent), Some(DagStatus::Accepted)));
                if let Some(parent) = invalid_parent {
                    DagStatus::Rejected(GovernanceRejectionReason::InvalidParent {
                        parent: *parent,
                    })
                } else {
                    DagStatus::Accepted
                }
            }
        };
        statuses.insert(id, status);
    }
    Ok(())
}

pub(super) fn collect_buffered(
    statuses: &BTreeMap<GovernanceOpId, DagStatus>,
) -> Vec<BufferedGovernanceNode> {
    statuses
        .iter()
        .filter_map(|(id, status)| match status {
            DagStatus::Buffered(missing) => Some(BufferedGovernanceNode {
                governance_op_id: *id,
                reason: GovernanceBufferReason::MissingParents(missing.clone()),
            }),
            _ => None,
        })
        .collect()
}

pub(super) fn collect_rejected(
    statuses: &BTreeMap<GovernanceOpId, DagStatus>,
) -> Vec<RejectedGovernanceNode> {
    statuses
        .iter()
        .filter_map(|(id, status)| match status {
            DagStatus::Rejected(reason) => Some(RejectedGovernanceNode {
                governance_op_id: *id,
                reason: reason.clone(),
            }),
            _ => None,
        })
        .collect()
}

pub(super) fn governance_heads<F: Family>(
    accepted_ids: &[GovernanceOpId],
    nodes: &BTreeMap<GovernanceOpId, Node<'_, F>>,
) -> Result<Vec<GovernanceOpId>, GovernanceReduceError> {
    let mut heads: BTreeSet<_> = accepted_ids.iter().copied().collect();
    for id in accepted_ids {
        for parent in node(nodes, id)?.parents() {
            heads.remove(parent);
        }
    }
    Ok(heads.into_iter().collect())
}

#[derive(Clone)]
pub(super) struct SemanticReduction<A> {
    pub(super) accepted: Vec<AcceptedGovernanceNode>,
    pub(super) buffered: Vec<BufferedGovernanceNode>,
    pub(super) rejected: Vec<RejectedGovernanceNode>,
    pub(super) governance_heads: Vec<GovernanceOpId>,
    pub(super) devices: Vec<DeviceGovernanceState<A>>,
    pub(super) void_activations: Vec<GovernanceOpId>,
    pub(super) accepted_count: usize,
    pub(super) base_checkpoint: Option<GovernanceOpId>,
    pub(super) prunable_base: Option<GovernanceOpId>,
    pub(super) base_unseen_by: Vec<(DeviceId, u32)>,
    pub(super) above_base: BTreeSet<GovernanceOpId>,
    pub(super) accepted_digest: [u8; 32],
    pub(super) removed_generations: BTreeMap<DeviceId, BTreeSet<u32>>,
}
