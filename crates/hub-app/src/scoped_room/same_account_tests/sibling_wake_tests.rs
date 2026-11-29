use super::*;
use hub_core::sibling_wake::WakeChannel;
use hub_viewbase::domain::DecodedDomainBody;

#[tokio::test]
async fn sibling_wake_reads_beyond_a_batch_survive_preferences_and_checkpoint_selection() {
    let a = Device::create("wake-read-batches").await;
    let room = RoomId::from_bytes([1; 32]);
    for n in 1..=129u8 {
        a.app
            .store()
            .advance_room_scoped_read_marker(
                a.account_id(),
                room,
                RoomChannelId::from_bytes([n; 32]),
                hub_store::RoomScopedReadMarkerPosition::new(
                    u64::from(n),
                    RoomOperationId::from_bytes([n; 32]),
                ),
            )
            .unwrap();
    }
    // Another account's local table row must never be published into this account's core.
    let foreign_room = RoomId::from_bytes([77; 32]);
    a.app
        .store()
        .advance_room_scoped_read_marker(
            AccountId::from_bytes([77; 32]),
            foreign_room,
            RoomChannelId::from_bytes([1; 32]),
            hub_store::RoomScopedReadMarkerPosition::new(99, RoomOperationId::from_bytes([1; 32])),
        )
        .unwrap();
    let at = test_now_ms();
    assert!(
        a.app
            .account_checkpoints()
            .publish_sibling_wake_reads(&a.device, at)
            .unwrap()
    );
    assert!(
        !a.app
            .account_checkpoints()
            .publish_sibling_wake_reads(&a.device, at + 1)
            .unwrap()
    );
    assert!(
        !a.app
            .account_checkpoints()
            .publish_sibling_wake_reads(&a.device, at + 2)
            .unwrap()
    );
    a.app
        .set_sibling_wake_interests(a.account_id(), true, vec![], vec![])
        .unwrap();
    a.app
        .account_checkpoints()
        .publish_sibling_wake_state(
            &a.device,
            &a.app.sibling_wake.local(a.account_id()).unwrap(),
            at + 3,
        )
        .unwrap();
    a.app
        .set_sibling_wake_interests(a.account_id(), false, vec![], vec![])
        .unwrap();
    a.app
        .account_checkpoints()
        .publish_sibling_wake_state(
            &a.device,
            &a.app.sibling_wake.local(a.account_id()).unwrap(),
            at + 4,
        )
        .unwrap();
    let prepared = a.app.prepare_rebuilt_account_view(a.account_id()).unwrap();
    let all = crate::sibling_wake::observed_reads(&prepared.base.domain().decoded);
    assert_eq!(all.len(), 129);
    assert!(!all.keys().any(|(room, _)| *room == foreign_room));
    assert_eq!(
        prepared
            .base
            .domain()
            .decoded
            .iter()
            .filter(|op| matches!(op.body(), DecodedDomainBody::SiblingWakeReads(_)))
            .count(),
        2,
        "unchanged positions are not reauthored"
    );
    let current = hub_viewbase::checkpoint::rotating_current_set(
        &prepared.sources,
        &[],
        None,
        &prepared.revoked,
    );
    let kept: Vec<_> = prepared
        .base
        .domain()
        .decoded
        .iter()
        .filter(|op| current.contains(&op.operation().unsigned.operation_id))
        .cloned()
        .collect();
    assert_eq!(
        crate::sibling_wake::observed_reads(&kept),
        all,
        "rotation keeps earlier channels, not just the newest batch"
    );
}

#[tokio::test]
async fn sibling_wake_read_moves_publish_one_chunk_with_the_newest_position_per_channel() {
    let a = Device::create("wake-read-burst").await;
    let room = RoomId::from_bytes([3; 32]);
    let first = RoomChannelId::from_bytes([1; 32]);
    let second = RoomChannelId::from_bytes([2; 32]);
    let position = |n: u8| {
        hub_store::RoomScopedReadMarkerPosition::new(
            u64::from(n),
            RoomOperationId::from_bytes([n; 32]),
        )
    };
    for n in 1..=5 {
        a.app
            .store()
            .advance_room_scoped_read_marker(a.account_id(), room, first, position(n))
            .unwrap();
        a.app.sibling_wake.read_changed();
    }
    a.app
        .store()
        .advance_room_scoped_read_marker(a.account_id(), room, second, position(7))
        .unwrap();
    a.app.sibling_wake.read_changed();
    assert!(
        !a.app
            .account_checkpoints()
            .publish_sibling_wake_reads(&a.device, test_now_ms())
            .unwrap()
    );
    let prepared = a.app.prepare_rebuilt_account_view(a.account_id()).unwrap();
    let decoded = &prepared.base.domain().decoded;
    assert_eq!(
        decoded
            .iter()
            .filter(|op| matches!(op.body(), DecodedDomainBody::SiblingWakeReads(_)))
            .count(),
        1,
        "six moves, one signed chunk"
    );
    let reads = crate::sibling_wake::observed_reads(decoded);
    assert_eq!(reads.len(), 2);
    assert_eq!(
        reads[&(room, first)],
        (5, RoomOperationId::from_bytes([5; 32]))
    );
    assert_eq!(
        reads[&(room, second)],
        (7, RoomOperationId::from_bytes([7; 32]))
    );
}

/// An account whose other devices declared no enabled interests records no wake hints, so
/// no message is decrypted or projected for a wake, and signs no read receipts.
#[tokio::test]
async fn a_single_device_account_does_no_sibling_wake_work_for_messages_and_reads() {
    let a = Device::create("wake-solo").await;
    let writer = Device::create("wake-solo-writer").await;
    let (room, channel, _) = room_with_members(&a, &[&writer], test_now_ms());
    a.app
        .set_sibling_wake_interests(
            a.account_id(),
            true,
            vec![WakeChannel {
                room,
                channel,
                all: true,
            }],
            vec![],
        )
        .unwrap();
    a.app
        .unlock_app_password(VaultPassword::new(&a.password), test_now_ms())
        .await
        .unwrap();
    let network = crate::AccountNetworkSupervisor::start(a.app.clone(), EndpointMode::LocalOnly)
        .await
        .unwrap();
    send(
        &writer,
        room,
        channel,
        "a message for the only device",
        test_now_ms(),
    );
    import_room(&writer, &a, room, channel);
    assert!(
        a.app.sibling_wake.queued_hints() == 0,
        "no wake hint is recorded, so no wake facts are read"
    );
    let message = a
        .app
        .scoped_rooms()
        .messages(
            &a.device,
            room,
            channel,
            ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .unwrap()
        .messages[0]
        .create_operation_id;
    a.app
        .scoped_rooms()
        .mark_channel_read(room, channel, message)
        .unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    let prepared = a.app.prepare_rebuilt_account_view(a.account_id()).unwrap();
    let decoded = &prepared.base.domain().decoded;
    assert!(
        decoded
            .iter()
            .any(|op| matches!(op.body(), DecodedDomainBody::SiblingWakeState(_))),
        "its own interests are still signed for a later sibling"
    );
    assert!(
        !decoded
            .iter()
            .any(|op| matches!(op.body(), DecodedDomainBody::SiblingWakeReads(_))),
        "no read receipts without a sibling to read them"
    );
    assert!(!a.app.sibling_wake.sibling_interests());
    network.shutdown().await.unwrap();
}

#[tokio::test]
async fn sibling_wake_reads_of_a_left_space_leave_the_rotated_core_and_are_not_republished() {
    let owner = Device::create("wake-left-owner").await;
    let a = Device::create("wake-left-member").await;
    let base = test_now_ms();
    let (left_room, left_channel, _) = room_with_members(&owner, &[&a], base);
    let (kept_room, kept_channel, _) = room_with_members(&owner, &[&a], base + 1_000);
    record_directory(&a);
    let position = |n: u8| {
        hub_store::RoomScopedReadMarkerPosition::new(
            base + u64::from(n),
            RoomOperationId::from_bytes([n; 32]),
        )
    };
    let publish = |at: u64| {
        a.app
            .account_checkpoints()
            .publish_sibling_wake_reads(&a.device, at)
            .unwrap()
    };
    // One receipt per Space, in chunks of their own.
    a.app
        .store()
        .advance_room_scoped_read_marker(a.account_id(), left_room, left_channel, position(1))
        .unwrap();
    assert!(!publish(base + 2_000));
    a.app
        .store()
        .advance_room_scoped_read_marker(a.account_id(), kept_room, kept_channel, position(2))
        .unwrap();
    assert!(!publish(base + 2_001));
    a.app
        .scoped_rooms()
        .leave_space(&a.device, left_room, base + 3_000)
        .unwrap();
    let prepared = a.app.prepare_rebuilt_account_view(a.account_id()).unwrap();
    assert!(prepared.base.space_directory().is_departed(left_room));
    let current = hub_viewbase::checkpoint::rotating_current_set(
        &prepared.sources,
        &[],
        None,
        &prepared.revoked,
    );
    let kept: Vec<_> = prepared
        .base
        .domain()
        .decoded
        .iter()
        .filter(|op| current.contains(&op.operation().unsigned.operation_id))
        .cloned()
        .collect();
    assert_eq!(
        crate::sibling_wake::observed_reads(&kept)
            .into_keys()
            .collect::<Vec<_>>(),
        vec![(kept_room, kept_channel)],
        "rotation drops the left Space's reads"
    );
    // A later local marker move in the left Space signs nothing.
    a.app
        .store()
        .advance_room_scoped_read_marker(a.account_id(), left_room, left_channel, position(3))
        .unwrap();
    assert!(!publish(base + 3_100));
    let prepared = a.app.prepare_rebuilt_account_view(a.account_id()).unwrap();
    assert_eq!(
        prepared
            .base
            .domain()
            .decoded
            .iter()
            .filter(|op| matches!(op.body(), DecodedDomainBody::SiblingWakeReads(_)))
            .count(),
        2
    );
}

#[tokio::test]
async fn sibling_wake_interests_and_reads_sync_and_the_read_moves_the_siblings_ui_marker() {
    let seed = fresh_seed();
    let a = Device::open("wake-a", Some(&seed)).await;
    let b = Device::open("wake-b", Some(&seed)).await;
    pair(&a, &b);
    let foreign = Device::create("wake-foreign").await;
    let at = test_now_ms();
    let (room, channel, _) = room_with_members(&a, &[&foreign], at);
    a.app
        .set_sibling_wake_space_interests(a.account_id(), true, vec![room], vec![], vec![])
        .unwrap();
    assert!(
        a.app
            .sibling_wake
            .local(a.account_id())
            .unwrap()
            .channels
            .as_slice()
            .iter()
            .any(|choice| choice.room == room && choice.channel == channel && choice.all),
        "All includes native channels never supplied by the WebView"
    );
    record_directory(&a);
    sync_account_core(&a, &b);
    register(&b, &foreign, room);
    import_room(&a, &b, room, channel);
    a.app
        .set_sibling_wake_interests(
            a.account_id(),
            true,
            vec![WakeChannel {
                room,
                channel,
                all: true,
            }],
            vec![],
        )
        .unwrap();
    // The receipt is produced only by the normal mark-read path below, with its admitted cursor.
    send(&foreign, room, channel, "new message", at + 300);
    import_room(&foreign, &a, room, channel);
    import_room(&foreign, &b, room, channel);
    let messages = a
        .app
        .scoped_rooms()
        .messages(
            &a.device,
            room,
            channel,
            ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .unwrap();
    let message = &messages.messages[0];
    let b_before = b
        .app
        .scoped_rooms()
        .channel_read_marker(room, channel)
        .unwrap();
    a.app
        .scoped_rooms()
        .mark_channel_read(room, channel, message.create_operation_id)
        .unwrap();
    let local = a.app.sibling_wake.local(a.account_id()).unwrap();
    assert!(
        !a.app
            .account_checkpoints()
            .publish_sibling_wake_reads(&a.device, at + 499)
            .unwrap()
    );
    a.app
        .account_checkpoints()
        .publish_sibling_wake_state(&a.device, &local, at + 500)
        .unwrap();
    sync_account_core(&a, &b);
    let prepared = b.app.prepare_rebuilt_account_view(b.account_id()).unwrap();
    assert!(
        prepared.base.domain().decoded.iter().any(
            |op| matches!(op.body(),DecodedDomainBody::SiblingWakeState(value) if value==&local)
        )
    );
    let reads = crate::sibling_wake::observed_reads(&prepared.base.domain().decoded);
    assert_eq!(
        reads[&(room, channel)],
        (message.created_at_ms, message.create_operation_id)
    );
    assert_eq!(reads.len(), 1);
    assert_eq!(
        b.app
            .scoped_rooms()
            .channel_read_marker(room, channel)
            .unwrap(),
        b_before,
        "a synced record moves nothing until it is adopted"
    );
    assert_eq!(
        crate::scoped_room::adopt_sibling_reads(&b.app, &reads).unwrap(),
        vec![(room, channel)]
    );
    assert_eq!(
        b.app
            .scoped_rooms()
            .channel_read_marker(room, channel)
            .unwrap()
            .map(|marker| (marker.created_at_ms(), marker.operation_id())),
        Some((message.created_at_ms, message.create_operation_id)),
        "read state syncs across the account's own devices"
    );
    assert!(
        a.app
            .account_checkpoints()
            .publish_sibling_wake_state(&a.device, &local, at + 501)
            .unwrap()
            .is_none()
    );
    let old = prepared
        .base
        .domain()
        .decoded
        .iter()
        .find(|op| matches!(op.body(), DecodedDomainBody::SiblingWakeState(_)))
        .unwrap()
        .operation()
        .unsigned
        .operation_id;
    let mut disabled = local.clone();
    disabled.enabled = false;
    let newest = a
        .app
        .account_checkpoints()
        .publish_sibling_wake_state(&a.device, &disabled, at + 502)
        .unwrap()
        .unwrap();
    a.app
        .account_checkpoints()
        .declare_device(&a.device, at + 503)
        .unwrap();
    let prepared = a.app.prepare_rebuilt_account_view(a.account_id()).unwrap();
    let current = hub_viewbase::checkpoint::rotating_current_set(
        &prepared.sources,
        &[],
        None,
        &prepared.revoked,
    );
    assert!(!current.contains(&old));
    assert!(current.contains(&newest));
    let features = &prepared.base.device_features()[&(a.device_id(), a.device.generation())];
    assert!(
        current.contains(&features.operation_id),
        "wake state must not replace device features in the checkpoint"
    );
}

#[tokio::test]
async fn sibling_wake_uses_real_reply_projection_and_filters_own_muted_blocked_messages() {
    let a = Device::create("wake-reader").await;
    let b = Device::create("wake-writer").await;
    let at = test_now_ms();
    let (room, channel, _) = room_with_members(&a, &[&b], at);
    send(&a, room, channel, "my question", at + 200);
    import_room(&a, &b, room, channel);
    let own = a
        .app
        .scoped_rooms()
        .messages(
            &a.device,
            room,
            channel,
            ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .unwrap()
        .messages[0]
        .create_operation_id;
    assert!(
        a.app
            .scoped_rooms()
            .sibling_wake_message(&a.device, (room, channel, own))
            .is_none()
    );
    b.app
        .scoped_rooms()
        .ensure_writer_lane(&b.device, room, channel, at + 300)
        .unwrap();
    let reply = b
        .app
        .scoped_rooms()
        .send_reply(&b.device, room, channel, "answer", own, at + 301)
        .unwrap();
    import_room(&b, &a, room, channel);
    assert_eq!(
        a.app
            .scoped_rooms()
            .sibling_wake_message(&a.device, (room, channel, reply.operation_id)),
        Some((at + 301, true))
    );
    let role = a
        .app
        .scoped_rooms()
        .define_role(
            &a.device,
            room,
            "Wake Helpers",
            hub_core::room_permissions::RoomPermissions::NONE,
            Default::default(),
            at + 400,
        )
        .unwrap();
    a.app
        .scoped_rooms()
        .assign_role(&a.device, room, role, a.account_id(), at + 401)
        .unwrap();
    import_room(&a, &b, room, channel);
    let role_message = b
        .app
        .scoped_rooms()
        .send_text(
            &b.device,
            room,
            channel,
            "@Wake Helpers please look",
            at + 1_000,
        )
        .unwrap();
    import_room(&b, &a, room, channel);
    assert!(
        a.app
            .scoped_rooms()
            .scoped_message_view(&a.device, room, channel, role_message.operation_id)
            .unwrap()
            .unwrap()
            .role_mention
    );
    assert_eq!(
        a.app
            .scoped_rooms()
            .sibling_wake_message(&a.device, (room, channel, role_message.operation_id)),
        Some((at + 1_000, true))
    );
    super::super::blocks::set_blocked_for_test(&a.app, &[b.account_id()]);
    assert!(
        a.app
            .scoped_rooms()
            .sibling_wake_message(&a.device, (room, channel, reply.operation_id))
            .is_none()
    );
    super::super::blocks::set_blocked_for_test(&a.app, &[]);
    a.app
        .update_scoped_session_priorities(crate::ScopedSessionPriorityUpdate::Snapshot {
            choices: vec![],
            muted_spaces: vec![room],
            muted_channels: vec![],
        })
        .unwrap();
    assert!(
        a.app
            .scoped_rooms()
            .sibling_wake_message(&a.device, (room, channel, reply.operation_id))
            .is_some(),
        "the sender's local mute does not replace the sleeping device's policy"
    );
}
