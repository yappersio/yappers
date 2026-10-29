use std::collections::BTreeMap;

use hub_core::{
    bounded::BoundedVec,
    ids::AccountId,
    limits::RELATIONSHIP_SELECTOR_OVERFLOW_SELECTORS,
    relationship::SignedRelationshipEvent,
    relationship_policy::{
        RelationshipLaneAuthorSelector, RelationshipPolicyError,
        RelationshipSelectorOverflowWitnessBody,
    },
    relationship_store::RelationshipSelectorQuarantine,
    view::{RelationshipEventProvenance, TrustedRelationshipLaneHead},
    wire::WireVersion,
};

use crate::relationship_lane::{RelationshipLaneReduction, RelationshipLaneSelector};

pub const MAX_RELATIONSHIP_DIRECTION_CANDIDATE_LANES: usize = 512;

#[derive(Clone)]
pub struct RelationshipDirectionInput<'a> {
    pub event_account: AccountId,
    pub peer_account: AccountId,
    pub lanes: &'a [RelationshipLaneReduction],
    /// Revalidated RequestPlain nodes; they consume no lane position or slot.
    pub requests: &'a [crate::relationship_lane::RelationshipRequestReduction],
    pub quarantine: RelationshipDirectionQuarantine,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RelationshipDirectionQuarantine {
    witness: Option<RelationshipSelectorOverflowWitnessBody>,
    persisted_denial: Option<(AccountId, AccountId)>,
}

impl RelationshipDirectionQuarantine {
    #[must_use]
    pub fn from_overflow_reduction(reduction: &RelationshipDirectionReduction) -> Option<Self> {
        reduction
            .selector_overflow_witness()
            .cloned()
            .map(|witness| Self {
                witness: Some(witness),
                persisted_denial: None,
            })
    }

    /// Restores a denial-only token from authenticated durable evidence.
    ///
    /// # Safety
    /// Caller must prove the witness came from the exclusive local store and
    /// passed its complete startup/transaction audit. Network or
    /// caller-constructed values violate the authority boundary.
    pub unsafe fn restore_trusted_persisted(
        witness: RelationshipSelectorOverflowWitnessBody,
    ) -> Result<Self, RelationshipPolicyError> {
        witness.validate_shape()?;
        Ok(Self {
            witness: Some(witness),
            persisted_denial: None,
        })
    }

    /// Restores denial from a canonical durable-store row.
    ///
    /// # Safety
    /// Caller must prove the row was loaded through the exclusive relationship
    /// repository after key/value, reservation, usage, and frontier audit.
    pub unsafe fn restore_trusted_store_record(
        record: &RelationshipSelectorQuarantine,
    ) -> Result<Self, RelationshipPolicyError> {
        record
            .validate_shape()
            .map_err(|_| RelationshipPolicyError::InvalidSelectorWitnessSet)?;
        Ok(Self {
            witness: None,
            persisted_denial: Some((record.event_account, record.peer_account)),
        })
    }

    #[must_use]
    pub fn witness(&self) -> Option<&RelationshipSelectorOverflowWitnessBody> {
        self.witness.as_ref()
    }

    fn denies(
        &self,
        event_account: AccountId,
        peer_account: AccountId,
    ) -> Result<bool, RelationshipDirectionReduceError> {
        match (self.witness.as_ref(), self.persisted_denial) {
            (None, None) => Ok(false),
            (None, Some(pair)) if pair == (event_account, peer_account) => Ok(true),
            (None, Some(_)) => Err(RelationshipDirectionReduceError::QuarantineDirectionMismatch),
            (Some(witness), _)
                if (witness.event_account, witness.peer_account)
                    == (event_account, peer_account) =>
            {
                Ok(true)
            }
            (Some(_), _) => Err(RelationshipDirectionReduceError::QuarantineDirectionMismatch),
        }
    }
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
    selector_overflow_witness: Option<RelationshipSelectorOverflowWitnessBody>,
    denied: bool,
}

#[cfg(test)]
impl RelationshipDirectionReduction {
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
            selector_overflow_witness: None,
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
    pub fn selector_overflow_witness(&self) -> Option<&RelationshipSelectorOverflowWitnessBody> {
        self.selector_overflow_witness.as_ref()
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
    #[error("relationship direction quarantine belongs to another account pair direction")]
    QuarantineDirectionMismatch,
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

    let verified_selectors: Vec<_> = lanes
        .iter()
        .filter(|(_, lane)| lane.selector_evidence_present())
        .map(|(selector, _)| RelationshipLaneAuthorSelector {
            device_id: selector.device_id,
            device_generation: selector.device_generation,
        })
        .collect();
    if verified_selectors.len() >= RELATIONSHIP_SELECTOR_OVERFLOW_SELECTORS {
        let witness = RelationshipSelectorOverflowWitnessBody::from_candidate(
            input.event_account,
            input.peer_account,
            &verified_selectors,
        )
        .map_err(|_| RelationshipDirectionReduceError::InvalidProvenance)?;
        return Ok(RelationshipDirectionReduction {
            event_account: input.event_account,
            peer_account: input.peer_account,
            accepted: Vec::new(),
            accepted_requests: Vec::new(),
            historical_requests: Vec::new(),
            heads: Vec::new(),
            selector_overflow_witness: Some(witness),
            denied: true,
        });
    }

    if input
        .quarantine
        .denies(input.event_account, input.peer_account)?
    {
        return Ok(RelationshipDirectionReduction {
            event_account: input.event_account,
            peer_account: input.peer_account,
            accepted: Vec::new(),
            accepted_requests: Vec::new(),
            historical_requests: Vec::new(),
            heads: Vec::new(),
            selector_overflow_witness: None,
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
        let selector = RelationshipLaneSelector {
            event_account: node.event_account,
            peer_account: node.peer_account,
            device_id: node.author_device_id,
            device_generation: node.author_device_generation,
        };
        if lanes.get(&selector).is_some_and(|lane| lane.overflow_witness().is_some()
            || lane.rejected().iter().any(|event| event.reason == crate::relationship_lane::RelationshipLaneRejectionReason::LaneOverflowQuarantine)) {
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
                lane_seq: head_event.unsigned.id_body.lane_seq,
                event_id: head_id,
            };
            head.validate_shape()
                .map_err(|_| RelationshipDirectionReduceError::InvalidProvenance)?;
            heads.push(head);
        }
    }
    accepted.sort_by_key(|item| item.event.unsigned.event_id);
    heads.sort_by_key(|head| {
        (
            head.event_account,
            head.peer_account,
            head.device_id,
            head.device_generation,
        )
    });

    Ok(RelationshipDirectionReduction {
        event_account: input.event_account,
        peer_account: input.peer_account,
        accepted,
        accepted_requests: accepted_requests.into_values().collect(),
        historical_requests: historical_requests.into_values().collect(),
        heads,
        selector_overflow_witness: None,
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
    fn selector_overflow_and_quarantine_never_select_a_subset() {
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
            quarantine: RelationshipDirectionQuarantine::default(),
        })
        .unwrap();
        let mut reversed = lanes;
        reversed.reverse();
        let reverse_order = reduce_relationship_direction(RelationshipDirectionInput {
            requests: &[],
            event_account: account,
            peer_account: peer,
            lanes: &reversed,
            quarantine: RelationshipDirectionQuarantine::default(),
        })
        .unwrap();
        assert_eq!(forward, reverse_order);
        assert!(forward.denied());
        assert!(forward.accepted().is_empty());
        assert_eq!(
            forward.selector_overflow_witness().unwrap().selectors.len(),
            33
        );

        let quarantine = RelationshipDirectionQuarantine::from_overflow_reduction(&forward)
            .expect("overflow reduction creates quarantine token");
        // SAFETY: test models a row authenticated by the durable store.
        let restored = unsafe {
            RelationshipDirectionQuarantine::restore_trusted_persisted(
                quarantine.witness().unwrap().clone(),
            )
        }
        .unwrap();
        assert_eq!(restored, quarantine);
        let allowed = vec![lane(account, peer, 1, true)];
        let quarantined = reduce_relationship_direction(RelationshipDirectionInput {
            requests: &[],
            event_account: account,
            peer_account: peer,
            lanes: &allowed,
            quarantine: quarantine.clone(),
        })
        .unwrap();
        assert!(quarantined.denied());
        assert!(quarantined.heads().is_empty());
        assert_eq!(
            reduce_relationship_direction(RelationshipDirectionInput {
                requests: &[],
                event_account: peer,
                peer_account: account,
                lanes: &[],
                quarantine,
            }),
            Err(RelationshipDirectionReduceError::QuarantineDirectionMismatch)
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
            quarantine: RelationshipDirectionQuarantine::default(),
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
                quarantine: RelationshipDirectionQuarantine::default(),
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
                quarantine: RelationshipDirectionQuarantine::default(),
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
                quarantine: RelationshipDirectionQuarantine::default(),
            }),
            Err(RelationshipDirectionReduceError::LaneLimit {
                actual: 513,
                limit: 512
            })
        );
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
            RelationshipLaneSelector {
                event_account: account,
                peer_account: peer,
                device_id,
                device_generation: 1,
            },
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
            ext: Default::default(),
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
