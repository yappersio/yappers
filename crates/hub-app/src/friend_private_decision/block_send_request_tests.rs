//! FE-02 over the two friends of `block_tests`' fixture: a DM that completes a
//! send request this device's user kept drops the request's unsent row in its
//! own enqueue, and a retry of the same request answers with that delivery and
//! queues nothing.

use hub_store::{PendingSendOwner, PendingSendPut, SendRequestId};

use super::*;
use crate::{FriendPacketOutboundError, enqueue_friend_packet_completing_send};

fn text_deliveries_to(local: &LocalAccount, peer: AccountId) -> usize {
    let (deliveries, _) = local
        .app
        .store()
        .outbox()
        .pending_account_page(local.account_id, None, 100)
        .unwrap();
    deliveries
        .iter()
        .filter(|delivery| {
            delivery.envelope.to_account == peer
                && delivery.envelope.content_type.as_str() == MESSAGE_ARCHIVE_CONTENT_TYPE
        })
        .count()
}

/// A DM sent for a kept request removes the row as it is queued; sending the
/// same request again -- after a crash between the commit and its answer, or
/// after an answer that was lost -- answers with the same delivery and queues
/// no second DM, and the request no longer keeps a row. The same request
/// named for another conversation is refused.
#[tokio::test]
async fn a_dm_for_a_send_request_is_queued_once_and_a_retry_answers_with_it() {
    let Friends { alice, bob } = friends().await;
    let owner = PendingSendOwner {
        account_id: alice.account_id,
        device_id: alice.device.device_id(),
        device_generation: alice.device.generation(),
    };
    let request_id = SendRequestId::from_bytes([0x5A; 16]);
    assert_eq!(
        alice
            .app
            .store()
            .put_pending_send(owner, request_id, 2_000, b"sealed intent")
            .unwrap(),
        PendingSendPut::Added
    );
    let text = ContentType::new(MESSAGE_ARCHIVE_CONTENT_TYPE.to_owned()).unwrap();
    let first = enqueue_friend_packet_completing_send(
        &alice.app,
        &alice.device,
        alice.account_id,
        bob.account_id,
        text.clone(),
        b"hello bob",
        2_100,
        request_id,
    )
    .unwrap();
    assert!(alice.app.store().pending_sends(owner).unwrap().is_empty());
    assert_eq!(text_deliveries_to(&alice, bob.account_id), 1);

    let again = enqueue_friend_packet_completing_send(
        &alice.app,
        &alice.device,
        alice.account_id,
        bob.account_id,
        text.clone(),
        b"hello bob",
        2_200,
        request_id,
    )
    .unwrap();
    assert_eq!(again.delivery_id, first.delivery_id);
    assert_eq!(again.packet_id, first.packet_id);
    assert_eq!(
        text_deliveries_to(&alice, bob.account_id),
        1,
        "the retry queued no second DM"
    );
    assert!(matches!(
        alice
            .app
            .store()
            .put_pending_send(owner, request_id, 2_300, b"sealed intent")
            .unwrap(),
        PendingSendPut::AlreadySent(_)
    ));

    let elsewhere = enqueue_friend_packet_completing_send(
        &alice.app,
        &alice.device,
        alice.account_id,
        AccountId::from_bytes([0x77; 32]),
        text,
        b"hello bob",
        2_400,
        request_id,
    );
    assert!(
        matches!(
            elsewhere,
            Err(FriendPacketOutboundError::SendRequestMismatch)
        ),
        "{elsewhere:?}"
    );
}
