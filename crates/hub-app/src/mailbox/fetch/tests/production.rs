//! The real repository receiver opens signed copies through one bounded opportunity.
use super::*;
use crate::mailbox::receive::RepositoryFetchReceiver;
use hub_store::mailbox::test_support::Fixture;
use std::sync::Arc;
mod copies;
pub(crate) use copies::{
    copies, install, malformed_packet_copies, message_copies, message_copies_at, offer_copies,
};

#[tokio::test]
async fn real_receiver_decrypts_one_body_commits_visible_history_and_acks_both_stores() {
    let f = Fixture::new();
    install(&f);
    let copies = copies(&f, 1);
    let account = f.local.account();
    let peer = f.peer.account();
    let app = Arc::new(crate::HubApp::from_shared_store(Arc::new(f.store)));
    let device = Arc::new(f.local.device);
    let mut receiver = RepositoryFetchReceiver::new(
        Arc::clone(&app),
        account,
        device,
        Vec::new(),
        Arc::new(|| Some(2000)),
    )
    .unwrap();
    let mut stores = [Store::new(1, &[], false), Store::new(2, &[], false)];
    stores[0].copies = vec![copies[0].clone()];
    stores[1].copies = vec![copies[1].clone()];
    let coordinator = FetchCoordinator::new(account);
    let report = coordinator
        .opportunity(&stores, &mut receiver, &mut Entropy(168))
        .await
        .unwrap();
    assert_eq!(report.bodies, 1);
    assert_eq!(report.acknowledged, 2);
    assert_eq!(stores[0].gets.load(Ordering::SeqCst), 1);
    assert_eq!(stores[1].gets.load(Ordering::SeqCst), 0);
    assert!(report.charged_bytes <= MAX_FETCH_BYTES);
    assert_eq!(
        app.store()
            .message_archive()
            .page_at(account, peer, None, 64, 2000)
            .unwrap()
            .messages
            .len(),
        1
    );
    assert_eq!(
        app.store()
            .mailbox()
            .receipt_intent_page(account, None, 64)
            .unwrap()
            .entries
            .len(),
        1
    );
    let again = coordinator
        .opportunity(&stores, &mut receiver, &mut Entropy(169))
        .await
        .unwrap();
    assert_eq!(again.bodies, 0);
    assert_eq!(again.acknowledged, 2);
    assert_eq!(
        stores[0].gets.load(Ordering::SeqCst) + stores[1].gets.load(Ordering::SeqCst),
        1
    );
}

#[tokio::test]
async fn real_receiver_quarantines_missing_epoch_keys_without_a_holder_ack_or_repeat_download() {
    let f = Fixture::new();
    install(&f);
    let copies = copies(&f, 2);
    let account = f.local.account();
    let peer = f.peer.account();
    let app = Arc::new(crate::HubApp::from_shared_store(Arc::new(f.store)));
    let device = Arc::new(f.local.device);
    let mut receiver = RepositoryFetchReceiver::new(
        Arc::clone(&app),
        account,
        device,
        Vec::new(),
        Arc::new(|| Some(2000)),
    )
    .unwrap();
    let mut transport = Store::new(1, &[], false);
    transport.copies = vec![copies[0].clone()];
    let transports = [transport];
    let coordinator = FetchCoordinator::new(account);
    let first = coordinator
        .opportunity(&transports, &mut receiver, &mut Entropy(170))
        .await
        .unwrap();
    assert_eq!(first.acknowledged, 0);
    assert!(
        app.store()
            .message_archive()
            .page_at(account, peer, None, 64, 2000)
            .unwrap()
            .messages
            .is_empty()
    );
    let second = coordinator
        .opportunity(&transports, &mut receiver, &mut Entropy(171))
        .await
        .unwrap();
    assert_eq!(second.acknowledged, 0);
    assert_eq!(second.bodies, 0);
    assert_eq!(transports[0].gets.load(Ordering::SeqCst), 1);
    assert!(
        app.store()
            .mailbox()
            .pending_acks(account, Fixture::stores()[0], 64)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        app.store()
            .mailbox()
            .quarantine_due(account, 32000, 64)
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn real_receiver_rejects_a_malformed_packet_once_and_keeps_integrity_evidence() {
    let f = Fixture::new();
    install(&f);
    let copies = malformed_packet_copies(&f, 67);
    let account = f.local.account();
    let app = Arc::new(crate::HubApp::from_shared_store(Arc::new(f.store)));
    let device = Arc::new(f.local.device);
    let mut receiver = RepositoryFetchReceiver::new(
        Arc::clone(&app),
        account,
        device,
        Vec::new(),
        Arc::new(|| Some(2000)),
    )
    .unwrap();
    let mut transport = Store::new(1, &[], false);
    transport.copies = vec![copies[0].clone()];
    let transports = [transport];
    let coordinator = FetchCoordinator::new(account);
    let first = coordinator
        .opportunity(&transports, &mut receiver, &mut Entropy(172))
        .await
        .unwrap();
    assert_eq!(first.bodies, 1);
    assert_eq!(first.acknowledged, 1);
    let second = coordinator
        .opportunity(&transports, &mut receiver, &mut Entropy(173))
        .await
        .unwrap();
    assert_eq!(second.bodies, 0);
    assert_eq!(transports[0].gets.load(Ordering::SeqCst), 1);
    let page = app
        .store()
        .mailbox()
        .claim_quarantine_page(
            account,
            32000,
            None,
            crate::mailbox::receive::QuarantineTrigger::Due,
            64,
            1024 * 1024,
        )
        .unwrap();
    assert_eq!(page.scanned, 1);
    assert!(page.rows.is_empty());
}
