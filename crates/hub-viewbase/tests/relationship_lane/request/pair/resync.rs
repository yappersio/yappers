//! Request-local consent keeps authenticated lane order without requiring old request nodes.
use super::*;
use hub_viewbase::{
    PrivateRelationshipPolicyInput, RelationshipContactProjectionInput,
    project_relationship_contact, reduce_private_relationship_policies,
};
#[path = "resync/revoked.rs"]
mod revoked;

struct Resync {
    sender: Fixture,
    receiver: Fixture,
    old: RequestPlain,
    new: RequestPlain,
    events: [SignedRelationshipEvent; 2],
}
impl Resync {
    fn new(marker: u8) -> Self {
        let mut sender = Fixture::new();
        let receiver = recipient(&sender);
        sender.peer = receiver.root.account_id();
        let old = request(&sender);
        let operations = std::slice::from_ref(&sender.authorize);
        let certificate = old.mailbox().unwrap().certificate.decode().unwrap();
        let anchor = hub_viewbase::request_anchor::RequestAnchorSearch::new(
            operations,
            &sender.governance,
            &certificate,
        )
        .unwrap()
        .canonical(operations)
        .unwrap();
        assert_eq!(
            old.ext.author_manifest_id,
            Some(anchor.manifest_id.into_bytes())
        );
        assert!(sender.catalog.manifest(anchor.manifest_id).is_some());
        let old_id = derive_relationship_mailbox_request_id(&old).unwrap();
        let first = decision(&receiver, &old, old_id, false);
        let mut new = old.clone();
        new.request_id = [marker; 16];
        // The re-sync request and its acceptance come after the old ones.
        new.created_at = old.created_at + 1;
        let new = sender.device.sign_mailbox_request(new).unwrap();
        let id = derive_relationship_mailbox_request_id(&new).unwrap();
        // L11: the new request is a root of its own incarnation, so its acceptance starts that
        // incarnation's own lane.
        let mut next = decision(&receiver, &new, id, false).unsigned;
        next.id_body.created_at_ms += 1;
        next.event_id = derive_relationship_event_id(&next.id_body).unwrap();
        let next = receiver.device.sign_relationship_event(next).unwrap();
        Self {
            sender,
            receiver,
            old,
            new,
            events: [first, next],
        }
    }
    fn pair(
        &self,
        governance: &CompleteGovernance,
        openings: &[RelationshipLaneFreezeOpening],
        include_old: bool,
        reverse: bool,
        flipped: bool,
    ) -> hub_viewbase::RelationshipPairReduction {
        let openings: std::sync::Arc<[RelationshipLaneFreezeOpening]> = openings.to_vec().into();
        let node = |request| {
            reduce_relationship_request(RelationshipRequestInput {
                owner: self.new.sender,
                peer: self.new.recipient,
                request,
                governance: Some(governance),
                manifests: &self.sender.catalog,
                freeze_openings: std::sync::Arc::clone(&openings),
            })
        };
        let mut nodes = vec![node(&self.new)];
        if include_old {
            nodes.push(node(&self.old));
        }
        let mut events = self.events.to_vec();
        if reverse {
            nodes.reverse();
            events.reverse();
        }
        let lanes: Vec<_> = events
            .iter()
            .map(|event| {
                self.receiver
                    .reduce(std::slice::from_ref(event), &[], &self.receiver.governance)
            })
            .collect();
        let local = reduce_relationship_direction(RelationshipDirectionInput {
            event_account: self.new.sender,
            peer_account: self.new.recipient,
            lanes: &[],
            requests: &nodes,
        })
        .unwrap();
        let peer = reduce_relationship_direction(RelationshipDirectionInput {
            event_account: self.new.recipient,
            peer_account: self.new.sender,
            lanes: &lanes,
            requests: &[],
        })
        .unwrap();
        let (local, peer) = if flipped {
            (&peer, &local)
        } else {
            (&local, &peer)
        };
        reduce_relationship_pair(RelationshipPairInput {
            local_account: local.event_account(),
            peer_account: peer.event_account(),
            local_direction: local,
            peer_direction: peer,
        })
        .unwrap()
    }
}

#[test]
fn words_only_resync_and_later_old_request_converge_to_the_latest_pair() {
    for marker in 91..99 {
        let case = Resync::new(marker);
        for include_old in [false, true] {
            // L11: the old and the re-sync request are two live incarnations, each accepted in
            // its own lane; every delivery order converges to the same contact.
            let mut chosen = std::collections::BTreeSet::new();
            for reverse in [false, true] {
                for flipped in [false, true] {
                    let pair =
                        case.pair(&case.sender.governance, &[], include_old, reverse, flipped);
                    assert_eq!(pair.contact().unwrap().state, ContactState::ACCEPTED);
                    let contact = pair.contact().unwrap();
                    chosen.insert((
                        flipped,
                        contact.request_id,
                        contact.accepted.as_ref().unwrap().event_id,
                    ));
                    if !include_old {
                        assert_eq!(
                            contact.request_id,
                            Some(FriendRequestId::from_bytes(case.new.request_id))
                        );
                        assert_eq!(
                            contact.accepted.as_ref().unwrap().event_id,
                            case.events[1].unsigned.event_id
                        );
                    }
                    assert!(
                        chosen.len() <= 2
                            && chosen.iter().filter(|(side, ..)| *side == flipped).count() == 1,
                        "every delivery order converges: {chosen:?}"
                    );
                    let policies =
                        reduce_private_relationship_policies(PrivateRelationshipPolicyInput {
                            local_account: pair.local_account(),
                            peer_account: pair.peer_account(),
                            source_operations: &[],
                            public_pair: &pair,
                        })
                        .unwrap();
                    let projected =
                        project_relationship_contact(RelationshipContactProjectionInput {
                            public_pair: &pair,
                            private_policies: &policies,
                        })
                        .unwrap();
                    assert_eq!(projected.contact(), pair.contact());
                }
            }
        }
    }
}

#[test]
fn forged_or_out_of_sequence_predecessor_cannot_authorize_resync() {
    for forged in [false, true] {
        let mut case = Resync::new(91);
        // L11: the re-sync acceptance stands in its own incarnation's lane, so only its own
        // signature and place in that lane can authorize it.
        if forged {
            case.events[1].device_signature = Ed25519Signature::from_bytes([7; 64]);
        } else {
            let mut next = case.events[1].unsigned.clone();
            next.id_body.lane_seq = 2;
            next.id_body.previous_event_id = Some(RelationshipEventId::from_bytes([77; 32]));
            next.event_id = derive_relationship_event_id(&next.id_body).unwrap();
            case.events[1] = case.receiver.device.sign_relationship_event(next).unwrap();
        }
        for reverse in [false, true] {
            let pair = case.pair(&case.sender.governance, &[], false, reverse, false);
            assert_eq!(pair.contact().unwrap().state, ContactState::PENDING);
            assert!(
                pair.accepted_event(case.events[1].unsigned.event_id)
                    .is_none()
            );
        }
    }
}
