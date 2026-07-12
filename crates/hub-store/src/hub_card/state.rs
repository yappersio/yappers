use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    hub_card::HubCardV1,
    ids::{AccountId, DeviceId},
    manifest::{ManifestGovernanceProofV1, TransportBindingV1},
};

use super::{CardAuthority, HubCardSnapshot, HubCardStoreError, StoredCard};

pub(super) enum ProposedEvaluation {
    Accept,
    Reject(HubCardStoreError),
    RecordConflict(HubCardStoreError),
}

pub(super) fn evaluate_proposed(
    existing: &[StoredCard],
    proposed: &HubCardV1,
    proposed_authority: &CardAuthority,
) -> ProposedEvaluation {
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

    let max_rotation_epoch = existing
        .iter()
        .map(|stored| stored.card.unsigned.rotation_epoch)
        .max()
        .expect("non-empty cards");
    match proposed.unsigned.rotation_epoch.cmp(&max_rotation_epoch) {
        std::cmp::Ordering::Less => {
            return ProposedEvaluation::Reject(HubCardStoreError::RotationEpochRollback {
                installed: max_rotation_epoch,
                proposed: proposed.unsigned.rotation_epoch,
            });
        }
        std::cmp::Ordering::Equal => {
            if existing
                .iter()
                .filter(|stored| stored.card.unsigned.rotation_epoch == max_rotation_epoch)
                .any(|stored| !same_account_route(&stored.card, proposed))
            {
                return ProposedEvaluation::RecordConflict(
                    HubCardStoreError::RotationEpochConflicted {
                        epoch: max_rotation_epoch,
                    },
                );
            }
        }
        std::cmp::Ordering::Greater => {}
    }

    if existing.iter().any(|stored| {
        !same_signer(&stored.card, proposed)
            && signer_active_in(stored, &proposed_authority.proof)
            && stored
                .card
                .unsigned
                .transport_binding
                .unsigned
                .iroh_endpoint_id
                == proposed
                    .unsigned
                    .transport_binding
                    .unsigned
                    .iroh_endpoint_id
    }) {
        return ProposedEvaluation::RecordConflict(HubCardStoreError::EndpointIdConflicted);
    }

    let mut relevant = existing
        .iter()
        .filter(|stored| same_signer(&stored.card, proposed));
    let max_addressing_generation = relevant
        .clone()
        .map(|stored| {
            stored
                .card
                .unsigned
                .transport_binding
                .unsigned
                .addressing_generation
        })
        .max();
    if let Some(installed) = max_addressing_generation {
        let proposed_generation = proposed
            .unsigned
            .transport_binding
            .unsigned
            .addressing_generation;
        match proposed_generation.cmp(&installed) {
            std::cmp::Ordering::Less => {
                return ProposedEvaluation::Reject(
                    HubCardStoreError::AddressingGenerationRollback {
                        installed,
                        proposed: proposed_generation,
                    },
                );
            }
            std::cmp::Ordering::Equal
                if relevant.any(|stored| {
                    stored.card.unsigned.transport_binding != proposed.unsigned.transport_binding
                }) =>
            {
                return ProposedEvaluation::RecordConflict(
                    HubCardStoreError::AddressingGenerationConflicted {
                        generation: installed,
                    },
                );
            }
            std::cmp::Ordering::Equal | std::cmp::Ordering::Greater => {}
        }
    }
    ProposedEvaluation::Accept
}

pub(super) fn stale_route_keys(
    existing: &[StoredCard],
    proposed: &HubCardV1,
    proposed_authority: &CardAuthority,
) -> Vec<Vec<u8>> {
    existing
        .iter()
        .filter(|stored| {
            same_signer(&stored.card, proposed)
                || (manifest_relation(stored, proposed, proposed_authority)
                    == ManifestRelation::ExistingAncestor
                    && !signer_active_in(stored, &proposed_authority.proof))
        })
        .map(|stored| stored.key.clone())
        .collect()
}

pub(super) fn current_snapshot(
    account_id: AccountId,
    stored: &[StoredCard],
) -> Result<HubCardSnapshot, HubCardStoreError> {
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
    let manifest_id = *manifest_ids.iter().next().expect("one maximal manifest");
    let max_manifest_generation = maximal[0].card.unsigned.manifest_generation;
    let max_rotation_epoch = stored
        .iter()
        .map(|stored| stored.card.unsigned.rotation_epoch)
        .max()
        .expect("stored account has cards");
    let rotation_cards = stored
        .iter()
        .filter(|stored| stored.card.unsigned.rotation_epoch == max_rotation_epoch)
        .collect::<Vec<_>>();
    let route = &rotation_cards[0].card;
    if rotation_cards
        .iter()
        .any(|stored| !same_account_route(&stored.card, route))
    {
        return Err(HubCardStoreError::RotationEpochConflicted {
            epoch: max_rotation_epoch,
        });
    }
    let candidates = stored
        .iter()
        .filter(|stored| {
            stored.card.unsigned.manifest_id == manifest_id
                && stored.card.unsigned.rotation_epoch == max_rotation_epoch
                && same_account_route(&stored.card, route)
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
            .map(|stored| {
                stored
                    .card
                    .unsigned
                    .transport_binding
                    .unsigned
                    .addressing_generation
            })
            .max()
            .expect("signer routes are non-empty");
        let current = routes
            .iter()
            .filter(|stored| {
                stored
                    .card
                    .unsigned
                    .transport_binding
                    .unsigned
                    .addressing_generation
                    == max_generation
            })
            .collect::<Vec<_>>();
        let binding = &current[0].card.unsigned.transport_binding;
        if current
            .iter()
            .any(|stored| stored.card.unsigned.transport_binding != *binding)
        {
            return Err(HubCardStoreError::AddressingGenerationConflicted {
                generation: max_generation,
            });
        }
        cards.push(current[0].card.clone());
    }
    let manifest = &maximal[0].authority.proof.manifest;
    let mut transport_bindings = Vec::<TransportBindingV1>::new();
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
            .map(|stored| {
                stored
                    .card
                    .unsigned
                    .transport_binding
                    .unsigned
                    .addressing_generation
            })
            .max()
            .unwrap_or(entry.transport_binding.unsigned.addressing_generation);
        let current = routes
            .iter()
            .filter(|stored| {
                stored
                    .card
                    .unsigned
                    .transport_binding
                    .unsigned
                    .addressing_generation
                    == max_generation
            })
            .map(|stored| &stored.card.unsigned.transport_binding)
            .collect::<Vec<_>>();
        let selected = current.first().copied().unwrap_or(&entry.transport_binding);
        if current.iter().any(|binding| **binding != *selected) {
            return Err(HubCardStoreError::AddressingGenerationConflicted {
                generation: max_generation,
            });
        }
        transport_bindings.push(selected.clone());
    }
    let mut endpoints = BTreeMap::new();
    for binding in &transport_bindings {
        let endpoint = binding.unsigned.iroh_endpoint_id;
        if endpoints
            .insert(endpoint, binding.unsigned.device_id)
            .is_some_and(|device_id| device_id != binding.unsigned.device_id)
        {
            return Err(HubCardStoreError::EndpointIdConflicted);
        }
    }
    Ok(HubCardSnapshot {
        account_id,
        manifest_id,
        manifest_generation: max_manifest_generation,
        manifest: manifest.clone(),
        rotation_epoch: max_rotation_epoch,
        cards,
        transport_bindings,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ManifestRelation {
    Same,
    ExistingAncestor,
    ProposedAncestor,
    Incomparable,
}

pub(super) fn manifest_relation(
    existing: &StoredCard,
    proposed: &HubCardV1,
    proposed_authority: &CardAuthority,
) -> ManifestRelation {
    if existing.card.unsigned.manifest_id == proposed.unsigned.manifest_id {
        return ManifestRelation::Same;
    }
    let existing_is_ancestor = existing
        .authority
        .proof
        .manifest
        .id_body
        .governance_heads
        .as_slice()
        .iter()
        .all(|head| proposed_authority.reachable.contains(head));
    let proposed_is_ancestor = proposed_authority
        .proof
        .manifest
        .id_body
        .governance_heads
        .as_slice()
        .iter()
        .all(|head| existing.authority.reachable.contains(head));
    match (existing_is_ancestor, proposed_is_ancestor) {
        (true, false) => ManifestRelation::ExistingAncestor,
        (false, true) => ManifestRelation::ProposedAncestor,
        (true, true) => ManifestRelation::Same,
        (false, false) => ManifestRelation::Incomparable,
    }
}

pub(super) fn reachable_governance(
    proof: &ManifestGovernanceProofV1,
) -> Option<BTreeSet<hub_core::ids::GovernanceOpId>> {
    let operations = proof
        .governance_operations
        .as_slice()
        .iter()
        .map(|operation| (operation.unsigned.governance_op_id, operation))
        .collect::<BTreeMap<_, _>>();
    let mut pending = proof.manifest.id_body.governance_heads.as_slice().to_vec();
    let mut reachable = BTreeSet::new();
    while let Some(operation_id) = pending.pop() {
        if !reachable.insert(operation_id) {
            continue;
        }
        let operation = operations.get(&operation_id)?;
        pending.extend(operation.unsigned.id_body.parents.as_slice());
    }
    Some(reachable)
}

fn same_signer(left: &HubCardV1, right: &HubCardV1) -> bool {
    left.unsigned.signer_device_id == right.unsigned.signer_device_id
        && left.unsigned.signer_device_generation == right.unsigned.signer_device_generation
}

fn same_account_route(left: &HubCardV1, right: &HubCardV1) -> bool {
    left.unsigned.mailbox_service_endpoint_id == right.unsigned.mailbox_service_endpoint_id
        && left.unsigned.mailbox_service_direct_addresses
            == right.unsigned.mailbox_service_direct_addresses
        && left.unsigned.mailbox_service_relay_urls == right.unsigned.mailbox_service_relay_urls
        && left.unsigned.mailbox_inbox_id == right.unsigned.mailbox_inbox_id
        && left.unsigned.friend_submission_secret == right.unsigned.friend_submission_secret
}

fn signer_active_in(stored: &StoredCard, proof: &ManifestGovernanceProofV1) -> bool {
    proof
        .manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .any(|entry| {
            entry.device_id == stored.card.unsigned.signer_device_id
                && entry.device_generation == stored.card.unsigned.signer_device_generation
        })
}
