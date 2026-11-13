//! The account inbox owns startup replay and bounded evidence cleanup.
use super::*;

#[tokio::test]
async fn inbox_startup_replays_parked_content_and_releases_expired_quarantine() {
    let f = Fixture::new();
    let case = park(
        &f,
        74,
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
    );
    let copy = crate::mailbox::fetch::tests::production::copies(&f, 1).remove(0);
    let account = f.local.account();
    let source = Fixture::stores()[0];
    f.store
        .mailbox()
        .quarantine_copy(
            account,
            source,
            &copy,
            hub_core::mailbox::storage_types::client_receive::QuarantineState::PENDING_KEYS,
            2000,
        )
        .unwrap();
    let endpoint = hub_net::EndpointConfig::new(
        iroh::SecretKey::from_bytes(&f.local.endpoint.to_bytes()),
        hub_net::EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let app = Arc::new(crate::HubApp::from_shared_store(Arc::new(f.store)));
    let inbox = crate::MailboxInbox::new(Arc::clone(&app), account, Arc::new(f.local.device));
    let report = inbox.fetch(&endpoint).await.unwrap();
    assert!(
        report.items >= 1,
        "local replay is charged to the original receive allowance"
    );
    assert!(
        app.store()
            .message_archive()
            .message(account, case.delivery)
            .unwrap()
            .is_some()
    );
    assert!(
        app.store()
            .mailbox()
            .parked_mailbox_page(account, hub_core::FORMAT_LEVEL, None, 64)
            .unwrap()
            .rows
            .is_empty()
    );
    let copy_id = copy.decode().unwrap().header.decode().unwrap().copy_id;
    assert_eq!(
        app.store()
            .mailbox()
            .plan_receive(account, source, &[copy_id])
            .unwrap()
            .missing,
        vec![copy_id],
        "expiry cleanup released quarantined custody"
    );
    assert_eq!(inbox.fetch(&endpoint).await.unwrap().items, 0);
    endpoint.close().await;
}
