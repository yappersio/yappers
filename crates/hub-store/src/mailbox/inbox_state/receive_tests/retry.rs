//! Historical opening preserves transport horizons while current authority and live controls stay current.
use super::*;

#[test]
fn pending_ciphertext_can_commit_after_expiry_without_backdating_new_receipt_work() {
    let f = Fixture::new();
    let case = PacketCase::new(
        &f,
        89,
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        &hub_core::direct_message::DirectMessage::encode_text(
            "retained before expiry",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
    );
    let now = 900_001;
    let prepared = f
        .store
        .mailbox()
        .prepare_receive_retry(
            case.input(&f, ReceiveContent::DirectMessage),
            &f.local.device,
            &[],
            &mut Entropy(190),
            now,
        )
        .unwrap();
    f.store.mailbox().commit_receive(prepared).unwrap();
    assert_eq!(
        f.store
            .message_archive()
            .page_at(f.local.account(), f.peer.account(), None, 64, now)
            .unwrap()
            .messages
            .len(),
        1
    );
    let rows = f
        .store
        .mailbox()
        .receipt_intent_page(f.local.account(), None, 64)
        .unwrap();
    assert_eq!(rows.entries[0].source_not_after, 500_000);
    assert_eq!(rows.entries[0].not_before_ms, now + 5000);
    let database = f.store.database();
    let read = database.begin_read().unwrap();
    use redb::ReadableDatabase;
    let key = held_key(
        f.local.account(),
        &identity(
            f.local.account(),
            f.peer.account(),
            case.packet.delivery_id,
            1,
            InnerKind::PACKET,
        ),
    );
    let raw = read
        .open_table(crate::mailbox::schema::MAILBOX_RECEIVE_IDENTITIES)
        .unwrap()
        .get(key.as_slice())
        .unwrap()
        .unwrap()
        .value()
        .to_vec();
    let held: hub_core::mailbox::storage_types::client_receive::ClientHeldIdentity =
        hub_core::codec::decode_canonical_body(&raw).unwrap();
    assert_eq!(held.received_at_ms, 2000);
    assert_eq!(held.not_after, 500_000);
}

#[test]
fn late_first_observation_cannot_reanimate_an_expired_packet_or_transient_offer() {
    let f = Fixture::new();
    let case = PacketCase::new(
        &f,
        90,
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        &hub_core::direct_message::DirectMessage::encode_text(
            "already expired at arrival",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
    );
    let mut input = case.input(&f, ReceiveContent::DirectMessage);
    input.now_ms = 600_000;
    assert!(matches!(
        f.store.mailbox().prepare_receive_retry(
            input,
            &f.local.device,
            &[],
            &mut Entropy(191),
            900_000
        ),
        Err(MailboxError::Crypto(hub_crypto::CryptoError::PacketExpired))
    ));
    let offer = categories::audio_offer(&f);
    let case = categories::control(
        &f,
        91,
        hub_core::audio::AUDIO_OFFER_CONTENT_TYPE,
        &encode_canonical_body(&offer).unwrap(),
    );
    assert!(matches!(
        f.store.mailbox().prepare_receive_retry(
            case.input(&f, ReceiveContent::OtherKnown),
            &f.local.device,
            &[],
            &mut Entropy(192),
            900_000
        ),
        Err(MailboxError::Inbox(
            crate::InboxStoreError::AudioControlExpired
        ))
    ));
    assert!(
        f.store
            .audio_sessions()
            .get(f.local.account(), offer.context.session_id)
            .unwrap()
            .is_none()
    );
    assert!(
        f.store
            .mailbox()
            .pending_acks(f.local.account(), Fixture::stores()[0], 64)
            .unwrap()
            .is_empty()
    );
}
