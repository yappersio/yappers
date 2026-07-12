use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalBody, CanonicalWireError, decode_canonical_body, encode_canonical_body},
    ids::{AccountId, DeviceId, FriendRequestId, GovernanceOpId, ManifestId, RelationshipEventId},
    limits::{RELATIONSHIP_LANE_PROOF_BYTES, RELATIONSHIP_LANE_PROOF_CARRIER_BYTES},
    relationship::{
        RelationshipContactAcceptedV1, RelationshipContactRequestedV1, RelationshipEventIdBodyV1,
        RelationshipEventUnsignedV1, RelationshipLaneEventsV1, RelationshipLaneProofV1,
        SignedRelationshipEventV1, derive_relationship_event_id,
    },
    relationship_proof::RelationshipLaneProofCarrier,
    relationship_smt::{
        FrozenRelationshipLaneProofV1, RelationshipLaneFreezeOpeningV1,
        RelationshipLaneFreezeOpeningsV1, RelationshipLaneHeadV1, RelationshipLaneMapV1,
        derive_relationship_lane_map_key,
    },
    wire::{Ed25519SignatureV1, RelationshipEventKindV1, RelationshipLaneProofKind, WireVersion},
};

fn account(marker: u8) -> AccountId {
    AccountId::from_bytes([marker; 32])
}

fn event() -> SignedRelationshipEventV1 {
    let selected = RelationshipContactRequestedV1 {
        version: WireVersion::new(),
        request_id: FriendRequestId::from_bytes([3; 16]),
        peer_account: account(2),
    };
    let id_body = RelationshipEventIdBodyV1 {
        version: WireVersion::new(),
        account_id: account(1),
        peer_account: account(2),
        author_device_id: DeviceId::from_bytes([4; 32]),
        author_device_generation: 1,
        author_manifest_id: ManifestId::from_bytes([5; 32]),
        lane_seq: 1,
        previous_event_id: None,
        causal_parents: BoundedVec::new(Vec::new()).unwrap(),
        created_at_ms: 1_700_000_000_000,
        event_kind: RelationshipEventKindV1::CONTACT_REQUESTED,
        event_body: BoundedBytes::new(encode_canonical_body(&selected).unwrap()).unwrap(),
    };
    let event_id = derive_relationship_event_id(&id_body).unwrap();
    SignedRelationshipEventV1 {
        version: WireVersion::new(),
        unsigned: RelationshipEventUnsignedV1 {
            version: WireVersion::new(),
            event_id,
            id_body,
        },
        device_signature: Ed25519SignatureV1::from_bytes([6; 64]),
    }
}

fn active_proof() -> RelationshipLaneProofV1 {
    let event = event();
    RelationshipLaneProofV1 {
        version: WireVersion::new(),
        target_event_id: event.unsigned.event_id,
        events: RelationshipLaneEventsV1::new(vec![event]).unwrap(),
    }
}

fn largest_shape_valid_active_proof() -> RelationshipLaneProofV1 {
    let requested_event_id = RelationshipEventId::from_bytes([1; 32]);
    let causal_parents = (1..=32)
        .map(|marker| RelationshipEventId::from_bytes([marker; 32]))
        .collect::<Vec<_>>();
    let mut events = Vec::with_capacity(64);
    let mut previous_event_id = None;

    for lane_seq in 1..=64 {
        let selected = RelationshipContactAcceptedV1 {
            version: WireVersion::new(),
            request_id: FriendRequestId::from_bytes([3; 16]),
            peer_account: account(2),
            requested_event_id,
        };
        let id_body = RelationshipEventIdBodyV1 {
            version: WireVersion::new(),
            account_id: account(1),
            peer_account: account(2),
            author_device_id: DeviceId::from_bytes([4; 32]),
            author_device_generation: u32::MAX,
            author_manifest_id: ManifestId::from_bytes([5; 32]),
            lane_seq,
            previous_event_id,
            causal_parents: BoundedVec::new(causal_parents.clone()).unwrap(),
            created_at_ms: u64::MAX,
            event_kind: RelationshipEventKindV1::CONTACT_ACCEPTED,
            event_body: BoundedBytes::new(encode_canonical_body(&selected).unwrap()).unwrap(),
        };
        let event_id = derive_relationship_event_id(&id_body).unwrap();
        events.push(SignedRelationshipEventV1 {
            version: WireVersion::new(),
            unsigned: RelationshipEventUnsignedV1 {
                version: WireVersion::new(),
                event_id,
                id_body,
            },
            device_signature: Ed25519SignatureV1::from_bytes([6; 64]),
        });
        previous_event_id = Some(event_id);
    }

    RelationshipLaneProofV1 {
        version: WireVersion::new(),
        target_event_id: events.last().unwrap().unsigned.event_id,
        events: RelationshipLaneEventsV1::new(events).unwrap(),
    }
}

fn frozen_proof() -> FrozenRelationshipLaneProofV1 {
    let active = active_proof();
    let event = &active.events.as_slice()[0];
    let head = RelationshipLaneHeadV1 {
        version: WireVersion::new(),
        account_id: event.unsigned.id_body.account_id,
        device_id: event.unsigned.id_body.author_device_id,
        device_generation: event.unsigned.id_body.author_device_generation,
        peer_account: event.unsigned.id_body.peer_account,
        lane_seq: event.unsigned.id_body.lane_seq,
        event_id: event.unsigned.event_id,
    };
    let map = RelationshipLaneMapV1::from_heads(std::slice::from_ref(&head)).unwrap();
    let map_key = derive_relationship_lane_map_key(&head.key_body()).unwrap();
    FrozenRelationshipLaneProofV1 {
        version: WireVersion::new(),
        target_event_id: active.target_event_id,
        events: active.events,
        freeze_openings: RelationshipLaneFreezeOpeningsV1::new(vec![
            RelationshipLaneFreezeOpeningV1 {
                version: WireVersion::new(),
                revoke_governance_op_id: GovernanceOpId::from_bytes([7; 32]),
                map_key,
                lane_head: head,
                proof: map.opening(map_key).unwrap(),
            },
        ])
        .unwrap(),
    }
}

#[test]
fn active_and_frozen_carriers_round_trip_and_expose_target() {
    let active = RelationshipLaneProofCarrier::active(active_proof());
    let frozen = RelationshipLaneProofCarrier::frozen(frozen_proof());

    for carrier in [active, frozen] {
        let target = carrier.target_event_id().unwrap();
        let encoded = encode_canonical_body(&carrier).unwrap();
        assert!(encoded.len() <= RELATIONSHIP_LANE_PROOF_CARRIER_BYTES);
        let decoded = decode_canonical_body::<RelationshipLaneProofCarrier>(&encoded).unwrap();
        assert_eq!(decoded, carrier);
        assert_eq!(decoded.target_event_id().unwrap(), target);
    }
}

#[test]
fn malformed_kind_and_option_pairings_fail_closed() {
    let active = active_proof();
    let frozen = frozen_proof();
    let malformed = [
        RelationshipLaneProofCarrier {
            version: WireVersion::new(),
            proof_kind: RelationshipLaneProofKind::ACTIVE,
            active: None,
            frozen: None,
        },
        RelationshipLaneProofCarrier {
            version: WireVersion::new(),
            proof_kind: RelationshipLaneProofKind::ACTIVE,
            active: Some(active.clone()),
            frozen: Some(frozen.clone()),
        },
        RelationshipLaneProofCarrier {
            version: WireVersion::new(),
            proof_kind: RelationshipLaneProofKind::FROZEN,
            active: Some(active),
            frozen: None,
        },
        RelationshipLaneProofCarrier {
            version: WireVersion::new(),
            proof_kind: RelationshipLaneProofKind::FROZEN,
            active: None,
            frozen: None,
        },
    ];

    for carrier in malformed {
        assert!(carrier.target_event_id().is_err());
        assert!(encode_canonical_body(&carrier).is_err());
    }
}

#[test]
fn nested_shape_and_oversized_body_fail_closed() {
    let mut invalid = RelationshipLaneProofCarrier::active(active_proof());
    invalid.active.as_mut().unwrap().events = RelationshipLaneEventsV1::new(Vec::new()).unwrap();
    assert!(encode_canonical_body(&invalid).is_err());

    let oversized = vec![0; RelationshipLaneProofCarrier::MAX_BODY_BYTES + 1];
    assert!(matches!(
        decode_canonical_body::<RelationshipLaneProofCarrier>(&oversized),
        Err(CanonicalWireError::BodyTooLarge {
            actual,
            max: RELATIONSHIP_LANE_PROOF_CARRIER_BYTES,
            ..
        }) if actual == RELATIONSHIP_LANE_PROOF_CARRIER_BYTES + 1
    ));
    assert_eq!(RelationshipLaneProofKind::ACTIVE.code(), 1);
    assert_eq!(RelationshipLaneProofKind::FROZEN.code(), 2);
    assert!(RelationshipLaneProofKind::from_code(3).is_err());
}

#[test]
fn largest_shape_valid_active_proof_stays_bounded_by_nested_cap() {
    let proof = largest_shape_valid_active_proof();
    let nested = encode_canonical_body(&proof).unwrap();

    assert_eq!(nested.len(), 88_578);
    assert!(nested.len() <= RELATIONSHIP_LANE_PROOF_BYTES);
    assert_eq!(proof.events.len(), 64);
    assert!(encode_canonical_body(&RelationshipLaneProofCarrier::active(proof)).is_ok());
}
