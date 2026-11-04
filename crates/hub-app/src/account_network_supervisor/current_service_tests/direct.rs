//! Current live routes get one direct opportunity without foreground mailbox work.
#![allow(clippy::unwrap_used)]
use super::*;
use hub_store::OutboxState;
// These real-service actions also commit local state and refresh supervisors. Their wall
// time under parallel CPU/disk load is not the direct dial budget; paused-clock tests of
// `direct_opportunity` enforce that exact three-second budget for both outbound paths.
const ACTION_COMPLETION: Duration = Duration::from_secs(30);

struct Pair {
    _alice_dir: tempfile::TempDir,
    _bob_dir: tempfile::TempDir,
    service: CurrentService,
    alice: Arc<HubApp>,
    bob: Arc<HubApp>,
    a: AccountNetworkSupervisor,
    b: AccountNetworkSupervisor,
}

async fn pair() -> Pair {
    let service = CurrentService::new(None).await;
    let (alice_dir, alice, alice_node) = service.account().await;
    let (bob_dir, bob, bob_node) = service.account().await;
    alice
        .mailbox_resources
        .close_from(alice_node.endpoint().id());
    bob.mailbox_resources.close_from(bob_node.endpoint().id());
    alice_node.shutdown().await;
    bob_node.shutdown().await;
    let a = start(&alice, &service).await;
    let b = start(&bob, &service).await;
    publish(&alice, &a).await;
    publish(&bob, &b).await;
    Pair {
        _alice_dir: alice_dir,
        _bob_dir: bob_dir,
        service,
        alice,
        bob,
        a,
        b,
    }
}

#[tokio::test]
async fn an_online_acceptance_applies_a_verified_direct_receipt() {
    let Pair {
        service,
        alice,
        bob,
        mut a,
        mut b,
        _alice_dir,
        _bob_dir,
    } = pair().await;
    let alice_id = a.identity().unwrap().account_id();
    let invite = b.prepare_friend_invite(now()).await.unwrap().friend_invite;
    let requested = a
        .request_friend_invite(
            invite,
            FriendDisplayName::new("Alice".into()).unwrap(),
            None,
            now(),
        )
        .await
        .unwrap();
    // A live R ends with empty EOF, not a request receipt.
    assert_eq!(requested.delivery.path, FriendDeliveryPath::Deferred);
    publish(&alice, &a).await;
    wait_contact(&bob, &mut b, alice_id, ContactState::PENDING).await;
    let accepted = accept_ready(&mut b, requested.delivery.request_id).await;
    assert_eq!(accepted.delivery.path, FriendDeliveryPath::DirectReceipt);
    let id = accepted.delivery.delivery_id.unwrap();
    assert_eq!(
        bob.store().outbox().status(id).unwrap().unwrap().state,
        OutboxState::Delivered
    );
    a.shutdown().await.unwrap();
    b.shutdown().await.unwrap();
    service.shutdown().await;
}

#[tokio::test]
async fn offline_request_and_acceptance_return_deferred_within_one_direct_window() {
    offline_request_and_acceptance(Duration::ZERO).await;
}

#[tokio::test]
async fn acceptance_authority_contention_spends_the_existing_direct_window() {
    offline_request_and_acceptance(Duration::from_millis(1500)).await;
}

async fn offline_request_and_acceptance(authority_delay: Duration) {
    let Pair {
        service,
        alice,
        bob,
        mut a,
        mut b,
        _alice_dir,
        _bob_dir,
    } = pair().await;
    let alice_id = a.identity().unwrap().account_id();
    let invite = b.prepare_friend_invite(now()).await.unwrap().friend_invite;
    b.shutdown().await.unwrap();
    let requested = tokio::time::timeout(
        Duration::from_secs(4),
        a.request_friend_invite(
            invite,
            FriendDisplayName::new("Alice".into()).unwrap(),
            None,
            now(),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(requested.delivery.path, FriendDeliveryPath::Deferred);
    assert!(
        alice
            .store()
            .mailbox()
            .request_intent(alice_id, *requested.delivery.request_id.as_bytes(),)
            .unwrap()
            .is_some()
    );
    publish(&alice, &a).await;
    b = start(&bob, &service).await;
    publish(&bob, &b).await;
    wait_contact(&bob, &mut b, alice_id, ContactState::PENDING).await;
    a.shutdown().await.unwrap();
    let held = if authority_delay.is_zero() {
        None
    } else {
        Some(
            bob.mailbox_acquisition
                .enter_until(
                    b.identity().unwrap().account_id(),
                    alice_id,
                    Instant::now() + Duration::from_secs(10),
                )
                .await
                .unwrap(),
        )
    };
    let release = tokio::spawn(async move {
        tokio::time::sleep(authority_delay).await;
        drop(held);
    });
    let began = Instant::now();
    let accepted = tokio::time::timeout(
        Duration::from_secs(4),
        b.accept_friend(requested.delivery.request_id, now()),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(began.elapsed() < Duration::from_secs(4));
    release.await.unwrap();
    assert_eq!(accepted.delivery.path, FriendDeliveryPath::Deferred);
    assert_ne!(
        bob.store()
            .outbox()
            .status(accepted.delivery.delivery_id.unwrap())
            .unwrap()
            .unwrap()
            .state,
        OutboxState::Delivered
    );
    b.shutdown().await.unwrap();
    service.shutdown().await;
}
