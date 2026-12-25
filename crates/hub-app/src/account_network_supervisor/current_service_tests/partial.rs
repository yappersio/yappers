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
    a.shutdown().await.unwrap();
    accept_ready(&mut b, requested.delivery.request_id).await;
    publish(&bob, &b).await;
    b.refresh_after_mutation().await.unwrap();
    let mut a = start(&alice, &service).await;
    wait_contact(&alice, &mut a, bob_id, ContactState::ACCEPTED).await;
    wait_ticket(&alice, &mut a, &mut b, bob_id).await;
    b.shutdown().await.unwrap();
    a.shutdown().await.unwrap();
    service.pause().await;
    let (_paired_dir, _paired, _keys) =
        paired::join(&alice, &VaultPassword::new(ACCOUNT_PASSWORD)).await;
    let a = start(&alice, &service).await;
    let runtime = a.active_runtime().unwrap();
    // On a busy machine the healthy store can miss its share of one pass, and the app asks again
    // in the next. A publication that waited for the paused store would confirm in none of them.
    for pass in 1.. {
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
        if publication.published > 0 {
            break;
        }
        assert!(
            pass < 3,
            "healthy source must confirm: published={} stores={} sync={}",
            publication.published,
            publication.stores,
            publication.owner_sync_needed
        );
    }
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
            ContentType::new(hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned())
                .unwrap(),
            &hub_core::direct_message::DirectMessage::encode_text(
                "offline while one store is down",
                None,
                hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
            )
            .unwrap(),
            now(),
            &mut OsEntropy,
        )
        .unwrap();
    let key = hub_store::mailbox::send_intent::SendKey {
        account: alice_id,
        logical_id: packet.envelope.delivery_id,
        revision: 0,
        kind: hub_core::mailbox::copy::InnerKind::PACKET,
    };
    tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            a.retry_delivery(bob_id, packet.envelope.delivery_id, now())
                .await
                .unwrap();
            let intent = alice.store().mailbox().load_send(key).unwrap().unwrap();
            if intent
                .row
                .destinations
                .as_slice()
                .iter()
                .any(|destination| destination.decode().unwrap().ever_committed)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("the healthy store confirms durable custody while its mirror stays offline");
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
