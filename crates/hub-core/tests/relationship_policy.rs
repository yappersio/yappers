#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalBody, CanonicalWireError, UnknownPart, decode_canonical_body},
    domains::IdentifierDomain,
    ids::{AccountId, DeviceId, FriendRequestId, OperationId, RelationshipEventId},
    relationship_policy::{
        ContactBlocked, ContactUnblocked, PrivateRelationshipPolicyPayload,
        RelationshipLaneAuthorSelector, RelationshipLaneOverflowWitnessBody,
        RelationshipLaneOverflowWitnessHash, RelationshipLaneOverflowed, RelationshipPolicyError,
        RelationshipRetired, RelationshipSelectorOverflowWitnessBody,
        RelationshipSelectorOverflowWitnessHash, RelationshipSelectorOverflowed, RequestExpired,
        RequestIgnored, derive_relationship_lane_overflow_witness_hash,
        derive_relationship_selector_overflow_witness_hash,
    },
    wire::{PrivateRelationshipPolicyCode, WireVersion},
};

fn account(marker: u8) -> AccountId {
    AccountId::from_bytes([marker; 32])
}

fn retired() -> RelationshipRetired {
    RelationshipRetired {
        version: WireVersion::new(),
        peer_account: account(2),
        ext: Default::default(),
    }
}

#[test]
fn retire_has_one_to_32_sorted_heads_and_no_operation_parents() {
    for count in [1, 2, 32] {
        let value = payload(
            PrivateRelationshipPolicyCode::RETIRE,
            &retired(),
            vec![],
            (1..=count).map(event).collect(),
        );
        let bytes = encode_canonical_body(&value).unwrap();
        assert_eq!(
            decode_canonical_body::<PrivateRelationshipPolicyPayload>(&bytes).unwrap(),
            value
        );
    }
    for (operations, relationships, error) in [
        (
            vec![],
            vec![],
            RelationshipPolicyError::InvalidRetirementParents,
        ),
        (
            vec![operation(1)],
            vec![event(1)],
            RelationshipPolicyError::InvalidRetirementParents,
        ),
        (
            vec![],
            vec![event(2), event(1)],
            RelationshipPolicyError::ParentsNotSortedUnique,
        ),
        (
            vec![],
            vec![event(1), event(1)],
            RelationshipPolicyError::ParentsNotSortedUnique,
        ),
    ] {
        let value = payload(
            PrivateRelationshipPolicyCode::RETIRE,
            &retired(),
            operations,
            relationships,
        );
        assert_eq!(value.validate_shape(), Err(error));
        assert!(encode_canonical_body(&value).is_err());
        assert!(
            decode_canonical_body::<PrivateRelationshipPolicyPayload>(
                &postcard::to_allocvec(&value).unwrap()
            )
            .is_err()
        );
    }
    #[derive(serde::Serialize)]
    struct TooManyParents {
        version: WireVersion,
        policy_kind: PrivateRelationshipPolicyCode,
        operation_parents: Vec<OperationId>,
        relationship_parents: Vec<RelationshipEventId>,
        body: Vec<u8>,
    }
    let oversized = TooManyParents {
        version: WireVersion::new(),
        policy_kind: PrivateRelationshipPolicyCode::RETIRE,
        operation_parents: vec![],
        relationship_parents: (1..=33).map(event).collect(),
        body: encode_canonical_body(&retired()).unwrap(),
    };
    assert!(
        decode_canonical_body::<PrivateRelationshipPolicyPayload>(
            &postcard::to_allocvec(&oversized).unwrap()
        )
        .is_err()
    );
    assert!(BoundedVec::<RelationshipEventId, 32>::new((1..=33).map(event).collect()).is_err());
}

#[test]
fn retirement_rejects_zero_peer_wrong_version_and_oversized_body() {
    let mut body = retired();
    body.peer_account = account(0);
    assert_eq!(
        body.validate_shape(),
        Err(RelationshipPolicyError::ZeroPeerAccount)
    );
    assert!(encode_canonical_body(&body).is_err());
    let mut bytes = vec![1];
    bytes.extend([0; 32]);
    assert!(decode_canonical_body::<RelationshipRetired>(&bytes).is_err());
    let mut bytes = encode_canonical_body(&retired()).unwrap();
    bytes[0] = 2;
    assert!(decode_canonical_body::<RelationshipRetired>(&bytes).is_err());
    assert!(BoundedBytes::<512>::new(vec![0; 513]).is_err());
    assert!(decode_canonical_body::<RelationshipRetired>(&vec![0; 513]).is_err());

    let valid = payload(
        PrivateRelationshipPolicyCode::RETIRE,
        &retired(),
        vec![],
        vec![event(1)],
    );
    for bytes in [vec![1], vec![1, 2, 3], vec![2; 33]] {
        let mut malformed = valid.clone();
        malformed.body = BoundedBytes::new(bytes).unwrap();
        assert_eq!(
            malformed.validate_shape(),
            Err(RelationshipPolicyError::InvalidSelectedBody)
        );
        let error = decode_canonical_body::<PrivateRelationshipPolicyPayload>(
            &postcard::to_allocvec(&malformed).unwrap(),
        )
        .unwrap_err();
        assert!(
            !matches!(error, CanonicalWireError::Unknown(_)),
            "malformed bounded RETIRE bodies must remain hard errors: {error:?}"
        );
    }
}

#[test]
fn future_policy_kind_and_nested_critical_extension_keep_their_unknown_parts() {
    let raw = |value: &PrivateRelationshipPolicyPayload| {
        let mut bytes = postcard::to_allocvec(value).unwrap();
        assert_eq!(bytes.pop(), Some(0)); // Omit this body's empty outer region.
        bytes
    };
    let mut value = payload(
        PrivateRelationshipPolicyCode::RETIRE,
        &retired(),
        vec![],
        vec![event(1)],
    );
    value.policy_kind = postcard::from_bytes(&[99]).unwrap();
    assert_eq!(
        value.validate_shape(),
        Err(RelationshipPolicyError::UnknownPolicyKind(99))
    );
    assert!(matches!(
        decode_canonical_body::<PrivateRelationshipPolicyPayload>(&raw(&value)),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(99)))
    ));
    assert!(matches!(
        encode_canonical_body(&value),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(99)))
    ));
    value.policy_kind = PrivateRelationshipPolicyCode::RETIRE;
    let mut body = encode_canonical_body(&retired()).unwrap();
    body.extend([3, 3, 1, 0xaa]);
    value.body = BoundedBytes::new(body).unwrap();
    assert_eq!(
        value.validate_shape(),
        Err(RelationshipPolicyError::UnknownSelectedBody(
            UnknownPart::CriticalField(3)
        ))
    );
    assert!(matches!(
        decode_canonical_body::<PrivateRelationshipPolicyPayload>(&raw(&value)),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(3)))
    ));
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
        ext: Default::default(),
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
            ext: Default::default(),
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
            ext: Default::default(),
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
            ext: Default::default(),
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
            ext: Default::default(),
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
            ext: Default::default(),
            version: WireVersion::new(),
            event_account: account(1),
            peer_account: account(2),
            device_id: DeviceId::from_bytes([5; 32]),
            device_generation: 1,
            witness_hash: RelationshipLaneOverflowWitnessHash::from_bytes([6; 32]),
        },
        vec![],
        vec![],
    );
    let selectors = payload(
        PrivateRelationshipPolicyCode::SELECTOR_OVERFLOW,
        &RelationshipSelectorOverflowed {
            ext: Default::default(),
            version: WireVersion::new(),
            event_account: account(1),
            peer_account: account(2),
            witness_hash: RelationshipSelectorOverflowWitnessHash::from_bytes([7; 32]),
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
        ext: Default::default(),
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
            ext: Default::default(),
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
    let lane = RelationshipLaneOverflowWitnessBody::from_candidate(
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
        .map(|marker| RelationshipLaneAuthorSelector {
            device_id: DeviceId::from_bytes([marker; 32]),
            device_generation: 1,
        })
        .collect::<Vec<_>>();
    selector_candidates.reverse();
    let selectors = RelationshipSelectorOverflowWitnessBody::from_candidate(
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
    let invalid = RelationshipSelectorOverflowWitnessBody {
        version: WireVersion::new(),
        event_account: account(1),
        peer_account: account(2),
        selectors: BoundedVec::new(
            (1..=33)
                .map(|marker| RelationshipLaneAuthorSelector {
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
