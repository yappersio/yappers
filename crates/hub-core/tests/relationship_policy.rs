use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalBody, decode_canonical_body, encode_canonical_body},
    domains::IdentifierDomain,
    ids::{AccountId, DeviceId, FriendRequestId, OperationId, RelationshipEventId},
    relationship_policy::{
        ContactBlocked, ContactUnblocked, PrivateRelationshipPolicyPayload,
        RelationshipLaneAuthorSelectorV1, RelationshipLaneOverflowWitnessBodyV1,
        RelationshipLaneOverflowWitnessHashV1, RelationshipLaneOverflowed, RelationshipPolicyError,
        RelationshipSelectorOverflowWitnessBodyV1, RelationshipSelectorOverflowWitnessHashV1,
        RelationshipSelectorOverflowed, RequestExpired, RequestIgnored,
        derive_relationship_lane_overflow_witness_hash,
        derive_relationship_selector_overflow_witness_hash,
    },
    wire::{PrivateRelationshipPolicyCode, WireVersion},
};

fn account(marker: u8) -> AccountId {
    AccountId::from_bytes([marker; 32])
}

fn operation(marker: u8) -> OperationId {
    OperationId::from_bytes([marker; 32])
}

fn event(marker: u8) -> RelationshipEventId {
    RelationshipEventId::from_bytes([marker; 32])
}

fn payload<T: CanonicalBody>(
    kind: PrivateRelationshipPolicyCode,
    body: &T,
    operations: Vec<OperationId>,
    relationships: Vec<RelationshipEventId>,
) -> PrivateRelationshipPolicyPayload {
    PrivateRelationshipPolicyPayload {
        version: WireVersion::new(),
        policy_kind: kind,
        operation_parents: BoundedVec::new(operations).unwrap(),
        relationship_parents: BoundedVec::new(relationships).unwrap(),
        body: BoundedBytes::new(encode_canonical_body(body).unwrap()).unwrap(),
    }
}

#[test]
fn all_six_policy_kinds_round_trip_with_typed_parents() {
    let ignored = payload(
        PrivateRelationshipPolicyCode::IGNORE,
        &RequestIgnored {
            version: WireVersion::new(),
            request_id: FriendRequestId::from_bytes([1; 16]),
            peer_account: account(2),
            requested_event_id: event(3),
        },
        vec![],
        vec![event(3)],
    );
    let blocked = payload(
        PrivateRelationshipPolicyCode::BLOCK,
        &ContactBlocked {
            version: WireVersion::new(),
            peer_account: account(2),
            request_id: None,
        },
        vec![],
        vec![],
    );
    let unblocked = payload(
        PrivateRelationshipPolicyCode::UNBLOCK,
        &ContactUnblocked {
            version: WireVersion::new(),
            peer_account: account(2),
            blocked_operation_id: operation(4),
        },
        vec![operation(4)],
        vec![],
    );
    let expired = payload(
        PrivateRelationshipPolicyCode::EXPIRE,
        &RequestExpired {
            version: WireVersion::new(),
            request_id: FriendRequestId::from_bytes([1; 16]),
            peer_account: account(2),
            requested_event_id: event(3),
            ignored_operation_id: Some(operation(4)),
        },
        vec![operation(4)],
        vec![event(3)],
    );
    let lane = payload(
        PrivateRelationshipPolicyCode::LANE_OVERFLOW,
        &RelationshipLaneOverflowed {
            version: WireVersion::new(),
            event_account: account(1),
            peer_account: account(2),
            device_id: DeviceId::from_bytes([5; 32]),
            device_generation: 1,
            witness_hash: RelationshipLaneOverflowWitnessHashV1::from_bytes([6; 32]),
        },
        vec![],
        vec![],
    );
    let selectors = payload(
        PrivateRelationshipPolicyCode::SELECTOR_OVERFLOW,
        &RelationshipSelectorOverflowed {
            version: WireVersion::new(),
            event_account: account(1),
            peer_account: account(2),
            witness_hash: RelationshipSelectorOverflowWitnessHashV1::from_bytes([7; 32]),
        },
        vec![],
        vec![],
    );

    for value in [ignored, blocked, unblocked, expired, lane, selectors] {
        let encoded = encode_canonical_body(&value).unwrap();
        assert_eq!(
            decode_canonical_body::<PrivateRelationshipPolicyPayload>(&encoded).unwrap(),
            value
        );
    }
}

#[test]
fn policy_rejects_missing_unsorted_and_wrong_typed_evidence() {
    let ignored_body = RequestIgnored {
        version: WireVersion::new(),
        request_id: FriendRequestId::from_bytes([1; 16]),
        peer_account: account(2),
        requested_event_id: event(3),
    };
    let missing = payload(
        PrivateRelationshipPolicyCode::IGNORE,
        &ignored_body,
        vec![],
        vec![],
    );
    assert_eq!(
        missing.validate_shape(),
        Err(RelationshipPolicyError::MissingTypedParent)
    );

    let mut unsorted = payload(
        PrivateRelationshipPolicyCode::IGNORE,
        &ignored_body,
        vec![],
        vec![event(3)],
    );
    unsorted.relationship_parents = BoundedVec::new(vec![event(3), event(2)]).unwrap();
    assert_eq!(
        unsorted.validate_shape(),
        Err(RelationshipPolicyError::ParentsNotSortedUnique)
    );

    let mut wrong = payload(
        PrivateRelationshipPolicyCode::BLOCK,
        &ignored_body,
        vec![],
        vec![event(3)],
    );
    assert_eq!(
        wrong.validate_shape(),
        Err(RelationshipPolicyError::InvalidSelectedBody)
    );
    wrong.policy_kind = PrivateRelationshipPolicyCode::IGNORE;
    assert_eq!(wrong.validate_shape(), Ok(()));
}

#[test]
fn policy_payload_accepts_both_parent_vectors_at_boundary() {
    let value = payload(
        PrivateRelationshipPolicyCode::BLOCK,
        &ContactBlocked {
            version: WireVersion::new(),
            peer_account: account(2),
            request_id: None,
        },
        (1..=32).map(operation).collect(),
        (1..=32).map(event).collect(),
    );
    let encoded = encode_canonical_body(&value).unwrap();
    assert!(encoded.len() > 512);
    assert!(encoded.len() <= 65_536);
    assert_eq!(
        decode_canonical_body::<PrivateRelationshipPolicyPayload>(&encoded).unwrap(),
        value
    );
}

#[test]
fn overflow_witnesses_require_exact_deterministic_sets() {
    let mut lane_candidates = (1..=70).map(event).collect::<Vec<_>>();
    lane_candidates.reverse();
    let lane = RelationshipLaneOverflowWitnessBodyV1::from_candidate(
        account(1),
        account(2),
        DeviceId::from_bytes([3; 32]),
        4,
        &lane_candidates,
    )
    .unwrap();
    assert_eq!(
        lane.event_ids.as_slice(),
        &(1..=65).map(event).collect::<Vec<_>>()
    );
    lane.validate_candidate(&lane_candidates).unwrap();
    let lane_hash = derive_relationship_lane_overflow_witness_hash(&lane).unwrap();
    assert!(!lane_hash.is_zero());
    assert_eq!(
        lane_hash.as_bytes(),
        &blake3::derive_key(
            IdentifierDomain::RelationshipLaneOverflowWitness.as_str(),
            &encode_canonical_body(&lane).unwrap(),
        )
    );

    let mut selector_candidates = (1..=40)
        .map(|marker| RelationshipLaneAuthorSelectorV1 {
            device_id: DeviceId::from_bytes([marker; 32]),
            device_generation: 1,
        })
        .collect::<Vec<_>>();
    selector_candidates.reverse();
    let selectors = RelationshipSelectorOverflowWitnessBodyV1::from_candidate(
        account(1),
        account(2),
        &selector_candidates,
    )
    .unwrap();
    selectors.validate_candidate(&selector_candidates).unwrap();
    assert!(
        !derive_relationship_selector_overflow_witness_hash(&selectors)
            .unwrap()
            .is_zero()
    );

    let mut short = lane.clone();
    short.event_ids = BoundedVec::new((1..=64).map(event).collect()).unwrap();
    assert_eq!(
        short.validate_shape(),
        Err(RelationshipPolicyError::InvalidLaneWitnessSet)
    );
    let mut not_smallest = lane.clone();
    not_smallest.event_ids = BoundedVec::new((2..=66).map(event).collect()).unwrap();
    assert_eq!(
        not_smallest.validate_candidate(&lane_candidates),
        Err(RelationshipPolicyError::WitnessNotSmallestCandidateSet)
    );
    let invalid = RelationshipSelectorOverflowWitnessBodyV1 {
        version: WireVersion::new(),
        event_account: account(1),
        peer_account: account(2),
        selectors: BoundedVec::new(
            (1..=33)
                .map(|marker| RelationshipLaneAuthorSelectorV1 {
                    device_id: DeviceId::from_bytes([marker; 32]),
                    device_generation: u32::from(marker != 1),
                })
                .collect(),
        )
        .unwrap(),
    };
    assert_eq!(
        invalid.validate_shape(),
        Err(RelationshipPolicyError::InvalidSelectorWitnessSet)
    );
}
