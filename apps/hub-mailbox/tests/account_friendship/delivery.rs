//! Stored ciphertext survives both sender and service restart; local cancellation makes no recall promise.
use super::*;
use hub_core::mailbox::{copy::InnerKind, storage_types::client_send::DeliveryProgress};
use hub_store::mailbox::send_intent::SendKey;

#[tokio::test]
async fn an_offline_burst_survives_sender_restart_and_service_restart_without_duplicate_history() {
    let mut service = CurrentService::new(None).await;
    let alice = Client::new(&service).await;
    let bob = Client::new(&service).await;
    befriend(&alice, &bob).await;
    let account = alice.node.identity().account_id();
    let peer = bob.node.identity().account_id();
    let destination = bob.node.endpoint().addr();
    let Client {
        directory,
        app,
        node,
        router,
    } = bob;
    router.shutdown().await.unwrap();
    node.shutdown().await;
    drop(app);
    let queued = (0..4)
        .map(|n| alice.enqueue(peer, format!("offline {n}").as_bytes()))
        .collect::<Vec<_>>();
    let report = alice.flush(peer, &destination).await;
    assert_eq!(report.mailbox_acknowledged, 4);
    for delivery in &queued {
        let row = alice
            .app
            .store()
            .mailbox()
            .load_send(SendKey {
                account,
                logical_id: delivery.envelope.delivery_id,
                revision: 0,
                kind: InnerKind::PACKET,
            })
            .unwrap()
            .unwrap();
        assert_eq!(row.row.progress, DeliveryProgress::SENT);
    }
    let alice = alice.restart(&service).await;
    service.pause().await;
    service.resume().await;
    let bob = Client::open(directory, &service).await;
    let first = bob.receive().await;
    assert_eq!(first.bodies, 4);
    let page = bob
        .app
        .message_history()
        .page(&bob.node.shared_signing_device(), peer, account, None, 64)
        .unwrap();
    assert_eq!(page.messages.len(), 4);
    bob.receive().await;
    assert_eq!(
        bob.app
            .message_history()
            .page(&bob.node.shared_signing_device(), peer, account, None, 64)
            .unwrap()
            .messages
            .len(),
        4
    );
    alice.shutdown().await;
    bob.shutdown().await;
    service.shutdown().await;
}

#[tokio::test]
async fn cancelling_committed_local_work_survives_outage_and_does_not_claim_remote_recall() {
    let mut service = CurrentService::new(None).await;
    let alice = Client::new(&service).await;
    let bob = Client::new(&service).await;
    befriend(&alice, &bob).await;
    let peer = bob.node.identity().account_id();
    let delivery = alice.enqueue(peer, b"already stored");
    let report = alice.flush(peer, &bob.node.endpoint().addr()).await;
    assert_eq!(report.mailbox_acknowledged, 1);
    service.pause().await;
    alice
        .app
        .store()
        .outbox()
        .cancel(delivery.envelope.delivery_id, now())
        .unwrap();
    let alice = alice.restart(&service).await;
    assert_eq!(
        alice
            .app
            .store()
            .outbox()
            .status(delivery.envelope.delivery_id)
            .unwrap()
            .unwrap()
            .state,
        hub_store::OutboxState::Cancelled
    );
    service.resume().await;
    assert_eq!(
        bob.receive().await.bodies,
        1,
        "custody cannot be recalled by local cancellation"
    );
    assert!(
        alice
            .flush(peer, &bob.node.endpoint().addr())
            .await
            .attempted
            == 0
    );
    alice.shutdown().await;
    bob.shutdown().await;
    service.shutdown().await;
}
