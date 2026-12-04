//! FE-02: a Space message sent for a send request this device's user kept
//! commits once. Its commit drops the request's unsent row in the same write,
//! and a retry of the request answers with that message and commits nothing,
//! across a restart too.

use hub_store::{PendingSendOwner, PendingSendPut, SendRequestId};

use super::*;
use crate::ScopedRequestSent;

fn owner_of(account: &TestAccount) -> PendingSendOwner {
    PendingSendOwner {
        account_id: account.account_id(),
        device_id: account.device().device_id(),
        device_generation: account.device().generation(),
    }
}

fn lane_messages(account: &TestAccount, room_id: RoomId, channel_id: RoomChannelId) -> usize {
    let membership = channel_lane(&account.app, room_id, channel_id, account.account_id());
    let writer = authoring::writer_scope(room_id, channel_id, account.account_id(), membership);
    authoring::fetch_scope_operations(account.app.store(), writer)
        .unwrap()
        .iter()
        .filter_map(|operation| {
            hub_core::channel_publication::decode_scoped_channel_publication(operation).ok()
        })
        .filter(|publication| publication.kind == ChannelPublicationKind::MESSAGE_CREATED)
        .count()
}

/// Two unsent messages are kept and survive a restart in their order. The
/// first commits for its request and leaves only the second; sending it again
/// answers with the same message and commits nothing, also after another
/// restart; the second, a reply, commits too. The same request named for
/// another channel is refused.
#[test]
fn a_space_message_for_a_send_request_commits_once_across_restarts() {
    let owner = TestAccount::create("fe02-space-owner");
    let scoped = owner.app.scoped_rooms();
    let room_id = scoped
        .create_space(owner.device(), "Owner Space", 1_000)
        .unwrap()
        .room_id;
    let channel_id = scoped
        .create_channel(owner.device(), room_id, "general", 1_010)
        .unwrap();
    let other_channel = scoped
        .create_channel(owner.device(), room_id, "other", 1_015)
        .unwrap();
    scoped
        .ensure_writer_lane(owner.device(), room_id, channel_id, 1_020)
        .unwrap();
    drop(scoped);
    let first = SendRequestId::from_bytes([0x31; 16]);
    let second = SendRequestId::from_bytes([0x32; 16]);
    for (request, at) in [(first, 1_030), (second, 1_031)] {
        assert_eq!(
            owner
                .app
                .store()
                .put_pending_send(owner_of(&owner), request, at, b"sealed intent")
                .unwrap(),
            PendingSendPut::Added
        );
    }

    let owner = owner.restart(1_040);
    let kept = owner.app.store().pending_sends(owner_of(&owner)).unwrap();
    assert_eq!(
        kept.iter().map(|row| row.request_id).collect::<Vec<_>>(),
        vec![first, second]
    );

    let scoped = owner.app.scoped_rooms();
    let sent = scoped
        .send_text_completing_send(
            owner.device(),
            room_id,
            channel_id,
            "first",
            &[],
            None,
            None,
            &[],
            first,
            2_000,
            None,
        )
        .unwrap();
    assert!(sent.authored);
    let sent = sent.sent;
    let kept = owner.app.store().pending_sends(owner_of(&owner)).unwrap();
    assert_eq!(
        kept.iter().map(|row| row.request_id).collect::<Vec<_>>(),
        vec![second]
    );
    let again = scoped
        .send_text_completing_send(
            owner.device(),
            room_id,
            channel_id,
            "first",
            &[],
            None,
            None,
            &[],
            first,
            3_000,
            None,
        )
        .unwrap();
    assert_eq!(
        again,
        ScopedRequestSent {
            sent,
            authored: false
        }
    );
    assert_eq!(lane_messages(&owner, room_id, channel_id), 1);
    drop(scoped);

    let owner = owner.restart(4_000);
    let scoped = owner.app.scoped_rooms();
    let after_restart = scoped
        .send_text_completing_send(
            owner.device(),
            room_id,
            channel_id,
            "first",
            &[],
            None,
            None,
            &[],
            first,
            4_100,
            None,
        )
        .unwrap();
    assert_eq!(
        after_restart,
        ScopedRequestSent {
            sent,
            authored: false
        }
    );
    assert_eq!(
        lane_messages(&owner, room_id, channel_id),
        1,
        "no retry committed a second message"
    );

    let reply = scoped
        .send_text_completing_send(
            owner.device(),
            room_id,
            channel_id,
            "second",
            &[],
            Some(sent.operation_id),
            None,
            &[],
            second,
            4_200,
            None,
        )
        .unwrap();
    assert!(reply.authored);
    assert_ne!(reply.sent.operation_id, sent.operation_id);
    assert!(
        owner
            .app
            .store()
            .pending_sends(owner_of(&owner))
            .unwrap()
            .is_empty()
    );
    assert_eq!(lane_messages(&owner, room_id, channel_id), 2);

    let elsewhere = scoped.send_text_completing_send(
        owner.device(),
        room_id,
        other_channel,
        "first",
        &[],
        None,
        None,
        &[],
        first,
        4_300,
        None,
    );
    assert!(
        matches!(elsewhere, Err(ScopedRoomError::SendRequestMismatch)),
        "{elsewhere:?}"
    );
}

/// A Space message for a send request tells the member it mentions once: the
/// call that authors it holds the notice for them (no session with them is
/// open), and a retry that a receipt answers holds no second one.
#[test]
fn a_receipt_answer_sends_no_mention_notice_again() {
    let owner = TestAccount::create("fe02-notice-owner");
    let named = TestAccount::create("fe02-notice-named");
    let room_id = setup_space_membership(&owner, &named, 1_000);
    let scoped = owner.app.scoped_rooms();
    let channel_id = scoped
        .create_channel(owner.device(), room_id, "general", 1_100)
        .unwrap();
    scoped
        .ensure_writer_lane(owner.device(), room_id, channel_id, 1_120)
        .unwrap();
    let request = SendRequestId::from_bytes([0x41; 16]);
    let mentions = [named.account_id()];
    let waiting = || {
        owner
            .app
            .scoped_room_runtime
            .mentions()
            .waiting_for(room_id, named.account_id())
    };
    assert_eq!(waiting(), 0);

    let first = scoped
        .send_text_completing_send(
            owner.device(),
            room_id,
            channel_id,
            "hello @named",
            &[],
            None,
            None,
            &mentions,
            request,
            2_000,
            None,
        )
        .unwrap();
    assert!(first.authored);
    assert_eq!(
        waiting(),
        1,
        "the authoring call tells the mentioned member"
    );

    let again = scoped
        .send_text_completing_send(
            owner.device(),
            room_id,
            channel_id,
            "hello @named",
            &[],
            None,
            None,
            &mentions,
            request,
            3_000,
            None,
        )
        .unwrap();
    assert!(!again.authored);
    assert_eq!(again.sent, first.sent);
    assert_eq!(waiting(), 1, "a receipt's answer tells nobody again");
}
