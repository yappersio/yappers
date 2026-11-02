//! Real database admission commits only a requested node and handles races atomically.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::mailbox::test_support::{Fixture, owner_service};
use hub_core::{account_view::*, bounded::BoundedVec, wire::WireVersion};
use hub_viewbase::{
    AccountReducerInput, DocumentCatalog, build_account_view, prepare_account_view_checkpoint,
    reduce_account, validate_complete_governance,
};

pub(in crate::mailbox::requests) fn fixture() -> (Fixture, ClientControlSemanticRow) {
    let (f, _, request) = super::super::tests::fixture();
    let repo = f.store.mailbox();
    let raw = repo
        .prepare_live_request(f.local.account(), &f.local.device, &request, 1100)
        .unwrap();
    repo.stage_live_request(raw, true).unwrap();
    let event = repo
        .live_request_events(f.local.account(), None, 64)
        .unwrap()
        .events
        .remove(0);
    let verified = repo
        .prepare_live_control(&event, f.peer.authority.clone(), 1100, |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    repo.commit_live_control(verified).unwrap();
    let event = repo
        .control_events(f.local.account(), None, 64)
        .unwrap()
        .events
        .remove(0);
    (f, event)
}

pub(in crate::mailbox::requests) fn projection(
    f: &Fixture,
) -> (ValidatedAccountViewCheckpoint, PublishedAccountViewReceipt) {
    projection_with_relationships(f, &[])
}
pub(in crate::mailbox::requests) fn projection_with_relationships(
    f: &Fixture,
    relationships: &[hub_viewbase::AccountRelationshipView],
) -> (ValidatedAccountViewCheckpoint, PublishedAccountViewReceipt) {
    let local = f.local.account();
    let evidence = f
        .store
        .account_views()
        .load_checkpoint_candidate(local)
        .unwrap();
    let governance = validate_complete_governance(local, evidence.governance()).unwrap();
    let documents = DocumentCatalog::new(local, &[]).unwrap();
    let base = reduce_account(AccountReducerInput {
        account_id: local,
        governance: &governance,
        sources: &[],
        documents: &documents,
    })
    .unwrap();
    let built = build_account_view(&base, relationships, evidence.evidence_token()).unwrap();
    let checkpoint = prepare_account_view_checkpoint(
        &built,
        AccountEvidenceFrontier {
            version: WireVersion::new(),
            account_id: local,
            governance_heads: BoundedVec::new(evidence.governance_frontier().to_vec()).unwrap(),
            source_heads: base.snapshot().id_body.source_heads.clone(),
            quarantine: evidence.quarantine_frontier().clone(),
            documents: BoundedVec::new(
                evidence
                    .documents()
                    .iter()
                    .map(|document| AccountDocumentFrontier {
                        document_id: document.document_id,
                        descriptor: document.descriptor.clone(),
                        revision: document.revision,
                        heads: BoundedVec::new(document.heads.clone()).unwrap(),
                    })
                    .collect(),
            )
            .unwrap(),
            peer_governance: BoundedVec::new(
                evidence
                    .peer_governance()
                    .iter()
                    .map(|peer| peer.frontier.clone().unwrap())
                    .collect(),
            )
            .unwrap(),
        },
        Default::default(),
    )
    .unwrap();
    let receipt = f
        .store
        .account_views()
        .publish_rebuilt_checkpoint_with_receipt(&evidence, &checkpoint)
        .unwrap();
    (checkpoint, receipt)
}

fn prepare(f: &Fixture, event: &ClientControlSemanticRow) -> PreparedIncomingRequest {
    let (checkpoint, receipt) = projection(f);
    f.store
        .mailbox()
        .prepare_incoming_request(event, &receipt, &checkpoint, 1200, |_| {
            Some(owner_service().public_key())
        })
        .unwrap()
}

#[test]
fn incoming_node_governance_and_handled_marker_commit_without_early_ticket_or_acceptance() {
    let (f, event) = fixture();
    let prepared = prepare(&f, &event);
    let result = f.store.mailbox().commit_incoming_request(prepared).unwrap();
    assert!(matches!(result, IncomingRequestCommit::Published(_)));
    let request = decode_canonical_body::<RequestPlain>(event.body.as_slice()).unwrap();
    let node = hub_core::relationship_publication::derive_relationship_mailbox_request_id(&request)
        .unwrap();
    assert_eq!(
        f.store
            .relationships()
            .requested_node(event.account, event.peer, node)
            .unwrap()
            .unwrap()
            .as_bytes(),
        event.body.as_slice()
    );
    assert!(
        f.store
            .mailbox()
            .control_events(event.account, None, 64)
            .unwrap()
            .events[0]
            .handled
    );
    assert!(
        f.store
            .mailbox()
            .load_ticket(event.account, event.peer)
            .unwrap()
            .is_none()
    );
    assert!(
        !f.store
            .account_views()
            .accepted_contact_since_published(event.account, event.peer)
            .unwrap()
    );
    assert!(
        f.store
            .peer_governance()
            .snapshot(event.account, event.peer)
            .unwrap()
            .is_some()
    );
    crate::relationship::audit(&f.store.database()).unwrap();
}

#[test]
fn handling_or_sender_revocation_races_leave_no_document_node() {
    for revoke in [false, true] {
        let (f, event) = fixture();
        let prepared = prepare(&f, &event);
        if revoke {
            let mut operations = f.peer.authority.operations().to_vec();
            operations.push(
                f.peer
                    .root
                    .revoke_device(
                        f.peer.device.device_id(),
                        1,
                        0,
                        None,
                        hub_core::governance::GovernanceRefs::new(
                            f.peer.authority.governance_heads().to_vec(),
                        )
                        .unwrap(),
                        1,
                    )
                    .unwrap(),
            );
            let current =
                hub_viewbase::ValidatedMailboxAuthority::validate(event.peer, operations).unwrap();
            let authority = f
                .store
                .mailbox()
                .prepare_control_authority(event.account, current)
                .unwrap();
            f.store
                .mailbox()
                .install_control_authority(authority)
                .unwrap();
        } else {
            f.store.mailbox().mark_control_handled(&event).unwrap();
        }
        let before = f.store.persisted_rows_fingerprint().unwrap();
        assert!(f.store.mailbox().commit_incoming_request(prepared).is_err());
        assert_eq!(f.store.persisted_rows_fingerprint().unwrap(), before);
    }
}

#[test]
fn fabricated_or_expired_semantic_claim_cannot_be_admitted() {
    let (f, mut event) = fixture();
    let (checkpoint, receipt) = projection(&f);
    assert!(
        f.store
            .mailbox()
            .prepare_incoming_request(&event, &receipt, &checkpoint, event.not_after, |_| Some(
                owner_service().public_key()
            ))
            .is_err()
    );
    event.identity = [199; 32];
    let before = f.store.persisted_rows_fingerprint().unwrap();
    assert!(
        f.store
            .mailbox()
            .prepare_incoming_request(&event, &receipt, &checkpoint, 1200, |_| Some(
                owner_service().public_key()
            ))
            .is_err()
    );
    assert_eq!(f.store.persisted_rows_fingerprint().unwrap(), before);
}

#[test]
fn stale_projection_aborts_before_any_document_or_handled_write() {
    let (f, event) = fixture();
    let prepared = prepare(&f, &event);
    let tx = crate::durable_write(&f.store.database()).unwrap();
    crate::account_evidence::touch_in_write(&tx, event.account).unwrap();
    tx.commit().unwrap();
    let before = f.store.persisted_rows_fingerprint().unwrap();
    assert!(f.store.mailbox().commit_incoming_request(prepared).is_err());
    assert_eq!(f.store.persisted_rows_fingerprint().unwrap(), before);
}

#[test]
fn a_new_local_block_consumes_only_local_evidence_without_syncing_a_node() {
    let (f, event) = fixture();
    let prepared = prepare(&f, &event);
    let tx = crate::durable_write(&f.store.database()).unwrap();
    crate::account_blocks::replace_in_write(
        &tx,
        event.account,
        &std::collections::BTreeMap::from([(
            event.peer,
            hub_core::ids::OperationId::from_bytes([201; 32]),
        )]),
    )
    .unwrap();
    tx.commit().unwrap();
    let before = f.store.relationships().usage(event.account).unwrap();
    assert!(matches!(
        f.store.mailbox().commit_incoming_request(prepared).unwrap(),
        IncomingRequestCommit::Blocked
    ));
    assert_eq!(
        f.store.relationships().usage(event.account).unwrap(),
        before
    );
    assert!(
        f.store
            .mailbox()
            .control_events(event.account, None, 64)
            .unwrap()
            .events[0]
            .handled
    );
    assert!(
        f.store
            .peer_governance()
            .snapshot(event.account, event.peer)
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_peer_governance_race_rolls_back_the_document_and_handled_marker() {
    let (f, event) = fixture();
    let prepared = prepare(&f, &event);
    let external = f
        .store
        .peer_governance()
        .prepare_merge(event.account, event.peer, f.peer.authority.operations())
        .unwrap();
    f.store.peer_governance().apply_prepared(&external).unwrap();
    let before = f.store.persisted_rows_fingerprint().unwrap();
    assert!(f.store.mailbox().commit_incoming_request(prepared).is_err());
    assert_eq!(f.store.persisted_rows_fingerprint().unwrap(), before);
    assert!(
        !f.store
            .mailbox()
            .control_events(event.account, None, 64)
            .unwrap()
            .events[0]
            .handled
    );
}

mod anchor;
