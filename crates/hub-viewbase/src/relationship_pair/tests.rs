//! Pure pair projection fixtures use request nodes and signed lane decisions as distinct inputs.
use super::*;
use crate::relationship_test_support::{
    TestEvent, accepted, accepted_after, account, direction, event_id, numbered_request,
    removal_of, removed, request_id, requested, unknown_kind, withdrawn,
};

/// VB-2: 1,500 open requests whose acceptances are chained (each names the previous one)
/// reduce within the work cap: a request's frontier walk stays inside that request and the
/// walks share their visited set, instead of walking each acceptance's whole history
/// (quadratic, past the 1,000,000-step cap).
#[test]
fn many_chained_acceptances_reduce_within_the_work_cap() {
    let local = account(1);
    let peer = account(2);
    let mut local_events = Vec::new();
    let mut peer_events = Vec::new();
    let mut previous: Option<TestEvent> = None;
    for number in 0..1_500_u16 {
        let request = numbered_request(local, peer, number);
        let acceptance = match &previous {
            Some(previous) => accepted_after(peer, local, &request, &[previous], 2),
            None => accepted(peer, local, &request, 2),
        };
        local_events.push(request);
        peer_events.push(acceptance.clone());
        previous = Some(acceptance);
    }
    let result = reduce(
        local,
        peer,
        direction(local, peer, local_events),
        direction(peer, local, peer_events),
    );
    assert!(result.rejected().is_empty());
    let contact = result.contact().unwrap();
    assert_eq!(contact.state, ContactState::ACCEPTED);
    // The last acceptance saw every other one, so it is the only one in the frontier.
    assert_eq!(
        contact.accepted.as_ref().unwrap().event_id,
        event_id(previous.as_ref().unwrap())
    );
}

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

/// Finding #3: an ex-friend cannot revive a removed friendship with an acceptance of the old
/// request that names the removal as a causal parent.
#[test]
fn an_acceptance_after_a_removal_does_not_reopen_the_request() {
    let local = account(1);
    let peer = account(2);
    let request = requested(local, peer, 1);
    let acceptance = accepted(peer, local, &request, 2);
    let removal = removed(local, peer, &acceptance, 3);
    let revival = accepted_after(peer, local, &request, &[&removal], 4);
    let result = reduce(
        local,
        peer,
        direction(local, peer, vec![request.clone(), removal.clone()]),
        direction(peer, local, vec![acceptance.clone(), revival.clone()]),
    );
    assert!(result.contact().is_none());
    assert_eq!(
        result
            .rejected_event(event_id(&revival))
            .map(|event| event.reason),
        Some(RelationshipPairRejectionReason::RequestClosed {
            event_id: event_id(&removal)
        })
    );
    assert!(result.accepted_event(event_id(&acceptance)).is_some());
    assert!(result.accepted_event(event_id(&removal)).is_some());

    // An acceptance of a new request that names the refused revival as a causal parent rests on
    // it and is refused with it; the new request stays pending.
    let second = requested(local, peer, 5);
    let resting = accepted_after(peer, local, &second, &[&revival], 6);
    let cascaded = reduce(
        local,
        peer,
        direction(local, peer, vec![request, removal, second]),
        direction(
            peer,
            local,
            vec![acceptance, revival.clone(), resting.clone()],
        ),
    );
    assert_eq!(cascaded.contact().unwrap().state, ContactState::PENDING);
    assert_eq!(
        cascaded
            .rejected_event(event_id(&resting))
            .map(|event| event.reason),
        Some(RelationshipPairRejectionReason::ParentRejected {
            event_id: event_id(&revival)
        })
    );
}

/// Finding #3: a withdrawn request stays closed, for an acceptance that saw the withdrawal and
/// for one concurrent with it.
#[test]
fn a_withdrawn_request_cannot_be_accepted_later() {
    let local = account(1);
    let peer = account(2);
    let request = requested(peer, local, 1);
    let withdrawal = withdrawn(peer, local, &request, 2);
    let later = accepted_after(local, peer, &request, &[&withdrawal], 3);
    let concurrent = accepted(local, peer, &request, 4);
    let result = reduce(
        local,
        peer,
        direction(local, peer, vec![later.clone(), concurrent.clone()]),
        direction(peer, local, vec![request, withdrawal.clone()]),
    );
    assert!(result.contact().is_none());
    for acceptance in [&later, &concurrent] {
        assert_eq!(
            result
                .rejected_event(event_id(acceptance))
                .map(|event| event.reason),
            Some(RelationshipPairRejectionReason::RequestClosed {
                event_id: event_id(&withdrawal)
            })
        );
    }
}

/// A new request after an unfriend starts a new friendship, and re-requests from both sides
/// show as pending, while the old request stays closed.
#[test]
fn a_new_request_after_an_unfriend_still_works() {
    let local = account(1);
    let peer = account(2);
    let first = requested(local, peer, 1);
    let first_acceptance = accepted(peer, local, &first, 2);
    let removal = removed(peer, local, &first_acceptance, 3);
    let revival = accepted_after(peer, local, &first, &[&removal], 4);

    let local_again = requested(local, peer, 5);
    let peer_again = requested(peer, local, 6);
    let both_pending = reduce(
        local,
        peer,
        direction(local, peer, vec![first.clone(), local_again.clone()]),
        direction(
            peer,
            local,
            vec![
                first_acceptance.clone(),
                removal.clone(),
                revival.clone(),
                peer_again.clone(),
            ],
        ),
    );
    assert_eq!(both_pending.contact().unwrap().state, ContactState::PENDING);

    let second_acceptance = accepted(peer, local, &local_again, 7);
    let friends = reduce(
        local,
        peer,
        direction(local, peer, vec![first, local_again.clone()]),
        direction(
            peer,
            local,
            vec![
                first_acceptance,
                removal,
                revival.clone(),
                second_acceptance.clone(),
            ],
        ),
    );
    let contact = friends.contact().unwrap();
    assert_eq!(contact.state, ContactState::ACCEPTED);
    assert_eq!(
        contact.accepted.as_ref().unwrap().event_id,
        event_id(&second_acceptance)
    );
    assert_eq!(
        contact.requested.as_ref().unwrap().event_id,
        event_id(&local_again)
    );
    assert!(friends.rejected_event(event_id(&revival)).is_some());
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
