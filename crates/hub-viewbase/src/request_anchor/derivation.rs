//! One aggregate ancestry/reduction budget across the canonical frontiers.
use super::*;
use std::collections::BTreeSet;
pub(super) enum Failure {
    Budget,
    Invalid,
}
pub(super) fn frontier(
    candidate: GovernanceOpId,
    index: &BTreeMap<GovernanceOpId, &GovernanceEnvelope>,
    account: hub_core::ids::AccountId,
    certificate: &DeviceCertificate,
    work: &mut RequestAnchorWork,
) -> Result<DeviceManifest, Failure> {
    let closure = closure(candidate, index, work)?;
    if !work.spend(closure.len()) {
        return Err(Failure::Budget);
    }
    work.reductions += 1;
    let governance = match crate::governance::reduce::validate_complete_governance_with_work(
        account,
        &closure,
        MAX_MANIFEST_GOVERNANCE_OPERATIONS,
        &mut work.steps,
    ) {
        Ok(governance) => governance,
        Err(error) => {
            let budget = matches!(
                error,
                crate::CompleteGovernanceError::Reduction(
                    crate::GovernanceReduceError::AncestryWorkLimit { .. }
                )
            );
            work.steps = work.steps.min(MAX_MANIFEST_GOVERNANCE_OPERATIONS);
            return Err(if budget {
                Failure::Budget
            } else {
                Failure::Invalid
            });
        }
    };
    let snapshot = governance
        .authority_snapshot()
        .map_err(|_| Failure::Invalid)?;
    let manifest = snapshot.manifest();
    if manifest.id_body.governance_heads.as_slice() != [candidate]
        || !manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| {
                entry.device_id == certificate.device_id
                    && entry.device_generation == certificate.device_generation
                    && entry.signing_public_key.as_bytes() == &certificate.signing_key
                    && entry.encryption_public_key.as_bytes() == &certificate.encryption_key
            })
    {
        return Err(Failure::Invalid);
    }
    Ok(manifest.clone())
}

fn closure(
    head: GovernanceOpId,
    index: &BTreeMap<GovernanceOpId, &GovernanceEnvelope>,
    work: &mut RequestAnchorWork,
) -> Result<Vec<GovernanceEnvelope>, Failure> {
    let mut pending = vec![head];
    let mut seen = BTreeSet::new();
    while let Some(id) = pending.pop() {
        if !work.spend(1) {
            return Err(Failure::Budget);
        }
        if !seen.insert(id) {
            continue;
        }
        let operation = index.get(&id).ok_or(Failure::Invalid)?;
        pending.extend(operation.closure_parents(|parent| index.contains_key(parent)));
    }
    seen.into_iter()
        .map(|id| {
            index
                .get(&id)
                .map(|operation| (*operation).clone())
                .ok_or(Failure::Invalid)
        })
        .collect()
}
