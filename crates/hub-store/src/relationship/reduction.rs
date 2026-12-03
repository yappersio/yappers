use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    bounded::BoundedVec,
    ids::RelationshipEventId,
    relationship::SignedRelationshipEvent,
    relationship_store::{
        RelationshipLaneEventSetHashBody, RelationshipLaneReductionOutcome,
        StoredRelationshipLaneReduction, derive_relationship_lane_event_set_hash,
    },
};
use hub_viewbase::RelationshipLaneSelector;

use super::RelationshipStoreError;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StructuralOutcome {
    Linear,
    Forked,
    Gapped,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct StructuralReduction {
    pub(super) outcome: StructuralOutcome,
    pub(super) common_seq: u32,
    pub(super) common_head: Option<RelationshipEventId>,
    pub(super) raw_heads: Vec<RelationshipEventId>,
}

impl StructuralReduction {
    pub(super) fn persisted(
        &self,
        local_account: hub_core::ids::AccountId,
        selector: RelationshipLaneSelector,
        events: &BTreeMap<RelationshipEventId, SignedRelationshipEvent>,
    ) -> Result<StoredRelationshipLaneReduction, RelationshipStoreError> {
        let event_set = RelationshipLaneEventSetHashBody::from_events(
            selector.event_account,
            selector.peer_account,
            selector.device_id,
            selector.device_generation,
            &events.values().cloned().collect::<Vec<_>>(),
        )
        .map_err(|_| RelationshipStoreError::InvalidVerifiedEvent)?;
        let event_set_hash = derive_relationship_lane_event_set_hash(&event_set)
            .map_err(|_| RelationshipStoreError::InvalidVerifiedEvent)?;
        let raw_heads = BoundedVec::new(self.raw_heads.clone())
            .map_err(|_| RelationshipStoreError::InvalidVerifiedEvent)?;
        let outcome = match self.outcome {
            StructuralOutcome::Linear => RelationshipLaneReductionOutcome::LINEAR,
            StructuralOutcome::Forked => RelationshipLaneReductionOutcome::FORKED,
            StructuralOutcome::Gapped => RelationshipLaneReductionOutcome::GAPPED,
        };
        StoredRelationshipLaneReduction::new(
            local_account,
            selector.event_account,
            selector.peer_account,
            selector.device_id,
            selector.device_generation,
            event_set_hash,
            outcome,
            self.common_seq,
            self.common_head,
            raw_heads,
        )
        .map_err(|_| RelationshipStoreError::InvalidVerifiedEvent)
    }
}

/// The structure of one lane epoch (ADR 0065): every event must belong to `epoch`.
pub(super) fn reduce(
    selector: RelationshipLaneSelector,
    epoch: u32,
    events: &BTreeMap<RelationshipEventId, SignedRelationshipEvent>,
) -> Result<StructuralReduction, RelationshipStoreError> {
    if events.is_empty() {
        return Err(RelationshipStoreError::EmptyLane);
    }
    if events.len() > hub_core::limits::RELATIONSHIP_LANE_EVENTS
        || events
            .values()
            .any(|event| event.unsigned.id_body.lane_epoch() != epoch)
    {
        return Err(RelationshipStoreError::InvalidVerifiedEvent);
    }
    let mut referenced = BTreeSet::new();
    for (event_id, event) in events {
        event
            .validate_integrity()
            .map_err(|_| RelationshipStoreError::InvalidVerifiedEvent)?;
        let body = &event.unsigned.id_body;
        if event.unsigned.event_id != *event_id
            || body.account_id != selector.event_account
            || body.peer_account != selector.peer_account
            || body.author_device_id != selector.device_id
            || body.author_device_generation != selector.device_generation
        {
            return Err(RelationshipStoreError::InvalidVerifiedEvent);
        }
        if let Some(previous) = body.previous_event_id
            && events.get(&previous).is_some_and(|previous_event| {
                let previous_body = &previous_event.unsigned.id_body;
                previous_body.lane_seq.checked_add(1) == Some(body.lane_seq)
                    && previous_body.author_manifest_id == body.author_manifest_id
            })
        {
            referenced.insert(previous);
        }
    }

    let raw_heads = events
        .keys()
        .filter(|event_id| !referenced.contains(event_id))
        .copied()
        .collect::<Vec<_>>();
    if raw_heads.is_empty() {
        return Err(RelationshipStoreError::InvalidVerifiedEvent);
    }

    let paths = raw_heads
        .iter()
        .filter_map(|head| path_to_root(*head, events))
        .collect::<Vec<_>>();
    let common = common_prefix(&paths);
    let gapped = paths.len() != raw_heads.len()
        || paths
            .iter()
            .flat_map(|path| path.iter())
            .copied()
            .collect::<BTreeSet<_>>()
            .len()
            != events.len();
    let outcome = if gapped {
        StructuralOutcome::Gapped
    } else if raw_heads.len() > 1 {
        StructuralOutcome::Forked
    } else {
        StructuralOutcome::Linear
    };
    let common_head = common.last().copied();
    let common_seq = common_head
        .map(|head| events[&head].unsigned.id_body.lane_seq)
        .unwrap_or(0);
    Ok(StructuralReduction {
        outcome,
        common_seq,
        common_head,
        raw_heads,
    })
}

fn path_to_root(
    head: RelationshipEventId,
    events: &BTreeMap<RelationshipEventId, SignedRelationshipEvent>,
) -> Option<Vec<RelationshipEventId>> {
    let mut reverse = Vec::new();
    let mut current = head;
    let anchor = events.get(&head)?.unsigned.id_body.author_manifest_id;
    for _ in 0..=events.len() {
        let event = events.get(&current)?;
        reverse.push(current);
        let body = &event.unsigned.id_body;
        if body.author_manifest_id != anchor {
            return None;
        }
        match body.previous_event_id {
            None if body.lane_seq == 1 => {
                reverse.reverse();
                return Some(reverse);
            }
            Some(previous) => {
                let previous_event = events.get(&previous)?;
                if previous_event.unsigned.id_body.lane_seq.checked_add(1) != Some(body.lane_seq) {
                    return None;
                }
                current = previous;
            }
            None => return None,
        }
    }
    None
}

fn common_prefix(paths: &[Vec<RelationshipEventId>]) -> Vec<RelationshipEventId> {
    let Some(first) = paths.first() else {
        return Vec::new();
    };
    let length = paths.iter().map(Vec::len).min().unwrap_or(0);
    (0..length)
        .take_while(|index| paths.iter().all(|path| path[*index] == first[*index]))
        .map(|index| first[index])
        .collect()
}
