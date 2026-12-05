#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::decode_canonical_body,
    ids::{AccountId, DeviceId, FriendRequestId, GovernanceOpId, ManifestId, RelationshipEventId},
    limits::{RELATIONSHIP_LANE_MAP_HEADS, SPARSE_MERKLE_OPENING_BYTES},
    relationship::{
        RelationshipContactRemoved, RelationshipEventBody, RelationshipEventIdBody,
        RelationshipEventUnsigned, SignedRelationshipEvent, derive_relationship_event_id,
    },
    relationship_smt::{
        FrozenRelationshipLaneProof, RelationshipLaneFreezeOpening, RelationshipLaneFreezeOpenings,
        RelationshipLaneHead, RelationshipLaneMap, RelationshipLaneMapKey,
        RelationshipLaneMapKeyBody, RelationshipLaneMapValue, RelationshipSmtError,
        SparseMerkleBitmap, SparseMerkleHash, SparseMerkleOpeningProof, SparseMerkleSibling,
        SparseMerkleSiblings, derive_relationship_lane_map_key, derive_relationship_lane_map_value,
        verify_relationship_lane_opening,
    },
    sparse_merkle::SparseMerkleProofError,
    wire::{
        Ed25519Signature, RelationshipEventKind, SparseMerkleRoot, SparseMerkleSiblingKind,
        WireVersion,
    },
};

fn account(marker: u8) -> AccountId {
    AccountId::from_bytes([marker; 32])
}

fn device(index: u32) -> DeviceId {
    let mut bytes = [0x5a; 32];
    bytes[..4].copy_from_slice(&index.to_le_bytes());
    DeviceId::from_bytes(bytes)
}

fn event_id(index: u32) -> RelationshipEventId {
    let mut bytes = [0xa5; 32];
    bytes[..4].copy_from_slice(&index.to_le_bytes());
    RelationshipEventId::from_bytes(bytes)
}

fn head(index: u32) -> RelationshipLaneHead {
    RelationshipLaneHead {
        version: WireVersion::new(),
        account_id: account(1),
        device_id: device(index),
        device_generation: 1,
        incarnation: hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
        peer_account: account(2),
        lane_seq: index % 64 + 1,
        event_id: event_id(index),
    }
}

fn relationship_event(
    lane_seq: u32,
    previous_event_id: Option<RelationshipEventId>,
    created_at_ms: u64,
) -> SignedRelationshipEvent {
    let selected = RelationshipContactRemoved {
        ext: Default::default(),
        version: WireVersion::new(),
        request_id: FriendRequestId::from_bytes([7; 16]),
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
        author_device_id: device(500),
        author_device_generation: 3,
        author_manifest_id: ManifestId::from_bytes([8; 32]),
        lane_seq,
        previous_event_id,
        causal_parents: BoundedVec::new(vec![hub_core::ids::RelationshipEventId::from_bytes(
            [99; 32],
        )])
        .unwrap(),
        created_at_ms,
        event_kind: RelationshipEventKind::CONTACT_REMOVED,
        event_body: BoundedBytes::new(encode_canonical_body(&selected).unwrap()).unwrap(),
    };
    let derived = derive_relationship_event_id(&id_body).unwrap();
    SignedRelationshipEvent {
        version: WireVersion::new(),
        unsigned: RelationshipEventUnsigned {
            version: WireVersion::new(),
            event_id: derived,
            id_body,
        },
        device_signature: Ed25519Signature::from_bytes([9; 64]),
    }
}

fn key(head: &RelationshipLaneHead) -> RelationshipLaneMapKey {
    derive_relationship_lane_map_key(&head.key_body()).unwrap()
}

fn value(head: &RelationshipLaneHead) -> RelationshipLaneMapValue {
    derive_relationship_lane_map_value(head).unwrap()
}

fn flip_first_byte(bytes: &[u8; 32]) -> [u8; 32] {
    let mut changed = *bytes;
    changed[0] ^= 1;
    changed
}

fn fork_height(left: &[u8; 32], right: &[u8; 32]) -> usize {
    (0..256)
        .rev()
        .find(|height| {
            let byte = height / 8;
            let bit = height % 8;
            ((left[byte] >> bit) & 1) != ((right[byte] >> bit) & 1)
        })
        .unwrap()
}

#[test]
fn empty_map_has_zero_root_empty_opening_and_valid_non_inclusion() {
    let map = RelationshipLaneMap::from_heads(&[]).unwrap();
    let missing = key(&head(1));
    let proof = map.opening(missing).unwrap();

    assert_eq!(map.root(), SparseMerkleRoot::from_bytes([0; 32]));
    assert_eq!(proof.leaf_bitmap.as_bytes(), &[0; 32]);
    assert!(proof.siblings.is_empty());
    assert_eq!(
        verify_relationship_lane_opening(map.root(), missing, None, &proof),
        Ok(true)
    );
}

#[test]
fn one_leaf_supports_inclusion_and_other_key_non_inclusion() {
    let present = head(1);
    let missing = head(2);
    let map = RelationshipLaneMap::from_heads(std::slice::from_ref(&present)).unwrap();
    let present_key = key(&present);
    let present_value = value(&present);
    let present_proof = map.opening(present_key).unwrap();
    let missing_key = key(&missing);
    let missing_proof = map.opening(missing_key).unwrap();

    assert_ne!(map.root(), SparseMerkleRoot::from_bytes([0; 32]));
    assert_eq!(
        verify_relationship_lane_opening(
            map.root(),
            present_key,
            Some(present_value),
            &present_proof,
        ),
        Ok(true)
    );
    assert_eq!(
        verify_relationship_lane_opening(map.root(), missing_key, None, &missing_proof),
        Ok(true)
    );
}

#[test]
fn ten_thousand_heads_are_deterministic_and_next_head_is_rejected() {
    let mut heads = (0..RELATIONSHIP_LANE_MAP_HEADS as u32)
        .map(head)
        .collect::<Vec<_>>();
    let forward_root = RelationshipLaneMap::from_heads(&heads).unwrap().root();
    heads.reverse();
    let reverse_map = RelationshipLaneMap::from_heads(&heads).unwrap();

    assert_eq!(reverse_map.root(), forward_root);

    heads.push(head(RELATIONSHIP_LANE_MAP_HEADS as u32));
    assert!(matches!(
        RelationshipLaneMap::from_heads(&heads),
        Err(RelationshipSmtError::TooManyHeads {
            actual: 10_001,
            max: 10_000,
        })
    ));
}

#[test]
fn opening_rejects_wrong_key_value_and_root() {
    let present = head(10);
    let other = head(11);
    let map = RelationshipLaneMap::from_heads(std::slice::from_ref(&present)).unwrap();
    let proof = map.opening(key(&present)).unwrap();

    assert_eq!(
        verify_relationship_lane_opening(map.root(), key(&other), Some(value(&present)), &proof),
        Ok(false)
    );
    assert_eq!(
        verify_relationship_lane_opening(map.root(), key(&present), Some(value(&other)), &proof),
        Ok(false)
    );
    assert_eq!(
        verify_relationship_lane_opening(
            SparseMerkleRoot::from_bytes(flip_first_byte(map.root().as_bytes())),
            key(&present),
            Some(value(&present)),
            &proof,
        ),
        Ok(false)
    );
}

#[test]
fn duplicate_key_and_invalid_key_or_head_selectors_fail_closed() {
    let first = head(20);
    let mut same_key = first.clone();
    same_key.lane_seq = 2;
    same_key.event_id = event_id(21);
    assert!(matches!(
        RelationshipLaneMap::from_heads(&[first, same_key]),
        Err(RelationshipSmtError::DuplicateMapKey)
    ));

    let invalid_key = RelationshipLaneMapKeyBody {
        version: WireVersion::new(),
        account_id: account(1),
        device_id: device(1),
        device_generation: 0,
        incarnation: hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
        peer_account: account(2),
    };
    assert_eq!(
        derive_relationship_lane_map_key(&invalid_key),
        Err(RelationshipSmtError::InvalidDeviceGeneration)
    );

    let mut same_account = invalid_key;
    same_account.device_generation = 1;
    same_account.peer_account = same_account.account_id;
    assert_eq!(
        derive_relationship_lane_map_key(&same_account),
        Err(RelationshipSmtError::OwnerEqualsPeer)
    );

    let mut invalid_head = head(22);
    invalid_head.lane_seq = 0;
    assert_eq!(
        derive_relationship_lane_map_value(&invalid_head),
        Err(RelationshipSmtError::InvalidLaneSequence)
    );
    invalid_head.lane_seq = 65;
    assert!(matches!(
        RelationshipLaneMap::from_heads(&[invalid_head]),
        Err(RelationshipSmtError::InvalidLaneSequence)
    ));
}

#[test]
fn bitmap_uses_lsb_first_byte_and_bit_order_with_increasing_path() {
    let left = head(30);
    let right = head(31);
    let left_key = key(&left);
    let right_key = key(&right);
    let map = RelationshipLaneMap::from_heads(&[left.clone(), right]).unwrap();
    let proof = map.opening(left_key).unwrap();
    let height = fork_height(left_key.as_bytes(), right_key.as_bytes());
    let mut expected_bitmap = [0_u8; 32];
    expected_bitmap[height / 8] = 1 << (height % 8);

    assert_eq!(proof.leaf_bitmap.as_bytes(), &expected_bitmap);
    assert_eq!(proof.siblings.len(), 1);
    assert_eq!(
        verify_relationship_lane_opening(map.root(), left_key, Some(value(&left)), &proof),
        Ok(true)
    );
}

#[test]
fn malformed_bitmap_path_zero_and_reversed_siblings_are_rejected() {
    let heads = (40..56).map(head).collect::<Vec<_>>();
    let map = RelationshipLaneMap::from_heads(&heads).unwrap();
    let (target, proof) = heads
        .iter()
        .find_map(|candidate| {
            let proof = map.opening(key(candidate)).unwrap();
            (proof.siblings.len() >= 2).then_some((candidate, proof))
        })
        .expect("multi-sibling opening");

    let mut mismatch_bitmap = proof.leaf_bitmap.into_bytes();
    let clear_height = (0..256)
        .find(|height| mismatch_bitmap[height / 8] & (1 << (height % 8)) != 0)
        .unwrap();
    mismatch_bitmap[clear_height / 8] &= !(1 << (clear_height % 8));
    let mismatch = SparseMerkleOpeningProof {
        version: WireVersion::new(),
        leaf_bitmap: SparseMerkleBitmap::from_bytes(mismatch_bitmap),
        siblings: proof.siblings.clone(),
    };
    assert_eq!(
        verify_relationship_lane_opening(map.root(), key(target), Some(value(target)), &mismatch),
        Err(RelationshipSmtError::BitmapPathLengthMismatch)
    );

    let mut zero_siblings = proof.siblings.as_slice().to_vec();
    zero_siblings[0].node = SparseMerkleHash::from_bytes([0; 32]);
    let explicit_zero = SparseMerkleOpeningProof {
        version: WireVersion::new(),
        leaf_bitmap: proof.leaf_bitmap,
        siblings: SparseMerkleSiblings::new(zero_siblings).unwrap(),
    };
    assert_eq!(
        verify_relationship_lane_opening(
            map.root(),
            key(target),
            Some(value(target)),
            &explicit_zero,
        ),
        Err(RelationshipSmtError::ZeroSibling)
    );

    let invalid_shape = SparseMerkleOpeningProof {
        version: WireVersion::new(),
        leaf_bitmap: SparseMerkleBitmap::from_bytes([u8::MAX; 32]),
        siblings: SparseMerkleSiblings::new(
            (0..256)
                .map(|_| SparseMerkleSibling {
                    version: WireVersion::new(),
                    sibling_kind: SparseMerkleSiblingKind::VALUE,
                    node: SparseMerkleHash::from_bytes([1; 32]),
                    zero_bits: SparseMerkleHash::from_bytes([1; 32]),
                    zero_count: 0,
                })
                .collect(),
        )
        .unwrap(),
    };
    assert_eq!(
        invalid_shape.validate_shape(),
        Err(SparseMerkleProofError::InvalidSiblingShape)
    );

    let mut height_five = [0; 32];
    height_five[0] = 1 << 5;
    let invalid_merge = SparseMerkleOpeningProof {
        version: WireVersion::new(),
        leaf_bitmap: SparseMerkleBitmap::from_bytes(height_five),
        siblings: SparseMerkleSiblings::new(vec![SparseMerkleSibling {
            version: WireVersion::new(),
            sibling_kind: SparseMerkleSiblingKind::MERGE_WITH_ZERO,
            node: SparseMerkleHash::from_bytes([1; 32]),
            zero_bits: SparseMerkleHash::from_bytes([0; 32]),
            zero_count: 6,
        }])
        .unwrap(),
    };
    assert_eq!(
        invalid_merge.validate_shape(),
        Err(SparseMerkleProofError::InvalidSiblingShape)
    );

    let mut reversed_siblings = proof.siblings.as_slice().to_vec();
    reversed_siblings.reverse();
    assert_ne!(reversed_siblings, proof.siblings.as_slice());
    let reversed = SparseMerkleOpeningProof {
        version: WireVersion::new(),
        leaf_bitmap: proof.leaf_bitmap,
        siblings: SparseMerkleSiblings::new(reversed_siblings).unwrap(),
    };
    // Reversed siblings never verify: refused as malformed, or as a path to another root.
    assert!(matches!(
        verify_relationship_lane_opening(map.root(), key(target), Some(value(target)), &reversed),
        Err(RelationshipSmtError::InvalidSiblingShape) | Ok(false)
    ));
}

#[test]
fn opening_is_canonical_and_within_wire_limit() {
    let heads = (100..356).map(head).collect::<Vec<_>>();
    let map = RelationshipLaneMap::from_heads(&heads).unwrap();
    let proof = map.opening(key(&heads[127])).unwrap();
    let encoded = encode_canonical_body(&proof).unwrap();

    assert!(encoded.len() <= SPARSE_MERKLE_OPENING_BYTES);
    assert_eq!(
        decode_canonical_body::<SparseMerkleOpeningProof>(&encoded).unwrap(),
        proof
    );
}

#[test]
fn frozen_proof_binds_openings_and_common_prefix() {
    let first = relationship_event(1, None, 10);
    let second = relationship_event(2, Some(first.unsigned.event_id), 11);
    let fork = relationship_event(2, Some(first.unsigned.event_id), 12);
    let lane_head = RelationshipLaneHead {
        version: WireVersion::new(),
        account_id: account(1),
        device_id: device(500),
        device_generation: 3,
        incarnation: hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
        peer_account: account(2),
        lane_seq: 2,
        event_id: second.unsigned.event_id,
    };
    let map = RelationshipLaneMap::from_heads(std::slice::from_ref(&lane_head)).unwrap();
    let opening = RelationshipLaneFreezeOpening {
        version: WireVersion::new(),
        revoke_governance_op_id: GovernanceOpId::from_bytes([1; 32]),
        map_key: key(&lane_head),
        lane_head,
        proof: map.opening(key(&head_for_event(&second))).unwrap(),
    };
    assert_eq!(opening.verify_membership_for_root(map.root()), Ok(true));
    assert_eq!(
        opening.verify_membership_for_root(SparseMerkleRoot::from_bytes([99; 32])),
        Ok(false)
    );

    let frozen = FrozenRelationshipLaneProof {
        version: WireVersion::new(),
        target_event_id: first.unsigned.event_id,
        events: hub_core::relationship::RelationshipLaneEvents::new(vec![
            first.clone(),
            second.clone(),
        ])
        .unwrap(),
        freeze_openings: RelationshipLaneFreezeOpenings::new(vec![opening.clone()]).unwrap(),
    };
    assert_eq!(frozen.validate_shape(), Ok(()));
    assert!(encode_canonical_body(&frozen).unwrap().len() <= 196_608);
    assert!(RelationshipLaneFreezeOpenings::new(vec![opening.clone(); 3]).is_ok());
    assert!(RelationshipLaneFreezeOpenings::new(vec![opening.clone(); 4]).is_err());

    let fork_head = head_for_event(&fork);
    let fork_map = RelationshipLaneMap::from_heads(std::slice::from_ref(&fork_head)).unwrap();
    let fork_key = key(&fork_head);
    let fork_opening = RelationshipLaneFreezeOpening {
        version: WireVersion::new(),
        revoke_governance_op_id: GovernanceOpId::from_bytes([2; 32]),
        map_key: fork_key,
        lane_head: fork_head,
        proof: fork_map.opening(fork_key).unwrap(),
    };
    let mut forked_events = vec![first.clone(), second.clone(), fork.clone()];
    forked_events.sort_by_key(|event| (event.unsigned.id_body.lane_seq, event.unsigned.event_id));
    let mut divergent = frozen.clone();
    divergent.events =
        hub_core::relationship::RelationshipLaneEvents::new(forked_events.clone()).unwrap();
    divergent.freeze_openings =
        RelationshipLaneFreezeOpenings::new(vec![opening.clone(), fork_opening]).unwrap();
    assert_eq!(divergent.validate_shape(), Ok(()));
    divergent.target_event_id = second.unsigned.event_id;
    assert_eq!(
        divergent.validate_shape(),
        Err(RelationshipSmtError::TargetOutsideFrozenPrefix)
    );

    let mut no_opening = frozen.clone();
    no_opening.freeze_openings = RelationshipLaneFreezeOpenings::new(Vec::new()).unwrap();
    assert_eq!(
        no_opening.validate_shape(),
        Err(RelationshipSmtError::MissingFreezeOpening)
    );

    let mut outside = frozen;
    outside.target_event_id = fork.unsigned.event_id;
    outside.events = hub_core::relationship::RelationshipLaneEvents::new(forked_events).unwrap();
    assert_eq!(
        outside.validate_shape(),
        Err(RelationshipSmtError::TargetOutsideFrozenPrefix)
    );

    let mut duplicate = outside;
    duplicate.target_event_id = duplicate.events.as_slice()[0].unsigned.event_id;
    duplicate.freeze_openings =
        RelationshipLaneFreezeOpenings::new(vec![opening.clone(), opening]).unwrap();
    assert_eq!(
        duplicate.validate_shape(),
        Err(RelationshipSmtError::FreezeOpeningsNotSortedUnique)
    );
}

fn head_for_event(event: &SignedRelationshipEvent) -> RelationshipLaneHead {
    let body = &event.unsigned.id_body;
    RelationshipLaneHead {
        version: WireVersion::new(),
        account_id: body.account_id,
        device_id: body.author_device_id,
        device_generation: body.author_device_generation,
        incarnation: hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
        peer_account: body.peer_account,
        lane_seq: body.lane_seq,
        event_id: event.unsigned.event_id,
    }
}

#[test]
fn lane_head_validates_exact_event() {
    let owner = account(1);
    let peer = account(2);
    let author = device(500);
    let selected = RelationshipContactRemoved {
        ext: Default::default(),
        version: WireVersion::new(),
        request_id: FriendRequestId::from_bytes([7; 16]),
        peer_account: peer,
        accepted_event_id: hub_core::ids::RelationshipEventId::from_bytes([99; 32]),
    };
    let event_body: RelationshipEventBody =
        BoundedBytes::new(encode_canonical_body(&selected).unwrap()).unwrap();
    let id_body = RelationshipEventIdBody {
        ext: hub_core::relationship::RelationshipEventIdExtensions::at(
            hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
            0,
            None,
        ),
        version: WireVersion::new(),
        account_id: owner,
        peer_account: peer,
        author_device_id: author,
        author_device_generation: 3,
        author_manifest_id: ManifestId::from_bytes([8; 32]),
        lane_seq: 1,
        previous_event_id: None,
        causal_parents: BoundedVec::new(vec![hub_core::ids::RelationshipEventId::from_bytes(
            [99; 32],
        )])
        .unwrap(),
        created_at_ms: 1_700_000_000_000,
        event_kind: RelationshipEventKind::CONTACT_REMOVED,
        event_body,
    };
    let exact_event_id = derive_relationship_event_id(&id_body).unwrap();
    let event = SignedRelationshipEvent {
        version: WireVersion::new(),
        unsigned: RelationshipEventUnsigned {
            version: WireVersion::new(),
            event_id: exact_event_id,
            id_body,
        },
        device_signature: Ed25519Signature::from_bytes([9; 64]),
    };
    let exact_head = RelationshipLaneHead {
        version: WireVersion::new(),
        account_id: owner,
        device_id: author,
        device_generation: 3,
        incarnation: hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
        peer_account: peer,
        lane_seq: 1,
        event_id: exact_event_id,
    };

    assert_eq!(exact_head.validate_event(&event), Ok(()));
    let mut wrong_head = exact_head;
    wrong_head.event_id = event_id(999);
    assert_eq!(
        wrong_head.validate_event(&event),
        Err(RelationshipSmtError::EventMismatch)
    );
}
