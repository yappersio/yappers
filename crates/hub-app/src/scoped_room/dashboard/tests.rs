use super::*;
use crate::StateInvalidationScope;

fn with_account(run: impl FnOnce(&Arc<crate::HubApp>, &DeviceKeyBundle)) {
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(crate::HubApp::open(Some(directory.path())).unwrap());
    let password = hub_crypto::VaultPassword::new("dashboard limits");
    app.create_account(crate::InitialVaultProtector::Password(&password))
        .unwrap();
    let unlocked = app.unlock_local_device_password(&password, 1).unwrap();
    run(&app, unlocked.signing_device());
}
fn id(n: u32) -> [u8; 32] {
    let mut id = [0; 32];
    id[..4].copy_from_slice(&n.to_be_bytes());
    id
}

#[test]
fn dashboard_cache_at_two_hundred_spaces_invalidates_only_the_changed_channel() {
    with_account(|app, device| {
        let rooms = app.scoped_rooms();
        let room = rooms.create_space(device, "cache", 1000).unwrap().room_id;
        rooms.create_channel(device, room, "general", 1100).unwrap();
        let base = rooms
            .spaces_dashboard(device)
            .unwrap()
            .remove(0)
            .channels
            .remove(0);
        let state = governance::state(app, room).unwrap();
        let mut cache = DashboardCache::default();
        for space in 1..=200u32 {
            for channel in 1..=10u32 {
                let room = RoomId::from_bytes(id(space));
                let channel = hub_core::ids::RoomChannelId::from_bytes(id(channel));
                let (ticket, _) = cache.lookup(room, channel, &state, None);
                let mut row = base.clone();
                row.summary.channel_id = channel;
                cache.store(room, channel, ticket, row);
            }
        }
        let changed_room = RoomId::from_bytes(id(100));
        let changed_channel = hub_core::ids::RoomChannelId::from_bytes(id(3));
        cache.invalidate(&[StateInvalidationScope::SpaceChannel {
            room_id: changed_room,
            channel_id: changed_channel,
        }]);
        let mut misses = 0;
        for space in 1..=200u32 {
            for channel in 1..=10u32 {
                misses += usize::from(
                    cache
                        .lookup(
                            RoomId::from_bytes(id(space)),
                            hub_core::ids::RoomChannelId::from_bytes(id(channel)),
                            &state,
                            None,
                        )
                        .1
                        .is_none(),
                );
            }
        }
        assert_eq!(misses, 1);
        let (old, _) = cache.lookup(changed_room, changed_channel, &state, None);
        cache.invalidate(&[StateInvalidationScope::SpaceChannel {
            room_id: changed_room,
            channel_id: changed_channel,
        }]);
        let (fresh, _) = cache.lookup(changed_room, changed_channel, &state, None);
        cache.store(changed_room, changed_channel, old, base.clone());
        assert!(
            cache
                .lookup(changed_room, changed_channel, &state, None)
                .1
                .is_none(),
            "late computations must not refill a newer slot"
        );
        cache.store(changed_room, changed_channel, fresh, base);
        assert!(
            cache
                .lookup(changed_room, changed_channel, &state, None)
                .1
                .is_some()
        );
        eprintln!(
            "LIMIT-11 spaces=200 channels_per_space=10 cached_channels=2000 changed_channel_cache_misses={misses}"
        );
    });
}

/// Plan slice S1: an app room's messages are dashboard activity like a text
/// channel's, while its live session keeps the voice reading.
#[test]
fn an_app_rooms_messages_are_dashboard_activity() {
    use hub_core::room_scoped_control::RoomChannelType;
    with_account(|app, device| {
        let rooms = app.scoped_rooms();
        let room = rooms
            .create_space(device, "app dashboard", 1_000)
            .unwrap()
            .room_id;
        let channel = rooms
            .create_channel_of_type(device, room, "app", RoomChannelType::APP, None, &[], 1_100)
            .unwrap();
        rooms
            .send_text(device, room, channel, "hello", 1_200)
            .unwrap();
        let dashboard = rooms.spaces_dashboard(device).unwrap().remove(0);
        let row = dashboard
            .channels
            .iter()
            .find(|row| row.summary.channel_id == channel)
            .expect("the app room is on the dashboard");
        assert_eq!(row.summary.channel_type, RoomChannelType::APP);
        assert_eq!(row.last_activity_ms, Some(1_200));
    });
}

#[test]
fn a_space_delta_rebuilds_one_channel_with_constant_activity_metadata() {
    with_account(|app, device| {
        let rooms = app.scoped_rooms();
        let mut spaces = Vec::new();
        let mut channels = Vec::new();
        for n in 0..2u64 {
            let at = 1000 + n * 10000;
            let room = rooms
                .create_space(device, &format!("Space {n}"), at)
                .unwrap()
                .room_id;
            spaces.push(room);
            let mut held = Vec::new();
            for channel in 0..10u64 {
                let at = at + 100 + channel * 10;
                let id = rooms
                    .create_channel(device, room, &format!("channel{channel}"), at)
                    .unwrap();
                rooms
                    .send_text(device, room, id, "activity", at + 1)
                    .unwrap();
                held.push(id);
            }
            channels.push(held);
        }
        assert_eq!(rooms.spaces_dashboard(device).unwrap().len(), 2);
        {
            let mut cache = app.scoped_room_runtime.dashboard.lock().unwrap();
            cache.activity_rows = 0;
            cache.channel_builds = 0;
        }
        rooms
            .send_text(device, spaces[0], channels[0][0], "changed", 30000)
            .unwrap();
        let changed = rooms.spaces_dashboard_for(device, &spaces[..1]).unwrap();
        assert_eq!(changed.len(), 1);
        assert_eq!(changed[0].channels.len(), 10);
        let activity_seek_rows;
        {
            let mut cache = app.scoped_room_runtime.dashboard.lock().unwrap();
            assert_eq!(cache.channel_builds, 1);
            activity_seek_rows = cache.activity_rows;
            assert!(activity_seek_rows <= 1);
            cache.channel_builds = 0;
            cache.activity_rows = 0;
        }
        rooms.spaces_dashboard_for(device, &spaces[1..]).unwrap();
        let local = rooms.local_account_id().unwrap();
        app.publish_state_invalidation(
            local,
            [StateInvalidationScope::SpacePresence { room_id: spaces[0] }],
        )
        .unwrap();
        rooms.spaces_dashboard_for(device, &spaces[..1]).unwrap();
        let cache = app.scoped_room_runtime.dashboard.lock().unwrap();
        assert_eq!(cache.channel_builds, 0);
        assert_eq!(cache.activity_rows, 0);
        eprintln!(
            "LIMIT-11 event old_activity_timeline_rows=202000 old_message_views=2000 new_spaces=1 new_channel_builds=1 new_activity_seek_rows={activity_seek_rows} new_message_views=0 presence_activity_rows=0"
        );
    });
}

#[test]
fn latest_activity_seeks_past_more_than_a_hundred_deleted_creates() {
    with_account(|app, device| {
        let rooms = app.scoped_rooms();
        let room = rooms.create_space(device, "seek", 1000).unwrap().room_id;
        let channel = rooms.create_channel(device, room, "general", 1100).unwrap();
        let first = rooms
            .send_text(device, room, channel, "still visible", 1200)
            .unwrap();
        let at = rooms
            .scoped_message_view(device, room, channel, first.operation_id)
            .unwrap()
            .unwrap()
            .created_at_ms;
        for n in 0..101u64 {
            let now = 2000 + n * 10;
            let sent = rooms
                .send_text(device, room, channel, "deleted", now)
                .unwrap();
            rooms
                .delete_message(device, room, channel, sent.operation_id, now + 1)
                .unwrap();
        }
        app.scoped_room_runtime
            .dashboard
            .lock()
            .unwrap()
            .activity_rows = 0;
        let dashboard = rooms.spaces_dashboard_for(device, &[room]).unwrap();
        assert_eq!(dashboard[0].last_activity_ms, Some(at));
        assert_eq!(
            app.scoped_room_runtime
                .dashboard
                .lock()
                .unwrap()
                .activity_rows,
            1
        );
    });
}

#[test]
fn activity_is_backfilled_during_the_bounded_v9_index_upgrade() {
    with_account(|app, device| {
        let rooms = app.scoped_rooms();
        let room = rooms.create_space(device, "upgrade", 1000).unwrap().room_id;
        let channel = rooms.create_channel(device, room, "general", 1100).unwrap();
        let sent = rooms
            .send_text(device, room, channel, "old retained activity", 1200)
            .unwrap();
        let at = rooms
            .scoped_message_view(device, room, channel, sent.operation_id)
            .unwrap()
            .unwrap()
            .created_at_ms;
        let mut delta = hub_store::RoomScopedIndexDelta::for_room(room);
        let mut prefix = room.as_bytes().to_vec();
        prefix.push(0x78);
        let mut end = prefix.clone();
        end.extend([255; 128]);
        for (key, _) in app
            .store()
            .room_scoped_index_range(
                hub_store::RoomScopedIndexTable::IndexMeta,
                &prefix,
                &end,
                64,
            )
            .unwrap()
        {
            delta.delete(hub_store::RoomScopedIndexTable::IndexMeta, &key);
        }
        let key = hub_store::index_meta_key(room);
        let mut meta = app
            .store()
            .room_scoped_index_get(hub_store::RoomScopedIndexTable::IndexMeta, &key)
            .unwrap()
            .unwrap();
        meta[..4].copy_from_slice(&9u32.to_be_bytes());
        delta.put(hub_store::RoomScopedIndexTable::IndexMeta, &key, &meta);
        app.store().commit_room_scoped_index(&delta).unwrap();
        app.scoped_room_runtime
            .dashboard
            .lock()
            .unwrap()
            .invalidate(&[StateInvalidationScope::Space { room_id: room }]);
        let mut ready = false;
        for _ in 0..1000 {
            rooms.run_decrypt_chunk(device, room).unwrap();
            if let Ok(dashboard) = rooms.spaces_dashboard_for(device, &[room]) {
                assert_eq!(dashboard[0].last_activity_ms, Some(at));
                ready = true;
                break;
            }
        }
        assert!(ready, "activity upgrade failed to finish");
    });
}

#[test]
fn presence_refreshes_voice_participants_without_rebuilding_text_activity() {
    with_account(|app, device| {
        let rooms = app.scoped_rooms();
        let room = rooms
            .create_space(device, "presence cache", 1000)
            .unwrap()
            .room_id;
        rooms.create_channel(device, room, "text", 1100).unwrap();
        rooms
            .create_voice_channel(device, room, "voice", &[], 1200)
            .unwrap();
        rooms.spaces_dashboard_for(device, &[room]).unwrap();
        {
            let mut cache = app.scoped_room_runtime.dashboard.lock().unwrap();
            cache.channel_builds = 0;
            cache.activity_rows = 0;
        }
        let local = app.store().local_identity().unwrap().unwrap().account_id();
        app.publish_state_invalidation(
            local,
            [StateInvalidationScope::SpacePresence { room_id: room }],
        )
        .unwrap();
        rooms.spaces_dashboard_for(device, &[room]).unwrap();
        let cache = app.scoped_room_runtime.dashboard.lock().unwrap();
        assert_eq!(
            cache.channel_builds, 1,
            "the voice participant projection must refresh"
        );
        assert_eq!(cache.activity_rows, 0, "text activity remains cached");
    });
}

#[test]
fn pruning_retained_content_removes_its_dashboard_activity() {
    with_account(|app, device| {
        let rooms = app.scoped_rooms();
        let room = rooms
            .create_space(device, "pruned dashboard", 1000)
            .unwrap()
            .room_id;
        let keeper = rooms
            .create_space(device, "unrelated dashboard", 5000)
            .unwrap()
            .room_id;
        let channel = rooms.create_channel(device, room, "general", 1100).unwrap();
        let mut sent = None;
        for n in 0..256u64 {
            sent = Some(
                rooms
                    .send_text(device, room, channel, "prune this activity", 1200 + n)
                    .unwrap(),
            );
        }
        let sent = sent.unwrap();
        let at = rooms
            .scoped_message_view(device, room, channel, sent.operation_id)
            .unwrap()
            .unwrap()
            .created_at_ms;
        let before = rooms.spaces_dashboard_for(device, &[room, keeper]).unwrap();
        assert_eq!(before.len(), 2);
        let settling = before
            .iter()
            .find(|space| space.room_id == room)
            .expect("the Space to prune is listed")
            .clone();
        rooms
            .prune_content(device, room, Some(&[channel]), at + 1, false, at + 2)
            .unwrap();
        // A settling Space is served from its last entry; the other one is read.
        let listed = rooms.spaces_dashboard_for(device, &[room, keeper]).unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(
            listed
                .iter()
                .find(|space| space.room_id == room)
                .expect("the settling Space keeps its last entry"),
            &settling
        );
        let key = hub_store::decrypt_queue_key(
            room,
            10,
            hub_core::ids::ChannelKeyEpochId::from_bytes(*channel.as_bytes()),
            hub_core::ids::RoomOperationId::from_bytes([0; 32]),
        );
        let cursor = app
            .store()
            .room_scoped_index_get(hub_store::RoomScopedIndexTable::DecryptQueue, &key)
            .unwrap()
            .unwrap();
        assert!(
            !cursor.is_empty(),
            "the bounded seek saves its cursor before yielding"
        );
        // The serving half is proven above. Forget it so the final loop's
        // unchanged "listed only once fresh" shape still watches the settle.
        app.scoped_room_runtime
            .dashboard
            .lock()
            .unwrap()
            .forget_served(room);
        for _ in 0..100 {
            rooms.run_decrypt_chunk(device, room).unwrap();
            let dashboard = rooms.spaces_dashboard_for(device, &[room, keeper]).unwrap();
            if let Some(dashboard) = dashboard.iter().find(|space| space.room_id == room) {
                assert_eq!(dashboard.last_activity_ms, None);
                return;
            }
        }
        panic!("pruned activity did not settle");
    });
}

#[test]
fn a_space_never_served_is_omitted_while_it_settles() {
    with_account(|app, device| {
        let rooms = app.scoped_rooms();
        let room = rooms
            .create_space(device, "settling dashboard", 1000)
            .unwrap()
            .room_id;
        let keeper = rooms
            .create_space(device, "listed dashboard", 5000)
            .unwrap()
            .room_id;
        let channel = rooms.create_channel(device, room, "general", 1100).unwrap();
        let mut sent = None;
        for n in 0..256u64 {
            sent = Some(
                rooms
                    .send_text(device, room, channel, "prune this activity", 1200 + n)
                    .unwrap(),
            );
        }
        let sent = sent.unwrap();
        let at = rooms
            .scoped_message_view(device, room, channel, sent.operation_id)
            .unwrap()
            .unwrap()
            .created_at_ms;
        rooms
            .prune_content(device, room, Some(&[channel]), at + 1, false, at + 2)
            .unwrap();
        let listed = rooms.spaces_dashboard_for(device, &[room, keeper]).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].room_id, keeper);
    });
}
