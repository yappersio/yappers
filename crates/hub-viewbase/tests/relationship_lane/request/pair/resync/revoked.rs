//! Requester revocation preserves only acceptance committed in its root-signed visible prefix.
use super::*;

#[test]
fn revoke_after_acceptance_keeps_friendship_in_every_delivery_order() {
    let case = Resync::new(91);
    let (frozen, opening) = case
        .sender
        .code_three_governance(&case.receiver.head(&case.events[1]), 1);
    for reverse in [false, true] {
        for flipped in [false, true] {
            let missing = case.pair(&frozen, &[], false, reverse, flipped);
            assert!(missing.contact().is_none());
            let pair = case.pair(
                &frozen,
                std::slice::from_ref(&opening),
                false,
                reverse,
                flipped,
            );
            let contact = pair.contact().unwrap();
            assert_eq!(contact.state, ContactState::ACCEPTED);
            assert_eq!(
                contact.request_id,
                Some(FriendRequestId::from_bytes(case.new.request_id))
            );
            assert_eq!(
                contact
                    .requested
                    .as_ref()
                    .unwrap()
                    .freeze_governance_ids
                    .as_slice(),
                &[opening.revoke_governance_op_id]
            );
            assert!(
                case.pair(
                    &frozen,
                    std::slice::from_ref(&opening),
                    true,
                    reverse,
                    flipped
                )
                .contact()
                    == pair.contact()
            );
        }
    }
}

#[test]
fn loss_freeze_before_acceptance_does_not_grandfather_it() {
    let case = Resync::new(91);
    let (frozen, opening) = case
        .sender
        .code_three_governance(&case.receiver.head(&case.events[0]), 1);
    for reverse in [false, true] {
        let pair = case.pair(
            &frozen,
            std::slice::from_ref(&opening),
            false,
            reverse,
            false,
        );
        assert!(pair.contact().is_none());
        assert!(
            pair.accepted_event(case.events[1].unsigned.event_id)
                .is_none()
        );
    }
}

#[test]
fn revoked_signature_or_forged_acceptance_or_unbound_opening_never_suffices() {
    let case = Resync::new(91);
    let (frozen, opening) = case
        .sender
        .code_three_governance(&case.receiver.head(&case.events[1]), 1);
    let node = reduce(&case.sender, &case.new, Some(&frozen), &case.sender.catalog);
    assert_eq!(
        node.status(),
        &RelationshipRequestStatus::Rejected(RelationshipLaneRejectionReason::FreezeExcluded)
    );
    assert!(node.accepted().is_none());
    let mut forged = Resync::new(91);
    forged.events[1].device_signature = Ed25519Signature::from_bytes([7; 64]);
    assert!(
        forged
            .pair(&frozen, std::slice::from_ref(&opening), false, false, false)
            .contact()
            .is_none()
    );
    let mut wrong = opening;
    wrong.revoke_governance_op_id = GovernanceOpId::from_bytes([99; 32]);
    assert!(
        case.pair(&frozen, &[wrong], false, false, false)
            .contact()
            .is_none()
    );
}
