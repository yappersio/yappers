//! A new device must not make a healthy store wait for its unavailable mirror.
use super::*;

#[tokio::test]
async fn pairing_during_a_store_outage_still_submits_an_offline_dm_to_the_healthy_store() {
    let mut service = CurrentService::pair().await;
    let (_a_dir, alice, a_node) = service.account().await;
    let (_b_dir, bob, b_node) = service.account().await;
    let alice_id = a_node.identity().account_id();
    let bob_id = b_node.identity().account_id();
    alice.mailbox_resources.close_from(a_node.endpoint().id());
    bob.mailbox_resources.close_from(b_node.endpoint().id());
    a_node.shutdown().await;
    b_node.shutdown().await;
    let mut a = start(&alice, &service).await;
    let mut b = start(&bob, &service).await;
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
    wait_contact(&bob, &mut b, alice_id, ContactState::PENDING).await;
    b.accept_friend(requested.delivery.request_id, now())
        .await
        .unwrap();
    wait_contact(&alice, &mut a, bob_id, ContactState::ACCEPTED).await;
    let inbox = crate::MailboxInbox::new(
        Arc::clone(&alice),
        alice_id,
        a.active_runtime().unwrap().signing_device(),
    );
    tokio::time::timeout(Duration::from_secs(20), async {
        while alice
            .store()
            .mailbox()
            .load_ticket(alice_id, bob_id)
            .unwrap()
            .is_none()
        {
            let _ = inbox.fetch(a.active_runtime().unwrap().endpoint()).await;
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    b.shutdown().await.unwrap();
    a.shutdown().await.unwrap();
    service.pause().await;
    let (_paired_dir, _paired, _keys) =
        paired::join(&alice, &VaultPassword::new(ACCOUNT_PASSWORD)).await;
    let a = start(&alice, &service).await;
    let runtime = a.active_runtime().unwrap();
    let prepared = alice.prepared_local_hub_card(now()).unwrap().unwrap();
    let publication = alice
        .publish_prepared_authority(
            runtime.identity(),
            runtime.endpoint(),
            &runtime.signing_device(),
            &prepared,
            now(),
        )
        .await
        .unwrap();
    assert!(
        publication.published > 0,
        "healthy source must confirm: published={} stores={} sync={}",
        publication.published,
        publication.stores,
        publication.owner_sync_needed
    );
    let manifest = alice
        .current_manifest_authority(alice_id)
        .unwrap()
        .manifest()
        .manifest_id;
    let locator = alice
        .store()
        .mailbox()
        .confirmed_authority_locator(alice_id, manifest)
        .unwrap();
    assert_eq!(locator.routes.len(), 1);
    assert_eq!(
        alice
            .store()
            .mailbox()
            .current_control_image(alice_id)
            .unwrap()
            .unwrap()
            .row()
            .own_authority
            .decode()
            .unwrap()
            .routes
            .len(),
        2,
        "replication keeps both targets"
    );
    let packet = alice
        .friend_packet_authoring()
        .enqueue(
            runtime.signing_device(),
            alice.current_manifest_authority(alice_id).unwrap(),
            bob_id,
            ContentType::new(hub_store::MESSAGE_ARCHIVE_CONTENT_TYPE.to_owned()).unwrap(),
            b"offline while one store is down",
            now(),
            &mut OsEntropy,
        )
        .unwrap();
    let report = a
        .retry_delivery(bob_id, packet.envelope.delivery_id, now())
        .await
        .unwrap();
    assert!(report.mailbox_acknowledged > 0);
    let key = hub_store::mailbox::send_intent::SendKey {
        account: alice_id,
        logical_id: packet.envelope.delivery_id,
        revision: 0,
        kind: hub_core::mailbox::copy::InnerKind::PACKET,
    };
    let frozen = alice
        .store()
        .mailbox()
        .load_send(key)
        .unwrap()
        .unwrap()
        .inner
        .unwrap();
    service.resume().await;
    publish(&alice, &a).await;
    assert_eq!(
        alice
            .store()
            .mailbox()
            .confirmed_authority_locator(alice_id, manifest)
            .unwrap()
            .routes
            .len(),
        2
    );
    assert!(
        alice
            .store()
            .mailbox()
            .load_send(key)
            .unwrap()
            .unwrap()
            .inner
            .unwrap()
            == frozen
    );
    a.shutdown().await.unwrap();
    service.shutdown().await;
}
