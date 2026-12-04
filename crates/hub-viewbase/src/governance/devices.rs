//! Shared governance devices implementation.

use super::*;

type AuthorizationGroups<A> = BTreeMap<(DeviceId, u32), Vec<(GovernanceOpId, A)>>;

pub(super) fn reduce_devices<F: Family>(
    accepted_ids: &[GovernanceOpId],
    nodes: &BTreeMap<GovernanceOpId, Node<'_, F>>,
    max_ancestry_steps: usize,
    work: &mut usize,
    only_device: Option<DeviceId>,
    void: &BTreeSet<GovernanceOpId>,
) -> Result<Vec<DeviceGovernanceState<F::Authorization>>, GovernanceReduceError> {
    let mut reachability = Reachability::<F>::new(nodes, max_ancestry_steps);
    reachability.steps = *work;
    let mut authorizations: AuthorizationGroups<F::Authorization> = BTreeMap::new();
    let mut revocations: BTreeMap<(DeviceId, u32), Vec<Revocation>> = BTreeMap::new();
    let mut activations = BTreeMap::new();
    for id in accepted_ids {
        match &node(nodes, id)?.action {
            Action::Authorize(payload)
                if only_device.is_none_or(|device| device == payload.device_id()) =>
            {
                authorizations
                    .entry((payload.device_id(), payload.generation()))
                    .or_default()
                    .push((*id, payload.as_ref().clone()));
            }
            Action::RevokeWithLanes(payload)
                if only_device.is_none_or(|device| device == payload.device_id) =>
            {
                revocations
                    .entry((payload.device_id, payload.device_generation))
                    .or_default()
                    .push(Revocation {
                        governance_op_id: *id,
                        frozen_seq: payload.frozen_seq,
                        frozen_head: payload.frozen_head,
                        relationship_lane_map_root: payload.relationship_lane_map_root,
                        room_lane_map_root: payload.room_lane_map_root,
                        revoked_at_ms: payload.revoked_at_ms,
                    });
            }
            // A void activation is never its generation's activation (finding #4).
            Action::Activate(payload)
                if only_device.is_none_or(|device| device == payload.device_id)
                    && !void.contains(id) =>
            {
                let key = (
                    payload.device_id,
                    payload.device_generation,
                    payload.authorization_op_id,
                );
                activations
                    .entry(key)
                    .and_modify(|current: &mut GovernanceOpId| *current = (*current).min(*id))
                    .or_insert(*id);
            }
            Action::Authorize(_)
            | Action::Activate(_)
            | Action::RevokeWithLanes(_)
            | Action::Checkpoint(_)
            | Action::CheckpointSeen(_)
            | Action::Ignorable => {}
        }
    }

    // Above a base checkpoint, its seed stands for the covered operations: every operation
    // here descends from it, so covered evidence is always in an operation's past and is never
    // queried by id.
    let seed = if accepted_ids
        .iter()
        .any(|id| nodes.get(id).is_some_and(|node| node.rootless))
    {
        base_seed::<F>(nodes)
    } else {
        None
    };
    let mut device_ids: BTreeSet<_> = authorizations.keys().map(|key| key.0).collect();
    if let Some(seed) = seed {
        device_ids.extend(
            seed.devices
                .keys()
                .filter(|device| only_device.is_none_or(|only| only == **device)),
        );
    }
    let mut devices = Vec::new();
    for device_id in device_ids {
        let seeded = seed
            .and_then(|seed| seed.devices.get(&device_id))
            .map(Vec::as_slice)
            .unwrap_or_default();
        let mut generations = Vec::new();
        let mut prior_evidence = Vec::new();
        let mut expected_generation = 1_u32;
        loop {
            let no_candidates = Vec::new();
            let candidates = authorizations
                .get(&(device_id, expected_generation))
                .unwrap_or(&no_candidates);
            let mut eligible = Vec::new();
            for candidate in candidates {
                if reachability.contains_all_ancestors(candidate.0, &prior_evidence)? {
                    eligible.push(candidate.clone());
                }
            }
            // A covered generation stands when nothing above the checkpoint added evidence
            // to an earlier generation that its covered authorizations cannot descend from.
            if let Some(covered) = seeded
                .get(expected_generation as usize - 1)
                .filter(|_| prior_evidence.is_empty())
            {
                let state = extend_covered_generation::<F>(
                    covered,
                    &eligible,
                    revocations
                        .get(&(device_id, expected_generation))
                        .map(Vec::as_slice)
                        .unwrap_or_default(),
                    &activations,
                    device_id,
                    &mut reachability,
                    &mut prior_evidence,
                )?;
                let frozen = !state.freezes.is_empty();
                generations.push(state);
                if !frozen {
                    break;
                }
                let Some(next) = expected_generation.checked_add(1) else {
                    break;
                };
                expected_generation = next;
                continue;
            }
            if eligible.is_empty() {
                break;
            }

            let effectful = generation_roots::<F>(&eligible, &mut reachability)?;
            let frontier = &effectful;
            let authorization_ids: Vec<_> = effectful.iter().map(|(id, _)| *id).collect();
            let identical = frontier
                .iter()
                .zip(frontier.iter().skip(1))
                .all(|(a, b)| a.1 == b.1);
            let (selected_authorization_id, authorization, conflicting_authorizations) =
                if identical {
                    let selected = frontier
                        .iter()
                        .min_by_key(|(id, _)| *id)
                        .ok_or(GovernanceReduceError::InternalInvariant)?;
                    (Some(selected.0), Some(selected.1.clone()), false)
                } else {
                    (None, None, true)
                };

            let mut freezes = Vec::new();
            for revocation in revocations
                .get(&(device_id, expected_generation))
                .into_iter()
                .flatten()
            {
                let mut stateful = false;
                for (authorize_id, _) in &effectful {
                    if !reachability.is_ancestor(revocation.governance_op_id, *authorize_id)? {
                        stateful = true;
                        break;
                    }
                }
                if stateful {
                    freezes.push(FreezeConstraint {
                        governance_op_id: revocation.governance_op_id,
                        frozen_seq: revocation.frozen_seq,
                        frozen_head: revocation.frozen_head,
                        relationship_lane_map_root: revocation.relationship_lane_map_root,
                        room_lane_map_root: revocation.room_lane_map_root,
                        revoked_at_ms: revocation.revoked_at_ms,
                    });
                }
            }
            // A removal signed with an earlier removal of this generation in its history is a
            // restatement: the earlier one keeps its cutoffs, its place in `prior_evidence` and
            // every lane that holds its opening. Concurrent removals all stand as before.
            let mut restated = BTreeMap::<GovernanceOpId, Vec<GovernanceOpId>>::new();
            for earlier in &freezes {
                for later in &freezes {
                    if earlier.governance_op_id != later.governance_op_id
                        && reachability
                            .is_ancestor(earlier.governance_op_id, later.governance_op_id)?
                    {
                        restated
                            .entry(later.governance_op_id)
                            .or_default()
                            .push(earlier.governance_op_id);
                    }
                }
            }
            let (restating, freezes): (Vec<_>, Vec<_>) = freezes
                .into_iter()
                .partition(|freeze| restated.contains_key(&freeze.governance_op_id));
            let restatements = restating
                .into_iter()
                .map(|freeze| FreezeRestatement {
                    restates: restated
                        .remove(&freeze.governance_op_id)
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|id| freezes.iter().any(|base| base.governance_op_id == *id))
                        .collect(),
                    freeze,
                })
                .collect();
            let mut conflict_resolved = !conflicting_authorizations;
            if !conflict_resolved {
                for freeze in &freezes {
                    if reachability
                        .contains_all_ancestors(freeze.governance_op_id, &authorization_ids)?
                    {
                        conflict_resolved = true;
                        break;
                    }
                }
            }

            // The next generation must descend from every earlier generation's authorizations
            // and removals. Each authorization of this generation already descends from all of
            // the earlier ones (it was eligible), so requiring this generation's evidence is the
            // same requirement by transitivity: the walk stops at the previous generation
            // instead of re-walking the device's whole history every generation, which made a
            // device re-paired a few thousand times exhaust the ancestry work budget.
            prior_evidence = eligible
                .iter()
                .map(|(id, _)| *id)
                .chain(freezes.iter().map(|freeze| freeze.governance_op_id))
                .collect();
            prior_evidence.sort_unstable();
            prior_evidence.dedup();
            let activation_id = selected_authorization_id.and_then(|authorization_id| {
                activations
                    .get(&(device_id, expected_generation, authorization_id))
                    .copied()
            });
            let requires_activation = selected_authorization_id
                .and_then(|id| nodes.get(&id))
                .is_some_and(|node| node.body().action_schema_version == 2);
            generations.push(DeviceGenerationState {
                device_generation: expected_generation,
                authorization_ids,
                selected_authorization_id,
                authorization,
                requires_activation,
                conflicting_authorizations,
                conflict_resolved,
                freezes,
                restatements,
                activation_id,
                pending: false,
                active: false,
            });
            if generations
                .last()
                .is_some_and(|generation| generation.freezes.is_empty())
            {
                break;
            }
            let Some(next) = expected_generation.checked_add(1) else {
                break;
            };
            expected_generation = next;
        }

        if let Some(last) = generations.last_mut() {
            let eligible = last.authorization.is_some()
                && !last.conflicting_authorizations
                && last.freezes.is_empty();
            let requires_activation = last.requires_activation;
            last.pending = eligible && requires_activation && last.activation_id.is_none();
            last.active = eligible && (!requires_activation || last.activation_id.is_some());
        }
        if !generations.is_empty() {
            devices.push(DeviceGovernanceState {
                device_id,
                generations,
            });
        }
    }
    *work = reachability.steps;
    Ok(devices)
}

/// A covered generation (from the base checkpoint's seed) with what above the checkpoint adds
/// to it, as the whole-graph reduction would compute it: every operation above descends from
/// the checkpoint, so it descends from every covered operation.
/// - The covered effectful authorizations stay the roots; an authorization above is eligible
///   but never a root.
/// - A removal above is stateful (no covered authorization descends from it). It restates every
///   covered removal of the generation, and earlier removals above that it descends from.
/// - A conflict a covered removal did not resolve is resolved by a removal above.
/// - The covered activation stays; one above counts only when none was covered.
///
/// `prior_evidence` becomes the evidence above the checkpoint the next generation must descend
/// from.
#[allow(clippy::too_many_arguments)]
fn extend_covered_generation<F: Family>(
    covered: &DeviceGenerationState<F::Authorization>,
    eligible_above: &[(GovernanceOpId, F::Authorization)],
    revocations_above: &[Revocation],
    activations: &BTreeMap<(DeviceId, u32, GovernanceOpId), GovernanceOpId>,
    device_id: DeviceId,
    reachability: &mut Reachability<'_, '_, F>,
    prior_evidence: &mut Vec<GovernanceOpId>,
) -> Result<DeviceGenerationState<F::Authorization>, GovernanceReduceError> {
    let mut state = covered.clone();
    state.pending = false;
    state.active = false;
    let covered_freezes = !covered.freezes.is_empty() || !covered.restatements.is_empty();
    let above = revocations_above
        .iter()
        .map(|revocation| FreezeConstraint {
            governance_op_id: revocation.governance_op_id,
            frozen_seq: revocation.frozen_seq,
            frozen_head: revocation.frozen_head,
            relationship_lane_map_root: revocation.relationship_lane_map_root,
            room_lane_map_root: revocation.room_lane_map_root,
            revoked_at_ms: revocation.revoked_at_ms,
        })
        .collect::<Vec<_>>();
    let mut restated_above = BTreeMap::<GovernanceOpId, Vec<GovernanceOpId>>::new();
    for earlier in &above {
        for later in &above {
            if earlier.governance_op_id != later.governance_op_id
                && reachability.is_ancestor(earlier.governance_op_id, later.governance_op_id)?
            {
                restated_above
                    .entry(later.governance_op_id)
                    .or_default()
                    .push(earlier.governance_op_id);
            }
        }
    }
    let (restating, base_above): (Vec<_>, Vec<_>) = above.into_iter().partition(|freeze| {
        covered_freezes || restated_above.contains_key(&freeze.governance_op_id)
    });
    for freeze in restating {
        let mut restates = covered
            .freezes
            .iter()
            .map(|base| base.governance_op_id)
            .collect::<Vec<_>>();
        restates.extend(
            restated_above
                .remove(&freeze.governance_op_id)
                .unwrap_or_default()
                .into_iter()
                .filter(|id| base_above.iter().any(|base| base.governance_op_id == *id)),
        );
        state
            .restatements
            .push(FreezeRestatement { freeze, restates });
    }
    if state.conflicting_authorizations && !base_above.is_empty() {
        state.conflict_resolved = true;
    }
    *prior_evidence = eligible_above
        .iter()
        .map(|(id, _)| *id)
        .chain(base_above.iter().map(|freeze| freeze.governance_op_id))
        .collect();
    prior_evidence.sort_unstable();
    prior_evidence.dedup();
    state.freezes.extend(base_above);
    if state.activation_id.is_none() {
        state.activation_id = state
            .selected_authorization_id
            .and_then(|authorization_id| {
                activations
                    .get(&(device_id, state.device_generation, authorization_id))
                    .copied()
            });
    }
    Ok(state)
}
