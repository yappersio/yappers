//! Accepted and withdrawn lane events reference the exact out-of-lane request node.
use super::*;
use hub_core::relationship::{RelationshipContactAccepted, RelationshipRequestWithdrawn};

fn recipient(sender: &Fixture) -> Fixture {
    let root = AccountMnemonic::import(
        "legal winner thank year wave sausage worth useful legal winner thank yellow",
    )
    .unwrap()
    .derive_root_signing_key()
    .unwrap();
    let device = DeviceKeyBundle::generate(
        1,
        &mut ScriptEntropy {
            values: [[61; 32], [62; 32], [63; 32]],
            index: 0,
        },
    )
    .unwrap();
    let authorize = root
        .authorize_device(&device, IrohEndpointId::from_bytes([64; 32]), refs([]), 0)
        .unwrap();
    let governance =
        validate_complete_governance(root.account_id(), std::slice::from_ref(&authorize)).unwrap();
    let manifest = governance.reduction().manifest.clone().unwrap();
    let mut catalog = ManifestCatalog::new();
    catalog
        .validate_and_insert(&manifest, std::slice::from_ref(&authorize))
        .unwrap();
    Fixture {
        root,
        device,
        peer: sender.root.account_id(),
        authorize,
        governance,
        manifest_id: manifest.manifest_id,
        catalog,
    }
}
fn decision(
    f: &Fixture,
    r: &RequestPlain,
    requested: RelationshipEventId,
    withdrawn: bool,
) -> SignedRelationshipEvent {
    let event_body = if withdrawn {
        encode_canonical_body(&RelationshipRequestWithdrawn {
            version: WireVersion::new(),
            request_id: FriendRequestId::from_bytes(r.request_id),
            peer_account: f.peer,
            requested_event_id: requested,
            ext: Default::default(),
        })
        .unwrap()
    } else {
        encode_canonical_body(&RelationshipContactAccepted {
            version: WireVersion::new(),
            request_id: FriendRequestId::from_bytes(r.request_id),
            peer_account: f.peer,
            requested_event_id: requested,
            ext: Default::default(),
        })
        .unwrap()
    };
    let body = RelationshipEventIdBody {
        version: WireVersion::new(),
        account_id: f.root.account_id(),
        peer_account: f.peer,
        author_device_id: f.device.device_id(),
        author_device_generation: f.device.generation(),
        author_manifest_id: f.manifest_id,
        lane_seq: 1,
        previous_event_id: None,
        causal_parents: RelationshipCausalParents::new(vec![requested]).unwrap(),
        created_at_ms: 10,
        event_kind: if withdrawn {
            RelationshipEventKind::REQUEST_WITHDRAWN
        } else {
            RelationshipEventKind::CONTACT_ACCEPTED
        },
        event_body: BoundedBytes::new(event_body).unwrap(),
        ext: Default::default(),
    };
    f.device
        .sign_relationship_event(RelationshipEventUnsigned {
            version: WireVersion::new(),
            event_id: derive_relationship_event_id(&body).unwrap(),
            id_body: body,
        })
        .unwrap()
}
fn directions(
    sender: &Fixture,
    receiver: &Fixture,
    request: &RequestPlain,
    include_request: bool,
    event: &SignedRelationshipEvent,
    withdraw: bool,
) -> (
    hub_viewbase::RelationshipDirectionReduction,
    hub_viewbase::RelationshipDirectionReduction,
) {
    let request = reduce(sender, request, Some(&sender.governance), &sender.catalog);
    let requests = if include_request {
        vec![request]
    } else {
        Vec::new()
    };
    let author = if withdraw { sender } else { receiver };
    let lane = author.reduce(
        std::slice::from_ref(event),
        &[],
        &author.governance,
        RelationshipLaneQuarantine::default(),
    );
    assert_eq!(lane.accepted().len(), 1);
    let lanes = vec![lane];
    let local = reduce_relationship_direction(RelationshipDirectionInput {
        event_account: sender.root.account_id(),
        peer_account: receiver.root.account_id(),
        lanes: if withdraw { &lanes } else { &[] },
        requests: &requests,
        quarantine: RelationshipDirectionQuarantine::default(),
    })
    .unwrap();
    let peer = reduce_relationship_direction(RelationshipDirectionInput {
        event_account: receiver.root.account_id(),
        peer_account: sender.root.account_id(),
        lanes: if withdraw { &[] } else { &lanes },
        requests: &[],
        quarantine: RelationshipDirectionQuarantine::default(),
    })
    .unwrap();
    (local, peer)
}

#[test]
fn mailbox_request_acceptance_gives_accepted_on_both_sides_and_unknown_node_buffers() {
    let mut sender = Fixture::new();
    let receiver = recipient(&sender);
    sender.peer = receiver.root.account_id();
    let r = request(&sender);
    let id = derive_relationship_mailbox_request_id(&r).unwrap();
    let event = decision(&receiver, &r, id, false);
    for include in [false, true] {
        let (local, peer) = directions(&sender, &receiver, &r, include, &event, false);
        for flipped in [false, true] {
            let (a, b) = if flipped {
                (&peer, &local)
            } else {
                (&local, &peer)
            };
            let pair = reduce_relationship_pair(RelationshipPairInput {
                local_account: a.event_account(),
                peer_account: b.event_account(),
                local_direction: a,
                peer_direction: b,
            })
            .unwrap();
            if include {
                let contact = pair.contact().unwrap();
                assert_eq!(contact.state, ContactState::ACCEPTED);
                assert_eq!(contact.requested.as_ref().unwrap().event_id, id);
                assert_eq!(
                    contact.accepted.as_ref().unwrap().event_id,
                    event.unsigned.event_id
                );
                assert_eq!(pair.accepted().len(), 2);
            } else {
                assert!(pair.contact().is_none());
                assert_eq!(pair.buffered().len(), 1);
            }
        }
    }
}

#[test]
fn mailbox_request_withdrawal_closes_the_node_without_a_requested_lane_slot() {
    let mut sender = Fixture::new();
    let receiver = recipient(&sender);
    sender.peer = receiver.root.account_id();
    let r = request(&sender);
    let id = derive_relationship_mailbox_request_id(&r).unwrap();
    let event = decision(&sender, &r, id, true);
    let (local, peer) = directions(&sender, &receiver, &r, true, &event, true);
    assert_eq!(local.heads().first().unwrap().lane_seq, 1);
    let pair = reduce_relationship_pair(RelationshipPairInput {
        local_account: r.sender,
        peer_account: r.recipient,
        local_direction: &local,
        peer_direction: &peer,
    })
    .unwrap();
    assert!(pair.contact().is_none());
    assert_eq!(pair.accepted().len(), 2);
}

#[test]
fn mailbox_request_resync_cannot_bypass_a_predecessors_missing_requested_node() {
    let mut sender = Fixture::new();
    let receiver = recipient(&sender);
    sender.peer = receiver.root.account_id();
    let original = request(&sender);
    let old_id = derive_relationship_mailbox_request_id(&original).unwrap();
    let old_accept = decision(&receiver, &original, old_id, false);
    let mut restored = original;
    restored.request_id = [91; 16];
    let restored = sender.device.sign_mailbox_request(restored).unwrap();
    let new_id = derive_relationship_mailbox_request_id(&restored).unwrap();
    let mut accepted = decision(&receiver, &restored, new_id, false).unsigned;
    accepted.id_body.lane_seq = 2;
    accepted.id_body.previous_event_id = Some(old_accept.unsigned.event_id);
    accepted.event_id = derive_relationship_event_id(&accepted.id_body).unwrap();
    let accepted = receiver.device.sign_relationship_event(accepted).unwrap();
    let lane = receiver.reduce(
        &[old_accept.clone(), accepted.clone()],
        &[],
        &receiver.governance,
        RelationshipLaneQuarantine::default(),
    );
    assert_eq!(lane.accepted().len(), 2);
    let node = reduce(
        &sender,
        &restored,
        Some(&sender.governance),
        &sender.catalog,
    );
    let local = reduce_relationship_direction(RelationshipDirectionInput {
        event_account: restored.sender,
        peer_account: restored.recipient,
        lanes: &[],
        requests: &[node],
        quarantine: RelationshipDirectionQuarantine::default(),
    })
    .unwrap();
    let peer = reduce_relationship_direction(RelationshipDirectionInput {
        event_account: restored.recipient,
        peer_account: restored.sender,
        lanes: &[lane],
        requests: &[],
        quarantine: RelationshipDirectionQuarantine::default(),
    })
    .unwrap();
    let pair = reduce_relationship_pair(RelationshipPairInput {
        local_account: restored.sender,
        peer_account: restored.recipient,
        local_direction: &local,
        peer_direction: &peer,
    })
    .unwrap();
    // This is the current causal rule, exposing the re-sync framing gap: the
    // history extension carries signed lane events, not the predecessor's R.
    assert_eq!(pair.contact().unwrap().state, ContactState::PENDING);
    assert!(
        pair.buffered()
            .iter()
            .any(|event| event.event_id == old_accept.unsigned.event_id)
    );
    assert!(
        pair.buffered()
            .iter()
            .any(|event| event.event_id == accepted.unsigned.event_id)
    );
    assert!(pair.accepted_event(new_id).is_some());
}
