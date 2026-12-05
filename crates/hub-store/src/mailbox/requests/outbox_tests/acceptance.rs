//! Actual R and signed acceptance fold through the model; tickets join only its commit.
use super::*;
use crate::mailbox::{send_intent::SendKey, tickets::RequestAcceptance};
use hub_core::{
    ids::FriendRequestId,
    mailbox::{copy::InnerKind, request::TicketExchange},
    wire::ContactState,
};
use hub_viewbase::*;
mod forward;

fn view(
    f: &Fixture,
    request: &RequestPlain,
) -> (
    ValidatedAccountViewCheckpoint,
    crate::PublishedAccountViewReceipt,
) {
    let local = f.local.account();
    let peer = f.peer.account();
    let peer_governance = ValidatedGovernanceClosure::validate(
        peer,
        f.store
            .peer_governance()
            .snapshot(local, peer)
            .unwrap()
            .unwrap()
            .operations,
    )
    .unwrap();
    let node = reduce_relationship_request(RelationshipRequestInput {
        freeze_openings: std::sync::Arc::from([]),
        owner: local,
        peer,
        request,
        governance: Some(peer_governance.complete_governance()),
        manifests: peer_governance.manifest_catalog(),
    });
    assert!(matches!(node.status(), RelationshipRequestStatus::Accepted));
    let actual = f.store.governance().load_page(local, None, 128).unwrap();
    let own = ValidatedGovernanceClosure::validate(local, actual.operations).unwrap();
    let selector = RelationshipLaneSelector {
        event_account: local,
        peer_account: peer,
        device_id: f.local.device.device_id(),
        device_generation: f.local.device.generation(),
        // L11: the local decisions continue the request node's incarnation.
        incarnation: hub_core::relationship_publication::relationship_request_incarnation(
            request,
            hub_core::relationship_publication::derive_relationship_mailbox_request_id(request)
                .unwrap(),
        ),
    };
    let events = f
        .store
        .relationships()
        .load_lane(local, selector)
        .unwrap()
        .map_or_else(Vec::new, |lane| lane.events);
    let lanes = if events.is_empty() {
        Vec::new()
    } else {
        vec![
            reduce_relationship_lane(RelationshipLaneInput {
                selector,
                governance: own.complete_governance(),
                events: &events,
                freeze_openings: &[],
                manifests: own.manifest_catalog(),
            })
            .unwrap(),
        ]
    };
    let incoming = reduce_relationship_direction(RelationshipDirectionInput {
        event_account: peer,
        peer_account: local,
        requests: &[node],
        lanes: &[],
    })
    .unwrap();
    let outgoing = reduce_relationship_direction(RelationshipDirectionInput {
        event_account: local,
        peer_account: peer,
        requests: &[],
        lanes: &lanes,
    })
    .unwrap();
    let pair = reduce_relationship_pair(RelationshipPairInput {
        local_account: local,
        peer_account: peer,
        local_direction: &outgoing,
        peer_direction: &incoming,
    })
    .unwrap();
    let policy = reduce_private_relationship_policies(PrivateRelationshipPolicyInput {
        local_account: local,
        peer_account: peer,
        source_operations: &[],
        public_pair: &pair,
    })
    .unwrap();
    let relationship = project_account_relationship(&pair, &policy).unwrap();
    super::super::admission::tests::projection_with_relationships(f, &[relationship])
}

#[test]
fn explicit_acceptance_lifts_local_ticket_retirement_only_with_the_matching_document_commit() {
    for stale in [false, true] {
        let (f, event) = super::super::admission::tests::fixture();
        let local = f.local.account();
        let peer = f.peer.account();
        let request = decode_canonical_body::<RequestPlain>(event.body.as_slice()).unwrap();
        let (empty, receipt) = super::super::admission::tests::projection(&f);
        let incoming = f
            .store
            .mailbox()
            .prepare_incoming_request(&event, &receipt, &empty, 1100, |_| {
                Some(owner_service().public_key())
            })
            .unwrap();
        f.store.mailbox().commit_incoming_request(incoming).unwrap();
        let (pending, receipt) = view(&f, &request);
        assert_eq!(
            pending.checkpoint().snapshot.id_body.contacts.as_slice()[0].state,
            ContactState::PENDING
        );
        // An independently signed earlier exchange can supply capability without
        // consent. Retiring it locally must continue to fence remote refreshes.
        let exchange = f
            .peer
            .device
            .sign_mailbox_ticket_exchange(TicketExchange {
                logical_id: hub_core::ids::DeliveryId::from_bytes([248; 16]),
                sender: peer,
                recipient: local,
                certificate: request.mailbox().unwrap().certificate.clone(),
                ticket: request.mailbox().unwrap().reply_ticket.clone(),
                authority: request.mailbox().unwrap().authority.clone(),
                signature: hub_core::wire::Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            })
            .unwrap();
        let ticket = f
            .store
            .mailbox()
            .prepare_ticket_exchange(local, &exchange, &f.peer.authority, |_| {
                Some(owner_service().public_key())
            })
            .unwrap();
        f.store.mailbox().install_ticket(ticket).unwrap();
        f.store.mailbox().retire_ticket(local, peer).unwrap();
        assert!(
            f.store
                .mailbox()
                .prepare_ticket_exchange(local, &exchange, &f.peer.authority, |_| Some(
                    owner_service().public_key()
                ))
                .is_err()
        );
        let acceptance = f
            .store
            .mailbox()
            .prepare_request_acceptance(
                RequestAcceptance {
                    request: &request,
                    latest: &f.peer.authority,
                    receipt: &receipt,
                    checkpoint: &pending,
                    now_ms: 1200,
                },
                |_| Some(owner_service().public_key()),
            )
            .unwrap();
        let growth = f
            .store
            .relationships()
            .prepare_growth_admission_for_current(&receipt, &pending, peer)
            .unwrap();
        assert!(
            f.store
                .mailbox()
                .load_ticket(local, peer)
                .unwrap()
                .is_none()
        );
        if stale {
            let tx = crate::durable_write(&f.store.database()).unwrap();
            crate::account_evidence::touch_account_in_write(&tx, local).unwrap();
            tx.commit().unwrap();
        }
        let before = f.store.persisted_rows_fingerprint().unwrap();
        let node =
            hub_core::relationship_publication::derive_relationship_mailbox_request_id(&request)
                .unwrap();
        let result = super::decision::queue(
            &f,
            &growth,
            FriendRequestId::from_bytes(request.request_id),
            node,
            Some(&acceptance),
        );
        if stale {
            assert!(result.is_err());
            assert_eq!(f.store.persisted_rows_fingerprint().unwrap(), before);
            assert!(
                f.store
                    .mailbox()
                    .load_ticket(local, peer)
                    .unwrap()
                    .is_none()
            );
        } else {
            let delivery = result.unwrap();
            assert!(
                f.store
                    .mailbox()
                    .load_ticket(local, peer)
                    .unwrap()
                    .is_some()
            );
            assert!(
                f.store
                    .mailbox()
                    .load_send(SendKey {
                        account: local,
                        logical_id: delivery.envelope.delivery_id,
                        revision: 0,
                        kind: InnerKind::PACKET
                    })
                    .unwrap()
                    .is_some()
            );
            let (accepted, accepted_receipt) = view(&f, &request);
            assert_eq!(
                accepted.checkpoint().snapshot.id_body.contacts.as_slice()[0].state,
                ContactState::ACCEPTED
            );
            assert!(
                f.store
                    .mailbox()
                    .current_sync_state(local)
                    .unwrap()
                    .unwrap()
                    .received
                    .as_slice()
                    .iter()
                    .any(|ticket| ticket.decode().unwrap().peer == peer)
            );
            let key = SendKey {
                account: local,
                logical_id: delivery.envelope.delivery_id,
                revision: 0,
                kind: InnerKind::PACKET,
            };
            let captured = f.store.mailbox().load_send(key).unwrap().unwrap();
            let expected = request
                .mailbox()
                .unwrap()
                .reply_ticket
                .decode()
                .unwrap()
                .stores;
            assert_eq!(captured.row.destinations.len(), expected.len());
            assert!(captured.row.not_after.is_none());
            assert!(captured.inner.is_none());
            for (destination, ticket) in captured
                .row
                .destinations
                .as_slice()
                .iter()
                .zip(expected.as_slice())
            {
                let destination = destination.decode().unwrap();
                assert!(destination.ticket == *ticket);
                assert!(destination.header.is_none());
                assert!(!destination.ever_committed);
            }
            let accepted_id = accepted.checkpoint().snapshot.id_body.contacts.as_slice()[0]
                .accepted
                .as_ref()
                .unwrap()
                .event_id;
            let growth = f
                .store
                .relationships()
                .prepare_growth_admission_for_current(&accepted_receipt, &accepted, peer)
                .unwrap();
            let removal = super::decision::queue_removed(
                &f,
                &growth,
                FriendRequestId::from_bytes(request.request_id),
                accepted_id,
            )
            .unwrap();
            let removal_key = SendKey {
                account: local,
                logical_id: removal.envelope.delivery_id,
                revision: 0,
                kind: InnerKind::PACKET,
            };
            let removal_intent = f.store.mailbox().load_send(removal_key).unwrap().unwrap();
            assert!(removal_intent.row.destinations == captured.row.destinations);
            // Retiring the local capability cannot strand already owned decision cleanup.
            f.store.mailbox().retire_ticket(local, peer).unwrap();
            assert!(
                f.store
                    .mailbox()
                    .load_ticket(local, peer)
                    .unwrap()
                    .is_none()
            );
            let retained = f.store.mailbox().load_send(key).unwrap().unwrap();
            assert!(retained.row.destinations == captured.row.destinations);
            assert_eq!(retained.row.artifact_hash, captured.row.artifact_hash);
            assert_eq!(retained.row.intent_seed, captured.row.intent_seed);
            let retained_removal = f.store.mailbox().load_send(removal_key).unwrap().unwrap();
            assert!(retained_removal.row.destinations == removal_intent.row.destinations);
            assert!(retained_removal.row.not_after.is_none());
            forward::inject(&f, removal_key);
            let before_refresh = f.store.mailbox().load_send(removal_key).unwrap().unwrap();
            let refreshed = super::decision::refresh(&f, &removal);
            assert_eq!(
                refreshed.envelope.delivery_revision,
                removal.envelope.delivery_revision + 1
            );
            let refreshed_key = SendKey {
                revision: refreshed.envelope.delivery_revision,
                ..removal_key
            };
            let refreshed_intent = f.store.mailbox().load_send(refreshed_key).unwrap().unwrap();
            assert!(refreshed_intent.row.destinations == before_refresh.row.destinations);
            assert!(
                encode_canonical_body(&refreshed_intent.row)
                    .unwrap()
                    .ends_with(&[3, 4, 1, 9])
            );
            assert!(refreshed_intent.row.not_after.is_none());
            assert!(refreshed_intent.inner.is_none());
            assert!(
                f.store
                    .mailbox()
                    .load_ticket(local, peer)
                    .unwrap()
                    .is_none()
            );
            // A new control cannot resurrect a capability that was already retired.
            let (closed, receipt) = view(&f, &request);
            let growth = f
                .store
                .relationships()
                .prepare_growth_admission_for_current(&receipt, &closed, peer)
                .unwrap();
            let later = super::decision::queue_removed(
                &f,
                &growth,
                FriendRequestId::from_bytes(request.request_id),
                accepted_id,
            )
            .unwrap();
            let later = f
                .store
                .mailbox()
                .load_send(SendKey {
                    account: local,
                    logical_id: later.envelope.delivery_id,
                    revision: 0,
                    kind: InnerKind::PACKET,
                })
                .unwrap()
                .unwrap();
            assert!(later.row.destinations.is_empty());
        }
    }
}
