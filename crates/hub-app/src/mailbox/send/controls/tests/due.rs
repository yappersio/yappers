//! Due retry uses real signed frozen ciphertext and the production inbox, without another body fetch.
use super::*;

pub(super) async fn retry(
    alice: &Arc<HubApp>,
    a: &crate::LocalDeviceNode,
    bob: &Arc<HubApp>,
    b: &crate::LocalDeviceNode,
) {
    let account = a.identity().account_id();
    let peer = b.identity().account_id();
    let now = hub_core::time::unix_now_ms_saturating();
    let packet = bob
        .friend_packet_authoring()
        .enqueue(
            b.shared_signing_device(),
            bob.current_manifest_authority(peer).unwrap(),
            account,
            hub_core::wire::ContentType::new(
                hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.into(),
            )
            .unwrap(),
            &hub_core::direct_message::DirectMessage::encode_text(
                "held until due",
                None,
                hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
            )
            .unwrap(),
            now,
            &mut OsEntropy,
        )
        .unwrap();
    let catalog = bob.mailbox_catalog().unwrap();
    let key = crate::mailbox::send::materialize::packet(
        bob.store(),
        b.signing_device(),
        &packet.envelope,
        |store| catalog.pin(store).map(|pin| pin.service_key()),
        now,
        hub_core::mailbox::copy::Wake::NONE,
    )
    .unwrap();
    let source = bob
        .store()
        .mailbox()
        .load_ticket(peer, account)
        .unwrap()
        .unwrap()
        .stores()
        .unwrap()
        .remove(0)
        .store_id;
    let copy = hub_core::codec::CanonicalBytes::from_value(
        &bob.store().mailbox().sealed_send_copy(key, source).unwrap(),
    )
    .unwrap();
    alice
        .store()
        .mailbox()
        .hold_copy_until_due(account, source, &copy, now + 60_000, now)
        .unwrap();
    let inbox = MailboxInbox::new(Arc::clone(alice), account, a.shared_signing_device());
    inbox.fetch(a.endpoint()).await.unwrap();
    assert!(
        alice
            .store()
            .message_archive()
            .message(account, packet.envelope.delivery_id)
            .unwrap()
            .is_none()
    );
    // Arrange a due retained row without wall-clock sleeps or changing any signed bytes.
    hub_store::mailbox::test_support::make_quarantine_due(
        alice.store(),
        account,
        source,
        copy.decode().unwrap().header.decode().unwrap().copy_id,
        now - 1,
    )
    .unwrap();
    let report = inbox.fetch(a.endpoint()).await.unwrap();
    assert_eq!(report.bodies, 1);
    assert!(
        alice
            .store()
            .message_archive()
            .message(account, packet.envelope.delivery_id)
            .unwrap()
            .is_some()
    );
    assert_eq!(inbox.fetch(a.endpoint()).await.unwrap().bodies, 0);
}
