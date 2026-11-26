//! Ordinary packets cannot settle before consent, including the not-addressed path.
use super::*;

#[test]
fn pending_consent_has_no_ack_and_the_original_packet_is_visible_after_acceptance() {
    let f = Fixture::with_accounts(11, 22, false);
    let case = PacketCase::new(
        &f,
        145,
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        &hub_core::direct_message::DirectMessage::encode_text(
            "arrived before decision",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
    );
    let attempt = || {
        f.store.mailbox().prepare_receive(
            case.input(&f, ReceiveContent::DirectMessage),
            &f.local.device,
            &mut Entropy(146),
        )
    };
    assert!(matches!(
        attempt(),
        Err(MailboxError::Inbox(
            crate::InboxStoreError::ContactNotAccepted
        ))
    ));
    for service in Fixture::stores() {
        assert!(
            f.store
                .mailbox()
                .pending_acks(f.local.account(), service, 64)
                .unwrap()
                .is_empty()
        );
    }
    assert!(
        f.store
            .mailbox()
            .receipt_intent_page(f.local.account(), None, 64)
            .unwrap()
            .entries
            .is_empty()
    );
    f.accept_peer();
    let result = f
        .store
        .mailbox()
        .commit_receive(attempt().unwrap())
        .unwrap();
    assert!(result.new_delivery);
    let history = f
        .store
        .message_archive()
        .page_at(f.local.account(), f.peer.account(), None, 64, 2000)
        .unwrap();
    assert_eq!(history.messages.len(), 1);
    assert_eq!(case.header.not_after, 500_000);
}

#[test]
fn pending_consent_cannot_ack_a_sibling_only_packet_as_not_addressed() {
    let f = Fixture::with_accounts(11, 22, false);
    let target = f
        .local
        .manifest()
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| entry.device_id == f.sibling.device_id())
        .unwrap();
    let packet = hub_crypto::encrypt_mailbox_packet_for_devices(
        &f.peer.device,
        f.peer.manifest(),
        f.local.manifest(),
        std::slice::from_ref(target),
        metadata(147, hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE),
        hub_core::wire::PacketNonce::from_bytes([7; 24]),
        &hub_core::direct_message::DirectMessage::encode_text(
            "sibling only before decision",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
        &mut Entropy(148),
    )
    .unwrap();
    let case = PacketCase::from_packet(&f, packet);
    let attempt = || {
        f.store.mailbox().prepare_receive(
            case.input(&f, ReceiveContent::DirectMessage),
            &f.local.device,
            &mut Entropy(149),
        )
    };
    assert!(matches!(
        attempt(),
        Err(MailboxError::Inbox(
            crate::InboxStoreError::ContactNotAccepted
        ))
    ));
    assert!(
        f.store
            .mailbox()
            .pending_acks(f.local.account(), Fixture::stores()[0], 64)
            .unwrap()
            .is_empty()
    );
    f.accept_peer();
    let result = f
        .store
        .mailbox()
        .commit_receive(attempt().unwrap())
        .unwrap();
    assert!(result.catchup_pending);
    assert!(!result.receipt_queued);
    assert_eq!(
        f.store
            .mailbox()
            .held_disposition(f.local.account(), Fixture::stores()[0], case.header.copy_id)
            .unwrap(),
        Some(AckDisposition::NOT_ADDRESSED)
    );
}
