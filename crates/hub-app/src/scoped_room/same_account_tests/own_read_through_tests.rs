//! Real signed admission on two independent stores/devices of one account.
use super::*;

async fn fixture() -> (Device, Device, Device, RoomId, RoomChannelId, u64) {
    let seed = fresh_seed();
    let a = Device::import("c10-own-a", &seed).await;
    let b = Device::import("c10-own-b", &seed).await;
    let foreign = Device::create("c10-foreign").await;
    pair(&a, &b);
    assert_ne!(a.device_id(), b.device_id());
    let base = test_now_ms() - 60_000;
    let (room, channel, _) = room_with_members(&a, &[&foreign], base);
    register(&b, &foreign, room);
    sync_account_core(&a, &b);
    import_room(&a, &b, room, channel);
    send(&a, room, channel, "seed", base + 100);
    import_room(&a, &b, room, channel);
    (a, b, foreign, room, channel, base)
}

fn message(
    device: &Device,
    room: RoomId,
    channel: RoomChannelId,
    text: &str,
) -> super::super::ScopedMessageView {
    device.app.scoped_rooms().messages(&device.device, room, channel,
        ScopedMessagePageRequest { before: None, limit: 50 }).unwrap().messages.into_iter()
        .find(|message| matches!(&message.content, super::super::ScopedMessageContent::Available { text: Some(value), .. } if value == text))
        .expect("real locally decrypted message")
}
fn marker(
    device: &Device,
    room: RoomId,
    channel: RoomChannelId,
) -> super::super::ScopedMessageCursor {
    device
        .app
        .scoped_rooms()
        .channel_read_marker(room, channel)
        .unwrap()
        .expect("existing marker")
}
fn reopen(device: Device) -> Device {
    let Device {
        _dir,
        app,
        identity,
        device,
        password,
    } = device;
    drop(app);
    Device {
        app: Arc::new(HubApp::open(Some(_dir.path())).expect("reopen existing admitted Space")),
        _dir,
        identity,
        device,
        password,
    }
}

#[tokio::test(start_paused = true)]
async fn sibling_own_create_reads_exact_foreign_prefix_on_both_devices_and_later_foreign_stays_unread_after_reopen()
 {
    let (a, b, foreign, room, channel, base) = fixture().await;
    send(&foreign, room, channel, "foreign before", base + 200);
    import_room(&foreign, &a, room, channel);
    import_room(&foreign, &b, room, channel);
    assert_eq!(unread_count(&a, room, channel), 1);
    assert_eq!(unread_count(&b, room, channel), 1);
    send(&a, room, channel, "own sibling", base + 300);
    import_room(&a, &b, room, channel);
    let own = message(&b, room, channel, "own sibling");
    for device in [&a, &b] {
        assert_eq!(
            marker(device, room, channel).operation_id(),
            own.create_operation_id
        );
        assert_eq!(unread_count(device, room, channel), 0);
    }
    send(&foreign, room, channel, "foreign after", base + 400);
    import_room(&foreign, &a, room, channel);
    import_room(&foreign, &b, room, channel);
    import_room(&a, &b, room, channel);
    assert_eq!(unread_count(&a, room, channel), 1);
    assert_eq!(unread_count(&b, room, channel), 1);
    let b = reopen(b);
    assert_eq!(
        marker(&b, room, channel).operation_id(),
        own.create_operation_id
    );
    assert_eq!(unread_count(&b, room, channel), 1);
    assert!(
        b.app
            .store()
            .room_scoped_read_marker(foreign.account_id(), room, channel)
            .unwrap()
            .is_none(),
        "this device never writes the foreign account's local cursor"
    );
}

#[tokio::test(start_paused = true)]
async fn fresh_backdated_own_prefix_is_selective_and_duplicate_or_rebuild_never_consumes_new_foreign_late_rows()
 {
    let (a, b, foreign, room, channel, base) = fixture().await;
    // The backdated own create is signed at its time: no causal floor (#37) or lane floor.
    for device in [&a, &b] {
        device.app.scoped_room_runtime.index_knobs().pace_freely();
    }
    send(&a, room, channel, "newest own", base + 500);
    import_room(&a, &b, room, channel);
    let held = marker(&b, room, channel);
    send(&foreign, room, channel, "late below prefix", base + 230);
    send(&foreign, room, channel, "late above prefix", base + 250);
    import_room(&foreign, &b, room, channel);
    assert_eq!(unread_count(&b, room, channel), 2);
    send(&a, room, channel, "backdated own", base + 240);
    import_room(&a, &b, room, channel);
    assert_eq!(marker(&b, room, channel), held, "marker never regresses");
    assert_eq!(
        unread_count(&b, room, channel),
        1,
        "only the exact fresh prefix clears"
    );
    send(
        &foreign,
        room,
        channel,
        "late after own observation",
        base + 220,
    );
    import_room(&foreign, &b, room, channel);
    assert_eq!(unread_count(&b, room, channel), 2);
    import_room(&a, &b, room, channel);
    assert_eq!(
        unread_count(&b, room, channel),
        2,
        "duplicate own replay cannot clear a new late arrival"
    );
    index::force_stale_for_test(b.app.store(), room).unwrap();
    // P-ROLE-PERMISSIONS-2: a rebuild is the bounded, resumable index
    // upgrade, one owned chunk per call, `Pending` until it completes.
    let mut chunks = 0;
    loop {
        match index::ensure_index_ready(&b.app, room) {
            Ok(()) => break,
            Err(super::super::ScopedRoomError::Pending { .. }) if chunks < 8192 => chunks += 1,
            Err(error) => panic!("the rebuild finishes: {error:?}"),
        }
    }
    assert_eq!(marker(&b, room, channel), held);
    assert_eq!(
        unread_count(&b, room, channel),
        2,
        "rebuild preserves local late-arrival history"
    );
}

#[tokio::test(start_paused = true)]
async fn own_reaction_and_removal_use_only_the_authenticated_target_cursor_never_the_later_reaction_stamp()
 {
    let (a, b, foreign, room, channel, base) = fixture().await;
    send(&foreign, room, channel, "reaction target", base + 200);
    send(&foreign, room, channel, "later foreign", base + 400);
    import_room(&foreign, &a, room, channel);
    import_room(&foreign, &b, room, channel);
    let target = message(&a, room, channel, "reaction target");
    assert_eq!(unread_count(&b, room, channel), 2);
    a.app
        .scoped_rooms()
        .set_reaction(
            &a.device,
            room,
            channel,
            target.message_id,
            "😊",
            true,
            base + 900,
        )
        .unwrap();
    import_room(&a, &b, room, channel);
    assert_eq!(
        marker(&b, room, channel).operation_id(),
        target.create_operation_id
    );
    assert_eq!(
        unread_count(&b, room, channel),
        1,
        "later foreign remains unread despite reaction clock"
    );
    a.app
        .scoped_rooms()
        .set_reaction(
            &a.device,
            room,
            channel,
            target.message_id,
            "😊",
            false,
            base + 1000,
        )
        .unwrap();
    import_room(&a, &b, room, channel);
    assert_eq!(
        marker(&b, room, channel).operation_id(),
        target.create_operation_id
    );
    assert_eq!(unread_count(&b, room, channel), 1);
}

#[tokio::test(start_paused = true)]
async fn an_own_create_tombstoned_in_the_same_import_cannot_advance_read_or_touch_another_channel()
{
    let (a, b, foreign, room, channel, base) = fixture().await;
    let held = marker(&b, room, channel);
    let second = a
        .app
        .scoped_rooms()
        .create_channel(&a.device, room, "other", base + 600)
        .unwrap();
    send(&a, room, second, "other own", base + 610);
    import_room(&a, &b, room, second);
    let other = marker(&b, room, second);
    send(&foreign, room, channel, "foreign remains", base + 700);
    import_room(&foreign, &b, room, channel);
    send(&a, room, channel, "removed before import", base + 800);
    let own = message(&a, room, channel, "removed before import");
    a.app
        .scoped_rooms()
        .delete_message(
            &a.device,
            room,
            channel,
            own.create_operation_id,
            base + 900,
        )
        .unwrap();
    import_room(&a, &b, room, channel);
    assert_eq!(
        marker(&b, room, channel),
        held,
        "final listing is tombstoned, staged create never grants a cursor"
    );
    assert_eq!(unread_count(&b, room, channel), 1);
    assert_eq!(
        marker(&b, room, second),
        other,
        "conversation markers stay isolated"
    );
}

#[tokio::test(start_paused = true)]
async fn unknown_foreign_and_blocked_target_candidates_never_grant_an_own_read_cursor() {
    let (a, b, foreign, room, channel, base) = fixture().await;
    let held = marker(&b, room, channel);
    send(&foreign, room, channel, "blocked target", base + 200);
    import_room(&foreign, &a, room, channel);
    import_room(&foreign, &b, room, channel);
    let target = message(&a, room, channel, "blocked target");
    let unknown = RoomOperationId::from_bytes([0x41; 32]);
    index::reconcile_own_read_through(
        &b.app,
        room,
        &[unknown, target.create_operation_id],
        &BTreeSet::from([unknown, target.create_operation_id]),
    )
    .unwrap();
    assert_eq!(
        marker(&b, room, channel),
        held,
        "unknown IDs and authenticated foreign authors cannot grant own authority"
    );
    super::super::blocks::set_blocked_for_test(&b.app, &[foreign.account_id()]);
    a.app
        .scoped_rooms()
        .set_reaction(
            &a.device,
            room,
            channel,
            target.message_id,
            "😊",
            true,
            base + 900,
        )
        .unwrap();
    import_room(&a, &b, room, channel);
    assert_eq!(
        marker(&b, room, channel),
        held,
        "own reaction cannot grant a prefix from a blocked target"
    );
}

#[tokio::test(start_paused = true)]
async fn a_valid_old_ready_store_reconciles_held_own_records_on_first_read_and_retains_foreign_late_after_restart()
 {
    use hub_core::{
        bounded::BoundedVec, room_scoped_support::RoomScopedSupportOperation, wire::WireVersion,
    };
    use hub_store::RoomScopedAdmissionBatch;
    let (a, b, foreign, room, channel, base) = fixture().await;
    let old_marker = marker(&b, room, channel);
    // A real session persists its authenticated peer authority. RAM-only
    // register() would disappear on reopen and buffer the next foreign lane.
    let foreign_authority = foreign
        .app
        .scoped_rooms()
        .local_account_authority(room)
        .unwrap();
    b.app
        .scoped_rooms()
        .persist_peer_account_authority(&foreign_authority)
        .unwrap();
    send(&foreign, room, channel, "before legacy own", base + 200);
    import_room(&foreign, &b, room, channel);
    send(&a, room, channel, "legacy own", base + 300);
    let own = message(&a, room, channel, "legacy own");
    let scope = authoring::channel_writer_scopes(&a.app, room, channel)
        .unwrap()
        .into_iter()
        .find(|scope| scope.subject_account_id == Some(a.account_id()))
        .unwrap();
    let operation = authoring::find_scope_operation(a.app.store(), scope, own.create_operation_id)
        .unwrap()
        .unwrap();
    let authority = a.app.scoped_rooms().local_account_authority(room).unwrap();
    let support = RoomScopedSupportOperation {
        version: WireVersion::new(),
        scope: operation.unsigned.id_body.scope,
        operation_id: operation.unsigned.operation_id,
    };
    let token = hub_room::verify_scoped_support_signature(&support, &operation, &authority)
        .unwrap()
        .into_owned_token();
    let publication = decode_scoped_channel_publication(&operation).unwrap();
    let object_id = derive_channel_object_commitment_digest(&publication.commitment).unwrap();
    let object = a
        .app
        .store()
        .room_scoped_object(object_id)
        .unwrap()
        .unwrap();
    {
        // Reproduce the old authenticated commit pipeline, not corrupt bytes or
        // a forged cursor: same verified token/index/object transaction, no C10 hook.
        let rooms = b.app.scoped_rooms();
        let owner = rooms.room_owner(room).unwrap();
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        let mut batch = index::IndexBatch::new(&b.app, room);
        let index::ContentJudgment::Store(row) = batch.judge(&operation).unwrap() else {
            panic!("valid own create");
        };
        batch.store(&operation, row).unwrap();
        let finished = batch.finish().unwrap();
        assert!(
            !finished.fallout_left,
            "simple admitted create finishes its index"
        );
        b.app
            .store()
            .commit_room_scoped_admission(
                &RoomScopedAdmissionBatch {
                    room_id: room,
                    operations: BoundedVec::new(vec![token]).unwrap(),
                    objects: BoundedVec::new(vec![object]).unwrap(),
                    index: finished.rows,
                },
                authoring::SCOPED_ROOM_WORK_LIMIT,
            )
            .unwrap();
    }
    assert_eq!(
        marker(&b, room, channel),
        old_marker,
        "old valid store lacks only the new inferred marker hook"
    );
    let b = reopen(b);
    assert!(
        !b.app
            .scoped_room_runtime
            .own_read_ready(b.account_id(), room)
    );
    index::ensure_index_ready(&b.app, room).unwrap();
    assert!(
        b.app
            .scoped_room_runtime
            .own_read_ready(b.account_id(), room)
    );
    assert_eq!(
        marker(&b, room, channel).operation_id(),
        own.create_operation_id
    );
    assert_eq!(
        unread_count(&b, room, channel),
        0,
        "foreign prefix below actual held own create is read"
    );
    send(
        &foreign,
        room,
        channel,
        "foreign late after own",
        base + 250,
    );
    let late = message(&foreign, room, channel, "foreign late after own");
    import_room(&foreign, &b, room, channel);
    assert_eq!(
        message(&b, room, channel, "foreign late after own").create_operation_id,
        late.create_operation_id,
        "the actual foreign create is admitted and decrypted, not pending"
    );
    let (start, end) = hub_store::late_unread_range(b.account_id(), room, channel);
    assert!(
        b.app
            .store()
            .room_scoped_index_range(
                hub_store::RoomScopedIndexTable::LateUnread,
                &start,
                &end,
                usize::MAX,
            )
            .unwrap()
            .iter()
            .any(|(_, value)| value.as_slice() == late.create_operation_id.as_bytes())
    );
    assert_eq!(unread_count(&b, room, channel), 1);
    let b = reopen(b);
    index::ensure_index_ready(&b.app, room).unwrap();
    assert_eq!(
        unread_count(&b, room, channel),
        1,
        "cold Ready replay never clears a new foreign late arrival"
    );
}
