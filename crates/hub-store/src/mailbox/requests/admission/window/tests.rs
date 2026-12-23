//! The capacity boundary is derived from real signed request/pair projections.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::mailbox::test_support::TestAccount;
use hub_core::{
    account_view::*, bounded::BoundedVec, document::SyncDocumentDescriptor, wire::WireVersion,
};
use hub_viewbase::*;

fn view(count: usize) -> (ValidatedAccountViewCheckpoint, AccountId) {
    let (fixture, _, request) = super::super::super::tests::fixture();
    let local = fixture.local.account();
    let own =
        ValidatedGovernanceClosure::validate(local, fixture.local.authority.operations().to_vec())
            .unwrap();
    let documents = DocumentCatalog::new(local, &[]).unwrap();
    let base = reduce_account(AccountReducerInput {
        account_id: local,
        governance: own.complete_governance(),
        sources: &[],
        documents: &documents,
    })
    .unwrap();
    let mut relationships = Vec::new();
    let mut document_frontiers = Vec::new();
    let mut peer_frontiers = Vec::new();
    let mut last = local;
    for seed in 1..=u8::MAX {
        let peer = TestAccount::new(seed);
        if peer.account() == local {
            continue;
        }
        let mut request = request.clone();
        request.sender = peer.account();
        request.ext.mailbox.as_mut().unwrap().certificate =
            CanonicalBytes::from_value(&peer.certificate).unwrap();
        request.ext.author_manifest_id = Some(peer.manifest().manifest_id.into_bytes());
        let mut ticket = request.mailbox().unwrap().reply_ticket.decode().unwrap();
        ticket.issuer_device = peer.device.device_id();
        ticket.issuer_generation = peer.device.generation();
        request.ext.mailbox.as_mut().unwrap().reply_ticket = CanonicalBytes::from_value(
            &peer
                .device
                .sign_mailbox_ticket(peer.account(), local, ticket)
                .unwrap(),
        )
        .unwrap();
        let request = peer.device.sign_mailbox_request(request).unwrap();
        let closure = ValidatedGovernanceClosure::validate(
            peer.account(),
            peer.authority.operations().to_vec(),
        )
        .unwrap();
        let node = reduce_relationship_request(RelationshipRequestInput {
            freeze_openings: std::sync::Arc::from([]),
            owner: local,
            peer: peer.account(),
            request: &request,
            governance: Some(closure.complete_governance()),
            manifests: closure.manifest_catalog(),
        });
        assert!(matches!(node.status(), RelationshipRequestStatus::Accepted));
        let local_direction = reduce_relationship_direction(RelationshipDirectionInput {
            event_account: local,
            peer_account: peer.account(),
            requests: &[],
            lanes: &[],
        })
        .unwrap();
        let peer_direction = reduce_relationship_direction(RelationshipDirectionInput {
            event_account: peer.account(),
            peer_account: local,
            requests: &[node],
            lanes: &[],
        })
        .unwrap();
        let pair = reduce_relationship_pair(RelationshipPairInput {
            local_account: local,
            peer_account: peer.account(),
            local_direction: &local_direction,
            peer_direction: &peer_direction,
        })
        .unwrap();
        let policies = reduce_private_relationship_policies(PrivateRelationshipPolicyInput {
            local_account: local,
            peer_account: peer.account(),
            source_operations: &[],
            public_pair: &pair,
        })
        .unwrap();
        relationships.push(project_account_relationship(&pair, &policies).unwrap());
        let descriptor =
            crate::relationship::request_nodes::descriptor(local, peer.account()).unwrap();
        document_frontiers.push(AccountDocumentFrontier {
            document_id: descriptor.document_id,
            descriptor: SyncDocumentDescriptor::relationship(descriptor.id_body),
            revision: 1,
            heads: BoundedVec::new(Vec::new()).unwrap(),
        });
        let closure_hash = hub_core::peer_governance::PeerGovernanceEvidenceSetHashBody::new(
            local,
            peer.account(),
            Vec::new(),
        )
        .unwrap();
        peer_frontiers.push(hub_core::peer_governance::PeerGovernanceFrontier {
            version: WireVersion::new(),
            local_account: local,
            peer_account: peer.account(),
            revision: 0,
            evidence_set_hash: hub_core::peer_governance::derive_peer_governance_evidence_set_hash(
                &closure_hash,
            )
            .unwrap(),
            record_count: 0,
            canonical_bytes: 0,
            refresh_required: false,
        });
        last = peer.account();
        if relationships.len() == count {
            break;
        }
    }
    document_frontiers.sort_by_key(|document| document.document_id);
    peer_frontiers.sort_by_key(|peer| peer.peer_account);
    let built = build_account_view(&base, &relationships, [0; 32]).unwrap();
    let view = prepare_account_view_checkpoint(
        &built,
        AccountEvidenceFrontier {
            version: WireVersion::new(),
            account_id: local,
            governance_heads: BoundedVec::new(
                own.complete_governance()
                    .reduction()
                    .governance_heads
                    .clone(),
            )
            .unwrap(),
            source_heads: base.snapshot().id_body.source_heads.clone(),
            documents: BoundedVec::new(document_frontiers).unwrap(),
            peer_governance: BoundedVec::new(peer_frontiers).unwrap(),
        },
        Default::default(),
    )
    .unwrap();
    (view, last)
}

fn request_id(marker: u8) -> FriendRequestId {
    FriendRequestId::from_bytes([marker; 16])
}

#[test]
fn the_last_inbound_peer_fits_and_a_pending_peer_replaces_its_request() {
    // The rule under a 128-request window, which the fixture's accounts can fill.
    let (below, pending) = view(127);
    assert_eq!(below.pending_inbound_slots(), 127);
    assert!(has_room_within(
        &below,
        AccountId::from_bytes([241; 32]),
        request_id(241),
        128
    ));
    assert!(
        has_room_within(&below, pending, request_id(241), 128),
        "a renewed request replaces the peer's pending row instead of adding a slot"
    );
    let current = below
        .checkpoint()
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .find(|contact| contact.peer_account == pending)
        .and_then(|contact| contact.request_id)
        .unwrap();
    assert!(
        !has_room_within(&below, pending, current, 128),
        "the row already counted here leaves no room for a second copy"
    );
    let (full, existing) = view(128);
    assert_eq!(full.pending_inbound_slots(), 128);
    assert!(!has_room_within(
        &full,
        AccountId::from_bytes([241; 32]),
        request_id(241),
        128
    ));
    assert!(has_room_within(&full, existing, request_id(241), 128));
    // Decision 2026-11-22: 128 unanswered requests no longer turn a distinct sender away.
    assert!(has_room(
        &full,
        AccountId::from_bytes([241; 32]),
        request_id(241)
    ));
}
