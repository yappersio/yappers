use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{encode_canonical_body, encode_canonical_body_v2},
    domain::{
        AccountOperationBodyV1, AccountOperationPayloadV1, ContactBlockedV1,
        OperationCausalParentsV1,
    },
    governance::{
        DomainOperationPayloadV1, OperationIdBodyV1, SignedOpUnsignedV1, SignedOpV1,
        derive_operation_id,
    },
    ids::{
        AccountId, DeviceId, DocumentId, FriendRequestId, ManifestId, OperationId,
        RelationshipEventId, ScopeId,
    },
    relationship::{
        RelationshipCausalParentsV1, RelationshipContactRequestedV1, RelationshipEventIdBodyV1,
        RelationshipEventUnsignedV1, SignedRelationshipEventV1, derive_relationship_event_id,
    },
    relationship_policy::{
        ContactBlockedV2, ContactUnblockedV2, PrivateOperationParentsV2,
        PrivateRelationshipParentsV2, PrivateRelationshipPolicyBodyV2,
        PrivateRelationshipPolicyPayloadV2, RelationshipLaneOverflowWitnessBodyV1,
        RelationshipLaneOverflowWitnessHashV1, RelationshipLaneOverflowedV2, RequestIgnoredV2,
        derive_relationship_lane_overflow_witness_hash,
    },
    view::RelationshipEventProvenanceV2,
    wire::{
        AccountOperationKindV1, DeviceOperationKindV1, Ed25519SignatureV1,
        PrivateRelationshipPolicyKindV2, RelationshipEventKindV1, WireVersionV1, WireVersionV2,
    },
};

use crate::{
    relationship_direction::{AcceptedRelationshipEventV2, RelationshipDirectionReduction},
    relationship_pair::{
        RelationshipPairInput, RelationshipPairReduction, reduce_relationship_pair,
    },
    relationship_private::{
        PrivateRelationshipOverflowPolicy, PrivateRelationshipPolicyBufferReason,
        PrivateRelationshipPolicyInput, PrivateRelationshipPolicyKind,
        PrivateRelationshipPolicyRejectionReason, reduce_private_relationship_policies,
    },
    source::AcceptedSourceOperation,
};

#[test]
fn relationship_private_schema_two_block_is_accepted() {
    let local = account(1);
    let peer = account(2);
    let pair = empty_pair(local, peer);
    let block = v2_policy(
        local,
        1,
        PrivateRelationshipPolicyKindV2::BLOCK,
        encode_canonical_body_v2(&ContactBlockedV2 {
            version: WireVersionV2::new(),
            peer_account: peer,
            request_id: None,
        })
        .unwrap(),
        vec![],
        vec![],
    );

    let result = reduce(local, peer, &[&block], &pair);

    assert_eq!(result.accepted().len(), 1);
    assert_eq!(
        result.accepted()[0].kind,
        PrivateRelationshipPolicyKind::Block
    );
    assert!(result.buffered().is_empty());
    assert!(result.rejected().is_empty());
}

#[test]
fn relationship_private_unblock_requires_exact_block_reference() {
    let local = account(1);
    let peer = account(2);
    let pair = empty_pair(local, peer);
    let block = block(local, peer, 1);
    let block_id = operation_id(&block);
    let valid_unblock = unblock(local, peer, 2, block_id, vec![block_id]);
    let unblock_id = operation_id(&valid_unblock);
    let wrong = unblock(local, peer, 3, unblock_id, vec![unblock_id]);

    let result = reduce(local, peer, &[&wrong, &valid_unblock, &block], &pair);

    assert!(result.accepted().iter().any(|policy| {
        policy.kind == PrivateRelationshipPolicyKind::Unblock
            && policy.operation_reference == Some(block_id)
    }));
    assert!(result.rejected().iter().any(|policy| {
        policy.operation_id == operation_id(&wrong)
            && policy.reason
                == PrivateRelationshipPolicyRejectionReason::WrongOperationReference {
                    operation_id: unblock_id,
                }
    }));
}

#[test]
fn relationship_private_inbound_request_can_be_ignored() {
    let local = account(1);
    let peer = account(2);
    let request = requested(peer, local, 7);
    let request_id = FriendRequestId::from_bytes([7; 16]);
    let request_event_id = request.unsigned.event_id;
    let pair = pair_with_inbound_request(local, peer, request);
    let ignore = v2_policy(
        local,
        1,
        PrivateRelationshipPolicyKindV2::IGNORE,
        encode_canonical_body_v2(&RequestIgnoredV2 {
            version: WireVersionV2::new(),
            request_id,
            peer_account: peer,
            requested_event_id: request_event_id,
        })
        .unwrap(),
        vec![],
        vec![request_event_id],
    );

    let result = reduce(local, peer, &[&ignore], &pair);

    assert_eq!(
        result.accepted()[0].kind,
        PrivateRelationshipPolicyKind::Ignore
    );
    assert_eq!(result.accepted()[0].request_id, Some(request_id));
    assert_eq!(
        result.accepted()[0].relationship_reference,
        Some(request_event_id)
    );
}

#[test]
fn relationship_private_missing_relationship_parent_is_buffered() {
    let local = account(1);
    let peer = account(2);
    let pair = empty_pair(local, peer);
    let missing = RelationshipEventId::from_bytes([9; 32]);
    let ignore = v2_policy(
        local,
        1,
        PrivateRelationshipPolicyKindV2::IGNORE,
        encode_canonical_body_v2(&RequestIgnoredV2 {
            version: WireVersionV2::new(),
            request_id: FriendRequestId::from_bytes([9; 16]),
            peer_account: peer,
            requested_event_id: missing,
        })
        .unwrap(),
        vec![],
        vec![missing],
    );

    let result = reduce(local, peer, &[&ignore], &pair);

    assert_eq!(
        result.buffered()[0].reason,
        PrivateRelationshipPolicyBufferReason::MissingRelationshipParent { event_id: missing }
    );
    assert!(result.accepted().is_empty());
    assert!(result.rejected().is_empty());
}

#[test]
fn relationship_private_legacy_v1_block_is_accepted() {
    let local = account(1);
    let peer = account(2);
    let pair = empty_pair(local, peer);
    let block = legacy_block(local, peer, 1);

    let result = reduce(local, peer, &[&block], &pair);

    assert_eq!(result.accepted().len(), 1);
    assert_eq!(
        result.accepted()[0].kind,
        PrivateRelationshipPolicyKind::LegacyBlock
    );
}

#[test]
fn relationship_private_signed_overflow_needs_no_local_witness() {
    let local = account(1);
    let peer = account(2);
    let pair = empty_pair(local, peer);
    let device_id = DeviceId::from_bytes([4; 32]);
    let event_ids = (1..=65)
        .map(|marker| RelationshipEventId::from_bytes([marker; 32]))
        .collect::<Vec<_>>();
    let witness = RelationshipLaneOverflowWitnessBodyV1::from_candidate(
        peer, local, device_id, 1, &event_ids,
    )
    .unwrap();
    let witness_hash = derive_relationship_lane_overflow_witness_hash(&witness).unwrap();
    let accepted = lane_overflow(local, peer, device_id, 1, witness_hash, 1);
    let independent_denial = lane_overflow(
        local,
        peer,
        device_id,
        1,
        RelationshipLaneOverflowWitnessHashV1::from_bytes([8; 32]),
        2,
    );

    let result = reduce(local, peer, &[&accepted, &independent_denial], &pair);

    assert!(result.accepted().iter().any(|policy| {
        policy.operation_id == operation_id(&accepted)
            && policy.kind == PrivateRelationshipPolicyKind::LaneOverflow
            && matches!(
                &policy.overflow,
                Some(PrivateRelationshipOverflowPolicy::Lane(body))
                    if body.device_id == device_id && body.device_generation == 1
            )
    }));
    assert!(
        result
            .accepted()
            .iter()
            .any(|policy| policy.operation_id == operation_id(&independent_denial))
    );
    assert!(result.rejected().is_empty());
}

#[test]
fn relationship_private_malformed_schema_two_policy_is_visible_unscoped() {
    let local = account(1);
    let peer = account(2);
    let pair = empty_pair(local, peer);
    let malformed = source_operation(local, 1, 2, vec![0xff]);

    let result = reduce(local, peer, &[&malformed], &pair);

    assert_eq!(result.unscoped_rejected().len(), 1);
    assert_eq!(
        result.unscoped_rejected()[0].reason,
        PrivateRelationshipPolicyRejectionReason::InvalidPayload
    );
}

#[test]
fn relationship_private_exact_duplicates_do_not_consume_quota() {
    let local = account(1);
    let peer = account(2);
    let pair = empty_pair(local, peer);
    let block = block(local, peer, 1);
    let operations = vec![&block; 4_097];

    let result = reduce(local, peer, &operations, &pair);

    assert_eq!(result.accepted().len(), 1);
    assert!(result.buffered().is_empty());
    assert!(result.rejected().is_empty());
}

#[test]
fn relationship_private_unrelated_peers_do_not_consume_pair_quota() {
    let local = account(1);
    let target_peer = account(2);
    let unrelated_peer = account(3);
    let pair = empty_pair(local, target_peer);
    let operations = (0_u64..4_097)
        .map(|index| {
            let mut request_bytes = [0_u8; 16];
            request_bytes[..8].copy_from_slice(&index.to_be_bytes());
            v2_policy(
                local,
                1,
                PrivateRelationshipPolicyKindV2::BLOCK,
                encode_canonical_body_v2(&ContactBlockedV2 {
                    version: WireVersionV2::new(),
                    peer_account: unrelated_peer,
                    request_id: Some(FriendRequestId::from_bytes(request_bytes)),
                })
                .unwrap(),
                vec![],
                vec![],
            )
        })
        .collect::<Vec<_>>();
    let references = operations.iter().collect::<Vec<_>>();

    let result = reduce(local, target_peer, &references, &pair);

    assert!(result.accepted().is_empty());
    assert!(result.buffered().is_empty());
    assert!(result.rejected().is_empty());
}

fn reduce(
    local: AccountId,
    peer: AccountId,
    operations: &[&AcceptedSourceOperation],
    public_pair: &RelationshipPairReduction,
) -> crate::relationship_private::PrivateRelationshipPolicyReduction {
    reduce_private_relationship_policies(PrivateRelationshipPolicyInput {
        local_account: local,
        peer_account: peer,
        source_operations: operations,
        public_pair,
    })
    .unwrap()
}

fn block(local: AccountId, peer: AccountId, marker: u8) -> AcceptedSourceOperation {
    v2_policy(
        local,
        marker,
        PrivateRelationshipPolicyKindV2::BLOCK,
        encode_canonical_body_v2(&ContactBlockedV2 {
            version: WireVersionV2::new(),
            peer_account: peer,
            request_id: None,
        })
        .unwrap(),
        vec![],
        vec![],
    )
}

fn unblock(
    local: AccountId,
    peer: AccountId,
    marker: u8,
    blocked_operation_id: OperationId,
    operation_parents: Vec<OperationId>,
) -> AcceptedSourceOperation {
    v2_policy(
        local,
        marker,
        PrivateRelationshipPolicyKindV2::UNBLOCK,
        encode_canonical_body_v2(&ContactUnblockedV2 {
            version: WireVersionV2::new(),
            peer_account: peer,
            blocked_operation_id,
        })
        .unwrap(),
        operation_parents,
        vec![],
    )
}

fn lane_overflow(
    local: AccountId,
    peer: AccountId,
    device_id: DeviceId,
    device_generation: u32,
    witness_hash: RelationshipLaneOverflowWitnessHashV1,
    marker: u8,
) -> AcceptedSourceOperation {
    v2_policy(
        local,
        marker,
        PrivateRelationshipPolicyKindV2::LANE_OVERFLOW,
        encode_canonical_body_v2(&RelationshipLaneOverflowedV2 {
            version: WireVersionV2::new(),
            event_account: peer,
            peer_account: local,
            device_id,
            device_generation,
            witness_hash,
        })
        .unwrap(),
        vec![],
        vec![],
    )
}

fn v2_policy(
    local: AccountId,
    marker: u8,
    policy_kind: PrivateRelationshipPolicyKindV2,
    body: Vec<u8>,
    mut operation_parents: Vec<OperationId>,
    mut relationship_parents: Vec<RelationshipEventId>,
) -> AcceptedSourceOperation {
    operation_parents.sort_unstable();
    relationship_parents.sort_unstable();
    let payload = PrivateRelationshipPolicyPayloadV2 {
        version: WireVersionV2::new(),
        policy_kind,
        operation_parents: PrivateOperationParentsV2::new(operation_parents).unwrap(),
        relationship_parents: PrivateRelationshipParentsV2::new(relationship_parents).unwrap(),
        body: PrivateRelationshipPolicyBodyV2::new(body).unwrap(),
    };
    source_operation(
        local,
        marker,
        2,
        encode_canonical_body_v2(&payload).unwrap(),
    )
}

fn legacy_block(local: AccountId, peer: AccountId, marker: u8) -> AcceptedSourceOperation {
    let payload = AccountOperationPayloadV1 {
        version: WireVersionV1::new(),
        operation_kind: AccountOperationKindV1::CONTACT_BLOCKED,
        causal_parents: OperationCausalParentsV1::new(vec![]).unwrap(),
        operation_body: AccountOperationBodyV1::new(
            encode_canonical_body(&ContactBlockedV1 {
                version: WireVersionV1::new(),
                peer_account: peer,
                request_id: None,
            })
            .unwrap(),
        )
        .unwrap(),
    };
    source_operation(local, marker, 1, encode_canonical_body(&payload).unwrap())
}

fn source_operation(
    account_id: AccountId,
    marker: u8,
    schema_version: u16,
    payload: Vec<u8>,
) -> AcceptedSourceOperation {
    let id_body = OperationIdBodyV1 {
        version: WireVersionV1::new(),
        account_id,
        scope_id: ScopeId::from_bytes([10; 32]),
        document_id: DocumentId::from_bytes([11; 32]),
        author_device_id: DeviceId::from_bytes([12; 32]),
        author_device_generation: 1,
        author_manifest_id: ManifestId::from_bytes([13; 32]),
        source_seq: 1,
        previous_operation_id: None,
        created_at_ms: u64::from(marker),
        carrier_kind: DeviceOperationKindV1::DOMAIN_OPERATION,
        schema_version,
        payload: DomainOperationPayloadV1::new(payload).unwrap(),
    };
    let operation_id = derive_operation_id(&id_body).unwrap();
    AcceptedSourceOperation::new(SignedOpV1 {
        version: WireVersionV1::new(),
        unsigned: SignedOpUnsignedV1 {
            version: WireVersionV1::new(),
            operation_id,
            id_body,
        },
        device_signature: Ed25519SignatureV1::from_bytes([marker; 64]),
    })
}

fn operation_id(operation: &AcceptedSourceOperation) -> OperationId {
    operation.operation().unsigned.operation_id
}

fn empty_pair(local: AccountId, peer: AccountId) -> RelationshipPairReduction {
    pair(local, peer, vec![])
}

fn pair_with_inbound_request(
    local: AccountId,
    peer: AccountId,
    request: SignedRelationshipEventV1,
) -> RelationshipPairReduction {
    pair(local, peer, vec![request])
}

fn pair(
    local: AccountId,
    peer: AccountId,
    inbound: Vec<SignedRelationshipEventV1>,
) -> RelationshipPairReduction {
    let local_direction = RelationshipDirectionReduction::from_test(local, peer, vec![]);
    let accepted = inbound
        .into_iter()
        .map(|event| {
            let provenance = RelationshipEventProvenanceV2 {
                version: WireVersionV2::new(),
                event_id: event.unsigned.event_id,
                event_account: peer,
                author_manifest_id: event.unsigned.id_body.author_manifest_id,
                governance_heads: BoundedVec::new(vec![]).unwrap(),
                freeze_governance_ids: BoundedVec::new(vec![]).unwrap(),
            };
            AcceptedRelationshipEventV2::from_test(event, provenance)
        })
        .collect();
    let peer_direction = RelationshipDirectionReduction::from_test(peer, local, accepted);
    reduce_relationship_pair(RelationshipPairInput {
        local_account: local,
        peer_account: peer,
        local_direction: &local_direction,
        peer_direction: &peer_direction,
    })
    .unwrap()
}

fn requested(author: AccountId, peer: AccountId, marker: u8) -> SignedRelationshipEventV1 {
    let body = RelationshipContactRequestedV1 {
        version: WireVersionV1::new(),
        request_id: FriendRequestId::from_bytes([marker; 16]),
        peer_account: peer,
    };
    let id_body = RelationshipEventIdBodyV1 {
        version: WireVersionV1::new(),
        account_id: author,
        peer_account: peer,
        author_device_id: DeviceId::from_bytes([marker; 32]),
        author_device_generation: 1,
        author_manifest_id: ManifestId::from_bytes([marker.wrapping_add(10); 32]),
        lane_seq: 1,
        previous_event_id: None,
        causal_parents: RelationshipCausalParentsV1::new(vec![]).unwrap(),
        created_at_ms: u64::from(marker),
        event_kind: RelationshipEventKindV1::CONTACT_REQUESTED,
        event_body: BoundedBytes::new(encode_canonical_body(&body).unwrap()).unwrap(),
    };
    let event_id = derive_relationship_event_id(&id_body).unwrap();
    SignedRelationshipEventV1 {
        version: WireVersionV1::new(),
        unsigned: RelationshipEventUnsignedV1 {
            version: WireVersionV1::new(),
            event_id,
            id_body,
        },
        device_signature: Ed25519SignatureV1::from_bytes([marker; 64]),
    }
}

fn account(marker: u8) -> AccountId {
    AccountId::from_bytes([marker; 32])
}
