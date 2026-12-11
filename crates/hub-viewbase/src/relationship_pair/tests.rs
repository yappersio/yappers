//! Pure pair projection fixtures use request nodes and signed lane decisions as distinct inputs.
use super::*;
use crate::relationship_test_support::{
    TestEvent, accepted, accepted_after, account, direction, event_id, incarnation_of,
    numbered_request, removal_of, removed, request_id, requested, requested_at,
    requested_superseding, unknown_kind, withdrawn,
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

/// ADR 0065: a closing event changes nothing in the pair and passes its lane's order through: a
/// removal in the next epoch, naming the closing event, ends the friendship accepted in the
/// epoch before, exactly as without epochs. A closing event whose earlier history the holder
/// lacks leaves nothing waiting.
#[test]
fn a_lane_closing_event_links_its_epochs_without_effect() {
    let local = account(1);
    let peer = account(2);
    let request = requested(peer, local, 1);
    let acceptance = accepted(local, peer, &request, 2);
    let closing = lane_closing_after(
        local,
        peer,
        event_id(&acceptance),
        incarnation_of(&acceptance),
        3,
    );
    let removal = in_next_epoch(removed(local, peer, &acceptance, 4), &closing);
    let result = reduce(
        local,
        peer,
        direction(
            local,
            peer,
            vec![acceptance.clone(), closing.clone(), removal.clone()],
        ),
        direction(peer, local, vec![request.clone()]),
    );
    assert_eq!(result.contact(), None);
    assert!(result.accepted_event(event_id(&removal)).is_some());
    assert!(result.accepted_event(event_id(&closing)).is_none());
    assert!(result.buffered().is_empty() && result.rejected().is_empty());

    let second = requested(peer, local, 6);
    let gap_closing = lane_closing_after(
        local,
        peer,
        RelationshipEventId::from_bytes([77; 32]),
        incarnation_of(&second),
        5,
    );
    let second_acceptance = in_next_epoch(accepted(local, peer, &second, 7), &gap_closing);
    let after_gap = reduce(
        local,
        peer,
        direction(local, peer, vec![gap_closing, second_acceptance.clone()]),
        direction(peer, local, vec![second]),
    );
    assert_eq!(after_gap.contact().unwrap().state, ContactState::ACCEPTED);
    assert!(after_gap.buffered().is_empty());
}

fn lane_closing_after(
    author: AccountId,
    peer: AccountId,
    previous: RelationshipEventId,
    incarnation: RelationshipEventId,
    marker: u8,
) -> TestEvent {
    use hub_core::{
        bounded::{BoundedBytes, BoundedVec},
        codec::encode_canonical_body,
        ids::{DeviceId, ManifestId},
        relationship::{
            RelationshipEventIdBody, RelationshipEventUnsigned, RelationshipLaneClosed,
            SignedRelationshipEvent, derive_relationship_event_id,
        },
        wire::{Ed25519Signature, RelationshipEventKind},
    };
    let id_body = RelationshipEventIdBody {
        ext: hub_core::relationship::RelationshipEventIdExtensions::at(incarnation, 0, None),
        version: WireVersion::new(),
        account_id: author,
        peer_account: peer,
        author_device_id: DeviceId::from_bytes([marker; 32]),
        author_device_generation: 1,
        author_manifest_id: ManifestId::from_bytes([marker; 32]),
        lane_seq: 64,
        previous_event_id: Some(previous),
        causal_parents: BoundedVec::new(Vec::new()).unwrap(),
        created_at_ms: u64::from(marker),
        event_kind: RelationshipEventKind::LANE_CLOSED,
        event_body: BoundedBytes::new(
            encode_canonical_body(&RelationshipLaneClosed {
                version: WireVersion::new(),
                peer_account: peer,
                ext: Default::default(),
            })
            .unwrap(),
        )
        .unwrap(),
    };
    TestEvent::Lane(SignedRelationshipEvent {
        version: WireVersion::new(),
        unsigned: RelationshipEventUnsigned {
            version: WireVersion::new(),
            event_id: derive_relationship_event_id(&id_body).unwrap(),
            id_body,
        },
        device_signature: Ed25519Signature::from_bytes([marker; 64]),
    })
}

/// `event` moved to the first place of the epoch after `closing`, naming it.
fn in_next_epoch(event: TestEvent, closing: &TestEvent) -> TestEvent {
    use hub_core::relationship::{
        RelationshipCausalParents, RelationshipEventIdExtensions, derive_relationship_event_id,
    };
    let TestEvent::Lane(mut event) = event else {
        panic!("a lane event");
    };
    let closing = event_id(closing);
    let body = &mut event.unsigned.id_body;
    let mut parents = body.causal_parents.as_slice().to_vec();
    parents.push(closing);
    parents.sort_unstable();
    body.causal_parents = RelationshipCausalParents::new(parents).unwrap();
    body.ext = RelationshipEventIdExtensions::at(body.incarnation(), 1, Some(closing));
    event.unsigned.event_id = derive_relationship_event_id(body).unwrap();
    TestEvent::Lane(event)
}

/// Rule 2.1 (causal supersession), test 1: a request signed while its device's clock ran
/// years ahead, then withdrawn, never blocks a later request from a correct clock: the later
/// node names the withdrawal, and nothing compares clocks.
#[test]
fn a_far_future_request_never_blocks_a_later_one_from_a_correct_clock() {
    let local = account(1);
    let peer = account(2);
    let years_ahead = requested_at(local, peer, 1, 10 * 365 * 24 * 60 * 60 * 1000);
    let withdrawal = withdrawn(local, peer, &years_ahead, 2);
    let later = requested_superseding(local, peer, 3, 5_000, &withdrawal);
    let pending = reduce(
        local,
        peer,
        direction(
            local,
            peer,
            vec![years_ahead.clone(), withdrawal.clone(), later.clone()],
        ),
        direction(peer, local, vec![]),
    );
    let contact = pending.contact().unwrap();
    assert_eq!(contact.state, ContactState::PENDING);
    assert_eq!(contact.request_id, Some(request_id(&later)));

    let acceptance = accepted(peer, local, &later, 4);
    let friends = reduce(
        local,
        peer,
        direction(local, peer, vec![years_ahead, withdrawal, later]),
        direction(peer, local, vec![acceptance]),
    );
    assert_eq!(friends.contact().unwrap().state, ContactState::ACCEPTED);
}

/// Rule 2.1, test 2: two sibling devices request at once, neither holding the other's node;
/// both nodes stay live and the peer's acceptance of either one stands.
#[test]
fn a_sibling_race_leaves_both_requests_live() {
    let local = account(1);
    let peer = account(2);
    let first = requested(local, peer, 1);
    let withdrawal = withdrawn(local, peer, &first, 2);
    let left = requested_superseding(local, peer, 3, 30, &withdrawal);
    let right = requested_superseding(local, peer, 4, 31, &withdrawal);
    for chosen in [&left, &right] {
        let acceptance = accepted(peer, local, chosen, 5);
        let result = reduce(
            local,
            peer,
            direction(
                local,
                peer,
                vec![
                    first.clone(),
                    withdrawal.clone(),
                    left.clone(),
                    right.clone(),
                ],
            ),
            direction(peer, local, vec![acceptance]),
        );
        let contact = result.contact().unwrap();
        assert_eq!(contact.state, ContactState::ACCEPTED);
        assert_eq!(contact.request_id, Some(request_id(chosen)));
    }
}

/// Rule 2.1 (renewal), review MAJOR 1: friends via a request, then a lagging sibling (or a
/// resend) makes a new request naming the old node, never having seen the acceptance. The new
/// node renews the old request: they stay friends, in either input order.
#[test]
fn a_renewal_by_a_lagging_sibling_never_voids_a_friendship() {
    let local = account(1);
    let peer = account(2);
    let first = requested(local, peer, 1);
    let acceptance = accepted(peer, local, &first, 2);
    let lagging = requested_superseding(local, peer, 3, 30, &first);
    let again = requested_superseding(local, peer, 4, 40, &lagging);
    for nodes in [
        vec![first.clone(), lagging.clone()],
        vec![lagging.clone(), first.clone(), again.clone()],
    ] {
        let result = reduce(
            local,
            peer,
            direction(local, peer, nodes),
            direction(peer, local, vec![acceptance.clone()]),
        );
        let contact = result.contact().unwrap();
        assert_eq!(contact.state, ContactState::ACCEPTED);
        assert_eq!(
            contact.accepted.as_ref().unwrap().event_id,
            event_id(&acceptance)
        );
        assert!(result.rejected_event(event_id(&acceptance)).is_none());
    }
    // The renewal is not a second request: unfriending ends them all.
    let removal = removed(peer, local, &acceptance, 5);
    let ended = reduce(
        local,
        peer,
        direction(local, peer, vec![first, lagging]),
        direction(peer, local, vec![acceptance, removal]),
    );
    assert!(ended.contact().is_none());
}

/// Rule 2.1 (renewal): a closure of any node of a renewed request closes all of them, so a
/// withdrawal can never be dodged by accepting an older node it did not see; only the newest
/// node of an open renewed request is pending.
#[test]
fn a_closure_of_a_renewed_request_closes_every_node_of_it() {
    let local = account(1);
    let peer = account(2);
    let oldest = requested(local, peer, 1);
    let middle = requested_superseding(local, peer, 2, 20, &oldest);
    let newest = requested_superseding(local, peer, 3, 30, &middle);
    let nodes = vec![oldest.clone(), middle.clone(), newest.clone()];
    let pending = reduce(
        local,
        peer,
        direction(local, peer, nodes.clone()),
        direction(peer, local, vec![]),
    );
    let contact = pending.contact().unwrap();
    assert_eq!(contact.state, ContactState::PENDING);
    assert_eq!(contact.request_id, Some(request_id(&newest)));
    let withdrawal = withdrawn(local, peer, &newest, 4);
    for replayed in [&oldest, &middle] {
        let acceptance = accepted(peer, local, replayed, 5);
        let mut held = nodes.clone();
        held.push(withdrawal.clone());
        let result = reduce(
            local,
            peer,
            direction(local, peer, held),
            direction(peer, local, vec![acceptance.clone()]),
        );
        assert!(result.contact().is_none());
        assert!(result.rejected_event(event_id(&acceptance)).is_some());
    }
}

/// Rule 2.1 (new request): a node naming the closure that ended the earlier request starts a
/// new one; the old request stays closed, and the new one is pending and can be accepted.
#[test]
fn a_new_request_naming_a_closure_starts_anew() {
    let local = account(1);
    let peer = account(2);
    let first = requested(local, peer, 1);
    let withdrawal = withdrawn(local, peer, &first, 2);
    let second = requested_superseding(local, peer, 3, 30, &withdrawal);
    let replay = accepted(peer, local, &first, 4);
    let result = reduce(
        local,
        peer,
        direction(
            local,
            peer,
            vec![first.clone(), withdrawal.clone(), second.clone()],
        ),
        direction(peer, local, vec![replay.clone()]),
    );
    let contact = result.contact().unwrap();
    assert_eq!(contact.state, ContactState::PENDING);
    assert_eq!(contact.request_id, Some(request_id(&second)));
    assert!(result.rejected_event(event_id(&replay)).is_some());
    let acceptance = accepted(peer, local, &second, 5);
    let friends = reduce(
        local,
        peer,
        direction(local, peer, vec![first, withdrawal, second]),
        direction(peer, local, vec![replay, acceptance]),
    );
    assert_eq!(friends.contact().unwrap().state, ContactState::ACCEPTED);
}

/// REL-1/REL-2: a lane event re-signed under another incarnation claim, as a hostile client
/// signs it.
fn claiming(event: TestEvent, incarnation: RelationshipEventId) -> TestEvent {
    let TestEvent::Lane(mut event) = event else {
        unreachable!("a lane event")
    };
    event.unsigned.id_body.ext.incarnation = Some(incarnation);
    event.unsigned.event_id =
        hub_core::relationship::derive_relationship_event_id(&event.unsigned.id_body).unwrap();
    TestEvent::Lane(event)
}

/// REL-1 (hostile review): an acceptance claiming another incarnation than the request it
/// answers is no answer to it, so the honest side never continues the false claim in its
/// removal and a RETIRE of the pair can never leave the request behind as consent.
#[test]
fn an_acceptance_claiming_another_incarnation_answers_nothing() {
    let local = account(1);
    let peer = account(2);
    let request = requested(local, peer, 1);
    let acceptance = claiming(
        accepted(peer, local, &request, 2),
        RelationshipEventId::from_bytes([0x2d; 32]),
    );
    let reduced = reduce(
        local,
        peer,
        direction(local, peer, vec![request]),
        direction(peer, local, vec![acceptance]),
    );
    assert!(
        reduced
            .contact()
            .is_none_or(|contact| contact.state != ContactState::ACCEPTED),
        "a removed peer must not become a friend on an answer to another incarnation"
    );
}

/// REL-2 (hostile review): the RETIRE of a whole pair names every incarnation the pair holds,
/// not only its frontier's, so a stranger's request covered by a withdrawal under another
/// incarnation claim goes with it instead of coming back as a new request.
#[test]
fn a_whole_pair_retirement_names_every_held_incarnation() {
    let local = account(1);
    let peer = account(2);
    let request = requested(peer, local, 1);
    let withdrawal = claiming(
        withdrawn(peer, local, &request, 2),
        RelationshipEventId::from_bytes([0x2d; 32]),
    );
    let ended = reduce(
        local,
        peer,
        direction(local, peer, Vec::new()),
        direction(peer, local, vec![request.clone(), withdrawal]),
    );
    let (retired, _) = ended.next_retirement(true);
    assert!(
        retired.contains(&event_id(&request)),
        "the request of a withdrawn stranger goes with its withdrawal: {retired:?}"
    );
}

/// The pair's account-relationship view with no private policies.
fn projected(pair: &RelationshipPairReduction) -> crate::AccountRelationshipView {
    let policies =
        crate::reduce_private_relationship_policies(crate::PrivateRelationshipPolicyInput {
            local_account: pair.local_account(),
            peer_account: pair.peer_account(),
            source_operations: &[],
            public_pair: pair,
        })
        .unwrap();
    crate::project_account_relationship(pair, &policies).unwrap()
}

/// REL-22: a stranger whose request stops projecting as pending -- withdrawn, or its whole
/// direction denied by 33 junk lanes -- leaves a pair holding nothing of this account's. It
/// stays in the strangers' window and never counts among the user's own rows.
#[test]
fn a_strangers_pair_that_stops_pending_stays_in_the_strangers_window() {
    let local = account(1);
    let peer = account(2);
    let request = requested(peer, local, 1);
    let waiting = projected(&reduce(
        local,
        peer,
        direction(local, peer, Vec::new()),
        direction(peer, local, vec![request.clone()]),
    ));
    assert!(waiting.pending_inbound());

    let withdrawn_pair = reduce(
        local,
        peer,
        direction(local, peer, Vec::new()),
        direction(
            peer,
            local,
            vec![request.clone(), withdrawn(peer, local, &request, 2)],
        ),
    );
    let withdrawn_view = projected(&withdrawn_pair);
    assert!(withdrawn_view.contact().is_none());
    assert!(
        withdrawn_view.pending_inbound(),
        "a withdrawn stranger took one of the user's own rows"
    );

    let denied = projected(&reduce(
        local,
        peer,
        direction(local, peer, Vec::new()),
        RelationshipDirectionReduction::denied_for_test(peer, local),
    ));
    assert!(denied.contact().is_none());
    assert!(
        denied.pending_inbound(),
        "a denied stranger direction took one of the user's own rows"
    );

    // A friendship is the user's own: it never counts in the strangers' window.
    let friends = projected(&reduce(
        local,
        peer,
        direction(local, peer, vec![accepted(local, peer, &request, 2)]),
        direction(peer, local, vec![request]),
    ));
    assert_eq!(friends.contact().unwrap().state, ContactState::ACCEPTED);
    assert!(!friends.pending_inbound());
}
