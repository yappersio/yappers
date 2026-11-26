//! Yapps lane 2 (core-catchup): an app room ignores the history window
//! (review 5.3), and a mirror pulls and serves app rooms it never opened
//! (review 5.4). Runs on the app room fixture (`app_room_tests`).

use hub_core::{room_scope::derive_room_scope_id, room_scoped_session::RoomScopedFrameKind};

use super::*;

const DAY_MS: u64 = 24 * 60 * 60 * 1_000;

/// An app room the owner pinned and wrote three updates to at the start;
/// returns the room, the channel and the owner's synced instance.
async fn old_room(
    owner: &TestAccount,
    members: &[&TestAccount],
) -> (RoomId, RoomChannelId, hub_store::WebxdcInstance) {
    let (room_id, channel_id) = room_with_members_in(owner, members, 1_000, RoomChannelType::APP);
    let bytes = bundle_bytes(1);
    let published = publish_bundle(owner, room_id, channel_id, &bytes, 2_000).await;
    pin(
        owner,
        room_id,
        channel_id,
        &pin_request(&bytes, &published, false, false),
        2_100,
    )
    .unwrap();
    let owner_app = room_app(owner, room_id, channel_id);
    for (n, now_ms) in [2_200_u64, 2_300, 2_400].into_iter().enumerate() {
        write(owner, &owner_app, &format!(r#"{{"n":{n}}}"#), now_ms);
    }
    (room_id, channel_id, owner_app)
}

/// The parts of every topic pull `account` asks for `topic`, as a fresh
/// session over a probe.
fn pull_parts(
    account: &TestAccount,
    room_id: RoomId,
    topic: hub_core::ids::RoomScopeId,
) -> Vec<hub_core::room_scoped_session::RoomScopedTopicPullPart> {
    let (queue, mut frames) = sync::WriterQueue::new_for_test();
    let mut probe = sync::PullProbe::new(&account.app, room_id, &queue);
    probe.want(
        topic,
        hub_core::room_scoped_session::RoomScopedTopicPullPart::ALL,
    );
    probe
        .advance(&account.app, room_id, &queue)
        .expect("advance the pulls");
    let mut parts = Vec::new();
    while let Ok(queued) = frames.try_recv() {
        if let RoomScopedFrameKind::TopicPull(pull) = queued.frame.kind
            && pull.topic == topic
        {
            parts.push(pull.part);
        }
    }
    parts
}

/// Review 5.3: a member whose device keeps only the last 7 days opens a room
/// whose pin, bundle message and updates are 60 days old. The room's lanes
/// come through ordinary sync from their start, never as ranged history, so
/// it reaches the same state as a member that keeps everything.
#[tokio::test]
async fn a_windowed_member_gets_an_old_app_rooms_bundle_and_every_update() {
    let owner = TestAccount::create("yc-window-owner").await;
    let carol = TestAccount::create("yc-window-carol").await;
    let (room_id, channel_id, owner_app) = old_room(&owner, &[&carol]).await;
    carol
        .app
        .scoped_rooms()
        .set_device_history_window(
            room_id,
            hub_store::RoomScopedHistoryChoice::Last7Days,
            60 * DAY_MS,
        )
        .unwrap();
    share_room(&owner, &carol, room_id, channel_id);
    let carol_app = room_app(&carol, room_id, channel_id);
    let topic = derive_room_scope_id(&authoring::channel_scope(room_id, channel_id)).unwrap();
    assert_eq!(
        carol
            .app
            .scoped_room_runtime
            .history_backfill()
            .lane_source(&carol.app, room_id, topic)
            .unwrap(),
        crate::scoped_room::history_backfill::LaneSource::Ordinary,
        "an opened app room is ordinary sync, never the window's ranged history"
    );
    assert_eq!(carol_app.bundle, owner_app.bundle);
    assert_eq!(payloads(&carol, &carol_app), payloads(&owner, &owner_app));
}

/// Review 5.4: a device that mirrors the Space pulls an app room's lanes and
/// holds its bundle message and every update without ever opening it.
#[tokio::test]
async fn a_mirror_that_never_opened_a_room_holds_its_bundle_and_updates() {
    let owner = TestAccount::create("yc-mirror-owner").await;
    let mirror = TestAccount::create("yc-mirror-mirror").await;
    let (room_id, channel_id, owner_app) = old_room(&owner, &[&mirror]).await;
    owner
        .app
        .scoped_rooms()
        .appoint_admin(&owner.device, room_id, mirror.account_id(), 3_000)
        .expect("appoint the mirror's account an Admin");
    import_scope(&owner, &mirror, room_id, authoring::space_scope(room_id));
    let topic = derive_room_scope_id(&authoring::channel_scope(room_id, channel_id)).unwrap();
    let parts = pull_parts(&mirror, room_id, topic);
    assert!(
        !parts.is_empty()
            && parts
                .iter()
                .all(|part| *part
                    == hub_core::room_scoped_session::RoomScopedTopicPullPart::AUTHORITY),
        "not mirrored and never opened: the authority part alone, got {parts:?}"
    );
    mirror
        .app
        .scoped_rooms()
        .set_mirrored_spaces(std::collections::BTreeSet::from([room_id]));
    assert!(mirror.app.scoped_rooms().is_mirrored(room_id));
    let parts = pull_parts(&mirror, room_id, topic);
    assert!(
        !parts.is_empty()
            && parts
                .iter()
                .all(|part| *part == hub_core::room_scoped_session::RoomScopedTopicPullPart::ALL),
        "a mirror pulls the whole room, its lanes following, got {parts:?}"
    );
    assert!(
        !crate::scoped_room::app_room::app_room_lanes_deferred(&mirror.app, room_id, channel_id)
            .unwrap(),
        "a mirror's lanes never wait"
    );
    // What the pull brings: the room's governance and the writer's lane.
    share_room(&owner, &mirror, room_id, channel_id);
    assert!(
        !mirror
            .app
            .store()
            .webxdc_state()
            .app_room_opened(room_id, channel_id)
            .unwrap(),
        "the mirror never opened the room"
    );
    let held =
        authoring::fetch_scope_operations(mirror.app.store(), lane(&owner, room_id, channel_id))
            .unwrap();
    let wanted =
        authoring::fetch_scope_operations(owner.app.store(), lane(&owner, room_id, channel_id))
            .unwrap();
    assert_eq!(
        held.len(),
        wanted.len(),
        "the mirror holds the bundle message and every update"
    );
    let _ = owner_app;

    // Mirroring off: a room never opened waits again.
    mirror
        .app
        .scoped_rooms()
        .set_mirrored_spaces(std::collections::BTreeSet::new());
    assert!(
        crate::scoped_room::app_room::app_room_lanes_deferred(&mirror.app, room_id, channel_id)
            .unwrap()
    );
}

/// An app room is never a ranged-history target, mirrored or windowed: the
/// backfill's channel test leaves it out, so neither a window's cursor nor a
/// mirror's walk selects it.
#[tokio::test]
async fn an_app_room_is_never_a_backfill_target() {
    let owner = TestAccount::create("yc-target-owner").await;
    let carol = TestAccount::create("yc-target-carol").await;
    let (room_id, channel_id, _) = old_room(&owner, &[&carol]).await;
    share_room(&owner, &carol, room_id, channel_id);
    let _ = room_app(&carol, room_id, channel_id);
    carol
        .app
        .scoped_rooms()
        .set_device_history_window(
            room_id,
            hub_store::RoomScopedHistoryChoice::Last7Days,
            60 * DAY_MS,
        )
        .unwrap();
    let topic = derive_room_scope_id(&authoring::channel_scope(room_id, channel_id)).unwrap();
    let book = carol.app.scoped_room_runtime.history_backfill();
    let _ = book.lane_source(&carol.app, room_id, topic).unwrap();
    assert!(
        carol
            .app
            .store()
            .room_scoped_backfill_cursor(room_id, channel_id)
            .unwrap()
            .is_none(),
        "no backfill cursor for an app room"
    );
}

/// `mirror` becomes an Admin of `room_id` (so it may mirror) and mirrors it.
fn start_mirror(owner: &TestAccount, mirror: &TestAccount, room_id: RoomId, now_ms: u64) {
    owner
        .app
        .scoped_rooms()
        .appoint_admin(&owner.device, room_id, mirror.account_id(), now_ms)
        .expect("appoint the mirror's account an Admin");
    import_scope(owner, mirror, room_id, authoring::space_scope(room_id));
    mirror
        .app
        .scoped_rooms()
        .set_mirrored_spaces(std::collections::BTreeSet::from([room_id]));
    assert!(mirror.app.scoped_rooms().is_mirrored(room_id));
}

/// The object digests of `account`'s held app updates in `lane_scope`.
fn update_objects(
    account: &TestAccount,
    lane_scope: RoomScopeIdBody,
) -> Vec<hub_core::ids::ChannelObjectCommitmentDigest> {
    authoring::fetch_scope_operations(account.app.store(), lane_scope)
        .unwrap()
        .iter()
        .filter_map(|operation| {
            let publication =
                hub_core::channel_publication::decode_scoped_channel_publication(operation).ok()?;
            (publication.kind == hub_core::channel_publication::ChannelPublicationKind::APP_UPDATE)
                .then(|| {
                    hub_core::channel_object::derive_channel_object_commitment_digest(
                        &publication.commitment,
                    )
                    .unwrap()
                })
        })
        .collect()
}

/// Review 2.3: every writer is gone but the mirror. A fresh joiner with a 7-day window gets
/// the app room's pin, bundle message and every update from the mirror alone and reaches
/// the writer's state.
#[tokio::test]
async fn a_fresh_joiner_reaches_the_same_state_from_the_mirror_alone_app_room() {
    let owner = TestAccount::create("yc-alone-room-owner").await;
    let mirror = TestAccount::create("yc-alone-room-mirror").await;
    let joiner = TestAccount::create("yc-alone-room-joiner").await;
    let (room_id, channel_id, owner_app) = old_room(&owner, &[&mirror, &joiner]).await;
    start_mirror(&owner, &mirror, room_id, 3_000);
    share_room(&owner, &mirror, room_id, channel_id);
    // The owner is offline from here on: the joiner reads the mirror only.
    joiner
        .app
        .scoped_rooms()
        .set_device_history_window(
            room_id,
            hub_store::RoomScopedHistoryChoice::Last7Days,
            60 * DAY_MS,
        )
        .unwrap();
    import_scope(&mirror, &joiner, room_id, authoring::space_scope(room_id));
    import_scope(
        &mirror,
        &joiner,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
    import_scope(&mirror, &joiner, room_id, lane(&owner, room_id, channel_id));
    let joiner_app = room_app(&joiner, room_id, channel_id);
    assert_eq!(joiner_app.bundle, owner_app.bundle);
    assert_eq!(payloads(&joiner, &joiner_app), payloads(&owner, &owner_app));
}

/// Review 2.3: the same for a Yapp in a text channel: the mirror's copy alone gives a fresh
/// joiner the app message and every update.
#[tokio::test]
async fn a_fresh_joiner_reaches_the_same_state_from_the_mirror_alone_text_channel() {
    let owner = TestAccount::create("yc-alone-text-owner").await;
    let mirror = TestAccount::create("yc-alone-text-mirror").await;
    let joiner = TestAccount::create("yc-alone-text-joiner").await;
    let (room_id, channel_id) =
        room_with_members_in(&owner, &[&mirror, &joiner], 1_000, RoomChannelType::TEXT);
    let bytes = bundle_bytes(1);
    let dir = tempfile::tempdir().unwrap();
    let blobs = hub_net::FilesystemBlobStore::load(dir.path().join("blobs"))
        .await
        .unwrap();
    let source = dir.path().join("board.xdc");
    std::fs::write(&source, &bytes).unwrap();
    let mut staged = owner
        .app
        .scoped_rooms()
        .stage_attachments(
            &owner.device,
            &blobs,
            room_id,
            channel_id,
            vec![ScopedOutgoingAttachment {
                source_path: source,
                file_name: ContentFileName::new("board.xdc".to_owned()).unwrap(),
                media_type: hub_core::wire::ContentType::new("application/zip".to_owned()).unwrap(),
            }],
            2_000,
            None,
        )
        .await
        .unwrap();
    staged.start_app("Board", None, [0x31; 32]).unwrap();
    let create = owner
        .app
        .scoped_rooms()
        .commit_staged_attachments(&owner.device, &mut staged, "", &[], None, 2_001)
        .unwrap()
        .operation_id;
    let instance = |account: &TestAccount| {
        let record = account
            .app
            .scoped_rooms()
            .channel_app_instance(&account.device, room_id, channel_id, create)
            .unwrap()
            .expect("the message starts an app");
        account
            .app
            .scoped_rooms()
            .sync_channel_app(&account.device, &record)
            .unwrap();
        record
    };
    let owner_app = instance(&owner);
    for n in 0..3_u64 {
        write(
            &owner,
            &owner_app,
            &format!(r#"{{"n":{n}}}"#),
            2_100 + n * 100,
        );
    }
    start_mirror(&owner, &mirror, room_id, 3_000);
    share_room(&owner, &mirror, room_id, channel_id);
    import_scope(&mirror, &joiner, room_id, authoring::space_scope(room_id));
    import_scope(
        &mirror,
        &joiner,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
    import_scope(&mirror, &joiner, room_id, lane(&owner, room_id, channel_id));
    let joiner_app = instance(&joiner);
    assert_eq!(payloads(&joiner, &joiner_app), payloads(&owner, &owner_app));
    assert_eq!(payloads(&joiner, &joiner_app).len(), 3);
}

/// Joining a Space costs nothing for an app room this device neither opened nor mirrors:
/// a session asks for its authority part alone, and its lanes wait.
#[tokio::test]
async fn an_unopened_unmirrored_app_room_still_costs_nothing_at_join() {
    let owner = TestAccount::create("yc-cost-owner").await;
    let carol = TestAccount::create("yc-cost-carol").await;
    let (room_id, channel_id, _) = old_room(&owner, &[&carol]).await;
    import_scope(&owner, &carol, room_id, authoring::space_scope(room_id));
    import_scope(
        &owner,
        &carol,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
    let topic = derive_room_scope_id(&authoring::channel_scope(room_id, channel_id)).unwrap();
    assert!(!carol.app.scoped_rooms().is_mirrored(room_id));
    let parts = pull_parts(&carol, room_id, topic);
    assert!(
        !parts.is_empty()
            && parts.iter().all(|part| {
                *part == hub_core::room_scoped_session::RoomScopedTopicPullPart::AUTHORITY
            }),
        "the authority part alone, got {parts:?}"
    );
    assert!(
        crate::scoped_room::app_room::app_room_lanes_deferred(&carol.app, room_id, channel_id)
            .unwrap()
    );
}

/// Turning mirroring off drops the update objects of every app room this device never
/// opened; a room it opened keeps them.
#[tokio::test]
async fn turning_the_mirror_off_drops_the_lanes_of_rooms_never_opened() {
    let owner = TestAccount::create("yc-off-owner").await;
    let mirror = TestAccount::create("yc-off-mirror").await;
    let (room_id, channel_id, _) = old_room(&owner, &[&mirror]).await;
    start_mirror(&owner, &mirror, room_id, 3_000);
    share_room(&owner, &mirror, room_id, channel_id);
    let objects = update_objects(&mirror, lane(&owner, room_id, channel_id));
    assert_eq!(objects.len(), 3, "the mirror holds the three updates");
    for digest in &objects {
        assert!(
            mirror
                .app
                .store()
                .room_scoped_object(*digest)
                .unwrap()
                .is_some()
        );
    }
    mirror
        .app
        .scoped_rooms()
        .set_mirrored_spaces(std::collections::BTreeSet::new());
    for digest in &objects {
        assert!(
            mirror
                .app
                .store()
                .room_scoped_object(*digest)
                .unwrap()
                .is_none(),
            "a room never opened keeps no update once mirroring is off"
        );
    }
    // A room this device opened keeps its updates when mirroring goes off.
    let opener = TestAccount::create("yc-off-opener").await;
    let (room_id, channel_id, _) = old_room(&owner, &[&opener]).await;
    start_mirror(&owner, &opener, room_id, 3_000);
    share_room(&owner, &opener, room_id, channel_id);
    let _ = room_app(&opener, room_id, channel_id);
    let kept = update_objects(&opener, lane(&owner, room_id, channel_id));
    opener
        .app
        .scoped_rooms()
        .set_mirrored_spaces(std::collections::BTreeSet::new());
    for digest in &kept {
        assert!(
            opener
                .app
                .store()
                .room_scoped_object(*digest)
                .unwrap()
                .is_some()
        );
    }
}
