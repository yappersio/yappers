//! Space read state syncs across the account's own devices (owner decision 2026-11-21): a read
//! on one device clears the channel on its siblings, an offline sibling folds only each
//! channel's newest position, an older position never un-reads, and neither a friend nor a
//! removed device receives one.
use super::*;
use hub_viewbase::domain::DecodedDomainBody;

fn unread(device: &Device, room: RoomId, channel: RoomChannelId) -> u32 {
    device
        .app
        .scoped_rooms()
        .channels(room)
        .unwrap()
        .into_iter()
        .find(|summary| summary.channel_id == channel)
        .expect("the channel is listed")
        .unread_count
}

/// The channel's messages on `device`, oldest first, as `(created_at_ms, create id)`.
fn positions(device: &Device, room: RoomId, channel: RoomChannelId) -> Vec<(u64, RoomOperationId)> {
    let mut positions: Vec<_> = device
        .app
        .scoped_rooms()
        .messages(
            &device.device,
            room,
            channel,
            ScopedMessagePageRequest {
                before: None,
                limit: 50,
            },
        )
        .unwrap()
        .messages
        .iter()
        .map(|message| (message.created_at_ms, message.create_operation_id))
        .collect();
    positions.sort();
    positions
}

fn marker(device: &Device, room: RoomId, channel: RoomChannelId) -> Option<(u64, RoomOperationId)> {
    device
        .app
        .scoped_rooms()
        .channel_read_marker(room, channel)
        .unwrap()
        .map(|marker| (marker.created_at_ms(), marker.operation_id()))
}

/// What a synced sibling's runtime adopts: the newest signed position per channel.
fn adopt(device: &Device) -> Vec<(RoomId, RoomChannelId)> {
    let prepared = device
        .app
        .prepare_rebuilt_account_view(device.account_id())
        .unwrap();
    let reads = crate::sibling_wake::observed_reads(&prepared.base.domain().decoded);
    crate::scoped_room::adopt_sibling_reads(&device.app, &reads).unwrap()
}

fn read_records(device: &Device) -> usize {
    device
        .app
        .prepare_rebuilt_account_view(device.account_id())
        .unwrap()
        .base
        .domain()
        .decoded
        .iter()
        .filter(|op| matches!(op.body(), DecodedDomainBody::SiblingWakeReads(_)))
        .count()
}

#[tokio::test]
async fn a_read_on_one_device_clears_the_channel_on_its_sibling_and_never_on_a_friend() {
    let seed = fresh_seed();
    let a = Device::open("read-sync-a", Some(&seed)).await;
    let b = Device::open("read-sync-b", Some(&seed)).await;
    pair(&a, &b);
    let friend = Device::create("read-sync-friend").await;
    let at = test_now_ms();
    let (room, channel, _) = room_with_members(&a, &[&friend], at);
    record_directory(&a);
    sync_account_core(&a, &b);
    register(&b, &friend, room);
    import_room(&a, &b, room, channel);
    for (n, text) in ["one", "two", "three"].into_iter().enumerate() {
        send(&friend, room, channel, text, at + 300 + 10 * n as u64);
    }
    import_room(&friend, &a, room, channel);
    import_room(&friend, &b, room, channel);
    let held = positions(&a, room, channel);
    let foreign: Vec<_> = held
        .iter()
        .copied()
        .filter(|position| position.0 >= at + 300)
        .collect();
    assert_eq!(foreign.len(), 3);
    assert_eq!(unread(&b, room, channel), 3);
    let friend_marker = marker(&friend, room, channel);

    // d2 is offline while d1 reads twice: each read signs a record of its own.
    for position in [foreign[0], foreign[2]] {
        a.app
            .scoped_rooms()
            .mark_channel_read(room, channel, position.1)
            .unwrap();
        assert!(
            !a.app
                .account_checkpoints()
                .publish_sibling_wake_reads(&a.device, test_now_ms())
                .unwrap()
        );
    }
    assert_eq!(read_records(&a), 2);
    assert_eq!(unread(&a, room, channel), 0);

    // d2 comes back: one sync, and only the newest position is adopted.
    sync_account_core(&a, &b);
    assert_eq!(
        unread(&b, room, channel),
        3,
        "nothing moves before adoption"
    );
    let mut elsewhere = b.app.subscribe_reads_elsewhere();
    assert_eq!(adopt(&b), vec![(room, channel)]);
    assert_eq!(
        elsewhere.try_recv().unwrap(),
        (
            b.account_id(),
            crate::ReadElsewhere::Channel {
                room_id: room,
                channel_id: channel,
            }
        ),
        "the host is told to dismiss the channel's notices on d2"
    );
    assert_eq!(marker(&b, room, channel), Some(foreign[2]));
    assert_eq!(unread(&b, room, channel), 0, "reading on d1 cleared d2");

    // An older position, from a record d2 already holds, never un-reads.
    let mut older = crate::sibling_wake::ReadPositions::new();
    older.insert((room, channel), foreign[0]);
    assert_eq!(
        crate::scoped_room::adopt_sibling_reads(&b.app, &older).unwrap(),
        vec![(room, channel)]
    );
    assert_eq!(marker(&b, room, channel), Some(foreign[2]));
    assert_eq!(unread(&b, room, channel), 0);
    assert!(
        elsewhere.try_recv().is_err(),
        "an older read dismisses nothing"
    );

    // A friend's account never holds the record, so its own marker never moves.
    assert_eq!(read_records(&friend), 0);
    assert_eq!(marker(&friend, room, channel), friend_marker);
}

#[tokio::test]
async fn a_removed_device_is_no_longer_a_sibling_to_sign_reads_for() {
    let seed = fresh_seed();
    let a = Device::import("read-sync-removed-a", &seed).await;
    let b = Device::import("read-sync-removed-b", &seed).await;
    pair(&a, &b);
    let lists_sibling = || {
        let authority = a.app.current_manifest_authority(a.account_id()).unwrap();
        crate::dm_history::has_other_active_device(
            authority.manifest(),
            a.device_id(),
            a.device.generation(),
        )
    };
    assert!(lists_sibling());
    revoke(&a, &b);
    assert!(
        !lists_sibling(),
        "a removed device receives no read records"
    );
}
