//! A real receiver restart preserves owed receipts and the existing account actor emits them without routes.
use super::*;
use hub_core::mailbox::{copy::InnerKind, storage_types::client_send::DeliveryProgress};
use hub_store::mailbox::send_intent::SendKey;
use std::time::Duration;

#[tokio::test]
async fn receiver_restart_retains_history_and_receipt_work_then_settles_without_feedback() {
    let service = CurrentService::new(None).await;
    let alice = Client::new(&service).await;
    let bob = Client::new(&service).await;
    befriend(&alice, &bob).await;
    let account = alice.node.identity().account_id();
    let peer = bob.node.identity().account_id();
    let packet = alice.enqueue(peer, b"receipt after restart");
    assert_eq!(
        alice
            .flush(peer, &bob.node.endpoint().addr())
            .await
            .mailbox_acknowledged,
        1
    );
    let key = SendKey {
        account,
        logical_id: packet.envelope.delivery_id,
        revision: 0,
        kind: InnerKind::PACKET,
    };
    bob.receive().await;
    assert_eq!(
        alice
            .app
            .store()
            .mailbox()
            .load_send(key)
            .unwrap()
            .unwrap()
            .row
            .progress,
        DeliveryProgress::SENT
    );
    let bob = bob.restart(&service).await;
    let owed = bob
        .app
        .store()
        .mailbox()
        .receipt_intent_page(peer, None, 64)
        .unwrap();
    assert!(
        owed.entries
            .iter()
            .any(|row| row.logical_id == key.logical_id)
    );
    let retries = hub_app::DeliveryRetryRuntime::spawn(
        Arc::clone(&bob.app),
        bob.node.endpoint().clone(),
        bob.node.shared_signing_device(),
        Vec::new(),
        hub_app::DeliveryRetryRuntimeConfig::default(),
    )
    .unwrap();
    tokio::time::timeout(Duration::from_secs(45), async {
        loop {
            alice.receive().await;
            if alice
                .app
                .store()
                .mailbox()
                .load_send(key)
                .unwrap()
                .unwrap()
                .row
                .progress
                == DeliveryProgress::DELIVERED
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    })
    .await
    .expect("the account actor must emit the exact persisted receipt batch");
    assert_eq!(
        bob.app
            .message_history()
            .page(&bob.node.shared_signing_device(), peer, account, None, 16)
            .unwrap()
            .messages
            .iter()
            .filter(|message| message.delivery_id == key.logical_id)
            .count(),
        1
    );
    assert!(
        alice
            .app
            .store()
            .mailbox()
            .receipt_intent_page(account, None, 64)
            .unwrap()
            .entries
            .iter()
            .all(|row| row.logical_id != key.logical_id)
    );
    retries.shutdown().await.unwrap();
    alice.shutdown().await;
    bob.shutdown().await;
    service.shutdown().await;
}
