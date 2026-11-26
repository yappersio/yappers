//! A real stored DM becomes Delivered only through a permitted recipient receipt, with no feedback.
use super::*;
use hub_store::mailbox::receipt_intent::ReceiptPreference;

pub(super) async fn round_trip(
    alice: &Arc<HubApp>,
    a: &crate::LocalDeviceNode,
    bob: &Arc<HubApp>,
    b: &crate::LocalDeviceNode,
) {
    let account = a.identity().account_id();
    let peer = b.identity().account_id();
    let now = hub_core::time::unix_now_ms_saturating();
    let packet = alice
        .friend_packet_authoring()
        .enqueue(
            a.shared_signing_device(),
            alice.current_manifest_authority(account).unwrap(),
            peer,
            hub_core::wire::ContentType::new(
                hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.into(),
            )
            .unwrap(),
            &hub_core::direct_message::DirectMessage::encode_text(
                "private receipt",
                None,
                hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
            )
            .unwrap(),
            now,
            &mut OsEntropy,
        )
        .unwrap();
    let mailbox =
        crate::DeliveryMailboxTarget::new(alice, account, peer, a.shared_signing_device()).unwrap();
    let report = alice
        .delivery_retry()
        .flush_route_after_recovery(
            a.endpoint(),
            crate::DeliveryRetryTarget {
                destination: &b.endpoint().addr(),
                mailbox: Some(&mailbox),
                local_device: &a.shared_signing_device(),
                local_account: account,
                peer_account: peer,
            },
            now,
            16,
        )
        .await
        .unwrap();
    assert_eq!(report.mailbox_acknowledged, 1);
    let key = SendKey {
        account,
        logical_id: packet.envelope.delivery_id,
        revision: 0,
        kind: InnerKind::PACKET,
    };
    let inbox = MailboxInbox::new(Arc::clone(bob), peer, b.shared_signing_device());
    assert_eq!(inbox.fetch(b.endpoint()).await.unwrap().bodies, 1);
    assert_eq!(
        alice
            .store()
            .mailbox()
            .load_send(key)
            .unwrap()
            .unwrap()
            .row
            .progress,
        DeliveryProgress::SENT
    );
    let owed = bob
        .store()
        .mailbox()
        .receipt_intent_page(peer, None, 64)
        .unwrap();
    let due = owed
        .entries
        .iter()
        .filter(|row| row.logical_id == packet.envelope.delivery_id)
        .map(|row| row.not_before_ms)
        .max()
        .expect("durable receive owes an outward receipt");
    assert!(due <= hub_core::time::unix_now_ms_saturating().saturating_add(30_000));
    let wait = due.saturating_sub(hub_core::time::unix_now_ms_saturating());
    tokio::time::sleep(std::time::Duration::from_millis(wait.saturating_add(1))).await;
    bob.store()
        .mailbox()
        .set_receipt_preference(peer, ReceiptPreference::Disabled)
        .unwrap();
    bob.complete_mailbox_sends(b.endpoint(), peer, b.shared_signing_device())
        .await
        .unwrap();
    let receiver = MailboxInbox::new(Arc::clone(alice), account, a.shared_signing_device());
    receiver.fetch(a.endpoint()).await.unwrap();
    assert_eq!(
        alice
            .store()
            .mailbox()
            .load_send(key)
            .unwrap()
            .unwrap()
            .row
            .progress,
        DeliveryProgress::SENT
    );
    bob.store()
        .mailbox()
        .set_receipt_preference(peer, ReceiptPreference::Enabled)
        .unwrap();
    bob.complete_mailbox_sends(b.endpoint(), peer, b.shared_signing_device())
        .await
        .unwrap();
    receiver.fetch(a.endpoint()).await.unwrap();
    assert!(
        bob.store()
            .mailbox()
            .receipt_intent_page(peer, None, 64)
            .unwrap()
            .entries
            .is_empty(),
        "the production receipt send settles its exact obligations atomically"
    );
    assert_eq!(
        alice
            .store()
            .mailbox()
            .load_send(key)
            .unwrap()
            .unwrap()
            .row
            .progress,
        DeliveryProgress::DELIVERED
    );
    assert!(
        alice
            .store()
            .mailbox()
            .receipt_intent_page(account, None, 64)
            .unwrap()
            .entries
            .iter()
            .all(|row| row.logical_id != packet.envelope.delivery_id)
    );
}
