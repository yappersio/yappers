//! Pure current live-card selection preserves manifest, discovery and device-route high waters.
#![deny(missing_docs)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    hub_card::HubCard,
    ids::{AccountId, DeviceId},
    manifest::{DeviceManifest, DeviceRouteEnvelope, ManifestGovernanceProof},
};

use super::{CardAuthority, HubCardSnapshot, HubCardStoreError, StoredCard};

/// A bounded proposal either advances state, is refused, or records an authenticated conflict.
pub(super) enum ProposedEvaluation {
    /// The proposal can be installed under the supplied complete authority.
    Accept,
    /// Refusal leaves the existing monotonic state intact.
    Reject(HubCardStoreError),
    /// The conflicting signed evidence remains durable until a later valid advance.
    RecordConflict(HubCardStoreError),
}

/// Evaluates complete authority, discovery epochs and per-device live route generations.
pub(super) fn evaluate_proposed(
    existing: &[StoredCard],
    proposed: &HubCard,
    proposed_authority: &CardAuthority,
) -> ProposedEvaluation {
    if proposed_authority.manifest.id_body.account_id != proposed.unsigned.account_id
        || existing
            .iter()
            .any(|stored| stored.card.unsigned.account_id != proposed.unsigned.account_id)
    {
        return ProposedEvaluation::Reject(HubCardStoreError::AuthorityMismatch);
    }
    if existing.is_empty() {
        return ProposedEvaluation::Accept;
    }
    let mut manifest_rollback = false;
    let mut manifest_conflict = false;
    for stored in existing {
        match manifest_relation(stored, proposed, proposed_authority) {
            ManifestRelation::Same | ManifestRelation::ExistingAncestor => {}
            ManifestRelation::ProposedAncestor => manifest_rollback = true,
            ManifestRelation::Incomparable => manifest_conflict = true,
        }
    }
    if manifest_conflict {
        return ProposedEvaluation::RecordConflict(HubCardStoreError::ManifestLineageConflicted);
    }
    if manifest_rollback {
        return ProposedEvaluation::Reject(HubCardStoreError::ManifestLineageRollback);
    }

    let Some(max_rotation_epoch) = existing
        .iter()
        .map(|stored| stored.card.unsigned.rotation_epoch)
        .max()
    else {
        return ProposedEvaluation::Reject(HubCardStoreError::Corrupt("no existing live card"));
    };
    match proposed.unsigned.rotation_epoch.cmp(&max_rotation_epoch) {
        std::cmp::Ordering::Less => {
            return ProposedEvaluation::Reject(HubCardStoreError::RotationEpochRollback {
                installed: max_rotation_epoch,
                proposed: proposed.unsigned.rotation_epoch,
            });
        }
        std::cmp::Ordering::Equal | std::cmp::Ordering::Greater => {}
    }

    if existing.iter().any(|stored| {
        !same_signer(&stored.card, proposed)
            && signer_active_in(stored, &proposed_authority.manifest)
            && stored.card.unsigned.iroh_endpoint_id == proposed.unsigned.iroh_endpoint_id
    }) {
        return ProposedEvaluation::RecordConflict(HubCardStoreError::EndpointIdConflicted);
    }

    let mut relevant = existing
        .iter()
        .filter(|stored| same_signer(&stored.card, proposed));
    let max_route_generation = relevant
        .clone()
        .filter_map(|stored| {
            stored
                .card
                .unsigned
                .route
                .as_ref()
                .map(|route| route.unsigned.route_generation)
        })
        .max();
    if let (Some(installed), Some(proposed_route)) =
        (max_route_generation, proposed.unsigned.route.as_ref())
    {
        match proposed_route.unsigned.route_generation.cmp(&installed) {
            std::cmp::Ordering::Less => {
                return ProposedEvaluation::Reject(HubCardStoreError::RouteGenerationRollback {
                    installed,
                    proposed: proposed_route.unsigned.route_generation,
                });
            }
            std::cmp::Ordering::Equal
                if relevant
                    .any(|stored| stored.card.unsigned.route.as_ref() != Some(proposed_route)) =>
            {
                return ProposedEvaluation::RecordConflict(
                    HubCardStoreError::RouteGenerationConflicted {
                        generation: installed,
                    },
                );
            }
            std::cmp::Ordering::Equal | std::cmp::Ordering::Greater => {}
        }
    }
    ProposedEvaluation::Accept
}

/// Selects superseded signer evidence and cards whose signer is no longer active.
pub(super) fn stale_route_keys(
    existing: &[StoredCard],
    proposed: &HubCard,
    proposed_authority: &CardAuthority,
) -> Vec<Vec<u8>> {
    existing
        .iter()
        .filter(|stored| {
            same_signer(&stored.card, proposed)
                || (manifest_relation(stored, proposed, proposed_authority)
                    == ManifestRelation::ExistingAncestor
                    && !signer_active_in(stored, &proposed_authority.manifest))
        })
        .map(|stored| stored.key.clone())
        .collect()
}

/// Selects the unique current authority and independent device routes without granting stale rights.
pub(super) fn current_snapshot(
    account_id: AccountId,
    stored: &[StoredCard],
) -> Result<HubCardSnapshot, HubCardStoreError> {
    if stored.iter().any(|stored| {
        stored.card.unsigned.account_id != account_id
            || stored.authority.manifest.id_body.account_id != account_id
    }) {
        return Err(HubCardStoreError::AuthorityMismatch);
    }
    let maximal = stored
        .iter()
        .filter(|candidate| {
            !stored.iter().any(|other| {
                manifest_relation(candidate, &other.card, &other.authority)
                    == ManifestRelation::ExistingAncestor
            })
        })
        .collect::<Vec<_>>();
    let manifest_ids = maximal
        .iter()
        .map(|stored| stored.card.unsigned.manifest_id)
        .collect::<BTreeSet<_>>();
    if manifest_ids.len() != 1 {
        return Err(HubCardStoreError::ManifestLineageConflicted);
    }
    let dominant = maximal
        .first()
        .copied()
        .ok_or(HubCardStoreError::Corrupt("no maximal live card"))?;
    let manifest_id = dominant.card.unsigned.manifest_id;
    let max_manifest_generation = dominant.card.unsigned.manifest_generation;
    let max_rotation_epoch = stored
        .iter()
        .map(|stored| stored.card.unsigned.rotation_epoch)
        .max()
        .ok_or(HubCardStoreError::Corrupt("no stored live card"))?;
    let candidates = stored
        .iter()
        .filter(|stored| {
            stored.card.unsigned.manifest_id == manifest_id
                && stored.card.unsigned.rotation_epoch == max_rotation_epoch
        })
        .collect::<Vec<_>>();
    if candidates.is_empty() {
        return Err(HubCardStoreError::DivergentHighWater);
    }
    let mut by_signer = BTreeMap::<(DeviceId, u32), Vec<&StoredCard>>::new();
    for stored in candidates {
        by_signer
            .entry((
                stored.card.unsigned.signer_device_id,
                stored.card.unsigned.signer_device_generation,
            ))
            .or_default()
            .push(stored);
    }
    let mut cards = Vec::with_capacity(by_signer.len());
    for routes in by_signer.into_values() {
        let max_generation = routes
            .iter()
            .filter_map(|stored| {
                stored
                    .card
                    .unsigned
                    .route
                    .as_ref()
                    .map(|route| route.unsigned.route_generation)
            })
            .max()
            .unwrap_or(0);
        let current = routes
            .iter()
            .filter(|stored| {
                if max_generation == 0 {
                    stored.card.unsigned.route.is_none()
                } else {
                    stored
                        .card
                        .unsigned
                        .route
                        .as_ref()
                        .is_some_and(|route| route.unsigned.route_generation == max_generation)
                }
            })
            .collect::<Vec<_>>();
        let selected = current
            .first()
            .copied()
            .ok_or(HubCardStoreError::Corrupt("no current device route"))?;
        if max_generation != 0
            && current
                .iter()
                .any(|stored| stored.card.unsigned.route != selected.card.unsigned.route)
        {
            return Err(HubCardStoreError::RouteGenerationConflicted {
                generation: max_generation,
            });
        }
        cards.push(selected.card.clone());
    }
    let manifest = &dominant.authority.manifest;
    let mut device_routes = Vec::<DeviceRouteEnvelope>::new();
    for entry in manifest.id_body.active_devices.as_slice() {
        let routes = stored
            .iter()
            .filter(|stored| {
                stored.card.unsigned.signer_device_id == entry.device_id
                    && stored.card.unsigned.signer_device_generation == entry.device_generation
            })
            .collect::<Vec<_>>();
        let max_generation = routes
            .iter()
            .filter_map(|stored| {
                stored
                    .card
                    .unsigned
                    .route
                    .as_ref()
                    .map(|route| route.unsigned.route_generation)
            })
            .max();
        let current = routes
            .iter()
            .filter_map(|stored| stored.card.unsigned.route.as_ref())
            .filter(|route| Some(route.unsigned.route_generation) == max_generation)
            .collect::<Vec<_>>();
        let Some(selected) = current.first().copied() else {
            continue;
        };
        if current.iter().any(|binding| **binding != *selected) {
            return Err(HubCardStoreError::RouteGenerationConflicted {
                generation: selected.unsigned.route_generation,
            });
        }
        device_routes.push(selected.clone());
    }
    Ok(HubCardSnapshot {
        account_id,
        manifest_id,
        manifest_generation: max_manifest_generation,
        manifest: manifest.clone(),
        rotation_epoch: max_rotation_epoch,
        cards,
        device_routes,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Authenticated relationship between two complete governance frontiers.
pub(super) enum ManifestRelation {
    /// Both cards name the same exact manifest.
    Same,
    /// The existing frontier causally precedes the proposed authority.
    ExistingAncestor,
    /// The proposal would regress the installed authority.
    ProposedAncestor,
    /// Neither complete frontier contains the other.
    Incomparable,
}

/// Whether `older`'s manifest lies below the base checkpoint `newer`'s pruned closure is rooted
/// at (option C): `newer` no longer reaches its heads, its generation (the accepted count it
/// derives from) is at most what that checkpoint covers, and it is one the covered history
/// derived (m1): every device generation it lists is one the checkpoint's table authorizes with
/// the same keys, and at the checkpoint's own count its heads are the covered heads. Such a
/// manifest precedes `newer`; pruning removes only the base's ancestors. A fork's manifest (a
/// device the main line never authorized, or other heads at the same count) is not.
fn below_base(older: &CardAuthority, newer: &CardAuthority) -> bool {
    let Some(base) = &newer.base else {
        return false;
    };
    let body = &older.manifest.id_body;
    let heads = body.governance_heads.as_slice();
    body.generation <= base.count
        && heads.iter().any(|head| !newer.reachable.contains(head))
        && body
            .active_devices
            .as_slice()
            .iter()
            .all(|entry| base.devices.contains(&super::base_device_digest(entry)))
        && (body.generation != base.count || {
            let mut heads = heads.to_vec();
            heads.sort_unstable();
            heads == base.covered_heads
        })
}

/// Compares complete authenticated governance heads, independently of routing hints.
pub(super) fn manifest_relation(
    existing: &StoredCard,
    proposed: &HubCard,
    proposed_authority: &CardAuthority,
) -> ManifestRelation {
    if existing.card.unsigned.manifest_id == proposed.unsigned.manifest_id {
        return ManifestRelation::Same;
    }
    let existing_is_ancestor = existing
        .authority
        .manifest
        .id_body
        .governance_heads
        .as_slice()
        .iter()
        .all(|head| proposed_authority.reachable.contains(head))
        || below_base(&existing.authority, proposed_authority);
    let proposed_is_ancestor = proposed_authority
        .manifest
        .id_body
        .governance_heads
        .as_slice()
        .iter()
        .all(|head| existing.authority.reachable.contains(head))
        || below_base(proposed_authority, &existing.authority);
    match (existing_is_ancestor, proposed_is_ancestor) {
        (true, false) => ManifestRelation::ExistingAncestor,
        (false, true) => ManifestRelation::ProposedAncestor,
        (true, true) => ManifestRelation::Same,
        (false, false) => ManifestRelation::Incomparable,
    }
}

/// Collects the exact manifest-rooted closure; incomplete evidence yields no authority.
pub(super) fn reachable_governance(
    proof: &ManifestGovernanceProof,
) -> Option<BTreeSet<hub_core::ids::GovernanceOpId>> {
    let operations = proof
        .governance_operations
        .as_slice()
        .iter()
        .map(|operation| (operation.unsigned.governance_op_id, operation))
        .collect::<BTreeMap<_, _>>();
    let manifest = proof.manifest.decode().ok()?;
    let mut pending = manifest.id_body.governance_heads.as_slice().to_vec();
    let mut reachable = BTreeSet::new();
    while let Some(operation_id) = pending.pop() {
        if !reachable.insert(operation_id) {
            continue;
        }
        let operation = operations.get(&operation_id)?;
        pending.extend(operation.closure_parents(|parent| operations.contains_key(parent)));
    }
    Some(reachable)
}

fn same_signer(left: &HubCard, right: &HubCard) -> bool {
    left.unsigned.signer_device_id == right.unsigned.signer_device_id
        && left.unsigned.signer_device_generation == right.unsigned.signer_device_generation
}

fn signer_active_in(stored: &StoredCard, manifest: &DeviceManifest) -> bool {
    manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .any(|entry| {
            entry.device_id == stored.card.unsigned.signer_device_id
                && entry.device_generation == stored.card.unsigned.signer_device_generation
        })
}
