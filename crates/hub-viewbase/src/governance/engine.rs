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
    for id in ordered {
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
        let mut causal = BTreeSet::new();
        let mut pending = node(nodes, &id)?.body().parents.as_slice().to_vec();
        while let Some(parent) = pending.pop() {
            if !causal.insert(parent) {
                continue;
            }
            consume_ancestry_step(steps, max_ancestry_steps)?;
            pending.extend(node(nodes, &parent)?.body().parents.as_slice());
        }
        let causal_ids: Vec<_> = causal.into_iter().collect();
        let devices = reduce_devices::<F>(
            &causal_ids,
            nodes,
            max_ancestry_steps,
            steps,
            Some(payload.device_id),
        )?;
        let selected = devices
            .iter()
            .find(|device| device.device_id == payload.device_id)
            .and_then(|device| device.generations.last());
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
