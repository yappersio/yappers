//! Socket-free replay integration uses real crypto, held custody and the shared archive reducer.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use hub_core::codec::encode_canonical_body;
use hub_store::mailbox::test_support::{Fixture, corrupt_parked_body};
mod blocked;
mod cancellation;
mod fixture;
use fixture::*;

mod startup;

#[tokio::test]
async fn higher_format_replay_after_transport_expiry_settles_exact_proof_without_new_signals() {
    let f = Fixture::new();
    let case = park(
        &f,
        75,
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
    );
    let account = f.local.account();
    let peer = f.peer.account();
    let before = receipt_bytes(&f.store, account);
    let page = f
        .store
        .mailbox()
        .parked_mailbox_page(account, hub_core::FORMAT_LEVEL, None, 64)
        .unwrap();
    assert_eq!(page.rows[0].exact_bytes(), case.body);
    assert_eq!(page.rows[0].inner().unwrap().exact_bytes(), case.inner);
    assert_eq!(
        encode_canonical_body(&page.rows[0].header().unwrap()).unwrap(),
        case.header
    );
    let app = Arc::new(crate::HubApp::from_shared_store(Arc::new(f.store)));
    let coordinator = ParkedReplayCoordinator::new(account);
    let device = Arc::new(f.local.device);
    let report = coordinator
        .opportunity(
            Arc::clone(&app),
            Arc::clone(&device),
            vec![],
            900_000,
            &mut crate::mailbox::fetch::tests::admitted(account),
        )
        .await
        .unwrap();
    assert_eq!(report.scanned, 1);
    assert_eq!(report.settled, 1);
    assert_eq!(report.retained, 0);
    assert!(report.issues.is_empty());
    assert!(
        app.store()
            .mailbox()
            .parked_mailbox_page(account, hub_core::FORMAT_LEVEL, None, 64)
            .unwrap()
            .rows
            .is_empty()
    );
    let message = app
        .store()
        .message_archive()
        .message(account, case.delivery)
        .unwrap()
        .unwrap();
    assert_eq!(message.peer_account_id(), peer);
    no_ack(&app, account);
    assert_eq!(receipt_bytes(app.store(), account), before);
    let again = coordinator
        .opportunity(
            Arc::clone(&app),
            device,
            vec![],
            900_001,
            &mut crate::mailbox::fetch::tests::admitted(account),
        )
        .await
        .unwrap();
    assert_eq!(again.scanned, 0);
    assert_eq!(again.settled, 0);
    no_ack(&app, account);
}

#[tokio::test]
async fn a_bad_row_is_reported_while_a_later_real_signed_row_still_settles() {
    let f = Fixture::new();
    let bad = park(
        &f,
        76,
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
    );
    let good = park(
        &f,
        77,
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
    );
    corrupt_parked_body(&f.store, &bad.key).unwrap();
    let account = f.local.account();
    let before = receipt_bytes(&f.store, account);
    let app = Arc::new(crate::HubApp::from_shared_store(Arc::new(f.store)));
    let report = ParkedReplayCoordinator::new(account)
        .opportunity(
            Arc::clone(&app),
            Arc::new(f.local.device),
            vec![],
            900_000,
            &mut crate::mailbox::fetch::tests::admitted(account),
        )
        .await
        .unwrap();
    assert_eq!(report.scanned, 2);
    assert_eq!(report.settled, 1);
    assert_eq!(report.issues, [ReplayIssue::Invalid]);
    assert!(
        app.store()
            .message_archive()
            .message(account, good.delivery)
            .unwrap()
            .is_some()
    );
    assert!(
        app.store()
            .message_archive()
            .message(account, bad.delivery)
            .unwrap()
            .is_none()
    );
    no_ack(&app, account);
    assert_eq!(receipt_bytes(app.store(), account), before);
}

#[tokio::test]
async fn still_unknown_content_gets_one_scoped_issue_and_no_same_format_retry() {
    let f = Fixture::new();
    let original = park(&f, 78, "application/vnd.hub.future-replay-test");
    let account = f.local.account();
    let peer = f.peer.account();
    let before = receipt_bytes(&f.store, account);
    let app = Arc::new(crate::HubApp::from_shared_store(Arc::new(f.store)));
    let device = Arc::new(f.local.device);
    let coordinator = ParkedReplayCoordinator::new(account);
    let report = coordinator
        .opportunity(
            Arc::clone(&app),
            Arc::clone(&device),
            vec![],
            900_000,
            &mut crate::mailbox::fetch::tests::admitted(account),
        )
        .await
        .unwrap();
    assert_eq!(report.scanned, 1);
    assert_eq!(report.retained, 1);
    assert_eq!(report.settled, 0);
    assert_eq!(report.issues, [ReplayIssue::Unsupported]);
    let kept = app
        .store()
        .parked_unknown(hub_store::ParkedUnknownCategory::MailboxContent, peer)
        .unwrap();
    assert_eq!(kept[0].bytes, original.body);
    assert_eq!(kept[0].format_level, hub_core::FORMAT_LEVEL);
    let again = coordinator
        .opportunity(
            Arc::clone(&app),
            device,
            vec![],
            900_001,
            &mut crate::mailbox::fetch::tests::admitted(account),
        )
        .await
        .unwrap();
    assert_eq!(again.retained, 0);
    no_ack(&app, account);
    assert_eq!(receipt_bytes(app.store(), account), before);
}

#[tokio::test]
async fn wrong_account_or_retained_device_defers_before_changing_a_format_marker() {
    let f = Fixture::new();
    let original = park(&f, 79, "application/vnd.hub.future-replay-test");
    let account = f.local.account();
    let peer = f.peer.account();
    let foreign = Arc::new(f.peer.device);
    let app = Arc::new(crate::HubApp::from_shared_store(Arc::new(f.store)));
    let device = Arc::new(f.local.device);
    assert!(matches!(
        ParkedReplayCoordinator::new(peer)
            .opportunity(
                Arc::clone(&app),
                Arc::clone(&device),
                vec![],
                900_000,
                &mut crate::mailbox::fetch::tests::admitted(account)
            )
            .await,
        Err(MailboxError::StateChanged)
    ));
    assert!(matches!(
        ParkedReplayCoordinator::new(account)
            .opportunity(
                Arc::clone(&app),
                device,
                vec![foreign],
                900_000,
                &mut crate::mailbox::fetch::tests::admitted(account)
            )
            .await,
        Err(MailboxError::InvalidInput(_))
    ));
    let kept = app
        .store()
        .parked_unknown(hub_store::ParkedUnknownCategory::MailboxContent, peer)
        .unwrap();
    assert_eq!(kept[0].bytes, original.body);
    assert!(kept[0].format_level < hub_core::FORMAT_LEVEL);
}
