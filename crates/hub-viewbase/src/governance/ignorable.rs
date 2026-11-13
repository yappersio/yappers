//! Device authority for ignorable governance actions.
//!
//! An action this build does not read but may ignore changes no device state, yet it counts as a
//! link (heads and generation). A root signature binds it to the account. A device signature
//! proves only possession of a key, so the key must be that of a device generation active in the
//! operation's causal past; otherwise any key could add links to the account.

use super::*;

/// Refuses each accepted device-signed ignorable action whose key no active device of its causal
/// past holds, and every accepted operation that rests on a refused one.
pub(super) fn validate_ignorable_device_signers<F: Family>(
    nodes: &BTreeMap<GovernanceOpId, Node<'_, F>>,
    statuses: &mut BTreeMap<GovernanceOpId, DagStatus>,
    max_ancestry_steps: usize,
    steps: &mut usize,
) -> Result<(), GovernanceReduceError> {
    let device_signed = |node: &Node<'_, F>| {
        matches!(node.action, Action::Ignorable)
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
        let parents = current.body().parents.as_slice();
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
        if !matches!(current.action, Action::Ignorable) {
            continue;
        }
        let key = parents.to_vec();
        if !pasts.contains_key(&key) {
            // Every parent is accepted, and so, by height order, is all of its past.
            let mut causal = BTreeSet::new();
            let mut pending = key.clone();
            while let Some(ancestor) = pending.pop() {
                if !causal.insert(ancestor) {
                    continue;
                }
                consume_ancestry_step(steps, max_ancestry_steps)?;
                pending.extend(node(nodes, &ancestor)?.body().parents.as_slice());
            }
            let devices = reduce_devices::<F>(
                &causal.into_iter().collect::<Vec<_>>(),
                nodes,
                max_ancestry_steps,
                steps,
                None,
                // No void activation needed: one a removal voids leaves its generation frozen,
                // never active, and a repeat stands beside the first (finding #4).
                &BTreeSet::new(),
            )?;
            pasts.insert(key.clone(), devices);
        }
        let bound = pasts.get(&key).is_some_and(|devices| {
            devices.iter().any(|device| {
                device.generations.last().is_some_and(|generation| {
                    generation.active
                        && generation
                            .authorization
                            .as_ref()
                            .is_some_and(|authorization| {
                                authorization.signing_key() == signing_public_key
                            })
                })
            })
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
