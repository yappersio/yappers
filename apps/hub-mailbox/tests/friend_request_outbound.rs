//! First contact retains exact signed R after real service custody, independent of live peers.
#[path = "../../../crates/hub-app/src/service_test_support.rs"]
mod service;
use hub_app::{FriendDeliveryPath, import_friend_invite_on_endpoint, send_friend_request};
use hub_core::{
    friend::FriendDisplayName, mailbox::storage_types::client_request::RequestDeliveryState,
};
use service::CurrentService;
use std::sync::Arc;

#[tokio::test]
async fn offline_friend_request_retains_exact_r_after_custody_and_restart() {
    let _ = tracing_subscriber::fmt()
        .with_test_writer()
        .with_env_filter("hub_app::mailbox::requests=debug,hub_app::delivery_retry_runtime=debug")
        .try_init();
    let service = CurrentService::new(None).await;
    let (directory, app, node) = service.account().await;
    let (_peer_directory, peer, peer_node) = service.account().await;
    let account = node.identity().account_id();
    let peer_id = peer_node.identity().account_id();
    let invite = peer
        .current_friend_invite(peer_node.shared_signing_device().as_ref(), "Recipient")
        .unwrap();
    let resolved = import_friend_invite_on_endpoint(&app, node.endpoint(), account, &invite)
        .await
        .unwrap();
    peer_node.shutdown().await;
    let now = hub_core::time::unix_now_ms_saturating();
    let delivery = send_friend_request(
        &app,
        &node,
        resolved.imported().card(),
        FriendDisplayName::new("Sender".into()).unwrap(),
        None,
        now,
    )
    .await
    .unwrap();
    assert!(matches!(
        delivery.path,
        FriendDeliveryPath::MailboxSubmitted | FriendDeliveryPath::Deferred
    ));
    let retries = hub_app::DeliveryRetryRuntime::spawn(
        Arc::clone(&app),
        node.endpoint().clone(),
        node.shared_signing_device(),
        Vec::new(),
        hub_app::DeliveryRetryRuntimeConfig::default(),
    )
    .unwrap();
    let completed = tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            let row = app
                .store()
                .mailbox()
                .request_intent(account, *delivery.request_id.as_bytes())
                .unwrap()
                .unwrap();
            if row
                .destinations
                .as_slice()
                .iter()
                .any(|exact| exact.decode().unwrap().state == RequestDeliveryState::COMMITTED)
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    })
    .await;
    let diagnostic = app
        .store()
        .mailbox()
        .request_intent(account, *delivery.request_id.as_bytes())
        .unwrap()
        .unwrap();
    let states = diagnostic
        .destinations
        .as_slice()
        .iter()
        .map(|entry| {
            let entry = entry.decode().unwrap();
            (entry.state.code(), entry.retry_at_ms)
        })
        .collect::<Vec<_>>();
    assert!(
        completed.is_ok(),
        "offline R continuation: phase={}, destinations={states:?}, now={}",
        diagnostic.phase.code(),
        hub_core::time::unix_now_ms_saturating()
    );
    assert!(delivery.packet_id.is_none() && delivery.delivery_id.is_none());
    let row = app
        .store()
        .mailbox()
        .request_intent(account, *delivery.request_id.as_bytes())
        .unwrap()
        .unwrap();
    assert!(
        row.destinations
            .as_slice()
            .iter()
            .any(|exact| exact.decode().unwrap().state == RequestDeliveryState::COMMITTED)
    );
    assert_eq!(row.request.decode().unwrap().recipient, peer_id);
    let exact = row.request.as_bytes().to_vec();
    let deadline = row.not_after;
    assert!(
        app.store()
            .outbox()
            .pending_due(u64::MAX, 64)
            .unwrap()
            .is_empty()
    );
    assert!(
        peer.store()
            .mailbox()
            .load_ticket(peer_id, account)
            .unwrap()
            .is_none()
    );
    retries.shutdown().await.unwrap();
    node.shutdown().await;
    drop(app);
    let reopened = hub_app::HubApp::open(Some(directory.path())).unwrap();
    let retained = reopened
        .store()
        .mailbox()
        .request_intent(account, *delivery.request_id.as_bytes())
        .unwrap()
        .unwrap();
    assert_eq!(retained.request.as_bytes(), exact);
    assert_eq!(retained.not_after, deadline);
    service.shutdown().await;
}
