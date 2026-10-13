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

/// Opens `author`'s writer lane, sends `text` dated `at_ms` and hands the
/// lane to `reader`, which judges it.
fn hand_over(
    author: &TestAccount,
    reader: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    text: &str,
    at_ms: u64,
) {
    let rooms = author.app.scoped_rooms();
    rooms
        .ensure_writer_lane(author.device(), room_id, channel_id, 2_000)
        .unwrap();
    rooms
        .send_text(author.device(), room_id, channel_id, text, at_ms)
        .unwrap();
    let lane = channel_lane(reader, room_id, channel_id, author.account_id());
    move_writer_lane(
        &author.app,
        &reader.app,
        room_id,
        channel_id,
        author.account_id(),
        lane,
    );
}

/// OR-3, no polling: with nothing held back the due-content task arms no
/// timer -- an hour of virtual time passes without it waking once. A message
/// held back arms it for when that message is due; one held back later but
/// due earlier moves the timer earlier; one due later leaves it. The
/// assertions read the timer the task armed, not what showed when.
#[tokio::test(start_paused = true)]
async fn the_due_timer_is_armed_only_for_held_content_and_moves_for_an_earlier_one() {
    let owner = TestAccount::create("or3-timer-owner");
    let member = TestAccount::create("or3-timer-member");
    let third = TestAccount::create("or3-timer-third");
    let (room_id, channel_id) = setup_shared_channel(&owner, &member, 1_000);
    admit_to_shared_channel(&owner, &[&member], &third, room_id, channel_id, 1_100);
    governance::set_admission_clock(&owner.app, NOW_MS);
    let due_at = |created_at_ms: u64| Some(created_at_ms - ALLOWED_CLOCK_SKEW_MS);

    let mut armed = owner.app.scoped_room_runtime.content_deadline();
    let cancel = tokio_util::sync::CancellationToken::new();
    let task = super::super::due_content::spawn(Arc::clone(&owner.app), cancel.clone());
    armed
        .changed()
        .await
        .expect("the task arms its first timer");
    assert_eq!(*armed.borrow_and_update(), None, "nothing is held");
    tokio::time::sleep(std::time::Duration::from_secs(3_600)).await;
    assert!(
        !armed.has_changed().unwrap(),
        "an idle Space wakes the task never"
    );

    let wait_until = |expected: Option<u64>| {
        let mut armed = armed.clone();
        async move {
            tokio::time::timeout(
                std::time::Duration::from_secs(60),
                armed.wait_for(|deadline| *deadline == expected),
            )
            .await
            .expect("the timer moves")
            .expect("the task runs");
        }
    };
    hand_over(
        &member,
        &owner,
        room_id,
        channel_id,
        "in an hour",
        NOW_MS + HOUR_MS,
    );
    wait_until(due_at(NOW_MS + HOUR_MS)).await;

    hand_over(
        &third,
        &owner,
        room_id,
        channel_id,
        "in half an hour",
        NOW_MS + HOUR_MS / 2,
    );
    wait_until(due_at(NOW_MS + HOUR_MS / 2)).await;

    hand_over(
        &member,
        &owner,
        room_id,
        channel_id,
        "in two hours",
        NOW_MS + 2 * HOUR_MS,
    );
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
    assert_eq!(
        *armed.borrow(),
        due_at(NOW_MS + HOUR_MS / 2),
        "a later hold leaves the timer where it is"
    );
    assert_eq!(
        owner.app.scoped_room_runtime.earliest_content_due(),
        Some(NOW_MS + HOUR_MS / 2)
    );

    cancel.cancel();
    task.await.unwrap();
}

/// LOW-3: a room whose release keeps failing -- here a held row that no longer reads -- is tried
/// again after a delay that doubles up to a bound, never every second for good. The count is of
/// the timers the task arms, one per try.
#[tokio::test(start_paused = true)]
async fn a_room_whose_release_keeps_failing_is_retried_with_a_bounded_backoff() {
    let owner = TestAccount::create("or3-backoff-owner");
    governance::set_admission_clock(&owner.app, NOW_MS);
    let room_id = RoomId::from_bytes([0x5A; 32]);
    let mut key = room_id.as_bytes().to_vec();
    key.push(0x75);
    key.extend(1_u64.to_be_bytes());
    key.extend([0_u8; 31]);
    let mut delta = hub_store::RoomScopedIndexDelta::for_room(room_id);
    delta.put(hub_store::RoomScopedIndexTable::IndexMeta, &key, &[]);
    owner.app.store().commit_room_scoped_index(&delta).unwrap();
    owner.app.scoped_room_runtime.note_content_due(room_id, 1);
    assert!(
        owner
            .app
            .scoped_rooms()
            .release_due_content(room_id)
            .is_err()
    );

    let mut armed = owner.app.scoped_room_runtime.content_deadline();
    let cancel = tokio_util::sync::CancellationToken::new();
    let task = super::super::due_content::spawn(Arc::clone(&owner.app), cancel.clone());
    let end = tokio::time::Instant::now() + std::time::Duration::from_secs(120);
    let mut tries = 0_u32;
    while let Ok(Ok(())) = tokio::time::timeout_at(end, armed.changed()).await {
        tries += 1;
    }
    cancel.cancel();
    task.await.unwrap();
    assert!(
        (2..=10).contains(&tries),
        "the failing room was tried {tries} times in two minutes"
    );
}
