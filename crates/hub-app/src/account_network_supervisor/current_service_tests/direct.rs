//! Current live routes get one direct opportunity without foreground mailbox work.
#![allow(clippy::unwrap_used)]
use super::*;
use hub_store::OutboxState;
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
    // A live R ends with an empty EOF once the friend's device stored it: delivered, no receipt.
    assert_eq!(requested.delivery.path, FriendDeliveryPath::DirectDelivered);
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

/// REL-07: two requests that cross become one friendship, whichever side the other's
/// request reaches first.
#[tokio::test]
async fn crossing_requests_settle_as_one_friendship_alice_first() {
    crossing_requests(true).await;
}

#[tokio::test]
async fn crossing_requests_settle_as_one_friendship_bob_first() {
    crossing_requests(false).await;
}

#[tokio::test]
async fn crossing_requests_sent_at_once_settle_as_one_friendship() {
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
    let bob_id = b.identity().unwrap().account_id();
    let alice_invite = a.prepare_friend_invite(now()).await.unwrap().friend_invite;
    let bob_invite = b.prepare_friend_invite(now()).await.unwrap().friend_invite;
    let (from_alice, from_bob) = tokio::join!(
        a.request_friend_invite(
            bob_invite,
            FriendDisplayName::new("Alice".into()).unwrap(),
            None,
            now(),
        ),
        b.request_friend_invite(
            alice_invite,
            FriendDisplayName::new("Bob".into()).unwrap(),
            None,
            now(),
        ),
    );
    from_alice.unwrap();
    from_bob.unwrap();
    publish(&alice, &a).await;
    publish(&bob, &b).await;
    wait_contact(&alice, &mut a, bob_id, ContactState::ACCEPTED).await;
    wait_contact(&bob, &mut b, alice_id, ContactState::ACCEPTED).await;
    for (app, local, peer) in [(&alice, alice_id, bob_id), (&bob, bob_id, alice_id)] {
        let view = app.rebuild_account_view(local).unwrap();
        let rows = view
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .filter(|contact| contact.peer_account == peer)
            .collect::<Vec<_>>();
        assert_eq!(rows.len(), 1, "one friendship row each");
        assert_eq!(rows[0].state, ContactState::ACCEPTED);
        assert!(!rows[0].is_pending_inbound());
    }
    a.shutdown().await.unwrap();
    b.shutdown().await.unwrap();
    service.shutdown().await;
}

async fn crossing_requests(alice_first: bool) {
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
    let bob_id = b.identity().unwrap().account_id();
    let alice_invite = a.prepare_friend_invite(now()).await.unwrap().friend_invite;
    let bob_invite = b.prepare_friend_invite(now()).await.unwrap().friend_invite;
    // Hold one side's send until the other's request has been admitted and shown pending.
    if alice_first {
        let sent = a
            .request_friend_invite(
                bob_invite,
                FriendDisplayName::new("Alice".into()).unwrap(),
                None,
                now(),
            )
            .await
            .unwrap();
        publish(&alice, &a).await;
        wait_contact(&bob, &mut b, alice_id, ContactState::PENDING).await;
        b.request_friend_invite(
            alice_invite,
            FriendDisplayName::new("Bob".into()).unwrap(),
            None,
            now(),
        )
        .await
        .unwrap();
        assert_eq!(sent.delivery.path, FriendDeliveryPath::DirectDelivered);
    } else {
        b.request_friend_invite(
            alice_invite,
            FriendDisplayName::new("Bob".into()).unwrap(),
            None,
            now(),
        )
        .await
        .unwrap();
        publish(&bob, &b).await;
        wait_contact(&alice, &mut a, bob_id, ContactState::PENDING).await;
        a.request_friend_invite(
            bob_invite,
            FriendDisplayName::new("Alice".into()).unwrap(),
            None,
            now(),
        )
        .await
        .unwrap();
    }
    publish(&alice, &a).await;
    publish(&bob, &b).await;
    wait_contact(&alice, &mut a, bob_id, ContactState::ACCEPTED).await;
    wait_contact(&bob, &mut b, alice_id, ContactState::ACCEPTED).await;
    for (app, local, peer) in [(&alice, alice_id, bob_id), (&bob, bob_id, alice_id)] {
        let view = app.rebuild_account_view(local).unwrap();
        let contacts = view.snapshot.id_body.contacts.as_slice();
        let rows = contacts
            .iter()
            .filter(|contact| contact.peer_account == peer)
            .collect::<Vec<_>>();
        assert_eq!(rows.len(), 1, "one friendship row each");
        assert_eq!(rows[0].state, ContactState::ACCEPTED);
        assert!(!rows[0].is_pending_inbound());
    }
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
    // The friend is offline, so the request is held by its mailbox at once.
    assert_eq!(
        requested.delivery.path,
        FriendDeliveryPath::MailboxSubmitted
    );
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
