//! The review queue of held edits: a review runs from the held revision's own
//! signed time, so an old message edited into held text today waits in the
//! queue, and clearing the filter stops holding new messages.

use hub_app::{HubApp, InitialVaultProtector, ScopedMessagePageRequest, ScopedWordFilterRule};
use hub_core::{
    bounded::BoundedString,
    room_scoped_control::{RoomWordFilterAction, RoomWordFilterEntry, RoomWordFilterMatch},
    time::unix_now_ms_saturating,
};
use hub_crypto::VaultPassword;
use std::sync::Arc;

const DAY_MS: u64 = 86_400_000;

fn review_recent_edit(original_age_days: u64) {
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    let password = VaultPassword::new("round-five-review-queue");
    app.create_account(InitialVaultProtector::Password(&password))
        .unwrap();
    let unlocked = app.unlock_local_device_password(&password, 1).unwrap();
    let device = unlocked.signing_device();
    let rooms = app.scoped_rooms();
    let now = unix_now_ms_saturating();
    let created_at = now - original_age_days * DAY_MS;
    let room = rooms
        .create_space(device, "Review queue", created_at - 100)
        .unwrap()
        .room_id;
    let channel = rooms
        .create_channel(device, room, "general", created_at - 90)
        .unwrap();
    rooms
        .ensure_writer_lane(device, room, channel, created_at - 80)
        .unwrap();
    let original = rooms
        .send_text(device, room, channel, "Ordinary original text", created_at)
        .unwrap();
    let original_page = rooms
        .messages(
            device,
            room,
            channel,
            ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .unwrap();
    let original_view = original_page
        .messages
        .iter()
        .find(|message| message.create_operation_id == original.operation_id)
        .expect("old original is admitted and visible before the edit");
    assert!(original_view.review.is_none());
    assert!(matches!(
        &original_view.content,
        hub_app::ScopedMessageContent::Available { text: Some(text), .. }
            if text == "Ordinary original text"
    ));
    rooms
        .set_word_filter(
            device,
            room,
            &ScopedWordFilterRule {
                entries: vec![RoomWordFilterEntry {
                    text: BoundedString::new("reviewword".to_owned()).unwrap(),
                    match_mode: RoomWordFilterMatch::WORD,
                    action: RoomWordFilterAction::HOLD,
                }],
                presets: vec![],
                hold_days: 7,
            },
            now - 1000,
        )
        .unwrap();
    let edited = rooms
        .edit_text(
            device,
            room,
            channel,
            original.operation_id,
            "Current edit containing reviewword",
            &[],
            now - 500,
        )
        .unwrap();
    let page = rooms
        .messages(
            device,
            room,
            channel,
            ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .unwrap();
    let view = page
        .messages
        .iter()
        .find(|message| message.create_operation_id == original.operation_id)
        .expect("author/moderator still sees the held message");
    let review = view
        .review
        .as_ref()
        .expect("current edit must wait for review");
    assert_eq!(review.revision_operation_id, edited.operation_id);
    assert!(
        review.expires_at_ms > now + 6 * DAY_MS,
        "the edited revision has almost seven days left"
    );
    let queue = rooms.held_messages(device, room).unwrap();
    // The same exact revision is still approvable; an empty queue is not evidence
    // that expiry, permissions or malformed content legitimately removed it.
    rooms
        .approve_message(
            device,
            room,
            channel,
            original.operation_id,
            edited.operation_id,
            now,
        )
        .expect("current held edit is valid and approvable");
    assert!(
        queue
            .iter()
            .any(|item| item.message.create_operation_id == original.operation_id),
        "review queue must include the currently held edit of a {original_age_days}-day-old message; queue length={}",
        queue.len(),
    );
}

#[test]
fn recent_original_edit_is_in_review_queue_positive_control() {
    review_recent_edit(1);
}

#[test]
fn old_original_recent_edit_is_in_review_queue() {
    review_recent_edit(8);
}

#[test]
fn clearing_filter_after_a_small_clock_correction_stops_holding_new_messages() {
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    let password = VaultPassword::new("round-five-filter-clock");
    app.create_account(InitialVaultProtector::Password(&password))
        .unwrap();
    let unlocked = app.unlock_local_device_password(&password, 1).unwrap();
    let device = unlocked.signing_device();
    let rooms = app.scoped_rooms();
    let now = unix_now_ms_saturating();
    let room = rooms
        .create_space(device, "Filter clock", now - 240_000)
        .unwrap()
        .room_id;
    let channel = rooms
        .create_channel(device, room, "general", now - 239_000)
        .unwrap();
    rooms
        .ensure_writer_lane(device, room, channel, now - 238_000)
        .unwrap();
    let hold = ScopedWordFilterRule {
        entries: vec![RoomWordFilterEntry {
            text: BoundedString::new("reviewword".to_owned()).unwrap(),
            match_mode: RoomWordFilterMatch::WORD,
            action: RoomWordFilterAction::HOLD,
        }],
        presets: vec![],
        hold_days: 7,
    };
    let clear = ScopedWordFilterRule {
        entries: vec![],
        presets: vec![],
        hold_days: 7,
    };
    // Control: with increasing timestamps, clearing actually changes enforcement.
    rooms
        .set_word_filter(device, room, &hold, now - 180_000)
        .unwrap();
    assert!(
        !rooms
            .check_outgoing_text(room, "reviewword", &[])
            .unwrap()
            .held
            .is_empty()
    );
    rooms
        .set_word_filter(device, room, &clear, now - 170_000)
        .unwrap();
    assert!(rooms.word_filter(room).unwrap().entries.is_empty());
    assert!(
        rooms
            .check_outgoing_text(room, "reviewword", &[])
            .unwrap()
            .held
            .is_empty()
    );

    // Same owner, causally later clear, after an ordinary 60-second backward clock
    // correction. Both records are within the five-minute allowed-skew interval.
    rooms
        .set_word_filter(device, room, &hold, now - 60_000)
        .unwrap();
    let cleared = rooms
        .set_word_filter(device, room, &clear, now - 120_000)
        .unwrap();
    assert_eq!(
        cleared.len(),
        1,
        "the correction must not invalidate the clear operation"
    );
    assert!(
        rooms.word_filter(room).unwrap().entries.is_empty(),
        "authoritative current filter is cleared"
    );
    let check = rooms.check_outgoing_text(room, "reviewword", &[]).unwrap();
    let sent = rooms
        .send_text(device, room, channel, "reviewword", now)
        .unwrap();
    let page = rooms
        .messages(
            device,
            room,
            channel,
            ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .unwrap();
    let view = page
        .messages
        .iter()
        .find(|message| message.create_operation_id == sent.operation_id)
        .expect("new message is admitted and visible to its author");
    assert!(
        view.review.is_none(),
        "new message after both rule timestamps must obey the causally current empty rule; outgoing held={:?}, review={:?}",
        check.held,
        view.review,
    );
}
