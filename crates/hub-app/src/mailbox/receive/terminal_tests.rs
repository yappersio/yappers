//! Authenticated refusals end as durable rejection or bounded integrity custody.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::mailbox::fetch::{
    FetchCoordinator,
    tests::production::{install, message_copies},
};
use hub_core::mailbox::inbox::AckDisposition;
use hub_store::mailbox::test_support::Fixture;

fn quarantined(error: MailboxError) {
    let f = Fixture::new();
    install(&f);
    let copy = message_copies(
        &f,
        1,
        101,
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        &hub_core::direct_message::DirectMessage::encode_text("terminal evidence", None).unwrap(),
    )
    .remove(0);
    let source = Fixture::stores()[0];
    let id = copy.decode().unwrap().header.decode().unwrap().copy_id;
    processing::quarantine(&f.store, f.local.account(), source, &copy, 2000, error).unwrap();
    let plan = f
        .store
        .mailbox()
        .plan_receive(f.local.account(), source, &[id])
        .unwrap();
    assert!(plan.missing.is_empty());
    assert!(plan.acknowledgements.is_empty());
    let page = f
        .store
        .mailbox()
        .claim_quarantine_page(
            f.local.account(),
            32000,
            None,
            QuarantineTrigger::Due,
            64,
            1024 * 1024,
        )
        .unwrap();
    assert_eq!(page.scanned, 1);
    assert!(page.rows.is_empty());
    assert!(
        f.store
            .mailbox()
            .quarantine_due(f.local.account(), 32000, 64)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn archive_conflict_is_durable_integrity_custody() {
    quarantined(MailboxError::Archive(
        hub_store::MessageArchiveStoreError::DeliveryConflict,
    ));
}
#[test]
fn authority_conflict_is_durable_integrity_custody() {
    quarantined(MailboxError::Authority(
        hub_viewbase::MailboxAuthorityError::ManifestMismatch,
    ));
}
#[test]
fn exhausted_state_changed_is_durable_integrity_custody() {
    quarantined(MailboxError::StateChanged);
}
#[test]
fn missing_state_is_durable_integrity_custody() {
    quarantined(MailboxError::NotFound);
}
#[test]
fn conflicting_state_is_durable_integrity_custody() {
    quarantined(MailboxError::Conflict);
}
#[test]
fn stale_state_is_durable_integrity_custody() {
    quarantined(MailboxError::Stale);
}
#[test]
fn outbox_conflict_is_durable_integrity_custody() {
    quarantined(MailboxError::Outbox(Box::new(
        hub_store::OutboxStoreError::EnvelopeMismatch,
    )));
}

#[tokio::test]
async fn unaccepted_contact_two_copies_are_rejected_once_without_another_body_download() {
    let f = Fixture::new();
    install(&f);
    f.remove_peer_acceptance();
    let account = f.local.account();
    let copies = message_copies(
        &f,
        1,
        102,
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        &hub_core::direct_message::DirectMessage::encode_text("removed contact", None).unwrap(),
    );
    let app = Arc::new(crate::HubApp::from_shared_store(Arc::new(f.store)));
    let mut receiver = RepositoryFetchReceiver::new(
        app.clone(),
        account,
        Arc::new(f.local.device),
        Vec::new(),
        Arc::new(|| Some(2000)),
    )
    .unwrap();
    let coordinator = FetchCoordinator::new(account);
    let opportunity = coordinator.begin().unwrap();
    for (source, copy) in Fixture::stores().into_iter().zip(copies) {
        receiver
            .receive(source, copy.clone(), opportunity.lease())
            .await
            .unwrap();
        let id = copy.decode().unwrap().header.decode().unwrap().copy_id;
        let plan = app
            .store()
            .mailbox()
            .plan_receive(account, source, &[id])
            .unwrap();
        assert!(plan.missing.is_empty());
        assert_eq!(plan.acknowledgements.len(), 1);
        assert_eq!(
            plan.acknowledgements[0].decode().unwrap().disposition,
            AckDisposition::REJECTED
        );
        app.store()
            .mailbox()
            .acknowledge_entries(account, source, &plan.acknowledgements)
            .unwrap();
        // MC-2 frees the confirmed ACK row; A2: a store listing the copy again is answered
        // from its tombstone with the same REJECTED ACK and no other body download.
        let relisted = app
            .store()
            .mailbox()
            .plan_receive(account, source, &[id])
            .unwrap();
        assert!(relisted.missing.is_empty());
        assert!(relisted.acknowledgements == plan.acknowledgements);
    }
    assert!(
        app.store()
            .mailbox()
            .receipt_intent_page(account, None, 64)
            .unwrap()
            .entries
            .is_empty()
    );
}

/// B1: a peer that filled its own share of the receive metadata has its copy refused with one
/// REJECTED ACK, so the store drops it rather than listing it for every fetch.
#[tokio::test]
async fn a_copy_of_a_peer_at_its_full_share_is_rejected_once() {
    let f = Fixture::new();
    install(&f);
    let account = f.local.account();
    f.store
        .mailbox()
        .fill_peer_share_for_test(account, f.peer.account());
    let copies = message_copies(
        &f,
        1,
        103,
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        &hub_core::direct_message::DirectMessage::encode_text("one too many", None).unwrap(),
    );
    let app = Arc::new(crate::HubApp::from_shared_store(Arc::new(f.store)));
    let mut receiver = RepositoryFetchReceiver::new(
        app.clone(),
        account,
        Arc::new(f.local.device),
        Vec::new(),
        Arc::new(|| Some(2000)),
    )
    .unwrap();
    let coordinator = FetchCoordinator::new(account);
    let opportunity = coordinator.begin().unwrap();
    let (source, copy) = Fixture::stores().into_iter().zip(copies).next().unwrap();
    receiver
        .receive(source, copy.clone(), opportunity.lease())
        .await
        .unwrap();
    let id = copy.decode().unwrap().header.decode().unwrap().copy_id;
    let plan = app
        .store()
        .mailbox()
        .plan_receive(account, source, &[id])
        .unwrap();
    assert!(plan.missing.is_empty(), "no other body download");
    assert_eq!(plan.acknowledgements.len(), 1);
    assert_eq!(
        plan.acknowledgements[0].decode().unwrap().disposition,
        AckDisposition::REJECTED
    );
}
