//! #217: a Space-wide "Mark all as read".
use super::*;
use hub_viewbase::domain::DecodedDomainBody;

/// `owner`'s Space with two channels `member` reads, each holding foreign messages the
/// member has not read: two in the first, three in the second.
fn two_unread_channels(
    owner: &TestAccount,
    member: &TestAccount,
) -> (RoomId, RoomChannelId, RoomChannelId) {
    for account in [owner, member] {
        account.app.scoped_room_runtime.index_knobs().pace_freely();
    }
    let (room, general) = setup_shared_channel(owner, member, 1000);
    let rooms = owner.app.scoped_rooms();
    let random = rooms
        .create_channel(owner.device(), room, "random", 2000)
        .unwrap();
    rooms
        .grant_channel_access_to_members(owner.device(), room, random, 2010)
        .unwrap();
    rooms
        .ensure_writer_lane(owner.device(), room, random, 2020)
        .unwrap();
    for scope in [
        authoring::space_scope(room),
        authoring::channel_scope(room, random),
    ] {
        let report = member
            .app
            .scoped_rooms()
            .import_operations(
                room,
                authoring::fetch_scope_operations(owner.app.store(), scope).unwrap(),
                Vec::new(),
            )
            .unwrap();
        assert!(report.rejected.is_empty(), "{report:?}");
    }
    for (channel, text, at) in [
        (general, "one", 3000),
        (general, "two", 3100),
        (random, "three", 3200),
        (random, "four", 3300),
        (random, "five", 3400),
    ] {
        rooms
            .send_text(owner.device(), room, channel, text, at)
            .unwrap();
    }
    for channel in [general, random] {
        import_foreign_unread_fixture(member, owner, room, channel);
    }
    (room, general, random)
}

fn unread(member: &TestAccount) -> (u32, Vec<(RoomChannelId, u32)>) {
    let row = member
        .app
        .scoped_rooms()
        .spaces_dashboard(member.device())
        .unwrap()
        .remove(0);
    let channels = row
        .channels
        .iter()
        .map(|channel| (channel.summary.channel_id, channel.summary.unread_count))
        .collect();
    (row.unread_count, channels)
}

fn newest(account: &TestAccount, room: RoomId, channel: RoomChannelId) -> (u64, RoomOperationId) {
    index::newest_listed(account.app.store(), room, channel, u64::MAX)
        .unwrap()
        .unwrap()
}

#[test]
fn mark_space_read_reads_every_channel_and_a_later_message_unreads_its_channel_again() {
    let owner = TestAccount::create("s217-owner");
    let member = TestAccount::create("s217-member");
    let (room, general, random) = two_unread_channels(&owner, &member);
    let (total, mut channels) = unread(&member);
    channels.sort();
    let mut expected = vec![(general, 2), (random, 3)];
    expected.sort();
    assert_eq!((total, channels), (5, expected));

    let rooms = member.app.scoped_rooms();
    let mut marked = rooms.mark_space_read(room).unwrap();
    marked.sort_by_key(|(channel, _)| *channel);
    let mut expected: Vec<_> = [general, random]
        .into_iter()
        .map(|channel| {
            let (created_at_ms, operation_id) = newest(&member, room, channel);
            (
                channel,
                ScopedMessageCursor::new(created_at_ms, operation_id),
            )
        })
        .collect();
    expected.sort_by_key(|(channel, _)| *channel);
    assert_eq!(marked, expected);
    for (channel, cursor) in &expected {
        assert_eq!(
            rooms.channel_read_marker(room, *channel).unwrap(),
            Some(*cursor)
        );
    }
    let (total, channels) = unread(&member);
    assert_eq!(total, 0);
    assert!(
        channels.iter().all(|(_, count)| *count == 0),
        "{channels:?}"
    );
    // Idempotent: nothing newer is held, so a second call moves nothing.
    assert_eq!(rooms.mark_space_read(room).unwrap().len(), 2);

    owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room, random, "six", 3500)
        .unwrap();
    import_foreign_unread_fixture(&member, &owner, room, random);
    let (total, channels) = unread(&member);
    assert_eq!(total, 1);
    for (channel, count) in channels {
        assert_eq!(count, u32::from(channel == random), "{channel:?}");
    }
}

#[test]
fn mark_space_read_publishes_one_sibling_read_chunk_with_every_channel() {
    let owner = TestAccount::create("s217-sibling-owner");
    let member = TestAccount::create("s217-sibling-member");
    let (room, general, random) = two_unread_channels(&owner, &member);
    member
        .app
        .sibling_wake
        .reads_dirty
        .store(false, std::sync::atomic::Ordering::Release);
    member.app.scoped_rooms().mark_space_read(room).unwrap();
    assert!(
        member
            .app
            .sibling_wake
            .reads_dirty
            .load(std::sync::atomic::Ordering::Acquire),
        "the Space-wide read asks the sibling runtime for a read receipt"
    );
    member
        .app
        .account_checkpoints()
        .publish_sibling_wake_reads(member.device(), 10_000)
        .unwrap();
    let prepared = member
        .app
        .prepare_rebuilt_account_view(member.account_id())
        .unwrap();
    let decoded = &prepared.base.domain().decoded;
    assert_eq!(
        decoded
            .iter()
            .filter(|op| matches!(op.body(), DecodedDomainBody::SiblingWakeReads(_)))
            .count(),
        1,
        "one signed chunk for the whole Space"
    );
    let reads = crate::sibling_wake::observed_reads(decoded);
    for channel in [general, random] {
        assert_eq!(reads[&(room, channel)], newest(&member, room, channel));
    }
}
