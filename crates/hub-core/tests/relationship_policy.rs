use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{
        CanonicalBodyV2, decode_canonical_body_v2, encode_canonical_body, encode_canonical_body_v2,
    },
    domains::IdentifierDomain,
    ids::{AccountId, DeviceId, FriendRequestId, OperationId, RelationshipEventId},
    relationship_policy::{
        ContactBlockedV2, ContactUnblockedV2, PrivateRelationshipPolicyPayloadV2,
        RelationshipLaneAuthorSelectorV1, RelationshipLaneOverflowWitnessBodyV1,
        RelationshipLaneOverflowWitnessHashV1, RelationshipLaneOverflowedV2,
        RelationshipPolicyError, RelationshipSelectorOverflowWitnessBodyV1,
        RelationshipSelectorOverflowWitnessHashV1, RelationshipSelectorOverflowedV2,
        RequestExpiredV2, RequestIgnoredV2, derive_relationship_lane_overflow_witness_hash,
        derive_relationship_selector_overflow_witness_hash,
    },
    wire::{PrivateRelationshipPolicyKindV2, WireVersionV1, WireVersionV2},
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

fn payload<T: CanonicalBodyV2>(
    kind: PrivateRelationshipPolicyKindV2,
    body: &T,
    operations: Vec<OperationId>,
    relationships: Vec<RelationshipEventId>,
) -> PrivateRelationshipPolicyPayloadV2 {
    PrivateRelationshipPolicyPayloadV2 {
        version: WireVersionV2::new(),
        policy_kind: kind,
        operation_parents: BoundedVec::new(operations).unwrap(),
        relationship_parents: BoundedVec::new(relationships).unwrap(),
        body: BoundedBytes::new(encode_canonical_body_v2(body).unwrap()).unwrap(),
    }
}

#[test]
fn all_six_policy_kinds_round_trip_with_typed_parents() {
    let ignored = payload(
        PrivateRelationshipPolicyKindV2::IGNORE,
        &RequestIgnoredV2 {
            version: WireVersionV2::new(),
            request_id: FriendRequestId::from_bytes([1; 16]),
            peer_account: account(2),
            requested_event_id: event(3),
        },
        vec![],
        vec![event(3)],
    );
    let blocked = payload(
        PrivateRelationshipPolicyKindV2::BLOCK,
        &ContactBlockedV2 {
            version: WireVersionV2::new(),
            peer_account: account(2),
            request_id: None,
        },
        vec![],
        vec![],
    );
    let unblocked = payload(
        PrivateRelationshipPolicyKindV2::UNBLOCK,
        &ContactUnblockedV2 {
            version: WireVersionV2::new(),
            peer_account: account(2),
            blocked_operation_id: operation(4),
        },
        vec![operation(4)],
        vec![],
    );
    let expired = payload(
        PrivateRelationshipPolicyKindV2::EXPIRE,
        &RequestExpiredV2 {
            version: WireVersionV2::new(),
            request_id: FriendRequestId::from_bytes([1; 16]),
            peer_account: account(2),
            requested_event_id: event(3),
            ignored_operation_id: Some(operation(4)),
        },
        vec![operation(4)],
        vec![event(3)],
    );
    let lane = payload(
        PrivateRelationshipPolicyKindV2::LANE_OVERFLOW,
        &RelationshipLaneOverflowedV2 {
            version: WireVersionV2::new(),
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
        PrivateRelationshipPolicyKindV2::SELECTOR_OVERFLOW,
        &RelationshipSelectorOverflowedV2 {
            version: WireVersionV2::new(),
            event_account: account(1),
            peer_account: account(2),
            witness_hash: RelationshipSelectorOverflowWitnessHashV1::from_bytes([7; 32]),
        },
        vec![],
        vec![],
    );

    for value in [ignored, blocked, unblocked, expired, lane, selectors] {
        let encoded = encode_canonical_body_v2(&value).unwrap();
        assert_eq!(
            decode_canonical_body_v2::<PrivateRelationshipPolicyPayloadV2>(&encoded).unwrap(),
            value
        );
    }
}

#[test]
fn policy_rejects_missing_unsorted_and_wrong_typed_evidence() {
    let ignored_body = RequestIgnoredV2 {
        version: WireVersionV2::new(),
        request_id: FriendRequestId::from_bytes([1; 16]),
        peer_account: account(2),
        requested_event_id: event(3),
    };
    let missing = payload(
        PrivateRelationshipPolicyKindV2::IGNORE,
        &ignored_body,
        vec![],
        vec![],
    );
    assert_eq!(
        missing.validate_shape(),
        Err(RelationshipPolicyError::MissingTypedParent)
    );

    let mut unsorted = payload(
        PrivateRelationshipPolicyKindV2::IGNORE,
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
        PrivateRelationshipPolicyKindV2::BLOCK,
        &ignored_body,
        vec![],
        vec![event(3)],
    );
    assert_eq!(
        wrong.validate_shape(),
        Err(RelationshipPolicyError::InvalidSelectedBody)
    );
    wrong.policy_kind = PrivateRelationshipPolicyKindV2::IGNORE;
    assert_eq!(wrong.validate_shape(), Ok(()));
}

#[test]
fn policy_payload_accepts_both_parent_vectors_at_boundary() {
    let value = payload(
        PrivateRelationshipPolicyKindV2::BLOCK,
        &ContactBlockedV2 {
            version: WireVersionV2::new(),
            peer_account: account(2),
            request_id: None,
        },
        (1..=32).map(operation).collect(),
        (1..=32).map(event).collect(),
    );
    let encoded = encode_canonical_body_v2(&value).unwrap();
    assert!(encoded.len() > 512);
    assert!(encoded.len() <= 65_536);
    assert_eq!(
        decode_canonical_body_v2::<PrivateRelationshipPolicyPayloadV2>(&encoded).unwrap(),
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
        version: WireVersionV1::new(),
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
