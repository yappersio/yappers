//! Pure pair projection fixtures use request nodes and signed lane decisions as distinct inputs.
use super::*;
use crate::relationship_test_support::{
    accepted, account, direction, event_id, removal_of, removed, request_id, requested,
    unknown_kind, withdrawn,
};

#[test]
fn inbound_request_then_matching_acceptance_projects_friendship() {
    let local = account(1);
    let peer = account(2);
    let first_request = requested(peer, local, 1);
    let accepted = accepted(local, peer, &first_request, 2);
    let result = reduce(
        local,
        peer,
        direction(local, peer, vec![accepted.clone()]),
        direction(peer, local, vec![first_request.clone()]),
    );
    let contact = result.contact().unwrap();
    assert_eq!(contact.state, ContactState::ACCEPTED);
    assert_eq!(
        contact.requested.as_ref().unwrap().event_id,
        event_id(&first_request)
    );
    assert_eq!(
        contact.accepted.as_ref().unwrap().event_id,
        event_id(&accepted)
    );
    assert_eq!(result.accepted().len(), 2);
    assert!(result.buffered().is_empty());
    assert!(result.rejected().is_empty());
}

#[test]
fn request_pending_missing_parent_and_wrong_direction_fail_closed() {
    let local = account(1);
    let peer = account(2);
    let first_request = requested(peer, local, 1);
    let pending = reduce(
        local,
        peer,
        direction(local, peer, vec![]),
        direction(peer, local, vec![first_request.clone()]),
    );
    assert_eq!(pending.contact().unwrap().state, ContactState::PENDING);

    let missing_request = requested(peer, local, 9);
    let orphan = accepted(local, peer, &missing_request, 2);
    let missing = reduce(
        local,
        peer,
        direction(local, peer, vec![orphan.clone()]),
        direction(peer, local, vec![]),
    );
    assert!(missing.contact().is_none());
    assert_eq!(
        missing.buffered()[0].reason,
        RelationshipPairBufferReason::MissingParent {
            event_id: event_id(&missing_request)
        }
    );

    let forged = accepted(peer, local, &first_request, 3);
    let rejected = reduce(
        local,
        peer,
        direction(local, peer, vec![]),
        direction(peer, local, vec![first_request.clone(), forged.clone()]),
    );
    assert_eq!(rejected.contact().unwrap().state, ContactState::PENDING);
    assert!(rejected.rejected().iter().any(|event| {
        event.event_id == event_id(&forged)
            && matches!(
                event.reason,
                RelationshipPairRejectionReason::AuthorDirectionMismatch { .. }
            )
    }));
}

#[test]
fn withdraw_and_remove_close_only_their_request() {
    let local = account(1);
    let peer = account(2);
    let first = requested(peer, local, 1);
    let withdrawal = withdrawn(peer, local, &first, 2);
    let closed = reduce(
        local,
        peer,
        direction(local, peer, vec![]),
        direction(peer, local, vec![first.clone(), withdrawal]),
    );
    assert!(closed.contact().is_none());

    let second = requested(peer, local, 3);
    let acceptance = accepted(local, peer, &second, 4);
    let removal = removed(peer, local, &acceptance, 5);
    let removed = reduce(
        local,
        peer,
        direction(local, peer, vec![acceptance]),
        direction(peer, local, vec![second, removal]),
    );
    assert!(removed.contact().is_none());
}

#[test]
fn pair_input_permutations_converge() {
    let local = account(1);
    let peer = account(2);
    let request = requested(peer, local, 1);
    let acceptance = accepted(local, peer, &request, 2);
    let baseline = reduce(
        local,
        peer,
        direction(local, peer, vec![acceptance.clone()]),
        direction(peer, local, vec![request.clone()]),
    );
    let permuted = reduce(
        local,
        peer,
        direction(local, peer, vec![acceptance.clone(), acceptance]),
        direction(peer, local, vec![request.clone(), request]),
    );
    assert_eq!(baseline, permuted);
}

#[test]
fn equal_precedence_uses_v1_canonical_event_tuple() {
    let local = account(1);
    let peer = account(2);
    let first = requested(peer, local, 1);
    let second = requested(peer, local, 2);
    let expected = event_id(&first).max(event_id(&second));
    let reduction = reduce(
        local,
        peer,
        direction(local, peer, vec![]),
        direction(peer, local, vec![second, first]),
    );
    assert_eq!(
        reduction
            .contact()
            .unwrap()
            .requested
            .as_ref()
            .unwrap()
            .event_id,
        expected
    );
}

#[test]
fn an_event_of_a_newer_kind_links_its_lane_without_effect() {
    let local = account(1);
    let peer = account(2);
    let request = requested(peer, local, 1);
    let acceptance = accepted(local, peer, &request, 2);
    let newer = unknown_kind(local, peer, &acceptance, 3);
    let result = reduce(
        local,
        peer,
        direction(local, peer, vec![acceptance.clone(), newer.clone()]),
        direction(peer, local, vec![request.clone()]),
    );
    assert_eq!(result.contact().unwrap().state, ContactState::ACCEPTED);
    assert!(result.accepted_event(event_id(&newer)).is_none());
    assert_eq!(result.accepted().len(), 2);
    assert!(result.buffered().is_empty());
    assert!(result.rejected().is_empty());

    // A known event never reads it as the event it selects: a removal naming it is rejected.
    let removal = removal_of(peer, local, &newer, request_id(&acceptance), 4);
    let selecting = reduce(
        local,
        peer,
        direction(local, peer, vec![acceptance, newer.clone()]),
        direction(peer, local, vec![request, removal.clone()]),
    );
    assert_eq!(selecting.contact().unwrap().state, ContactState::ACCEPTED);
    assert_eq!(
        selecting.rejected_event(event_id(&removal)).unwrap().reason,
        RelationshipPairRejectionReason::WrongReferencedKind {
            event_id: event_id(&newer)
        }
    );
}

fn reduce(
    local: AccountId,
    peer: AccountId,
    local_direction: RelationshipDirectionReduction,
    peer_direction: RelationshipDirectionReduction,
) -> RelationshipPairReduction {
    reduce_relationship_pair(RelationshipPairInput {
        local_account: local,
        peer_account: peer,
        local_direction: &local_direction,
        peer_direction: &peer_direction,
    })
    .unwrap()
}
