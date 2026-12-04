//! Device authority for device-signed links: ignorable governance actions and checkpoint seens.
//!
//! An action this build does not read but may ignore changes no device state, yet it counts as a
//! link (heads and generation). A root signature binds it to the account. A device signature
//! proves only possession of a key, so the key must be that of a device generation active in the
//! operation's causal past; otherwise any key could add links to the account.
//!
//! A checkpoint seen is bound the same way to the generation it names, which may also be pending
//! (a paired device states it before it activates), and the checkpoint it names must be in its
//! causal past.

use super::*;

/// Refuses each accepted device-signed ignorable action whose key no active device of its causal
/// past holds, each checkpoint seen not signed by the active or pending generation it names or
/// without its checkpoint in its past, and every accepted operation that rests on a refused one.
pub(super) fn validate_device_signed_links<F: Family>(
    nodes: &BTreeMap<GovernanceOpId, Node<'_, F>>,
    statuses: &mut BTreeMap<GovernanceOpId, DagStatus>,
    max_ancestry_steps: usize,
    steps: &mut usize,
    void: &BTreeSet<GovernanceOpId>,
) -> Result<(), GovernanceReduceError> {
    let device_signed = |node: &Node<'_, F>| {
        matches!(node.action, Action::Ignorable | Action::CheckpointSeen(_))
            && matches!(
                node.signer(),
                hub_core::governance::GovernanceSigner::Device { .. }
            )
    };
    if !nodes.values().any(device_signed) {
        return Ok(());
    }
    // Device states keyed by the parent set they were reduced under.
    let mut pasts =
        BTreeMap::<Vec<GovernanceOpId>, Vec<DeviceGovernanceState<F::Authorization>>>::new();
    for id in ordered_ids::<F>(nodes) {
        if !matches!(statuses.get(&id), Some(DagStatus::Accepted)) {
            continue;
        }
        let current = node(nodes, &id)?;
        let parents = current.parents();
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
        let hub_core::governance::GovernanceSigner::Device { signing_public_key } =
            current.signer()
        else {
            continue;
        };
        if !matches!(
            current.action,
            Action::Ignorable | Action::CheckpointSeen(_)
        ) {
            continue;
        }
        let key = parents.to_vec();
        if let Action::CheckpointSeen(seen) = &current.action
            && !seen_checkpoint_in_past::<F>(nodes, &key, seen.checkpoint_id, max_ancestry_steps)?
        {
            statuses.insert(
                id,
                DagStatus::Rejected(GovernanceRejectionReason::InvalidCheckpoint),
            );
            continue;
        }
        if !pasts.contains_key(&key) {
            // Every parent is accepted, and so, by height order, is all of its past.
            let mut causal = BTreeSet::new();
            let mut pending = key.clone();
            while let Some(ancestor) = pending.pop() {
                if !causal.insert(ancestor) {
                    continue;
                }
                consume_ancestry_step(steps, max_ancestry_steps)?;
                pending.extend(node(nodes, &ancestor)?.parents());
            }
            let devices = reduce_devices::<F>(
                &causal.into_iter().collect::<Vec<_>>(),
                nodes,
                max_ancestry_steps,
                steps,
                None,
                void,
            )?;
            pasts.insert(key.clone(), devices);
        }
        let bound = pasts
            .get(&key)
            .is_some_and(|devices| match &current.action {
                Action::CheckpointSeen(seen) => devices
                    .iter()
                    .filter(|device| device.device_id == seen.device_id)
                    .flat_map(|device| &device.generations)
                    .any(|generation| {
                        generation.device_generation == seen.device_generation
                            && (generation.active || generation.pending)
                            && generation
                                .authorization
                                .as_ref()
                                .is_some_and(|authorization| {
                                    authorization.signing_key() == signing_public_key
                                })
                    }),
                _ => devices.iter().any(|device| {
                    device.generations.last().is_some_and(|generation| {
                        generation.active
                            && generation
                                .authorization
                                .as_ref()
                                .is_some_and(|authorization| {
                                    authorization.signing_key() == signing_public_key
                                })
                    })
                }),
            });
        if !bound {
            statuses.insert(
                id,
                DagStatus::Rejected(GovernanceRejectionReason::UnboundDeviceSigner),
            );
        }
    }
    Ok(())
}

/// Whether `checkpoint` is a whole checkpoint (its last part) in the causal past of `parents`.
fn seen_checkpoint_in_past<F: Family>(
    nodes: &BTreeMap<GovernanceOpId, Node<'_, F>>,
    parents: &[GovernanceOpId],
    checkpoint: GovernanceOpId,
    max_ancestry_steps: usize,
) -> Result<bool, GovernanceReduceError> {
    if nodes
        .get(&checkpoint)
        .and_then(Node::seed)
        .is_none_or(|seed| seed.more_parts)
    {
        return Ok(false);
    }
    let Some(height) = nodes
        .get(&checkpoint)
        .map(|node| node.body().logical_height)
    else {
        return Ok(false);
    };
    // Walk down only to the checkpoint's height: nothing lower can lead to it.
    let mut steps = 0;
    let mut seen = BTreeSet::new();
    let mut pending = parents.to_vec();
    while let Some(current) = pending.pop() {
        if current == checkpoint {
            return Ok(true);
        }
        if !seen.insert(current) {
            continue;
        }
        consume_ancestry_step(&mut steps, max_ancestry_steps)?;
        let current = node(nodes, &current)?;
        if current.body().logical_height > height {
            pending.extend(current.parents().iter().copied());
        }
    }
    Ok(false)
}
