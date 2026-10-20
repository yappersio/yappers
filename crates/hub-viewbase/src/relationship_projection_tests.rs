use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::encode_canonical_body,
    governance::{
        DomainOperationPayload, OperationIdBody, SignedOp, SignedOpUnsigned, derive_operation_id,
    },
    ids::{
        AccountId, DeviceId, DocumentId, FriendRequestId, ManifestId, OperationId,
        RelationshipEventId, ScopeId,
    },
    relationship::{
        RelationshipCausalParents, RelationshipContactAccepted, RelationshipContactRequested,
        RelationshipEventIdBody, RelationshipEventUnsigned, SignedRelationshipEvent,
        derive_relationship_event_id,
    },
    relationship_policy::{
        ContactBlocked, ContactUnblocked, PrivateOperationParents, PrivateRelationshipParents,
        PrivateRelationshipPolicyBody, PrivateRelationshipPolicyPayload,
        RelationshipLaneOverflowWitnessHash, RelationshipLaneOverflowed,
        RelationshipSelectorOverflowWitnessHash, RelationshipSelectorOverflowed, RequestExpired,
        RequestIgnored,
    },
    view::RelationshipEventProvenance,
    wire::{
        ContactState, DeviceOperationKind, Ed25519Signature, PrivateRelationshipPolicyCode,
        RelationshipEventKind, WireVersion,
    },
};

use crate::{
    relationship_direction::{AcceptedRelationshipEvent, RelationshipDirectionReduction},
    relationship_pair::{
        RelationshipPairInput, RelationshipPairReduction, reduce_relationship_pair,
    },
    relationship_private::{
        PrivateRelationshipPolicyInput, PrivateRelationshipPolicyReduction,
        reduce_private_relationship_policies,
    },
    relationship_projection::{
        DeniedRelationshipLane, RelationshipContactProjection, RelationshipContactProjectionInput,
        project_relationship_contact,
    },
    source::AcceptedSourceOperation,
};

#[test]
fn active_block_overrides_friendship_and_exact_unblock_restores_it() {
    let local = account(1);
    let peer = account(2);
    let request = requested(peer, local, 1);
    let acceptance = accepted(local, peer, &request, 2);
    let pair = pair(local, peer, vec![acceptance], vec![request]);
    let block = block(local, peer, 3, vec![]);

    let blocked = project(&pair, policies(local, peer, &[&block], &pair));
    let blocked_contact = blocked.contact().unwrap();
    assert_eq!(blocked_contact.state, ContactState::BLOCKED);
    assert_eq!(
        blocked_contact.private_policy_operation_id,
        Some(operation_id(&block))
    );

    let unblock = unblock(local, peer, 4, operation_id(&block));
    let restored = project(&pair, policies(local, peer, &[&unblock, &block], &pair));
    assert_eq!(restored.contact().unwrap().state, ContactState::ACCEPTED);
}

/// Plan slice S40b: a block that saw the friendship's request closes it, so
/// its exact unblock leaves no contact rather than restoring the friendship,
/// and a later request starts afresh as pending.
#[test]
fn unblocking_a_block_that_saw_the_request_leaves_no_contact() {
    let local = account(1);
    let peer = account(2);
    let request = requested(peer, local, 1);
    let acceptance = accepted(local, peer, &request, 2);
    let saw_request = policy(
        local,
        3,
        PrivateRelationshipPolicyCode::BLOCK,
        encode_canonical_body(&ContactBlocked {
            ext: Default::default(),
            version: WireVersion::new(),
            peer_account: peer,
            request_id: Some(request_id(&request)),
        })
        .unwrap(),
        vec![],
        vec![event_id(&request)],
    );
    let unblock = unblock(local, peer, 4, operation_id(&saw_request));
    let friends = pair(local, peer, vec![acceptance.clone()], vec![request.clone()]);

    let blocked = project(&friends, policies(local, peer, &[&saw_request], &friends));
    assert_eq!(blocked.contact().unwrap().state, ContactState::BLOCKED);
    let unblocked = project(
        &friends,
        policies(local, peer, &[&unblock, &saw_request], &friends),
    );
    assert_eq!(unblocked.contact(), None);

    let again = requested(local, peer, 5);
    let renewed = pair(local, peer, vec![acceptance, again.clone()], vec![request]);
    let pending = project(
        &renewed,
        policies(local, peer, &[&unblock, &saw_request], &renewed),
    );
    let contact = pending.contact().unwrap();
    assert_eq!(contact.state, ContactState::PENDING);
    assert_eq!(contact.request_id, Some(request_id(&again)));
}

/// Plan slice S40b (review m6): with crossing requests, a block that names
/// only one of them leaves the other -- and the peer's concurrent acceptance
/// of it -- outside its causal past, so the friendship would return after
/// the unblock; a block naming every request of the pair leaves no contact.
#[test]
fn a_block_naming_every_crossing_request_leaves_no_contact_after_unblock() {
    let local = account(1);
    let peer = account(2);
    let from_peer = requested(peer, local, 1);
    let from_local = requested(local, peer, 2);
    let acceptance = accepted(peer, local, &from_local, 3);
    let crossing = pair(
        local,
        peer,
        vec![from_local.clone()],
        vec![from_peer.clone(), acceptance],
    );
    let block_naming = |marker: u8, requests: Vec<RelationshipEventId>| {
        policy(
            local,
            marker,
            PrivateRelationshipPolicyCode::BLOCK,
            encode_canonical_body(&ContactBlocked {
                ext: Default::default(),
                version: WireVersion::new(),
                peer_account: peer,
                request_id: Some(request_id(&from_peer)),
            })
            .unwrap(),
            vec![],
            requests,
        )
    };

    let partial = block_naming(4, vec![event_id(&from_peer)]);
    let partial_unblock = unblock(local, peer, 5, operation_id(&partial));
    let restored = project(
        &crossing,
        policies(local, peer, &[&partial_unblock, &partial], &crossing),
    );
    assert_eq!(restored.contact().unwrap().state, ContactState::ACCEPTED);

    let complete = block_naming(6, vec![event_id(&from_peer), event_id(&from_local)]);
    let complete_unblock = unblock(local, peer, 7, operation_id(&complete));
    let blocked = project(&crossing, policies(local, peer, &[&complete], &crossing));
    assert_eq!(blocked.contact().unwrap().state, ContactState::BLOCKED);
    let unblocked = project(
        &crossing,
        policies(local, peer, &[&complete_unblock, &complete], &crossing),
    );
    assert_eq!(unblocked.contact(), None);
}

#[test]
fn unblocking_one_of_two_concurrent_blocks_leaves_other_active() {
    let local = account(1);
    let peer = account(2);
    let pair = pair(local, peer, vec![], vec![]);
    let first = block(local, peer, 1, vec![]);
    let second = block(local, peer, 2, vec![]);
    let unblock_first = unblock(local, peer, 3, operation_id(&first));

    let result = project(
        &pair,
        policies(local, peer, &[&unblock_first, &second, &first], &pair),
    );

    let contact = result.contact().unwrap();
    assert_eq!(contact.state, ContactState::BLOCKED);
    assert_eq!(
        contact.private_policy_operation_id,
        Some(operation_id(&second))
    );
}

#[test]
fn descendant_block_through_non_policy_source_op_does_not_revive_ancestor() {
    let local = account(1);
    let peer = account(2);
    let request = requested(peer, local, 1);
    let acceptance = accepted(local, peer, &request, 2);
    let pair = pair(local, peer, vec![acceptance], vec![request]);
    let first = policy_on_source(
        local,
        10,
        1,
        None,
        10,
        PrivateRelationshipPolicyCode::BLOCK,
        encode_canonical_body(&ContactBlocked {
            ext: Default::default(),
            version: WireVersion::new(),
            peer_account: peer,
            request_id: None,
        })
        .unwrap(),
        vec![],
        vec![],
    );
    let middle =
        source_operation_on_source(local, 10, 2, Some(operation_id(&first)), 11, vec![0xff]);
    let second = policy_on_source(
        local,
        10,
        3,
        Some(operation_id(&middle)),
        12,
        PrivateRelationshipPolicyCode::BLOCK,
        encode_canonical_body(&ContactBlocked {
            ext: Default::default(),
            version: WireVersion::new(),
            peer_account: peer,
            request_id: None,
        })
        .unwrap(),
        vec![],
        vec![],
    );
    let unblock_second = unblock(local, peer, 20, operation_id(&second));

    let result = project(
        &pair,
        policies(
            local,
            peer,
            &[&unblock_second, &middle, &second, &first],
            &pair,
        ),
    );

    assert_eq!(result.contact().unwrap().state, ContactState::ACCEPTED);
}

#[test]
fn ignore_projects_ignored_but_concurrent_public_accept_wins() {
    let local = account(1);
    let peer = account(2);
    let request = requested(peer, local, 1);
    let request_event_id = event_id(&request);
    let pending_pair = pair(local, peer, vec![], vec![request.clone()]);
    let ignore = ignore(local, peer, &request, 2);

    let ignored = project(
        &pending_pair,
        policies(local, peer, &[&ignore], &pending_pair),
    );
    let ignored_contact = ignored.contact().unwrap();
    assert_eq!(ignored_contact.state, ContactState::IGNORED);
    assert_eq!(
        ignored_contact.requested.as_ref().unwrap().event_id,
        request_event_id
    );
    assert_eq!(
        ignored_contact.private_policy_operation_id,
        Some(operation_id(&ignore))
    );

    let acceptance = accepted(local, peer, &request, 3);
    let accepted_pair = pair(local, peer, vec![acceptance.clone()], vec![request]);
    let accepted = project(
        &accepted_pair,
        policies(local, peer, &[&ignore], &accepted_pair),
    );
    let accepted_contact = accepted.contact().unwrap();
    assert_eq!(accepted_contact.state, ContactState::ACCEPTED);
    assert_eq!(
        accepted_contact.accepted.as_ref().unwrap().event_id,
        event_id(&acceptance)
    );
}

#[test]
fn expire_closes_pending_request() {
    let local = account(1);
    let peer = account(2);
    let request = requested(peer, local, 1);
    let pair = pair(local, peer, vec![], vec![request.clone()]);
    let expire = expire(local, peer, &request, 2);

    let result = project(&pair, policies(local, peer, &[&expire], &pair));

    assert!(result.contact().is_none());
}

#[test]
fn lane_overflow_removes_only_exact_lane_evidence_without_blocking() {
    let local = account(1);
    let peer = account(2);
    let denied_request = requested(peer, local, 1);
    let reverse_request = requested(local, peer, 2);
    let reverse_acceptance = accepted(peer, local, &reverse_request, 3);
    let pair = pair(
        local,
        peer,
        vec![reverse_request.clone()],
        vec![denied_request, reverse_acceptance.clone()],
    );
    let overflow = lane_overflow(local, peer, local, DeviceId::from_bytes([1; 32]), 4);

    let result = project(&pair, policies(local, peer, &[&overflow], &pair));

    assert_eq!(
        result.denied_lanes(),
        &[DeniedRelationshipLane {
            event_account: peer,
            peer_account: local,
            device_id: DeviceId::from_bytes([1; 32]),
            device_generation: 1,
        }]
    );
    let contact = result.contact().unwrap();
    assert_eq!(contact.state, ContactState::ACCEPTED);
    assert_eq!(
        contact.requested.as_ref().unwrap().event_id,
        event_id(&reverse_request)
    );
    assert_eq!(
        contact.accepted.as_ref().unwrap().event_id,
        event_id(&reverse_acceptance)
    );
    assert_ne!(contact.state, ContactState::BLOCKED);
}

#[test]
fn selector_overflow_removes_only_exact_direction() {
    let local = account(1);
    let peer = account(2);
    let denied_request = requested(peer, local, 1);
    let surviving_request = requested(local, peer, 2);
    let pair = pair(
        local,
        peer,
        vec![surviving_request.clone()],
        vec![denied_request],
    );
    let overflow = selector_overflow(local, peer, local, 3);

    let result = project(&pair, policies(local, peer, &[&overflow], &pair));

    let contact = result.contact().unwrap();
    assert_eq!(contact.state, ContactState::PENDING);
    assert_eq!(
        contact.requested.as_ref().unwrap().event_id,
        event_id(&surviving_request)
    );
    assert_eq!(result.denied_directions().len(), 1);
    assert_eq!(result.denied_directions()[0].event_account, peer);
    assert_eq!(result.denied_directions()[0].peer_account, local);
}

#[test]
fn projection_input_permutations_converge() {
    let local = account(1);
    let peer = account(2);
    let request = requested(peer, local, 1);
    let acceptance = accepted(local, peer, &request, 2);
    let block = block(local, peer, 3, vec![]);
    let unblock = unblock(local, peer, 4, operation_id(&block));
    let ignore = ignore(local, peer, &request, 5);

    let first_pair = pair(local, peer, vec![acceptance.clone()], vec![request.clone()]);
    let first = project(
        &first_pair,
        policies(local, peer, &[&block, &ignore, &unblock], &first_pair),
    );
    let second_pair = pair(
        local,
        peer,
        vec![acceptance.clone(), acceptance],
        vec![request.clone(), request],
    );
    let second = project(
        &second_pair,
        policies(local, peer, &[&unblock, &ignore, &block], &second_pair),
    );

    assert_eq!(first, second);
    assert_eq!(first.contact().unwrap().state, ContactState::ACCEPTED);
}

fn project(
    public_pair: &RelationshipPairReduction,
    private_policies: PrivateRelationshipPolicyReduction,
) -> RelationshipContactProjection {
    project_relationship_contact(RelationshipContactProjectionInput {
        public_pair,
        private_policies: &private_policies,
    })
    .unwrap()
}

fn policies(
    local: AccountId,
    peer: AccountId,
    operations: &[&AcceptedSourceOperation],
    public_pair: &RelationshipPairReduction,
) -> PrivateRelationshipPolicyReduction {
    reduce_private_relationship_policies(PrivateRelationshipPolicyInput {
        local_account: local,
        peer_account: peer,
        source_operations: operations,
        public_pair,
    })
    .unwrap()
}

fn block(
    local: AccountId,
    peer: AccountId,
    marker: u8,
    operation_parents: Vec<OperationId>,
) -> AcceptedSourceOperation {
    policy(
        local,
        marker,
        PrivateRelationshipPolicyCode::BLOCK,
        encode_canonical_body(&ContactBlocked {
            ext: Default::default(),
            version: WireVersion::new(),
            peer_account: peer,
            request_id: None,
        })
        .unwrap(),
        operation_parents,
        vec![],
    )
}

fn unblock(
    local: AccountId,
    peer: AccountId,
    marker: u8,
    blocked_operation_id: OperationId,
) -> AcceptedSourceOperation {
    policy(
        local,
        marker,
        PrivateRelationshipPolicyCode::UNBLOCK,
        encode_canonical_body(&ContactUnblocked {
            ext: Default::default(),
            version: WireVersion::new(),
            peer_account: peer,
            blocked_operation_id,
        })
        .unwrap(),
        vec![blocked_operation_id],
        vec![],
    )
}

fn ignore(
    local: AccountId,
    peer: AccountId,
    request: &SignedRelationshipEvent,
    marker: u8,
) -> AcceptedSourceOperation {
    policy(
        local,
        marker,
        PrivateRelationshipPolicyCode::IGNORE,
        encode_canonical_body(&RequestIgnored {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: request_id(request),
            peer_account: peer,
            requested_event_id: event_id(request),
        })
        .unwrap(),
        vec![],
        vec![event_id(request)],
    )
}

fn expire(
    local: AccountId,
    peer: AccountId,
    request: &SignedRelationshipEvent,
    marker: u8,
) -> AcceptedSourceOperation {
    policy(
        local,
        marker,
        PrivateRelationshipPolicyCode::EXPIRE,
        encode_canonical_body(&RequestExpired {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: request_id(request),
            peer_account: peer,
            requested_event_id: event_id(request),
            ignored_operation_id: None,
        })
        .unwrap(),
        vec![],
        vec![event_id(request)],
    )
}

fn lane_overflow(
    local: AccountId,
    event_account: AccountId,
    event_peer: AccountId,
    device_id: DeviceId,
    marker: u8,
) -> AcceptedSourceOperation {
    policy(
        local,
        marker,
        PrivateRelationshipPolicyCode::LANE_OVERFLOW,
        encode_canonical_body(&RelationshipLaneOverflowed {
            ext: Default::default(),
            version: WireVersion::new(),
            event_account,
            peer_account: event_peer,
            device_id,
            device_generation: 1,
            witness_hash: RelationshipLaneOverflowWitnessHash::from_bytes([marker; 32]),
        })
        .unwrap(),
        vec![],
        vec![],
    )
}

fn selector_overflow(
    local: AccountId,
    event_account: AccountId,
    event_peer: AccountId,
    marker: u8,
) -> AcceptedSourceOperation {
    policy(
        local,
        marker,
        PrivateRelationshipPolicyCode::SELECTOR_OVERFLOW,
        encode_canonical_body(&RelationshipSelectorOverflowed {
            ext: Default::default(),
            version: WireVersion::new(),
            event_account,
            peer_account: event_peer,
            witness_hash: RelationshipSelectorOverflowWitnessHash::from_bytes([marker; 32]),
        })
        .unwrap(),
        vec![],
        vec![],
    )
}

fn policy(
    local: AccountId,
    marker: u8,
    policy_kind: PrivateRelationshipPolicyCode,
    body: Vec<u8>,
    operation_parents: Vec<OperationId>,
    relationship_parents: Vec<RelationshipEventId>,
) -> AcceptedSourceOperation {
    policy_on_source(
        local,
        marker,
        1,
        None,
        marker,
        policy_kind,
        body,
        operation_parents,
        relationship_parents,
    )
}

#[allow(clippy::too_many_arguments)]
fn policy_on_source(
    local: AccountId,
    device_marker: u8,
    source_seq: u64,
    previous_operation_id: Option<OperationId>,
    marker: u8,
    policy_kind: PrivateRelationshipPolicyCode,
    body: Vec<u8>,
    mut operation_parents: Vec<OperationId>,
    mut relationship_parents: Vec<RelationshipEventId>,
) -> AcceptedSourceOperation {
    operation_parents.sort_unstable();
    relationship_parents.sort_unstable();
    let payload = PrivateRelationshipPolicyPayload {
        ext: Default::default(),
        version: WireVersion::new(),
        policy_kind,
        operation_parents: PrivateOperationParents::new(operation_parents).unwrap(),
        relationship_parents: PrivateRelationshipParents::new(relationship_parents).unwrap(),
        body: PrivateRelationshipPolicyBody::new(body).unwrap(),
    };
    source_operation_on_source(
        local,
        device_marker,
        source_seq,
        previous_operation_id,
        marker,
        encode_canonical_body(&payload).unwrap(),
    )
}

fn source_operation_on_source(
    account_id: AccountId,
    device_marker: u8,
    source_seq: u64,
    previous_operation_id: Option<OperationId>,
    marker: u8,
    payload: Vec<u8>,
) -> AcceptedSourceOperation {
    let id_body = OperationIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id,
        scope_id: ScopeId::from_bytes([10; 32]),
        document_id: DocumentId::from_bytes([11; 32]),
        author_device_id: DeviceId::from_bytes([device_marker; 32]),
        author_device_generation: 1,
        author_manifest_id: ManifestId::from_bytes([13; 32]),
        source_seq,
        previous_operation_id,
        created_at_ms: u64::from(marker),
        carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
        schema_version: 1,
        payload: DomainOperationPayload::new(payload).unwrap(),
    };
    let operation_id = derive_operation_id(&id_body).unwrap();
    AcceptedSourceOperation::new(SignedOp {
        version: WireVersion::new(),
        unsigned: SignedOpUnsigned {
            version: WireVersion::new(),
            operation_id,
            id_body,
        },
        device_signature: Ed25519Signature::from_bytes([marker; 64]),
    })
}

fn operation_id(operation: &AcceptedSourceOperation) -> OperationId {
    operation.operation().unsigned.operation_id
}

fn pair(
    local: AccountId,
    peer: AccountId,
    local_events: Vec<SignedRelationshipEvent>,
    peer_events: Vec<SignedRelationshipEvent>,
) -> RelationshipPairReduction {
    let local_direction = direction(local, peer, local_events);
    let peer_direction = direction(peer, local, peer_events);
    reduce_relationship_pair(RelationshipPairInput {
        local_account: local,
        peer_account: peer,
        local_direction: &local_direction,
        peer_direction: &peer_direction,
    })
    .unwrap()
}

fn direction(
    event_account: AccountId,
    peer_account: AccountId,
    events: Vec<SignedRelationshipEvent>,
) -> RelationshipDirectionReduction {
    let accepted = events
        .into_iter()
        .map(|event| {
            let provenance = RelationshipEventProvenance {
                version: WireVersion::new(),
                event_id: event.unsigned.event_id,
                event_account,
                author_manifest_id: event.unsigned.id_body.author_manifest_id,
                governance_heads: BoundedVec::new(vec![]).unwrap(),
                freeze_governance_ids: BoundedVec::new(vec![]).unwrap(),
            };
            AcceptedRelationshipEvent::from_test(event, provenance)
        })
        .collect();
    RelationshipDirectionReduction::from_test(event_account, peer_account, accepted)
}

fn requested(author: AccountId, peer: AccountId, marker: u8) -> SignedRelationshipEvent {
    let body = RelationshipContactRequested {
        ext: Default::default(),
        version: WireVersion::new(),
        request_id: FriendRequestId::from_bytes([marker; 16]),
        peer_account: peer,
        display_name: hub_core::bounded::BoundedString::new("Peer".to_owned()).unwrap(),
        avatar_included: false,
    };
    event(
        author,
        peer,
        marker,
        RelationshipEventKind::CONTACT_REQUESTED,
        encode_canonical_body(&body).unwrap(),
        vec![],
    )
}

fn accepted(
    author: AccountId,
    peer: AccountId,
    request: &SignedRelationshipEvent,
    marker: u8,
) -> SignedRelationshipEvent {
    let body = RelationshipContactAccepted {
        ext: Default::default(),
        version: WireVersion::new(),
        request_id: request_id(request),
        peer_account: peer,
        requested_event_id: event_id(request),
    };
    event(
        author,
        peer,
        marker,
        RelationshipEventKind::CONTACT_ACCEPTED,
        encode_canonical_body(&body).unwrap(),
        vec![event_id(request)],
    )
}

fn event(
    author: AccountId,
    peer: AccountId,
    marker: u8,
    kind: RelationshipEventKind,
    body: Vec<u8>,
    parents: Vec<RelationshipEventId>,
) -> SignedRelationshipEvent {
    let id_body = RelationshipEventIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: author,
        peer_account: peer,
        author_device_id: DeviceId::from_bytes([marker; 32]),
        author_device_generation: 1,
        author_manifest_id: ManifestId::from_bytes([marker.wrapping_add(10); 32]),
        lane_seq: 1,
        previous_event_id: None,
        causal_parents: RelationshipCausalParents::new(parents).unwrap(),
        created_at_ms: u64::from(marker),
        event_kind: kind,
        event_body: BoundedBytes::new(body).unwrap(),
    };
    let event_id = derive_relationship_event_id(&id_body).unwrap();
    SignedRelationshipEvent {
        version: WireVersion::new(),
        unsigned: RelationshipEventUnsigned {
            version: WireVersion::new(),
            event_id,
            id_body,
        },
        device_signature: Ed25519Signature::from_bytes([marker; 64]),
    }
}

fn request_id(event: &SignedRelationshipEvent) -> FriendRequestId {
    let bytes = event.unsigned.id_body.event_body.as_slice();
    if event.unsigned.id_body.event_kind == RelationshipEventKind::CONTACT_REQUESTED {
        hub_core::codec::decode_canonical_body::<RelationshipContactRequested>(bytes)
            .unwrap()
            .request_id
    } else {
        hub_core::codec::decode_canonical_body::<RelationshipContactAccepted>(bytes)
            .unwrap()
            .request_id
    }
}

fn event_id(event: &SignedRelationshipEvent) -> RelationshipEventId {
    event.unsigned.event_id
}

fn account(marker: u8) -> AccountId {
    AccountId::from_bytes([marker; 32])
}
