//! Complete governance and manifest lineage authenticate current and historical live cards.

use super::*;

/// Requires exact persisted governance and the trusted current manifest.
pub(super) fn persisted_route_authority(
    read: &redb::ReadTransaction,
    target_manifest: &DeviceManifest,
    incoming: &[GovernanceEnvelope],
) -> Result<RouteAuthority, HubCardStoreError> {
    let trusted = manifest::trusted_manifest_in_read(
        read,
        target_manifest.id_body.account_id,
        target_manifest.manifest_id,
    )?
    .ok_or(HubCardStoreError::AuthorityMismatch)?;
    if trusted != *target_manifest {
        return Err(HubCardStoreError::AuthorityMismatch);
    }
    let current = governance::snapshot_in_read(read, target_manifest.id_body.account_id)?;
    let complete =
        validate_complete_governance(target_manifest.id_body.account_id, &current.operations)
            .map_err(|_| HubCardStoreError::AuthorityMismatch)?;
    if complete
        .authority_snapshot()
        .map_err(|_| HubCardStoreError::AuthorityMismatch)?
        .manifest()
        != target_manifest
    {
        return Err(HubCardStoreError::AuthorityMismatch);
    }
    if !incoming.is_empty() {
        let current_by_id = current
            .operations
            .iter()
            .map(|operation| (operation.unsigned.governance_op_id, operation))
            .collect::<BTreeMap<_, _>>();
        let incoming_by_id = incoming
            .iter()
            .map(|operation| (operation.unsigned.governance_op_id, operation))
            .collect::<BTreeMap<_, _>>();
        if current_by_id.len() != current.operations.len()
            || incoming_by_id.len() != incoming.len()
            || current_by_id != incoming_by_id
        {
            return Err(HubCardStoreError::AuthorityMismatch);
        }
    }
    authority_from_governance(target_manifest.clone(), &current.operations)
}

/// Rejects discovery rollback and conflicting or regressed governance lineage.
pub(super) fn validate_prepared_transition(
    read: &redb::ReadTransaction,
    previous: &HubCard,
    proposed: &HubCard,
    proposed_authority: &RouteAuthority,
) -> Result<(), HubCardStoreError> {
    if proposed.unsigned.rotation_epoch < previous.unsigned.rotation_epoch {
        return Err(HubCardStoreError::RotationEpochRollback {
            installed: previous.unsigned.rotation_epoch,
            proposed: proposed.unsigned.rotation_epoch,
        });
    }
    let previous = historical_authority_in_read(read, previous)?;
    match manifest_relation(&previous, proposed_authority) {
        crate::hub_card::state::ManifestRelation::Same
        | crate::hub_card::state::ManifestRelation::ExistingAncestor => Ok(()),
        crate::hub_card::state::ManifestRelation::ProposedAncestor => {
            Err(HubCardStoreError::ManifestLineageRollback)
        }
        crate::hub_card::state::ManifestRelation::Incomparable => {
            Err(HubCardStoreError::ManifestLineageConflicted)
        }
    }
}

/// Compares complete authenticated governance ancestry without endpoint inference.
pub(super) fn manifest_relation(
    existing: &RouteAuthority,
    proposed: &RouteAuthority,
) -> crate::hub_card::state::ManifestRelation {
    if existing.manifest.manifest_id == proposed.manifest.manifest_id {
        return crate::hub_card::state::ManifestRelation::Same;
    }
    // A manifest below the base precedes every one at or above it.
    match (existing.below_base, proposed.below_base) {
        (true, false) => return crate::hub_card::state::ManifestRelation::ExistingAncestor,
        (false, true) => return crate::hub_card::state::ManifestRelation::ProposedAncestor,
        (true, true) => return crate::hub_card::state::ManifestRelation::Incomparable,
        (false, false) => {}
    }
    let existing_is_ancestor = existing
        .manifest
        .id_body
        .governance_heads
        .as_slice()
        .iter()
        .all(|head| proposed.reachable.contains(head));
    let proposed_is_ancestor = proposed
        .manifest
        .id_body
        .governance_heads
        .as_slice()
        .iter()
        .all(|head| existing.reachable.contains(head));
    match (existing_is_ancestor, proposed_is_ancestor) {
        (true, false) => crate::hub_card::state::ManifestRelation::ExistingAncestor,
        (false, true) => crate::hub_card::state::ManifestRelation::ProposedAncestor,
        (true, true) => crate::hub_card::state::ManifestRelation::Same,
        (false, false) => crate::hub_card::state::ManifestRelation::Incomparable,
    }
}

/// Requires the trusted card manifest to equal the account current authority.
pub(super) fn exact_authority_in_read(
    read: &redb::ReadTransaction,
    card: &HubCard,
) -> Result<RouteAuthority, HubCardStoreError> {
    let manifest = manifest::trusted_manifest_in_read(
        read,
        card.unsigned.account_id,
        card.unsigned.manifest_id,
    )?
    .ok_or(HubCardStoreError::AuthorityMismatch)?;
    hub_crypto::check_hub_card(card, &manifest)?;
    let governance = governance::snapshot_in_read(read, card.unsigned.account_id)?;
    let complete = validate_complete_governance(card.unsigned.account_id, &governance.operations)
        .map_err(|_| HubCardStoreError::AuthorityMismatch)?;
    if complete
        .authority_snapshot()
        .map_err(|_| HubCardStoreError::AuthorityMismatch)?
        .manifest()
        != &manifest
    {
        return Err(HubCardStoreError::AuthorityMismatch);
    }
    authority_from_governance(manifest, &governance.operations)
}

#[cfg(test)]
/// The startup audit's view of a stored card's authority: the exact current one, or (SW-17) a
/// stale one, which names a trusted manifest the account's current manifest descends from. A
/// governance change the device had no time to follow with its card leaves one -- an approver
/// killed between its commit of a new device and its route refresh -- and the next refresh
/// replaces it. Any other mismatch stays corrupt.
pub(super) fn audited_authority_in_read(
    read: &redb::ReadTransaction,
    card: &HubCard,
) -> Result<RouteAuthority, HubCardStoreError> {
    match exact_authority_in_read(read, card) {
        Err(HubCardStoreError::AuthorityMismatch) => {}
        exact => return exact,
    }
    let stored = historical_authority_in_read(read, card)?;
    let governance = governance::snapshot_in_read(read, card.unsigned.account_id)?;
    let current_manifest =
        validate_complete_governance(card.unsigned.account_id, &governance.operations)
            .map_err(|_| HubCardStoreError::AuthorityMismatch)?
            .authority_snapshot()
            .map_err(|_| HubCardStoreError::AuthorityMismatch)?
            .manifest()
            .clone();
    let current = authority_from_governance(current_manifest, &governance.operations)?;
    match manifest_relation(&stored, &current) {
        crate::hub_card::state::ManifestRelation::ExistingAncestor => Ok(stored),
        _ => Err(HubCardStoreError::AuthorityMismatch),
    }
}

/// Authenticates a retained card using its exact trusted historical manifest.
pub(super) fn historical_authority_in_read(
    read: &redb::ReadTransaction,
    card: &HubCard,
) -> Result<RouteAuthority, HubCardStoreError> {
    let manifest = manifest::trusted_manifest_in_read(
        read,
        card.unsigned.account_id,
        card.unsigned.manifest_id,
    )?
    .ok_or(HubCardStoreError::AuthorityMismatch)?;
    hub_crypto::check_hub_card(card, &manifest)?;
    let governance = governance::snapshot_in_read(read, card.unsigned.account_id)?;
    if below_base(&manifest, &governance.operations) {
        return Ok(RouteAuthority {
            manifest,
            reachable: BTreeSet::new(),
            below_base: true,
        });
    }
    authority_from_governance(manifest, &governance.operations)
}

/// Whether a trusted manifest's heads were pruned below the governance's base checkpoint: the
/// governance holds a checkpoint none of whose parents it holds (it was pruned), and some head
/// of the manifest is not held. A stored manifest is trusted, and pruning removes only the
/// base's ancestors, so such a manifest precedes every manifest at or above the base.
fn below_base(manifest: &DeviceManifest, operations: &[GovernanceEnvelope]) -> bool {
    let held = operations
        .iter()
        .map(|operation| operation.unsigned.governance_op_id)
        .collect::<BTreeSet<_>>();
    manifest
        .id_body
        .governance_heads
        .as_slice()
        .iter()
        .any(|head| !held.contains(head))
        && operations.iter().any(|operation| {
            let body = &operation.unsigned.id_body;
            body.action_kind == hub_core::wire::GovernanceActionKind::CHECKPOINT
                && !body
                    .parents
                    .as_slice()
                    .iter()
                    .any(|parent| held.contains(parent))
        })
}

/// Builds bounded ancestry only from the complete manifest-rooted governance graph.
pub(super) fn authority_from_governance(
    manifest: DeviceManifest,
    operations: &[GovernanceEnvelope],
) -> Result<RouteAuthority, HubCardStoreError> {
    let operations = operations
        .iter()
        .map(|operation| (operation.unsigned.governance_op_id, operation))
        .collect::<BTreeMap<_, _>>();
    let mut pending = manifest.id_body.governance_heads.as_slice().to_vec();
    let mut reachable = BTreeSet::new();
    while let Some(operation_id) = pending.pop() {
        if !reachable.insert(operation_id) {
            continue;
        }
        let operation = operations
            .get(&operation_id)
            .ok_or(HubCardStoreError::AuthorityMismatch)?;
        pending.extend(operation.closure_parents(|parent| operations.contains_key(parent)));
    }
    Ok(RouteAuthority {
        manifest,
        reachable,
        below_base: false,
    })
}
