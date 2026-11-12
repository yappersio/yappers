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
    mut statuses: BTreeMap<GovernanceOpId, DagStatus>,
    max_steps: usize,
    ancestry_steps: &mut usize,
) -> Result<SemanticReduction<F::Authorization>, GovernanceReduceError> {
    #[cfg(test)]
    record_reduction();
    reduce_dag::<F>(nodes, &mut statuses)?;
    validate_device_activations::<F>(nodes, &mut statuses, max_steps, ancestry_steps)?;

    let accepted_ids = ordered_ids::<F>(nodes)
        .into_iter()
        .filter(|id| matches!(statuses.get(id), Some(DagStatus::Accepted)))
        .collect::<Vec<_>>();
    let accepted = accepted_ids
        .iter()
        .map(|id| {
            Ok(AcceptedGovernanceNode {
                governance_op_id: *id,
                logical_height: node(nodes, id)?.body().logical_height,
            })
        })
        .collect::<Result<Vec<_>, GovernanceReduceError>>()?;
    let buffered = collect_buffered(&statuses);
    let rejected = collect_rejected(&statuses);
    let governance_heads = governance_heads::<F>(&accepted_ids, nodes)?;
    let devices = reduce_devices::<F>(&accepted_ids, nodes, max_steps, ancestry_steps, None)?;

    Ok(SemanticReduction {
        accepted,
        buffered,
        rejected,
        governance_heads,
        devices,
    })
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
pub(super) fn validate_device_activations<F: Family>(
    nodes: &BTreeMap<GovernanceOpId, Node<'_, F>>,
    statuses: &mut BTreeMap<GovernanceOpId, DagStatus>,
    max_ancestry_steps: usize,
    steps: &mut usize,
) -> Result<(), GovernanceReduceError> {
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
            .body()
            .parents
            .as_slice()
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
        let parents = node(nodes, &id)?.body().parents.as_slice();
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
                    for parent in node(nodes, &root)?.body().parents.as_slice() {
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
                && nodes
                    .get(&payload.authorization_op_id)
                    .is_some_and(|node| node.body().action_schema_version == 2)
        });
        if !valid {
            statuses.insert(
                id,
                DagStatus::Rejected(GovernanceRejectionReason::InvalidActivation),
            );
        }
    }
    settle_activations::<F>(nodes, statuses, &ordered, max_ancestry_steps, steps)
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
        pending.extend(
            node(nodes, &current)?
                .body()
                .parents
                .as_slice()
                .iter()
                .copied(),
        );
    }
    Ok(past)
}

/// Judges activations against the whole validated set, not only their own causal past
/// (security finding #4):
/// - an activation of a device generation that a removal anywhere in the set did not see is
///   refused, so a removed device cannot mint activations below its removal;
/// - at most one activation stands per (device, generation, authorization): among the first ones
///   (none of the others in their causal past), the smallest id the root built on, else the
///   smallest id.
///
/// An activation that an accepted root operation rests on is never refused here, so no root
/// operation is ever refused through this rule: a refusal reaches only activations.
fn settle_activations<F: Family>(
    nodes: &BTreeMap<GovernanceOpId, Node<'_, F>>,
    statuses: &mut BTreeMap<GovernanceOpId, DagStatus>,
    ordered: &[GovernanceOpId],
    max_ancestry_steps: usize,
    steps: &mut usize,
) -> Result<(), GovernanceReduceError> {
    let accepted = |statuses: &BTreeMap<GovernanceOpId, DagStatus>, id: &GovernanceOpId| {
        matches!(statuses.get(id), Some(DagStatus::Accepted))
    };
    let mut activations = BTreeMap::<(DeviceId, u32, GovernanceOpId), Vec<GovernanceOpId>>::new();
    let mut removals = BTreeMap::<(DeviceId, u32), Vec<GovernanceOpId>>::new();
    for id in ordered {
        if !accepted(statuses, id) {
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
            Action::Authorize(_) => {}
        }
    }
    if activations.is_empty() {
        return Ok(());
    }
    // Every strict ancestor of an accepted root operation, in one reverse topological pass.
    let mut rooted = BTreeSet::new();
    for id in ordered.iter().rev() {
        if !accepted(statuses, id) {
            continue;
        }
        let node = node(nodes, id)?;
        if !matches!(node.action, Action::Activate(_)) || rooted.contains(id) {
            rooted.extend(node.body().parents.as_slice().iter().copied());
        }
    }

    let mut removal_pasts = BTreeMap::<GovernanceOpId, BTreeSet<GovernanceOpId>>::new();
    let mut refused = BTreeMap::new();
    let mut standing_by_key = Vec::new();
    for ((device_id, generation, _), ids) in &activations {
        let mut standing = Vec::new();
        'activation: for id in ids {
            if !rooted.contains(id) {
                for removal in removals
                    .get(&(*device_id, *generation))
                    .into_iter()
                    .flatten()
                {
                    if !removal_pasts.contains_key(removal) {
                        let past = causal_past(nodes, *removal, max_ancestry_steps, steps)?;
                        removal_pasts.insert(*removal, past);
                    }
                    if !removal_pasts[removal].contains(id) {
                        refused.insert(
                            *id,
                            GovernanceRejectionReason::ActivationAfterRemoval { removal: *removal },
                        );
                        continue 'activation;
                    }
                }
            }
            standing.push(*id);
        }
        standing_by_key.push(standing);
    }
    let mut reachability = Reachability::<F>::new(nodes, max_ancestry_steps);
    reachability.steps = *steps;
    for standing in standing_by_key {
        if standing.len() < 2 {
            continue;
        }
        // The first activations of the key: a later one that saw another is never the winner.
        let first = reachability.roots(&standing)?;
        let winner = first
            .iter()
            .copied()
            .filter(|id| rooted.contains(id))
            .min()
            .or_else(|| first.iter().copied().min())
            .ok_or(GovernanceReduceError::InternalInvariant)?;
        for id in standing {
            if id != winner && !rooted.contains(&id) {
                refused.insert(
                    id,
                    GovernanceRejectionReason::DuplicateActivation { winner },
                );
            }
        }
    }
    *steps = reachability.steps;
    if refused.is_empty() {
        return Ok(());
    }
    for (id, reason) in refused {
        statuses.insert(id, DagStatus::Rejected(reason));
    }
    // Only activations rest on a refused activation; refuse them with it.
    for id in ordered {
        if !accepted(statuses, id) {
            continue;
        }
        if let Some(parent) = node(nodes, id)?
            .body()
            .parents
            .as_slice()
            .iter()
            .filter(|parent| matches!(statuses.get(parent), Some(DagStatus::Rejected(_))))
            .min()
        {
            statuses.insert(
                *id,
                DagStatus::Rejected(GovernanceRejectionReason::InvalidParent { parent: *parent }),
            );
        }
    }
    Ok(())
}

pub(super) fn reduce_dag<F: Family>(
    nodes: &BTreeMap<GovernanceOpId, Node<'_, F>>,
    statuses: &mut BTreeMap<GovernanceOpId, DagStatus>,
) -> Result<(), GovernanceReduceError> {
    let all_ids: BTreeSet<_> = nodes.keys().chain(statuses.keys()).copied().collect();
    let ordered_ids = ordered_ids::<F>(nodes);

    for id in ordered_ids {
        let body = &node(nodes, &id)?.body();
        if let Some(parent) = body
            .parents
            .as_slice()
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
        for parent in node(nodes, id)?.body().parents.as_slice() {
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
}
