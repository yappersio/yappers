//! First-contact custody never grants consent, including across restart and private block.
use super::*;
use hub_core::wire::ContactState;

#[tokio::test]
async fn staged_request_is_pending_after_restart_and_a_matching_decision_alone_accepts() {
    let service = CurrentService::new(None).await;
    let alice = Client::new(&service).await;
    let bob = Client::new(&service).await;
    let requested = alice.request(&bob).await;
    let bob = bob.restart(&service).await;
    bob.receive().await;
    let account = bob.node.identity().account_id();
    let peer = alice.node.identity().account_id();
    let view = bob.app.rebuild_account_view(account).unwrap();
    assert!(
        view.snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .any(|entry| entry.peer_account == peer && entry.state == ContactState::PENDING)
    );
    assert!(
        bob.app
            .store()
            .mailbox()
            .load_ticket(account, peer)
            .unwrap()
            .is_none()
    );
    let accepted = hub_app::send_friend_accept(&bob.app, &bob.node, requested, now())
        .await
        .unwrap();
    assert!(accepted.packet_id.is_some());
    bob.publish().await;
    alice.receive().await;
    let view = alice.app.rebuild_account_view(peer).unwrap();
    assert!(
        view.snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .any(|entry| entry.peer_account == account && entry.state == ContactState::ACCEPTED)
    );
    alice.shutdown().await;
    bob.shutdown().await;
    service.shutdown().await;
}
