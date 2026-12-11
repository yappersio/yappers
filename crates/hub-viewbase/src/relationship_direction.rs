use std::collections::BTreeMap;

use hub_core::{
    bounded::BoundedVec,
    ids::AccountId,
    limits::RELATIONSHIP_SELECTOR_OVERFLOW_SELECTORS,
    relationship::SignedRelationshipEvent,
    view::{RelationshipEventProvenance, TrustedRelationshipLaneHead},
    wire::WireVersion,
};

use crate::relationship_lane::{RelationshipLaneReduction, RelationshipLaneSelector};

/// bound: live -- the lanes of one direction of a pair: its live device generations (32) and the
/// frozen lanes a live request pins; other frozen lanes are pruned whole (ADR 0065), and a
/// retired pair gains no lane.
pub const MAX_RELATIONSHIP_DIRECTION_CANDIDATE_LANES: usize = 512;

#[derive(Clone)]
pub struct RelationshipDirectionInput<'a> {
    pub event_account: AccountId,
    pub peer_account: AccountId,
    pub lanes: &'a [RelationshipLaneReduction],
    /// Revalidated RequestPlain nodes; they consume no lane position or slot.
    pub requests: &'a [crate::relationship_lane::RelationshipRequestReduction],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcceptedRelationshipEvent {
    event: SignedRelationshipEvent,
    provenance: RelationshipEventProvenance,
}

#[cfg(test)]
impl AcceptedRelationshipEvent {
    pub(crate) fn from_test(
        event: SignedRelationshipEvent,
        provenance: RelationshipEventProvenance,
    ) -> Self {
        Self { event, provenance }
    }
}

impl AcceptedRelationshipEvent {
    #[must_use]
    pub fn event(&self) -> &SignedRelationshipEvent {
        &self.event
    }

    #[must_use]
    pub fn provenance(&self) -> &RelationshipEventProvenance {
        &self.provenance
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelationshipDirectionReduction {
    event_account: AccountId,
    peer_account: AccountId,
    accepted: Vec<AcceptedRelationshipEvent>,
    accepted_requests: Vec<crate::relationship_pair::AcceptedPairRelationshipEvent>,
    historical_requests: Vec<crate::relationship_lane::HistoricalRequest>,
    heads: Vec<TrustedRelationshipLaneHead>,
    denied: bool,
}

#[cfg(test)]
impl RelationshipDirectionReduction {
    /// A direction the selector bound denied whole: no event, request or head.
    pub(crate) fn denied_for_test(event_account: AccountId, peer_account: AccountId) -> Self {
        Self {
            event_account,
            peer_account,
            accepted: Vec::new(),
            accepted_requests: Vec::new(),
            historical_requests: Vec::new(),
            heads: Vec::new(),
            denied: true,
        }
    }

    pub(crate) fn from_test(
        event_account: AccountId,
        peer_account: AccountId,
        accepted: Vec<AcceptedRelationshipEvent>,
        accepted_requests: Vec<crate::relationship_pair::AcceptedPairRelationshipEvent>,
    ) -> Self {
        Self {
            event_account,
            peer_account,
            accepted,
            accepted_requests,
            historical_requests: Vec::new(),
            heads: Vec::new(),
            denied: false,
        }
    }
}

impl RelationshipDirectionReduction {
    #[must_use]
    pub fn event_account(&self) -> AccountId {
        self.event_account
    }

    #[must_use]
    pub fn peer_account(&self) -> AccountId {
        self.peer_account
    }

    #[must_use]
    pub fn accepted(&self) -> &[AcceptedRelationshipEvent] {
        &self.accepted
    }

    /// Authorized request nodes after this direction's lane/selector denials.
    pub fn accepted_requests(&self) -> &[crate::relationship_pair::AcceptedPairRelationshipEvent] {
        &self.accepted_requests
    }
    pub(crate) fn historical_requests(&self) -> &[crate::relationship_lane::HistoricalRequest] {
        &self.historical_requests
    }

    #[must_use]
    pub fn heads(&self) -> &[TrustedRelationshipLaneHead] {
        &self.heads
    }

    #[must_use]
    pub fn denied(&self) -> bool {
        self.denied
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RelationshipDirectionReduceError {
    #[error("relationship direction owner must differ from peer")]
    InvalidDirection,
    #[error("relationship direction exceeds lane input limit: {actual} > {limit}")]
    LaneLimit { actual: usize, limit: usize },
    /// Request nodes remain inside the existing pair event-count bound.
    #[error("relationship direction exceeds request input limit")]
    RequestLimit,
    #[error("relationship lane reduction belongs to another direction")]
    WrongLaneDirection,
    #[error("relationship direction contains conflicting reductions for one lane selector")]
    DuplicateLaneConflict,
    #[error("relationship lane provenance exceeds its bounded governance vectors")]
    InvalidProvenance,
}

/// REL-22: what a direction past the selector bound keeps before it is denied whole: only the
/// lanes of an incarnation `held` names (one a request record or node of the pair starts). A
/// direction within the bound keeps every lane untouched, so no friendship, block, restore or
/// pruned history below the bound ever loses one; past it, junk lanes under made-up
/// incarnations go instead of the whole direction. Counts as [`reduce_relationship_direction`]
/// does: lanes with selector evidence and no effective freeze.
pub fn retain_held_incarnations_past_selector_bound(
    lanes: &mut Vec<RelationshipLaneReduction>,
    held: &std::collections::BTreeSet<hub_core::ids::RelationshipEventId>,
) {
    let live = |lane: &RelationshipLaneReduction| {
        lane.selector_evidence_present() && lane.effective_freezes().is_empty()
    };
    let mut directions = BTreeMap::<(AccountId, AccountId), usize>::new();
    for lane in lanes.iter().filter(|lane| live(lane)) {
        let selector = lane.selector();
        *directions
            .entry((selector.event_account, selector.peer_account))
            .or_default() += 1;
    }
    lanes.retain(|lane| {
        let selector = lane.selector();
        directions
            .get(&(selector.event_account, selector.peer_account))
            .is_none_or(|count| *count < RELATIONSHIP_SELECTOR_OVERFLOW_SELECTORS)
            || held.contains(&selector.incarnation)
    });
}

pub fn reduce_relationship_direction(
    input: RelationshipDirectionInput<'_>,
) -> Result<RelationshipDirectionReduction, RelationshipDirectionReduceError> {
    if input.event_account == input.peer_account {
        return Err(RelationshipDirectionReduceError::InvalidDirection);
    }
    if input.lanes.len() > MAX_RELATIONSHIP_DIRECTION_CANDIDATE_LANES {
        return Err(RelationshipDirectionReduceError::LaneLimit {
            actual: input.lanes.len(),
            limit: MAX_RELATIONSHIP_DIRECTION_CANDIDATE_LANES,
        });
    }
    if input.requests.len() > crate::relationship_pair::MAX_RELATIONSHIP_PAIR_EVENTS {
        return Err(RelationshipDirectionReduceError::RequestLimit);
    }

    let mut lanes = BTreeMap::<RelationshipLaneSelector, &RelationshipLaneReduction>::new();
    for lane in input.lanes {
        let selector = lane.selector();
        if selector.event_account != input.event_account
            || selector.peer_account != input.peer_account
        {
            return Err(RelationshipDirectionReduceError::WrongLaneDirection);
        }
        if let Some(existing) = lanes.insert(selector, lane)
            && existing != lane
        {
            return Err(RelationshipDirectionReduceError::DuplicateLaneConflict);
        }
    }

    // ADR 0013's bound counts the live device generations that write toward the peer. A
    // generation its account removed (a signed removal froze its lane) writes nothing more, so
    // its frozen lane keeps its evidence but frees its place: devices come and go for a
    // lifetime, and the pair never meets the bound by history alone.
    let verified_selector_count = lanes
        .values()
        .filter(|lane| lane.selector_evidence_present() && lane.effective_freezes().is_empty())
        .count();
    if verified_selector_count >= RELATIONSHIP_SELECTOR_OVERFLOW_SELECTORS {
        return Ok(RelationshipDirectionReduction {
            event_account: input.event_account,
            peer_account: input.peer_account,
            accepted: Vec::new(),
            accepted_requests: Vec::new(),
            historical_requests: Vec::new(),
            heads: Vec::new(),
            denied: true,
        });
    }

    let mut accepted_requests = BTreeMap::new();
    let mut historical_requests = BTreeMap::new();
    for request in input.requests {
        let Some(node) = request
            .accepted()
            .or_else(|| request.historical().map(|history| &history.node))
        else {
            continue;
        };
        if (node.event_account, node.peer_account) != (input.event_account, input.peer_account) {
            return Err(RelationshipDirectionReduceError::WrongLaneDirection);
        }
        let selector = node.lane_selector();
        if lanes.get(&selector).is_some_and(|lane| lane.overflowed()) {
            continue;
        }
        if let Some(history) = request.historical() {
            if historical_requests
                .insert(node.event_id, history.clone())
                .is_some_and(|prior| prior != *history)
            {
                return Err(RelationshipDirectionReduceError::DuplicateLaneConflict);
            }
        } else if accepted_requests
            .insert(node.event_id, node.clone())
            .is_some_and(|prior| prior != *node)
        {
            return Err(RelationshipDirectionReduceError::DuplicateLaneConflict);
        }
    }
    let mut accepted = Vec::new();
    let mut heads = Vec::new();
    for (selector, lane) in lanes {
        let freeze_ids: Vec<_> = lane
            .effective_freezes()
            .iter()
            .map(|freeze| freeze.governance_op_id)
            .collect();
        for event in lane.accepted() {
            let body = &event.unsigned.id_body;
            let provenance = RelationshipEventProvenance {
                version: WireVersion::new(),
                event_id: event.unsigned.event_id,
                event_account: input.event_account,
                author_manifest_id: body.author_manifest_id,
                governance_heads: BoundedVec::new(lane.governance_heads().to_vec())
                    .map_err(|_| RelationshipDirectionReduceError::InvalidProvenance)?,
                freeze_governance_ids: BoundedVec::new(freeze_ids.clone())
                    .map_err(|_| RelationshipDirectionReduceError::InvalidProvenance)?,
            };
            provenance
                .validate_shape()
                .map_err(|_| RelationshipDirectionReduceError::InvalidProvenance)?;
            accepted.push(AcceptedRelationshipEvent {
                event: event.clone(),
                provenance,
            });
        }

        if let Some(head_id) = lane.accepted_head() {
            let head_event = lane
                .accepted()
                .iter()
                .find(|event| event.unsigned.event_id == head_id)
                .ok_or(RelationshipDirectionReduceError::InvalidProvenance)?;
            let head = TrustedRelationshipLaneHead {
                version: WireVersion::new(),
                event_account: input.event_account,
                peer_account: input.peer_account,
                device_id: selector.device_id,
                device_generation: selector.device_generation,
                incarnation: selector.incarnation,
                lane_seq: head_event.unsigned.id_body.lane_seq,
                event_id: head_id,
            };
            head.validate_shape()
                .map_err(|_| RelationshipDirectionReduceError::InvalidProvenance)?;
            heads.push(head);
        }
    }
    accepted.sort_by_key(|item| item.event.unsigned.event_id);
    heads.sort_by_key(TrustedRelationshipLaneHead::lane_key);

    Ok(RelationshipDirectionReduction {
        event_account: input.event_account,
        peer_account: input.peer_account,
        accepted,
        accepted_requests: accepted_requests.into_values().collect(),
        historical_requests: historical_requests.into_values().collect(),
        heads,
        denied: false,
    })
}

#[cfg(test)]
mod tests {
    use hub_core::{
        bounded::{BoundedBytes, BoundedVec},
        codec::encode_canonical_body,
        ids::{DeviceId, FriendRequestId, GovernanceOpId, ManifestId},
        relationship::{
            RelationshipContactRemoved, RelationshipEventIdBody, RelationshipEventUnsigned,
            SignedRelationshipEvent, derive_relationship_event_id,
        },
        wire::{Ed25519Signature, RelationshipEventKind},
    };

    use super::*;
    use crate::relationship_lane::RelationshipLaneReduction;

    #[test]
    fn selector_overflow_denies_every_lane_in_any_order() {
        let account = AccountId::from_bytes([1; 32]);
        let peer = AccountId::from_bytes([2; 32]);
        let lanes: Vec<_> = (1..=34)
            .map(|marker| lane(account, peer, marker, true))
            .collect();
        let forward = reduce_relationship_direction(RelationshipDirectionInput {
            requests: &[],
            event_account: account,
            peer_account: peer,
            lanes: &lanes,
        })
        .unwrap();
        let mut reversed = lanes;
        reversed.reverse();
        let reverse_order = reduce_relationship_direction(RelationshipDirectionInput {
            requests: &[],
            event_account: account,
            peer_account: peer,
            lanes: &reversed,
        })
        .unwrap();
        assert_eq!(forward, reverse_order);
        assert!(forward.denied());
        assert!(forward.accepted().is_empty());
        assert!(forward.heads().is_empty());
    }

    /// ADR 0013 with ADR 0065: forty device generations toward one peer over a lifetime, each
    /// removed (its lane frozen) before the next, never deny the direction; thirty-three live
    /// ones still do.
    #[test]
    fn removed_device_generations_free_their_selector_places() {
        let account = AccountId::from_bytes([1; 32]);
        let peer = AccountId::from_bytes([2; 32]);
        let mut lanes: Vec<_> = (1..=40)
            .map(|marker| {
                let mut lane = lane(account, peer, marker, true);
                if marker < 40 {
                    lane.freeze_for_test(GovernanceOpId::from_bytes([marker; 32]));
                }
                lane
            })
            .collect();
        let reduction = reduce_relationship_direction(RelationshipDirectionInput {
            requests: &[],
            event_account: account,
            peer_account: peer,
            lanes: &lanes,
        })
        .unwrap();
        assert!(!reduction.denied());
        assert_eq!(reduction.accepted().len(), 40);
        assert_eq!(reduction.heads().len(), 40);

        for lane in lanes.iter_mut().take(33) {
            *lane = self::lane(account, peer, lane.selector().device_id.as_bytes()[0], true);
        }
        let live = reduce_relationship_direction(RelationshipDirectionInput {
            requests: &[],
            event_account: account,
            peer_account: peer,
            lanes: &lanes,
        })
        .unwrap();
        assert!(
            live.denied(),
            "33 live generations still overflow the bound"
        );
    }

    #[test]
    fn accepted_events_gain_provenance_and_sorted_heads() {
        let account = AccountId::from_bytes([1; 32]);
        let peer = AccountId::from_bytes([2; 32]);
        let lanes = vec![lane(account, peer, 2, true), lane(account, peer, 1, true)];
        let reduction = reduce_relationship_direction(RelationshipDirectionInput {
            requests: &[],
            event_account: account,
            peer_account: peer,
            lanes: &lanes,
        })
        .unwrap();
        assert!(!reduction.denied());
        assert_eq!(reduction.accepted().len(), 2);
        assert_eq!(reduction.heads().len(), 2);
        assert!(reduction.heads().windows(2).all(|pair| {
            (pair[0].device_id, pair[0].device_generation)
                < (pair[1].device_id, pair[1].device_generation)
        }));
        assert!(reduction.accepted().iter().all(|event| {
            event.provenance().event_id == event.event().unsigned.event_id
                && event.provenance().governance_heads.as_slice()
                    == [GovernanceOpId::from_bytes([9; 32])]
        }));
    }

    #[test]
    fn wrong_direction_conflict_and_raw_limit_fail_closed() {
        let account = AccountId::from_bytes([1; 32]);
        let peer = AccountId::from_bytes([2; 32]);
        let wrong = vec![lane(peer, account, 1, true)];
        assert_eq!(
            reduce_relationship_direction(RelationshipDirectionInput {
                requests: &[],
                event_account: account,
                peer_account: peer,
                lanes: &wrong,
            }),
            Err(RelationshipDirectionReduceError::WrongLaneDirection)
        );

        let one = lane(account, peer, 1, true);
        let changed = lane_with_state(account, peer, 1, false, true);
        assert_eq!(
            reduce_relationship_direction(RelationshipDirectionInput {
                requests: &[],
                event_account: account,
                peer_account: peer,
                lanes: &[one, changed],
            }),
            Err(RelationshipDirectionReduceError::DuplicateLaneConflict)
        );

        let too_many: Vec<_> = (0..513)
            .map(|index| lane(account, peer, index as u8, false))
            .collect();
        assert_eq!(
            reduce_relationship_direction(RelationshipDirectionInput {
                requests: &[],
                event_account: account,
                peer_account: peer,
                lanes: &too_many,
            }),
            Err(RelationshipDirectionReduceError::LaneLimit {
                actual: 513,
                limit: 512
            })
        );
    }

    /// REL-22: one device's 33 lanes under made-up incarnations would deny the whole
    /// direction; past the bound only the lanes of held incarnations stay, and the direction
    /// is not denied. Below the bound nothing is dropped, held or not.
    #[test]
    fn past_the_selector_bound_only_held_incarnations_stay() {
        let account = AccountId::from_bytes([1; 32]);
        let peer = AccountId::from_bytes([2; 32]);
        let held_incarnation = hub_core::ids::RelationshipEventId::from_bytes([5; 32]);
        let junk = |marker: u8| {
            let mut event = event(account, peer, DeviceId::from_bytes([7; 32]), marker);
            event.unsigned.id_body.ext.incarnation =
                Some(hub_core::ids::RelationshipEventId::from_bytes([marker; 32]));
            event.unsigned.event_id =
                derive_relationship_event_id(&event.unsigned.id_body).unwrap();
            RelationshipLaneReduction::from_test(
                RelationshipLaneSelector::of(&event),
                vec![event],
                vec![GovernanceOpId::from_bytes([9; 32])],
                1,
                true,
            )
        };
        let held = std::collections::BTreeSet::from([held_incarnation]);

        let mut within: Vec<_> = (1..=32_u8).map(junk).collect();
        retain_held_incarnations_past_selector_bound(&mut within, &held);
        assert_eq!(
            within.len(),
            32,
            "a direction within the bound keeps every lane"
        );

        let mut past: Vec<_> = (1..=33_u8).map(junk).collect();
        assert!(
            reduce_relationship_direction(RelationshipDirectionInput {
                requests: &[],
                event_account: account,
                peer_account: peer,
                lanes: &past,
            })
            .unwrap()
            .denied(),
            "33 unfiltered junk lanes deny the direction"
        );
        retain_held_incarnations_past_selector_bound(&mut past, &held);
        assert_eq!(past.len(), 1);
        assert_eq!(past[0].selector().incarnation, held_incarnation);
        let reduction = reduce_relationship_direction(RelationshipDirectionInput {
            requests: &[],
            event_account: account,
            peer_account: peer,
            lanes: &past,
        })
        .unwrap();
        assert!(!reduction.denied());
        assert_eq!(reduction.heads().len(), 1);
    }

    fn lane(
        account: AccountId,
        peer: AccountId,
        marker: u8,
        accepted: bool,
    ) -> RelationshipLaneReduction {
        lane_with_state(account, peer, marker, accepted, accepted)
    }

    fn lane_with_state(
        account: AccountId,
        peer: AccountId,
        marker: u8,
        accepted: bool,
        selector_evidence_present: bool,
    ) -> RelationshipLaneReduction {
        let device_id = DeviceId::from_bytes([marker; 32]);
        let event = event(account, peer, device_id, marker);
        RelationshipLaneReduction::from_test(
            RelationshipLaneSelector::of(&event),
            accepted.then_some(event).into_iter().collect(),
            vec![GovernanceOpId::from_bytes([9; 32])],
            usize::from(selector_evidence_present),
            selector_evidence_present,
        )
    }

    fn event(
        account: AccountId,
        peer: AccountId,
        device_id: DeviceId,
        marker: u8,
    ) -> SignedRelationshipEvent {
        let selected = RelationshipContactRemoved {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: FriendRequestId::from_bytes([marker; 16]),
            peer_account: peer,
            accepted_event_id: hub_core::ids::RelationshipEventId::from_bytes([199; 32]),
        };
        let id_body = RelationshipEventIdBody {
            ext: hub_core::relationship::RelationshipEventIdExtensions::at(
                hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
                0,
                None,
            ),
            version: WireVersion::new(),
            account_id: account,
            peer_account: peer,
            author_device_id: device_id,
            author_device_generation: 1,
            author_manifest_id: ManifestId::from_bytes([8; 32]),
            lane_seq: 1,
            previous_event_id: None,
            causal_parents: BoundedVec::new(vec![hub_core::ids::RelationshipEventId::from_bytes(
                [199; 32],
            )])
            .unwrap(),
            created_at_ms: u64::from(marker),
            event_kind: RelationshipEventKind::CONTACT_REMOVED,
            event_body: BoundedBytes::new(encode_canonical_body(&selected).unwrap()).unwrap(),
        };
        let event_id = derive_relationship_event_id(&id_body).unwrap();
        SignedRelationshipEvent {
            version: WireVersion::new(),
            unsigned: RelationshipEventUnsigned {
                version: WireVersion::new(),
                event_id,
                id_body,
            },
            device_signature: Ed25519Signature::from_bytes([7; 64]),
        }
    }
}
