//! Real signed control publication joins document, outbox and compact send atomically.
//! The referenced external node may still be missing; no consent is claimed here.
use super::*;
use crate::mailbox::send_intent::{AuthoredRelationshipPacket, PacketSendOptions, SendKey};
use hub_core::{
    friend::{FRIEND_DECISION_CONTENT_TYPE, FriendDecisionPayload},
    hub_card::HubCardUnsigned,
    ids::{FriendRequestId, RelationshipEventId},
    mailbox::copy::InnerKind,
    relationship::{
        RelationshipCausalParents, RelationshipContactAccepted, RelationshipContactRemoved,
        RelationshipEventIdBody, RelationshipEventUnsigned, RelationshipLaneEvents,
        RelationshipLaneProof, derive_relationship_event_id,
    },
    relationship_proof::RelationshipLaneProofCarrier,
    relationship_publication::RelationshipDocumentRecord,
    wire::{
        ContentType, FriendDecisionKind, PacketKind, PayloadClass, RelationshipEventKind,
        WireVersion,
    },
};
use hub_viewbase::{
    RelationshipLaneInput, RelationshipLaneSelector, ValidatedGovernanceClosure,
    reduce_relationship_lane,
};

/// Queues a real signed decision using the store's actual local governance.
pub(super) fn queue(
    f: &Fixture,
    growth: &crate::PreparedRelationshipGrowthAdmission,
    request_id: FriendRequestId,
    requested: RelationshipEventId,
    acceptance: Option<&crate::mailbox::tickets::PreparedRequestAcceptance>,
) -> crate::mailbox::MailboxResult<crate::OutboxDelivery> {
    queue_kind(
        f,
        growth,
        request_id,
        requested,
        acceptance,
        FriendDecisionKind::ACCEPTED,
    )
}
/// Queues a signed removal through the same actual outbox/compact writer.
pub(super) fn queue_removed(
    f: &Fixture,
    growth: &crate::PreparedRelationshipGrowthAdmission,
    request_id: FriendRequestId,
    accepted: RelationshipEventId,
) -> crate::mailbox::MailboxResult<crate::OutboxDelivery> {
    queue_kind(
        f,
        growth,
        request_id,
        accepted,
        None,
        FriendDecisionKind::REMOVED,
    )
}
fn queue_kind(
    f: &Fixture,
    growth: &crate::PreparedRelationshipGrowthAdmission,
    request_id: FriendRequestId,
    requested: RelationshipEventId,
    acceptance: Option<&crate::mailbox::tickets::PreparedRequestAcceptance>,
    kind: FriendDecisionKind,
) -> crate::mailbox::MailboxResult<crate::OutboxDelivery> {
    let local = f.local.account();
    let peer = f.peer.account();
    let actual = f.store.governance().load_page(local, None, 128).unwrap();
    assert!(actual.next_operation_id.is_none());
    let governance = ValidatedGovernanceClosure::validate(local, actual.operations).unwrap();
    // L11: the decision continues the incarnation of the node or acceptance it answers.
    let incarnation = f
        .store
        .relationships()
        .incarnation_of(local, peer, requested)
        .unwrap()
        // A root node this store does not hold is its own incarnation.
        .unwrap_or(requested);
    let selector = RelationshipLaneSelector {
        event_account: local,
        peer_account: peer,
        device_id: f.local.device.device_id(),
        device_generation: f.local.device.generation(),
        incarnation,
    };
    let mut events = f
        .store
        .relationships()
        .load_lane(local, selector)
        .unwrap()
        .map_or_else(Vec::new, |lane| lane.events);
    let previous = events
        .iter()
        .max_by_key(|event| event.unsigned.id_body.lane_seq);
    let event_body = if kind == FriendDecisionKind::REMOVED {
        encode_canonical_body(&RelationshipContactRemoved {
            version: WireVersion::new(),
            request_id,
            peer_account: peer,
            accepted_event_id: requested,
            ext: Default::default(),
        })
        .unwrap()
    } else {
        encode_canonical_body(&RelationshipContactAccepted {
            version: WireVersion::new(),
            request_id,
            peer_account: peer,
            requested_event_id: requested,
            ext: Default::default(),
        })
        .unwrap()
    };
    let body = RelationshipEventIdBody {
        version: WireVersion::new(),
        account_id: local,
        peer_account: peer,
        author_device_id: f.local.device.device_id(),
        author_device_generation: f.local.device.generation(),
        author_manifest_id: governance.manifest().manifest_id,
        lane_seq: previous.map_or(1, |event| {
            event.unsigned.id_body.lane_seq.checked_add(1).unwrap()
        }),
        previous_event_id: previous.map(|event| event.unsigned.event_id),
        causal_parents: RelationshipCausalParents::new(vec![requested]).unwrap(),
        created_at_ms: 1200,
        event_kind: if kind == FriendDecisionKind::REMOVED {
            RelationshipEventKind::CONTACT_REMOVED
        } else {
            RelationshipEventKind::CONTACT_ACCEPTED
        },
        event_body: BoundedBytes::new(event_body).unwrap(),
        ext: hub_core::relationship::RelationshipEventIdExtensions::at(incarnation, 0, None),
    };
    let event = f
        .local
        .device
        .sign_relationship_event(RelationshipEventUnsigned {
            version: WireVersion::new(),
            event_id: derive_relationship_event_id(&body).unwrap(),
            id_body: body,
        })
        .unwrap();
    events.push(event.clone());
    // The proof's shape takes the lane's events in (epoch, sequence) order; the store loads
    // them by event id.
    events.sort_by_key(|event| {
        (
            event.unsigned.id_body.lane_epoch(),
            event.unsigned.id_body.lane_seq,
        )
    });
    let lane = reduce_relationship_lane(RelationshipLaneInput {
        selector,
        governance: governance.complete_governance(),
        events: &events,
        freeze_openings: &[],
        manifests: governance.manifest_catalog(),
    })
    .unwrap();
    assert!(
        lane.accepted()
            .iter()
            .any(|accepted| accepted.unsigned.event_id == event.unsigned.event_id)
    );
    let card = f
        .local
        .device
        .sign_hub_card(HubCardUnsigned {
            version: WireVersion::new(),
            account_id: local,
            rotation_epoch: 1,
            signer_device_id: f.local.device.device_id(),
            signer_device_generation: f.local.device.generation(),
            signer_public_key: f.local.device.signing_key().public_key(),
            iroh_endpoint_id: f.local.endpoint.endpoint_id(),
            route: None,
            manifest_id: governance.manifest().manifest_id,
            manifest_generation: governance.manifest().id_body.generation,
            inline_manifest_proof: None,
            ext: Default::default(),
        })
        .unwrap();
    let payload = encode_canonical_body(&FriendDecisionPayload {
        version: WireVersion::new(),
        request_id,
        decision_kind: kind,
        proof: RelationshipLaneProofCarrier::active(RelationshipLaneProof {
            version: WireVersion::new(),
            target_event_id: event.unsigned.event_id,
            events: RelationshipLaneEvents::new(events).unwrap(),
        }),
        return_hub_card: card,
        ext: Default::default(),
    })
    .unwrap();
    let records = [RelationshipDocumentRecord::relationship_event(&event).unwrap()];
    f.store.mailbox().author_and_enqueue_relationship(
        AuthoredRelationshipPacket {
            follow_up: None,
            sender: crate::SenderSelector {
                account_id: local,
                device_id: f.local.device.device_id(),
                device_generation: f.local.device.generation(),
            },
            peer,
            expected_frontier: governance.manifest().id_body.governance_heads.as_slice(),
            event: event.unsigned.event_id,
            lane: &lane,
            records: &records,
            growth,
            resync_answer: false,
            mailbox: PacketSendOptions {
                intent_seed: [244; 32],
                receipts_allowed: false,
            },
            acceptance,
        },
        &mut Entropy(245),
        |allocation, entropy| {
            let packet = hub_crypto::encrypt_packet_with_nonce(
                &f.local.device,
                governance.manifest(),
                f.peer.manifest(),
                hub_crypto::PacketMetadata {
                    delivery_id: allocation.delivery_id,
                    delivery_revision: allocation.delivery_revision,
                    packet_seq: allocation.packet_seq,
                    created_at_ms: 1200,
                    expires_at_ms: None,
                    kind: PacketKind::FRIEND_DECISION,
                    content_type: ContentType::new(FRIEND_DECISION_CONTENT_TYPE.to_owned())
                        .unwrap(),
                    schema_version: 1,
                    payload_class: PayloadClass::INLINE,
                },
                allocation.nonce,
                &payload,
                entropy,
            )?;
            let source = hub_crypto::seal_outbox_payload(
                &f.local.device,
                local,
                allocation.delivery_id,
                &payload,
                entropy,
            )?
            .encode()?;
            Ok((packet, source))
        },
    )
}

/// Re-encrypts the same owned decision through the authorized outbox revision API.
pub(super) fn refresh(f: &Fixture, delivery: &crate::OutboxDelivery) -> crate::OutboxDelivery {
    let account = f.local.account();
    let actual = f.store.governance().load_page(account, None, 128).unwrap();
    let governance = ValidatedGovernanceClosure::validate(account, actual.operations).unwrap();
    let source = f
        .store
        .outbox()
        .payload_source(delivery.envelope.delivery_id)
        .unwrap()
        .unwrap();
    let source = hub_crypto::SealedOutboxPayload::decode(&source).unwrap();
    let payload = hub_crypto::open_outbox_payload(
        &f.local.device,
        account,
        delivery.envelope.delivery_id,
        &source,
    )
    .unwrap();
    let old = &delivery.envelope;
    f.store
        .outbox()
        .refresh_revision_at_governance_frontier(
            old.delivery_id,
            governance.manifest().id_body.governance_heads.as_slice(),
            &mut Entropy(246),
            |allocation, entropy| {
                hub_crypto::encrypt_packet_with_nonce(
                    &f.local.device,
                    governance.manifest(),
                    f.peer.manifest(),
                    hub_crypto::PacketMetadata {
                        delivery_id: allocation.delivery_id,
                        delivery_revision: allocation.delivery_revision,
                        packet_seq: allocation.packet_seq,
                        created_at_ms: old.created_at_ms,
                        expires_at_ms: old.expires_at_ms,
                        kind: old.kind,
                        content_type: old.content_type.clone(),
                        schema_version: old.schema_version,
                        payload_class: old.payload_class,
                    },
                    allocation.nonce,
                    &payload,
                    entropy,
                )
            },
        )
        .unwrap()
}

#[test]
fn signed_decision_document_outbox_and_compact_intent_commit_or_roll_back_together() {
    for stale in [false, true] {
        let (f, _, _) = outgoing();
        let local = f.local.account();
        let peer = f.peer.account();
        let (view, receipt) = super::super::admission::tests::projection(&f);
        let growth = f
            .store
            .relationships()
            .prepare_growth_admission_for_current(&receipt, &view, peer)
            .unwrap();
        if stale {
            let tx = crate::durable_write(&f.store.database()).unwrap();
            crate::account_evidence::touch_account_in_write(&tx, local).unwrap();
            tx.commit().unwrap();
        }
        let before = f.store.persisted_rows_fingerprint().unwrap();
        let result = queue(
            &f,
            &growth,
            FriendRequestId::from_bytes([242; 16]),
            RelationshipEventId::from_bytes([243; 32]),
            None,
        );
        if stale {
            assert!(result.is_err());
            assert_eq!(f.store.persisted_rows_fingerprint().unwrap(), before);
        } else {
            let delivery = result.unwrap();
            let intent = f
                .store
                .mailbox()
                .load_send(SendKey {
                    account: local,
                    logical_id: delivery.envelope.delivery_id,
                    revision: 0,
                    kind: InnerKind::PACKET,
                })
                .unwrap()
                .unwrap();
            assert_eq!(intent.row.intent_seed, [244; 32]);
            assert!(
                f.store
                    .outbox()
                    .get(delivery.envelope.delivery_id)
                    .unwrap()
                    .is_some()
            );
            assert_eq!(f.store.relationships().usage(local).unwrap().event_count, 1);
            assert!(
                f.store
                    .message_archive()
                    .page_at(local, peer, None, 64, 1300)
                    .unwrap()
                    .messages
                    .is_empty()
            );
        }
    }
}
