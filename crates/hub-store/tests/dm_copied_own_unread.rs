//! D4-01: a sibling's late copy of an old sent message is not a read here; a live one still is.
use hub_core::ids::{AccountId, DeliveryId, DeviceId, PacketId};
use hub_crypto::{DeviceKeyBundle, LocalMessageDirection, OsEntropy};
use hub_store::{CopiedArchiveMessage, Store};

const ACCOUNT: AccountId = AccountId::from_bytes([1; 32]);
const PEER: AccountId = AccountId::from_bytes([2; 32]);

/// Copies one DM from a sibling and returns its archive sequence here.
/// A1: the delivery id the author of a `direction` message binds with salt `marker`.
fn delivery(direction: LocalMessageDirection, marker: u8) -> DeliveryId {
    let author = if direction == LocalMessageDirection::Outgoing {
        ACCOUNT
    } else {
        PEER
    };
    hub_core::direct_message::dm_delivery_id(author, &[marker; 16])
}

fn copy(
    store: &Store,
    device: &DeviceKeyBundle,
    direction: LocalMessageDirection,
    marker: u8,
    created_at_ms: u64,
    admitted_at_ms: u64,
) -> u64 {
    store
        .message_archive()
        .admit_copied(
            device,
            ACCOUNT,
            CopiedArchiveMessage {
                sibling_device_id: DeviceId::from_bytes([5; 32]),
                sibling_device_generation: 1,
                peer_account_id: PEER,
                direction,
                delivery_id: delivery(direction, marker),
                packet_id: PacketId::from_bytes([marker; 32]),
                created_at_ms,
                content_type: hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                body: &hub_core::direct_message::DirectMessage::encode_text(
                    "text",
                    None,
                    [marker; 16],
                )
                .unwrap(),
            },
            admitted_at_ms,
            &mut OsEntropy,
        )
        .unwrap();
    store
        .message_archive()
        .message(ACCOUNT, delivery(direction, marker))
        .unwrap()
        .unwrap()
        .archive_seq()
}

#[test]
fn a_late_copy_of_an_old_outgoing_dm_keeps_a_newer_incoming_dm_unread_after_restart() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();

    // A new incoming message arrives while this conversation is not open on this device.
    let incoming = copy(
        &store,
        &device,
        LocalMessageDirection::Incoming,
        3,
        2_000_000,
        2_001_000,
    );
    let page = store
        .message_archive()
        .page_at(ACCOUNT, PEER, None, 10, 2_001_000)
        .unwrap();
    assert_eq!(page.read_through_seq, None);

    // A reconnecting sibling supplies a message this account sent long before the incoming one
    // existed. Neither device has read the newer message.
    let outgoing = copy(
        &store,
        &device,
        LocalMessageDirection::Outgoing,
        4,
        1_000,
        2_001_001,
    );
    assert!(outgoing > incoming, "the copy takes a newer sequence here");
    drop(store);

    let store = Store::open(Some(directory.path())).unwrap();
    let page = store
        .message_archive()
        .page_at(ACCOUNT, PEER, None, 10, 2_002_000)
        .unwrap();
    assert_eq!(page.messages.len(), 2);
    assert_eq!(
        page.read_through_created_at_ms, None,
        "there is no explicit sibling read"
    );
    assert!(
        page.read_through_seq
            .is_none_or(|through| through < incoming),
        "importing older outgoing history must not read the newer incoming message: incoming \
         seq {incoming}, inferred floor {:?}",
        page.read_through_seq,
    );
}

#[test]
fn a_live_copy_of_a_sibling_reply_still_reads_the_incoming_dm_before_it() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    let incoming = copy(
        &store,
        &device,
        LocalMessageDirection::Incoming,
        3,
        2_000_000,
        2_001_000,
    );
    // The reader answered on the sibling a moment ago; its copy arrives right away.
    let reply = copy(
        &store,
        &device,
        LocalMessageDirection::Outgoing,
        4,
        2_002_000,
        2_003_000,
    );
    let page = store
        .message_archive()
        .page_at(ACCOUNT, PEER, None, 10, 2_003_000)
        .unwrap();
    assert_eq!(page.read_through_seq, Some(reply));
    assert!(incoming < reply);
}
