#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalBody, CanonicalWireError, UnknownPart, decode_canonical_body},
    ids::{AccountId, DeviceId, FriendRequestId, GovernanceOpId, ManifestId, RelationshipEventId},
    limits::{RELATIONSHIP_LANE_PROOF_BYTES, RELATIONSHIP_LANE_PROOF_CARRIER_BYTES},
    relationship::{
        RelationshipContactAccepted, RelationshipContactRemoved, RelationshipEventIdBody,
        RelationshipEventIdExtensions, RelationshipEventUnsigned, RelationshipLaneClosed,
        RelationshipLaneEvents, RelationshipLaneProof, SignedRelationshipEvent,
        derive_relationship_event_id,
    },
    relationship_proof::RelationshipLaneProofCarrier,
    relationship_smt::{
        FrozenRelationshipLaneProof, RelationshipLaneFreezeOpening, RelationshipLaneFreezeOpenings,
        RelationshipLaneHead, RelationshipLaneMap, derive_relationship_lane_map_key,
    },
    wire::{Ed25519Signature, RelationshipEventKind, RelationshipLaneProofKind, WireVersion},
};

fn account(marker: u8) -> AccountId {
    AccountId::from_bytes([marker; 32])
}

fn event() -> SignedRelationshipEvent {
    let selected = RelationshipContactRemoved {
        ext: Default::default(),
        version: WireVersion::new(),
        request_id: FriendRequestId::from_bytes([3; 16]),
        peer_account: account(2),
        accepted_event_id: hub_core::ids::RelationshipEventId::from_bytes([99; 32]),
    };
    let id_body = RelationshipEventIdBody {
        ext: hub_core::relationship::RelationshipEventIdExtensions::at(
            hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
            0,
            None,
        ),
        version: WireVersion::new(),
        account_id: account(1),
        peer_account: account(2),
        author_device_id: DeviceId::from_bytes([4; 32]),
        author_device_generation: 1,
        author_manifest_id: ManifestId::from_bytes([5; 32]),
        lane_seq: 1,
        previous_event_id: None,
        causal_parents: BoundedVec::new(vec![hub_core::ids::RelationshipEventId::from_bytes(
            [99; 32],
        )])
        .unwrap(),
        created_at_ms: 1_700_000_000_000,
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
        device_signature: Ed25519Signature::from_bytes([6; 64]),
    }
}

fn active_proof() -> RelationshipLaneProof {
    let event = event();
    RelationshipLaneProof {
        version: WireVersion::new(),
        target_event_id: event.unsigned.event_id,
        events: RelationshipLaneEvents::new(vec![event]).unwrap(),
    }
}

/// ADR 0065: the largest proof is an epoch past the first: the previous epoch's closing event
/// as its anchor, then 63 events (the 64th slot is the epoch's own closing event, which a
/// proof never targets).
fn largest_shape_valid_active_proof() -> RelationshipLaneProof {
    let requested_event_id = RelationshipEventId::from_bytes([1; 32]);
    let causal_parents = (1..=32)
        .map(|marker| RelationshipEventId::from_bytes([marker; 32]))
        .collect::<Vec<_>>();
    let sign = |id_body: RelationshipEventIdBody| {
        let event_id = derive_relationship_event_id(&id_body).unwrap();
        SignedRelationshipEvent {
            version: WireVersion::new(),
            unsigned: RelationshipEventUnsigned {
                version: WireVersion::new(),
                event_id,
                id_body,
            },
            device_signature: Ed25519Signature::from_bytes([6; 64]),
        }
    };
    let anchor = sign(RelationshipEventIdBody {
        ext: hub_core::relationship::RelationshipEventIdExtensions::at(
            hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
            0,
            None,
        ),
        version: WireVersion::new(),
        account_id: account(1),
        peer_account: account(2),
        author_device_id: DeviceId::from_bytes([4; 32]),
        author_device_generation: u32::MAX,
        author_manifest_id: ManifestId::from_bytes([5; 32]),
        lane_seq: 64,
        previous_event_id: Some(RelationshipEventId::from_bytes([200; 32])),
        causal_parents: BoundedVec::new(causal_parents.clone()).unwrap(),
        created_at_ms: u64::MAX,
        event_kind: RelationshipEventKind::LANE_CLOSED,
        event_body: BoundedBytes::new(
            encode_canonical_body(&RelationshipLaneClosed {
                version: WireVersion::new(),
                peer_account: account(2),
                ext: Default::default(),
            })
            .unwrap(),
        )
        .unwrap(),
    });
    let anchor_id = anchor.unsigned.event_id;
    let mut events = vec![anchor];
    let mut previous_event_id = None;

    for lane_seq in 1..=63 {
        let selected = RelationshipContactAccepted {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: FriendRequestId::from_bytes([3; 16]),
            peer_account: account(2),
            requested_event_id,
        };
        let mut parents = causal_parents.clone();
        if lane_seq == 1 {
            parents[31] = anchor_id;
            parents.sort_unstable();
        }
        let id_body = RelationshipEventIdBody {
            ext: RelationshipEventIdExtensions::at(
                hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
                1,
                (lane_seq == 1).then_some(anchor_id),
            ),
            version: WireVersion::new(),
            account_id: account(1),
            peer_account: account(2),
            author_device_id: DeviceId::from_bytes([4; 32]),
            author_device_generation: u32::MAX,
            author_manifest_id: ManifestId::from_bytes([5; 32]),
            lane_seq,
            previous_event_id,
            causal_parents: BoundedVec::new(parents).unwrap(),
            created_at_ms: u64::MAX,
            event_kind: RelationshipEventKind::CONTACT_ACCEPTED,
            event_body: BoundedBytes::new(encode_canonical_body(&selected).unwrap()).unwrap(),
        };
        let event = sign(id_body);
        previous_event_id = Some(event.unsigned.event_id);
        events.push(event);
    }

    RelationshipLaneProof {
        version: WireVersion::new(),
        target_event_id: events.last().unwrap().unsigned.event_id,
        events: RelationshipLaneEvents::new(events).unwrap(),
    }
}

fn frozen_proof() -> FrozenRelationshipLaneProof {
    let active = active_proof();
    let event = &active.events.as_slice()[0];
    let head = RelationshipLaneHead {
        version: WireVersion::new(),
        account_id: event.unsigned.id_body.account_id,
        device_id: event.unsigned.id_body.author_device_id,
        device_generation: event.unsigned.id_body.author_device_generation,
        incarnation: hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
        peer_account: event.unsigned.id_body.peer_account,
        lane_seq: event.unsigned.id_body.lane_seq,
        event_id: event.unsigned.event_id,
    };
    let map = RelationshipLaneMap::from_heads(std::slice::from_ref(&head)).unwrap();
    let map_key = derive_relationship_lane_map_key(&head.key_body()).unwrap();
    FrozenRelationshipLaneProof {
        version: WireVersion::new(),
        target_event_id: active.target_event_id,
        events: active.events,
        freeze_openings: RelationshipLaneFreezeOpenings::new(vec![RelationshipLaneFreezeOpening {
            version: WireVersion::new(),
            revoke_governance_op_id: GovernanceOpId::from_bytes([7; 32]),
            map_key,
            lane_head: head,
            proof: map.opening(map_key).unwrap(),
        }])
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
    invalid.active.as_mut().unwrap().events = RelationshipLaneEvents::new(Vec::new()).unwrap();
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
    let unknown = RelationshipLaneProofKind::from_code(3).unwrap();
    assert!(!unknown.is_known());
    assert_eq!(unknown.code(), 3);
}

/// WF-5: a proof kind a later build adds is unknown, never malformed.
#[test]
fn an_unknown_proof_kind_is_unknown_not_malformed() {
    let unknown = RelationshipLaneProofKind::from_code(3).unwrap();
    let carrier = RelationshipLaneProofCarrier {
        version: WireVersion::new(),
        proof_kind: unknown,
        active: Some(active_proof()),
        frozen: None,
    };
    assert!(matches!(
        encode_canonical_body(&carrier),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(3)))
    ));

    let mut bytes =
        encode_canonical_body(&RelationshipLaneProofCarrier::active(active_proof())).unwrap();
    assert_eq!(bytes[1], 1);
    bytes[1] = 3;
    assert!(matches!(
        decode_canonical_body::<RelationshipLaneProofCarrier>(&bytes),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(3)))
    ));
}

#[test]
fn largest_shape_valid_active_proof_stays_bounded_by_nested_cap() {
    let proof = largest_shape_valid_active_proof();
    let nested = encode_canonical_body(&proof).unwrap();

    assert_eq!(nested.len(), 91_054);
    assert!(nested.len() <= RELATIONSHIP_LANE_PROOF_BYTES);
    assert_eq!(proof.events.len(), 64);
    assert!(encode_canonical_body(&RelationshipLaneProofCarrier::active(proof)).is_ok());
}
