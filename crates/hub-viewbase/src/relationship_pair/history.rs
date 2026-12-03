//! Historical R requires a valid peer acceptance inside every requester-signed freeze prefix.
//! Lane signatures/sequence remain owned by lane reduction; no current permission comes from R alone.
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use super::*;
use crate::relationship_lane::HistoricalRequest;
use hub_core::relationship_smt::RelationshipLaneFreezeOpening;

/// Restores only nodes backed by a matching peer acceptance and each effective root prefix.
pub(super) fn restore(
    input: &RelationshipPairInput<'_>,
    events: &mut BTreeMap<RelationshipEventId, IndexedEvent>,
    unknown: &UnknownLinks,
    steps: &mut usize,
) -> Result<(), RelationshipPairReduceError> {
    let mut acceptances = BTreeMap::<_, Vec<_>>::new();
    for (id, event) in events.iter() {
        if let PublicBody::Accepted { requested, .. } = event.body {
            acceptances.entry(requested).or_default().push(*id);
        }
    }
    for history in input
        .local_direction
        .historical_requests()
        .iter()
        .chain(input.peer_direction.historical_requests())
    {
        let mut retained = false;
        for id in acceptances
            .get(&history.node.event_id)
            .into_iter()
            .flatten()
        {
            let Some(event) = events.get(id) else {
                continue;
            };
            let authorized = event.accepted.event_account == history.node.peer_account
                && event.accepted.request_id == history.node.request_id
                && preserves(history, *id, event, Lane { events, unknown }, steps)?;
            if let Some(event) = events.get_mut(id) {
                event.request_authorized = authorized;
            }
            retained |= authorized;
        }
        if !retained {
            continue;
        }
        let mut node = history.node.clone();
        let mut freezes = history
            .freezes
            .iter()
            .map(|freeze| freeze.governance_op_id)
            .collect::<Vec<_>>();
        freezes.sort_unstable();
        freezes.dedup();
        node.provenance.freeze_governance_ids = hub_core::bounded::BoundedVec::new(freezes)
            .map_err(|_| RelationshipPairReduceError::InvalidContactView)?;
        let candidate = IndexedEvent {
            body: PublicBody::Requested {
                request_id: node.request_id,
            },
            accepted: node,
            edges: Vec::new(),
            sequence_predecessor: None,
            lane: None,
            request_authorized: true,
        };
        if let Some(existing) = events.get(&candidate.accepted.event_id) {
            if existing.accepted != candidate.accepted {
                return Err(RelationshipPairReduceError::DuplicateEventConflict);
            }
        } else {
            events.insert(candidate.accepted.event_id, candidate);
        }
    }
    Ok(())
}

fn preserves(
    history: &HistoricalRequest,
    id: RelationshipEventId,
    acceptance: &IndexedEvent,
    lane: Lane<'_>,
    steps: &mut usize,
) -> Result<bool, RelationshipPairReduceError> {
    for freeze in &history.freezes {
        let proven = match proves(history, id, acceptance, lane, steps, freeze)? {
            Some(proven) => proven,
            // A restatement supplies the cutoff only where the freeze's own opening is missing.
            None => {
                let mut restated = None;
                for restatement in history
                    .restatements
                    .iter()
                    .filter(|restatement| restatement.restates.contains(&freeze.governance_op_id))
                {
                    restated = proves(history, id, acceptance, lane, steps, &restatement.freeze)?;
                    if restated.is_some() {
                        break;
                    }
                }
                restated.unwrap_or(false)
            }
        };
        if !proven {
            return Ok(false);
        }
    }
    Ok(!history.freezes.is_empty())
}

/// Whether the one opening of `removal` for the acceptance's lane keeps `id` in its prefix;
/// `None` when no such opening is held.
fn proves(
    history: &HistoricalRequest,
    id: RelationshipEventId,
    acceptance: &IndexedEvent,
    lane: Lane<'_>,
    steps: &mut usize,
    removal: &crate::governance::FreezeConstraint,
) -> Result<Option<bool>, RelationshipPairReduceError> {
    let mut found = false;
    for opening in history.openings.iter() {
        spend(steps)?;
        let head = &opening.lane_head;
        if opening.revoke_governance_op_id != removal.governance_op_id
            || head.account_id != acceptance.accepted.event_account
            || head.peer_account != history.node.event_account
            || head.device_id != acceptance.accepted.author_device_id
            || head.device_generation != acceptance.accepted.author_device_generation
        {
            continue;
        }
        if opening.validate_shape().is_err()
            || !opening
                .verify_membership_for_root(removal.relationship_lane_map_root)
                .unwrap_or(false)
            || !in_prefix(id, opening, lane, steps)?
            || found
        {
            return Ok(Some(false));
        }
        found = true;
    }
    Ok(found.then_some(true))
}

/// Every lane position the pair holds: its events, and the links of kinds it does not know.
#[derive(Clone, Copy)]
struct Lane<'a> {
    events: &'a BTreeMap<RelationshipEventId, IndexedEvent>,
    unknown: &'a UnknownLinks,
}

impl Lane<'_> {
    /// The `((epoch, lane_seq), lane predecessor)` of a held lane event.
    fn position(self, id: RelationshipEventId) -> Option<LanePosition> {
        self.events
            .get(&id)
            .and_then(|event| event.lane)
            .or_else(|| self.unknown.get(&id).copied())
    }
}

fn in_prefix(
    id: RelationshipEventId,
    opening: &RelationshipLaneFreezeOpening,
    lane: Lane<'_>,
    steps: &mut usize,
) -> Result<bool, RelationshipPairReduceError> {
    let head = &opening.lane_head;
    if lane.position(head.event_id).map(|position| position.0.1) != Some(head.lane_seq) {
        return Ok(false);
    }
    let mut current = Some(head.event_id);
    // ADR 0065: the walk follows the lane across its epochs, so it is bounded by what is held.
    for _ in 0..=lane.events.len().saturating_add(lane.unknown.len()) {
        spend(steps)?;
        let Some(next) = current else {
            return Ok(false);
        };
        if next == id {
            return Ok(true);
        }
        current = lane.position(next).and_then(|position| position.1);
    }
    Ok(false)
}

fn spend(steps: &mut usize) -> Result<(), RelationshipPairReduceError> {
    *steps = steps.saturating_add(1);
    if *steps > MAX_RELATIONSHIP_PAIR_TRAVERSAL_STEPS {
        return Err(RelationshipPairReduceError::TraversalLimit {
            limit: MAX_RELATIONSHIP_PAIR_TRAVERSAL_STEPS,
        });
    }
    Ok(())
}
