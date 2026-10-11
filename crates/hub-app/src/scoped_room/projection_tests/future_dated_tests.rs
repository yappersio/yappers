//! OR-3: content another account dated more than `ALLOWED_CLOCK_SKEW_MS`
//! ahead of this device's clock waits for its time, as a governance record
//! does (`hub_room::FUTURE_DATED_MS`): stored, but neither shown, counted
//! unread nor placed in its channel until it is due.

use hub_core::limits::ALLOWED_CLOCK_SKEW_MS;

use super::*;

const NOW_MS: u64 = 10_000_000;
const HOUR_MS: u64 = 3_600_000;

/// The creates `reader` lists in `channel_id`, oldest first.
fn listed(
    reader: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Vec<RoomOperationId> {
    let mut page = reader
        .app
        .scoped_rooms()
        .messages(
            reader.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 50,
            },
        )
        .unwrap()
        .messages;
    page.reverse();
    page.into_iter()
        .map(|message| message.create_operation_id)
        .collect()
}

fn unread(reader: &TestAccount, room_id: RoomId, channel_id: RoomChannelId) -> u32 {
    reader
        .app
        .scoped_rooms()
        .channels(room_id)
        .unwrap()
        .into_iter()
        .find(|summary| summary.channel_id == channel_id)
        .expect("channel listed")
        .unread_count
}

/// A message dated an hour ahead is held: the reader lists and counts the
/// others in their order, and a release before its time changes nothing.
/// Once the reader's clock is within the skew of it, a release shows it in
/// its place and counts it. A message dated exactly the skew ahead shows at
/// once.
#[test]
fn a_message_dated_an_hour_ahead_waits_for_its_time_and_then_shows() {
    let owner = TestAccount::create("or3-owner-1");
    let member = TestAccount::create("or3-member-1");
    let (room_id, channel_id) = setup_shared_channel(&owner, &member, 1_000);
    governance::set_admission_clock(&owner.app, NOW_MS);

    let member_rooms = member.app.scoped_rooms();
    let send = |text: &str, at_ms: u64| {
        member_rooms
            .send_text(member.device(), room_id, channel_id, text, at_ms)
            .unwrap()
            .operation_id
    };
    let on_time = send("on time", NOW_MS);
    let within_skew = send("within the skew", NOW_MS + ALLOWED_CLOCK_SKEW_MS);
    let ahead = send("an hour ahead", NOW_MS + HOUR_MS);
    let own = owner
        .app
        .scoped_rooms()
        .send_text(
            owner.device(),
            room_id,
            channel_id,
            "the reader's own",
            NOW_MS + 1,
        )
        .unwrap()
        .operation_id;
    let member_lane = channel_lane(&owner, room_id, channel_id, member.account_id());
    move_writer_lane(
        &member.app,
        &owner.app,
        room_id,
        channel_id,
        member.account_id(),
        member_lane,
    );

    assert_eq!(
        listed(&owner, room_id, channel_id),
        [on_time, own, within_skew]
    );
    assert_eq!(unread(&owner, room_id, channel_id), 2);
    assert!(
        index::stored_standing(owner.app.store(), ahead)
            .unwrap()
            .is_some(),
        "the message is stored while it waits"
    );

    assert_eq!(
        index::next_due(owner.app.store(), room_id).unwrap(),
        Some(NOW_MS + HOUR_MS)
    );
    owner
        .app
        .scoped_rooms()
        .release_due_content(room_id)
        .unwrap();
    assert_eq!(
        listed(&owner, room_id, channel_id),
        [on_time, own, within_skew]
    );

    governance::set_admission_clock(&owner.app, NOW_MS + HOUR_MS - ALLOWED_CLOCK_SKEW_MS);
    owner
        .app
        .scoped_rooms()
        .release_due_content(room_id)
        .unwrap();
    assert_eq!(
        listed(&owner, room_id, channel_id),
        [on_time, own, within_skew, ahead]
    );
    assert_eq!(unread(&owner, room_id, channel_id), 3);
    assert_eq!(index::next_due(owner.app.store(), room_id).unwrap(), None);
}
