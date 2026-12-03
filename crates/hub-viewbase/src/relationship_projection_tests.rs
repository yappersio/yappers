use hub_core::{
    codec::encode_canonical_body,
    governance::{
        DomainOperationPayload, OperationIdBody, SignedOp, SignedOpUnsigned, derive_operation_id,
    },
    ids::{AccountId, DeviceId, DocumentId, ManifestId, OperationId, RelationshipEventId, ScopeId},
    limits::ALLOWED_CLOCK_SKEW_MS,
    relationship_policy::{
        ContactBlocked, ContactUnblocked, PrivateOperationParents, PrivateRelationshipParents,
        PrivateRelationshipPolicyBody, PrivateRelationshipPolicyPayload, RequestExpired,
        RequestIgnored,
    },
    wire::{
        ContactState, DeviceOperationKind, Ed25519Signature, PrivateRelationshipPolicyCode,
        WireVersion,
    },
};

use crate::{
    relationship_pair::{
        RelationshipPairInput, RelationshipPairReduction, reduce_relationship_pair,
    },
    relationship_private::{
        PrivateRelationshipPolicyInput, PrivateRelationshipPolicyReduction,
        reduce_private_relationship_policies,
    },
    relationship_projection::{
        IGNORE_COOLDOWN_MS, RelationshipContactProjection, RelationshipContactProjectionInput,
        UNANSWERED_REQUEST_LIFETIME_MS, project_relationship_contact,
    },
    source::AcceptedSourceOperation,
};

#[test]
fn a_block_that_named_no_request_still_ends_the_old_friendship() {
    let local = account(1);
    let peer = account(2);
    let request = requested_at(peer, local, 1, 1_000);
    let acceptance = accepted(local, peer, &request, 2);
    let friends = pair(local, peer, vec![acceptance], vec![request.clone()]);
    let block = block_at(local, peer, 3, 400_000, vec![]);

    let blocked = project(&friends, policies(local, peer, &[&block], &friends));
    let blocked_contact = blocked.contact().unwrap();
    assert_eq!(blocked_contact.state, ContactState::BLOCKED);
    assert_eq!(
        blocked_contact.private_policy_operation_id,
        Some(operation_id(&block))
    );

    let unblock = unblock_at(local, peer, 4, 500_000, operation_id(&block));
    let restored = project(
        &friends,
        policies(local, peer, &[&unblock, &block], &friends),
    );
    assert!(
        restored.contact().is_none(),
        "a block a device signed without the request still ends the old generation"
    );

    let renewed = requested_at(local, peer, 5, 600_000);
    let renewed_pair = pair(local, peer, vec![renewed.clone()], vec![request]);
    let pending = project(
        &renewed_pair,
        policies(local, peer, &[&unblock, &block], &renewed_pair),
    );
    assert_eq!(
        pending.contact().unwrap().state,
        ContactState::PENDING,
        "only a request signed after the unblock starts again"
    );
    assert_eq!(
        pending.contact().unwrap().request_id,
        Some(request_id(&renewed))
    );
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

/// A block ends every request of the pair, not only the ones it named: with crossing requests a
/// partial name (a policy signed before the other request arrived) leaves no contact after the
/// unblock either, just as the complete name does.
#[test]
fn a_block_ends_every_crossing_request_even_when_it_named_one() {
    let local = account(1);
    let peer = account(2);
    let from_peer = requested_at(peer, local, 1, 1_000);
    let from_local = requested_at(local, peer, 2, 2_000);
    let acceptance = accepted(peer, local, &from_local, 3);
    let crossing = pair(
        local,
        peer,
        vec![from_local.clone()],
        vec![from_peer.clone(), acceptance],
    );
    let block_naming = |marker: u8, created_at_ms: u64, requests: Vec<RelationshipEventId>| {
        policy_at(
            local,
            marker,
            created_at_ms,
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

    let partial = block_naming(4, 400_000, vec![event_id(&from_peer)]);
    let partial_unblock = unblock_at(local, peer, 5, 500_000, operation_id(&partial));
    let restored = project(
        &crossing,
        policies(local, peer, &[&partial_unblock, &partial], &crossing),
    );
    assert!(
        restored.contact().is_none(),
        "the request the partial block did not name is still of the ended generation"
    );

    let complete = block_naming(
        6,
        600_000,
        vec![event_id(&from_peer), event_id(&from_local)],
    );
    let complete_unblock = unblock_at(local, peer, 7, 700_000, operation_id(&complete));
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
    let first = policy_on_source(
        local,
        10,
        1,
        None,
        1,
        1,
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
        source_operation_on_source(local, 10, 2, Some(operation_id(&first)), 2, 2, vec![0xff]);
    let second = policy_on_source(
        local,
        10,
        3,
        Some(operation_id(&middle)),
        3,
        3,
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
    let unblock_second = unblock(local, peer, 4, operation_id(&second));
    let request = requested(peer, local, 5);
    let acceptance = accepted(local, peer, &request, 6);
    let pair = pair(local, peer, vec![acceptance], vec![request]);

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

/// US-05: a new request the peer made within 7 days of the ignore is filed silently with the
/// ignored one -- the contact stays ignored, with no pending inbound request (no notification,
/// no slot of the pending window) -- whichever order the two arrive in.
#[test]
fn an_ignored_accounts_new_request_stays_silent_for_7_days() {
    let local = account(1);
    let peer = account(2);
    let first = requested(peer, local, 1);
    let ignore = ignore(local, peer, &first, 2);
    // The ignore is signed at 2 ms.
    let within = requested_at(peer, local, 3, 2 + IGNORE_COOLDOWN_MS - 1);
    let pair = pair(local, peer, vec![], vec![first.clone(), within.clone()]);

    let result = project(&pair, policies(local, peer, &[&ignore], &pair));
    let contact = result.contact().unwrap();
    assert_eq!(contact.state, ContactState::IGNORED);
    assert_eq!(contact.request_id, Some(request_id(&first)));
    assert!(!result.pending_inbound());

    let after = requested_at(peer, local, 4, 2 + IGNORE_COOLDOWN_MS);
    let pair = pair_with(local, peer, &[&first, &within, &after]);
    let result = project(&pair, policies(local, peer, &[&ignore], &pair));
    let contact = result.contact().unwrap();
    assert_eq!(contact.state, ContactState::PENDING, "7 days on, it shows");
    assert_eq!(contact.request_id, Some(request_id(&after)));
    assert!(result.pending_inbound());
}

/// CLK-A12: an ignore signed on a clock running years ahead holds the peer's later requests for
/// no longer than the ignored request's own lifetime plus the cooldown, never for years.
#[test]
fn a_future_dated_ignore_does_not_silence_requests_for_years() {
    let local = account(1);
    let peer = account(2);
    let first = requested_at(peer, local, 1, DAY_MS);
    let years_ahead = DAY_MS + 5 * 365 * DAY_MS;
    let ignore = policy_at(
        local,
        2,
        years_ahead,
        PrivateRelationshipPolicyCode::IGNORE,
        encode_canonical_body(&RequestIgnored {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: request_id(&first),
            peer_account: peer,
            requested_event_id: event_id(&first),
        })
        .unwrap(),
        vec![],
        vec![event_id(&first)],
    );
    let later = DAY_MS + UNANSWERED_REQUEST_LIFETIME_MS + IGNORE_COOLDOWN_MS;
    let after = requested_at(peer, local, 3, later);
    let pair = pair_with(local, peer, &[&first, &after]);
    let result = project(&pair, policies(local, peer, &[&ignore], &pair));
    let contact = result.contact().unwrap();
    assert_eq!(contact.state, ContactState::PENDING);
    assert_eq!(contact.request_id, Some(request_id(&after)));
    assert!(result.pending_inbound());
}

const DAY_MS: u64 = 24 * 60 * 60 * 1_000;

/// F1 (US-05): the stock "send again" withdraws the ignored request and makes a new one. The
/// withdrawal closes the ignored request, but the ignore still holds: the new request made
/// within 7 days stays silent.
#[test]
fn withdraw_and_send_again_during_the_hold_stays_silent() {
    let local = account(1);
    let peer = account(2);
    let first = requested(peer, local, 1);
    let ignore = ignore(local, peer, &first, 2);
    let withdrawal = withdrawn(peer, local, &first, 3);
    let again = requested_at(peer, local, 4, 2 + IGNORE_COOLDOWN_MS - 1);
    let pair = pair_with(local, peer, &[&first, &withdrawal, &again]);

    let result = project(&pair, policies(local, peer, &[&ignore], &pair));
    assert!(!result.pending_inbound());
    assert_ne!(
        result.contact().map(|contact| contact.state),
        Some(ContactState::PENDING)
    );
}

fn pair_with(
    local: AccountId,
    peer: AccountId,
    requests: &[&crate::relationship_test_support::TestEvent],
) -> RelationshipPairReduction {
    pair(
        local,
        peer,
        vec![],
        requests.iter().map(|request| (*request).clone()).collect(),
    )
}

/// Test 0.0.1 #62: a new request past the ignore's cooldown (US-05) shows as pending, not
/// hidden behind the old ignored request; expiring the ignored request alone leaves no contact.
#[test]
fn a_new_request_after_an_ignore_shows_pending() {
    let local = account(1);
    let peer = account(2);
    let first = requested(peer, local, 1);
    let ignore = ignore(local, peer, &first, 2);
    let second = requested_at(peer, local, 3, 2 + IGNORE_COOLDOWN_MS);
    let pair = pair(local, peer, vec![], vec![first.clone(), second.clone()]);

    let result = project(&pair, policies(local, peer, &[&ignore], &pair));
    let contact = result.contact().unwrap();
    assert_eq!(contact.state, ContactState::PENDING);
    assert_eq!(contact.request_id, Some(request_id(&second)));

    let only_first = pair_of_one(local, peer, &first);
    let removed = policy(
        local,
        4,
        PrivateRelationshipPolicyCode::EXPIRE,
        encode_canonical_body(&RequestExpired {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: request_id(&first),
            peer_account: peer,
            requested_event_id: event_id(&first),
            ignored_operation_id: Some(operation_id(&ignore)),
        })
        .unwrap(),
        vec![operation_id(&ignore)],
        vec![event_id(&first)],
    );
    let result = project(
        &only_first,
        policies(local, peer, &[&removed, &ignore], &only_first),
    );
    assert!(result.contact().is_none());
}

fn pair_of_one(
    local: AccountId,
    peer: AccountId,
    request: &crate::relationship_test_support::TestEvent,
) -> RelationshipPairReduction {
    pair(local, peer, vec![], vec![request.clone()])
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
fn projection_input_permutations_converge() {
    let local = account(1);
    let peer = account(2);
    let block = block(local, peer, 1, vec![]);
    let unblock = unblock(local, peer, 2, operation_id(&block));
    let request = requested(peer, local, 3);
    let acceptance = accepted(local, peer, &request, 4);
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
    block_at(local, peer, marker, u64::from(marker), operation_parents)
}

fn block_at(
    local: AccountId,
    peer: AccountId,
    marker: u8,
    created_at_ms: u64,
    operation_parents: Vec<OperationId>,
) -> AcceptedSourceOperation {
    policy_at(
        local,
        marker,
        created_at_ms,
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
    unblock_at(local, peer, marker, u64::from(marker), blocked_operation_id)
}

fn unblock_at(
    local: AccountId,
    peer: AccountId,
    marker: u8,
    created_at_ms: u64,
    blocked_operation_id: OperationId,
) -> AcceptedSourceOperation {
    policy_at(
        local,
        marker,
        created_at_ms,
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
    request: &crate::relationship_test_support::TestEvent,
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
    request: &crate::relationship_test_support::TestEvent,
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

fn policy(
    local: AccountId,
    marker: u8,
    policy_kind: PrivateRelationshipPolicyCode,
    body: Vec<u8>,
    operation_parents: Vec<OperationId>,
    relationship_parents: Vec<RelationshipEventId>,
) -> AcceptedSourceOperation {
    policy_at(
        local,
        marker,
        u64::from(marker),
        policy_kind,
        body,
        operation_parents,
        relationship_parents,
    )
}

fn policy_at(
    local: AccountId,
    marker: u8,
    created_at_ms: u64,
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
        created_at_ms,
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
    created_at_ms: u64,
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
        created_at_ms,
        encode_canonical_body(&payload).unwrap(),
    )
}

fn source_operation_on_source(
    account_id: AccountId,
    device_marker: u8,
    source_seq: u64,
    previous_operation_id: Option<OperationId>,
    marker: u8,
    created_at_ms: u64,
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
        created_at_ms,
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
    local_events: Vec<crate::relationship_test_support::TestEvent>,
    peer_events: Vec<crate::relationship_test_support::TestEvent>,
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

use crate::relationship_test_support::{
    accepted, accepted_after, account, direction, event_id, removed, removed_after, removed_at,
    request_id, requested, requested_at, withdrawn,
};

/// The pair reduction and the projection share one definition of closed: a removal that rests
/// on a refused revival is refused with it, yet still closes its own request in both.
#[test]
fn a_closure_refused_with_a_revival_still_closes_its_request_in_both() {
    let local = account(1);
    let peer = account(2);
    let first = requested(local, peer, 1);
    let first_acceptance = accepted(peer, local, &first, 2);
    let first_removal = removed(local, peer, &first_acceptance, 3);
    let revival = accepted_after(peer, local, &first, &[&first_removal], 4);
    let second = requested(local, peer, 5);
    let second_acceptance = accepted(peer, local, &second, 6);
    let second_removal = removed_after(peer, local, &second_acceptance, &[&revival], 7);
    let pair = pair(
        local,
        peer,
        vec![first, first_removal, second],
        vec![
            first_acceptance,
            revival,
            second_acceptance,
            second_removal.clone(),
        ],
    );
    assert!(pair.rejected_event(event_id(&second_removal)).is_some());
    assert!(pair.contact().is_none());
    let projection = project(&pair, policies(local, peer, &[], &pair));
    assert!(projection.contact().is_none());
}

/// Finding #3: a removed friendship stays removed in the contact projection when the ex-friend
/// signs a new acceptance of the old request on top of the removal.
#[test]
fn a_revived_acceptance_after_a_removal_projects_no_contact() {
    let local = account(1);
    let peer = account(2);
    let request = requested(local, peer, 1);
    let acceptance = accepted(peer, local, &request, 2);
    let removal = removed(local, peer, &acceptance, 3);
    let revival = accepted_after(peer, local, &request, &[&removal], 4);
    let pair = pair(
        local,
        peer,
        vec![request, removal],
        vec![acceptance, revival],
    );
    let projection = project(&pair, policies(local, peer, &[], &pair));
    assert!(projection.contact().is_none());
}

#[test]
fn an_outgoing_display_winner_cannot_hide_an_inbound_pending_slot() {
    let local = account(1);
    let peer = account(2);
    let inbound = requested(peer, local, 1);
    let outbound = requested(local, peer, 2);
    let pair = pair(local, peer, vec![outbound], vec![inbound]);
    let projection = project(&pair, policies(local, peer, &[], &pair));
    assert_eq!(
        projection
            .contact()
            .unwrap()
            .requested
            .as_ref()
            .unwrap()
            .event_account,
        local
    );
    assert!(projection.pending_inbound());
}

#[test]
fn accepting_a_crossed_request_releases_its_pending_inbound_slot() {
    let local = account(1);
    let peer = account(2);
    let inbound = requested(peer, local, 1);
    let outbound = requested(local, peer, 2);
    let acceptance = accepted(local, peer, &inbound, 3);
    let pair = pair(local, peer, vec![outbound, acceptance], vec![inbound]);
    let projection = project(&pair, policies(local, peer, &[], &pair));
    assert_eq!(projection.contact().unwrap().state, ContactState::ACCEPTED);
    assert!(!projection.pending_inbound());
}

/// A block or an unblock ends the pair's earlier request generation even when the policy did
/// not name the request -- a device was offline while it was signed. A renewed request after
/// the unblock is the only pending one, and no old row can win the contact.
#[test]
fn a_block_and_unblock_end_requests_the_policy_did_not_name() {
    let local = account(1);
    let peer = account(2);
    let old_inbound = requested_at(peer, local, 9, 1_000);
    let old_outbound = requested_at(local, peer, 8, 8_000);
    let block = block_at(local, peer, 10, 400_000, vec![]);
    let unblock = unblock_at(local, peer, 11, 500_000, operation_id(&block));
    let renewed = requested_at(peer, local, 1, 600_000);
    let pair = pair(
        local,
        peer,
        vec![old_outbound],
        vec![old_inbound, renewed.clone()],
    );

    let projection = project(&pair, policies(local, peer, &[&unblock, &block], &pair));
    let contact = projection
        .contact()
        .expect("the renewed request is pending");
    assert_eq!(contact.state, ContactState::PENDING);
    assert_eq!(contact.request_id, Some(request_id(&renewed)));
    assert!(projection.pending_inbound());
}

/// An ignore signed before a later block or unblock is part of the ended generation: it cannot
/// silence the pair's renewed request for the rest of its seven-day cooldown.
#[test]
fn an_ignore_before_a_block_does_not_silence_the_new_generation() {
    let local = account(1);
    let peer = account(2);
    let old = requested_at(peer, local, 9, 1_000);
    let ignore = ignore(local, peer, &old, 2);
    let block = block_at(local, peer, 3, 400_000, vec![]);
    let unblock = unblock_at(local, peer, 4, 500_000, operation_id(&block));
    let renewed = requested_at(peer, local, 1, 600_000);
    let pair = pair(local, peer, vec![], vec![old, renewed.clone()]);

    let projection = project(
        &pair,
        policies(local, peer, &[&unblock, &block, &ignore], &pair),
    );
    let contact = projection.contact().expect("the renewed request shows");
    assert_eq!(contact.state, ContactState::PENDING);
    assert_eq!(contact.request_id, Some(request_id(&renewed)));
    assert!(projection.pending_inbound());
}

/// A removal ends the pair's earlier request generation like a block does: an old crossing
/// request cannot pair with a request made after the friendship was removed.
#[test]
fn a_removal_ends_the_pairs_earlier_request_generation() {
    let local = account(1);
    let peer = account(2);
    let first = requested_at(local, peer, 9, 1_000);
    let old_inbound = requested_at(peer, local, 8, 1_000);
    let acceptance = accepted(peer, local, &first, 2);
    let removal = removed_at(peer, local, &acceptance, 3, 400_000);
    let renewed = requested_at(local, peer, 1, 600_000);
    let pair = pair(
        local,
        peer,
        vec![first.clone(), renewed.clone()],
        vec![old_inbound, acceptance, removal],
    );

    let projection = project(&pair, policies(local, peer, &[], &pair));
    let contact = projection
        .contact()
        .expect("the renewed request is pending");
    assert_eq!(contact.state, ContactState::PENDING);
    assert_eq!(contact.request_id, Some(request_id(&renewed)));
    assert!(!projection.pending_inbound());
}

/// A peer four minutes behind our clock still signed this request after our unblock: the
/// shared skew allowance makes it current, and the friendship stands.
#[test]
fn a_four_minute_slow_peer_request_after_the_unblock_is_current() {
    let local = account(1);
    let peer = account(2);
    let unblock_ms = 10 * ALLOWED_CLOCK_SKEW_MS;
    let block_ms = unblock_ms - 2 * ALLOWED_CLOCK_SKEW_MS;
    let request = requested_at(peer, local, 1, unblock_ms - 4 * 60 * 1_000);
    let acceptance = accepted(local, peer, &request, 2);
    let block = block_at(local, peer, 3, block_ms, vec![]);
    let unblock = unblock_at(local, peer, 4, unblock_ms, operation_id(&block));
    let pair = pair(local, peer, vec![acceptance], vec![request.clone()]);

    let projection = project(&pair, policies(local, peer, &[&unblock, &block], &pair));
    let contact = projection.contact().expect("the fresh request is current");
    assert_eq!(contact.state, ContactState::ACCEPTED);
    assert_eq!(contact.request_id, Some(request_id(&request)));
}

/// A request signed twenty minutes before the unblock is outside the skew window and stays in
/// the ended generation.
#[test]
fn a_twenty_minute_old_request_before_the_unblock_is_not_current() {
    let local = account(1);
    let peer = account(2);
    let unblock_ms = 10 * ALLOWED_CLOCK_SKEW_MS;
    let block_ms = unblock_ms - 25 * 60 * 1_000;
    let request = requested_at(peer, local, 1, unblock_ms - 20 * 60 * 1_000);
    let block = block_at(local, peer, 2, block_ms, vec![]);
    let unblock = unblock_at(local, peer, 3, unblock_ms, operation_id(&block));
    let pair = pair(local, peer, vec![], vec![request]);

    let projection = project(&pair, policies(local, peer, &[&unblock, &block], &pair));
    assert!(
        projection.contact().is_none(),
        "a request twenty minutes before the unblock is of the ended generation"
    );
    assert!(!projection.pending_inbound());
}

/// While a block stands, even a request inside the skew window stays hidden; the allowance
/// applies only after the unblock.
#[test]
fn an_active_block_hides_a_request_inside_the_skew_window() {
    let local = account(1);
    let peer = account(2);
    let block_ms = 10 * ALLOWED_CLOCK_SKEW_MS;
    let request = requested_at(peer, local, 1, block_ms - 4 * 60 * 1_000);
    let block = block_at(local, peer, 2, block_ms, vec![]);
    let pair = pair(local, peer, vec![], vec![request]);

    let projection = project(&pair, policies(local, peer, &[&block], &pair));
    let contact = projection.contact().unwrap();
    assert_eq!(contact.state, ContactState::BLOCKED);
    assert_eq!(
        contact.private_policy_operation_id,
        Some(operation_id(&block))
    );
    assert!(!projection.pending_inbound());
}

/// Never-brick R8 (2026-11-29): one peer blocked and unblocked for twice the old 4,096-policy
/// bound still reduces and projects (the account's own policies are not capped, and each
/// block's closed requests are found once, not by re-walking every earlier block). The last
/// unblock leaves no contact; one more block blocks.
#[test]
fn block_unblock_history_past_twice_the_old_bound_still_projects() {
    let local = account(1);
    let peer = account(2);
    let request = requested(peer, local, 1);
    let acceptance = accepted(local, peer, &request, 2);
    let friends = pair(local, peer, vec![acceptance], vec![request.clone()]);
    let body_block = encode_canonical_body(&ContactBlocked {
        ext: Default::default(),
        version: WireVersion::new(),
        peer_account: peer,
        request_id: None,
    })
    .unwrap();
    let mut operations: Vec<AcceptedSourceOperation> = Vec::new();
    let push = |operations: &mut Vec<AcceptedSourceOperation>,
                kind,
                body: Vec<u8>,
                parents: Vec<OperationId>,
                relationship| {
        let seq = operations.len() as u64 + 1;
        let previous = operations.last().map(operation_id);
        let operation = policy_on_source(
            local,
            1,
            seq,
            previous,
            1,
            10 + seq,
            kind,
            body,
            parents,
            relationship,
        );
        let id = operation_id(&operation);
        operations.push(operation);
        id
    };
    let mut last_unblock = None;
    for cycle in 0..4_097 {
        let relationship = if cycle == 0 {
            vec![event_id(&request)]
        } else {
            vec![]
        };
        let block = push(
            &mut operations,
            PrivateRelationshipPolicyCode::BLOCK,
            body_block.clone(),
            last_unblock.into_iter().collect(),
            relationship,
        );
        let unblock_body = encode_canonical_body(&ContactUnblocked {
            ext: Default::default(),
            version: WireVersion::new(),
            peer_account: peer,
            blocked_operation_id: block,
        })
        .unwrap();
        last_unblock = Some(push(
            &mut operations,
            PrivateRelationshipPolicyCode::UNBLOCK,
            unblock_body,
            vec![block],
            vec![],
        ));
    }
    let all: Vec<_> = operations.iter().collect();
    assert!(all.len() > 2 * 4_096);
    let unblocked = project(&friends, policies(local, peer, &all, &friends));
    assert_eq!(unblocked.contact(), None);

    push(
        &mut operations,
        PrivateRelationshipPolicyCode::BLOCK,
        body_block,
        last_unblock.into_iter().collect(),
        vec![],
    );
    let all: Vec<_> = operations.iter().collect();
    let blocked = project(&friends, policies(local, peer, &all, &friends));
    assert_eq!(blocked.contact().unwrap().state, ContactState::BLOCKED);
}
