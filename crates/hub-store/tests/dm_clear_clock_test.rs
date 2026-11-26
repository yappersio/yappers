//! D1-02: clearing a visible message survives a late sibling copy.
use hub_core::ids::{AccountId, DeviceId, PacketId};
use hub_crypto::{DeviceKeyBundle, LocalMessageDirection, OsEntropy};
use hub_store::{CopiedArchiveMessage, MessageArchiveInsertOutcome, Store};

#[test]
fn a_clear_keeps_a_visible_slightly_future_dated_original_deleted_on_reimport() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    let account = AccountId::from_bytes([1; 32]);
    let peer = AccountId::from_bytes([2; 32]);
    let now = 1_000_000;
    // Thirty seconds of ordinary clock skew, well within the five-minute visibility bound.
    let body = hub_core::direct_message::DirectMessage::encode_text(
        "visible message from a clock thirty seconds ahead",
        None,
        [4; 16],
    )
    .unwrap();
    let original = || CopiedArchiveMessage {
        sibling_device_id: DeviceId::from_bytes([3; 32]),
        sibling_device_generation: 1,
        peer_account_id: peer,
        direction: LocalMessageDirection::Incoming,
        delivery_id: hub_core::direct_message::dm_delivery_id(peer, &[4; 16]),
        packet_id: PacketId::from_bytes([5; 32]),
        created_at_ms: now + 30_000,
        content_type: hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        body: &body,
    };
    assert!(matches!(
        store
            .message_archive()
            .admit_copied(&device, account, original(), now, &mut OsEntropy,)
            .unwrap(),
        MessageArchiveInsertOutcome::Inserted { .. }
    ));
    assert_eq!(
        store
            .message_archive()
            .page_at(account, peer, None, 10, now)
            .unwrap()
            .messages
            .len(),
        1
    );
    assert_eq!(
        store
            .message_archive()
            .clear_conversation_with_outcome_at(account, peer, now,)
            .unwrap(),
        (1, true)
    );
    assert_eq!(
        store
            .message_archive()
            .usage(account, peer)
            .unwrap()
            .conversation_messages,
        0
    );
    drop(store);

    // Another sibling retained the original, but had not received the local clear. Its late
    // history copy is exactly the same message, not a fresh send after the clear.
    let store = Store::open(Some(directory.path())).unwrap();
    let result = store
        .message_archive()
        .admit_copied(&device, account, original(), now + 60_000, &mut OsEntropy)
        .unwrap();
    assert_eq!(
        result,
        MessageArchiveInsertOutcome::Deleted,
        "the cleared snapshot must not reappear merely because its signed clock was slightly ahead"
    );
}
