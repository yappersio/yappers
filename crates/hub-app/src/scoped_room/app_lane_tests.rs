//! Webxdc S5: mini apps in a channel (`super::super::app_lane`), on this
//! file's members fixture: the instance message, updates round trip between
//! three members, a late member catching up, a kick stopping writes and the
//! per-author bound.

use hub_core::content::ContentFileName;

use super::*;
use crate::scoped_room::ScopedOutgoingAttachment;

/// A blob store of its own for an account that stages a bundle.
async fn blobs() -> (tempfile::TempDir, hub_net::FilesystemBlobStore) {
    let dir = tempfile::tempdir().expect("create blob directory");
    let blobs = hub_net::FilesystemBlobStore::load(dir.path().join("blobs"))
        .await
        .expect("load blob store");
    (dir, blobs)
}

/// `author` sends a mini app into `channel_id`: one `.xdc` file whose
/// message starts the app. Returns the message's create operation id.
async fn send_app(
    author: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    now_ms: u64,
) -> RoomOperationId {
    send_app_into(author, room_id, channel_id, None, now_ms).await
}

/// [`send_app`] into the thread `thread` anchors, when given.
async fn send_app_into(
    author: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    thread: Option<RoomOperationId>,
    now_ms: u64,
) -> RoomOperationId {
    let (dir, blobs) = blobs().await;
    let source = dir.path().join("checklist.xdc");
    std::fs::write(&source, b"PK\x05\x06 a bundle stand-in").expect("write bundle");
    let mut staged = author
        .app
        .scoped_rooms()
        .stage_attachments(
            &author.device,
            &blobs,
            room_id,
            channel_id,
            vec![ScopedOutgoingAttachment {
                source_path: source,
                file_name: ContentFileName::new("checklist.xdc".to_owned()).unwrap(),
                media_type: hub_core::wire::ContentType::new("application/zip".to_owned()).unwrap(),
            }],
            now_ms,
            None,
        )
        .await
        .expect("stage the bundle");
    staged
        .start_app("Checklist", None, [0x31; 32])
        .expect("the message starts an app");
    staged.set_thread(thread);
    author
        .app
        .scoped_rooms()
        .commit_staged_attachments(&author.device, &mut staged, "", &[], None, now_ms + 1)
        .expect("send the app")
        .operation_id
}

/// `account`'s instance of the app `create` starts, materialized.
fn instance(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    create: RoomOperationId,
) -> hub_store::WebxdcInstance {
    let record = account
        .app
        .scoped_rooms()
        .channel_app_instance(&account.device, room_id, channel_id, create)
        .expect("resolve the app")
        .expect("the message starts an app");
    account
        .app
        .scoped_rooms()
        .sync_channel_app(&account.device, &record)
        .expect("sync the app");
    record
}

/// What `account`'s app holds, in serial order: (author, sequence, payload).
fn updates(
    account: &TestAccount,
    record: &hub_store::WebxdcInstance,
) -> Vec<(AccountId, u64, String)> {
    let key = hub_crypto::WebxdcStorageKey::for_device(&account.device);
    account
        .app
        .store()
        .webxdc_state()
        .updates(&key, record.account, &record.instance, 0, 1_000)
        .expect("read the app's updates")
        .into_iter()
        .map(|update| {
            (
                update.author_account,
                update.author_serial,
                String::from_utf8(update.payload).unwrap(),
            )
        })
        .collect()
}

fn lane(account: &TestAccount, room_id: RoomId, channel_id: RoomChannelId) -> RoomScopeIdBody {
    let membership = current_lane(account, room_id, channel_id, account.account_id());
    authoring::writer_scope(room_id, channel_id, account.account_id(), membership)
}

/// Three members of a group: the owner sends an app, every member resolves
/// the same instance from the message, and updates written by two of them
/// reach all three in the same order, with the lane's signed author and the
/// author's own sequence.
#[tokio::test]
async fn three_members_share_an_apps_updates_through_their_lanes() {
    let owner = TestAccount::create("s5-owner").await;
    let bob = TestAccount::create("s5-bob").await;
    let carol = TestAccount::create("s5-carol").await;
    let (room_id, channel_id) = room_with_members(&owner, &[&bob, &carol], 1_000);
    let create = send_app(&owner, room_id, channel_id, 2_000).await;
    let owner_lane = lane(&owner, room_id, channel_id);
    for member in [&bob, &carol] {
        import_scope(&owner, member, room_id, owner_lane);
    }
    let owner_app = instance(&owner, room_id, channel_id, create);
    let bob_app = instance(&bob, room_id, channel_id, create);
    let carol_app = instance(&carol, room_id, channel_id, create);
    assert_eq!(bob_app.instance, owner_app.instance);
    assert_eq!(carol_app.instance, owner_app.instance);
    assert_eq!(bob_app.created_by, owner.account_id());
    assert!(updates(&carol, &carol_app).is_empty());

    owner
        .app
        .scoped_rooms()
        .send_channel_app_update(
            &owner.device,
            &owner_app,
            r#"{"item":"milk"}"#,
            "milk",
            2_100,
        )
        .expect("the owner writes");
    import_scope(&owner, &bob, room_id, owner_lane);
    bob.app
        .scoped_rooms()
        .sync_channel_app(&bob.device, &bob_app)
        .unwrap();
    bob.app
        .scoped_rooms()
        .send_channel_app_update(&bob.device, &bob_app, r#"{"item":"eggs"}"#, "eggs", 2_200)
        .expect("bob writes");
    let bob_lane = lane(&bob, room_id, channel_id);
    for (from, scope) in [(&owner, owner_lane), (&bob, bob_lane)] {
        for to in [&owner, &bob, &carol] {
            if from.account_id() != to.account_id() {
                import_scope(from, to, room_id, scope);
            }
        }
    }
    let expected = vec![
        (owner.account_id(), 1, r#"{"item":"milk"}"#.to_owned()),
        (bob.account_id(), 1, r#"{"item":"eggs"}"#.to_owned()),
    ];
    for (account, record) in [(&owner, &owner_app), (&bob, &bob_app), (&carol, &carol_app)] {
        account
            .app
            .scoped_rooms()
            .sync_channel_app(&account.device, record)
            .unwrap();
        assert_eq!(updates(account, record), expected);
    }
    // A second pass judges nothing again.
    let again = carol
        .app
        .scoped_rooms()
        .sync_channel_app(&carol.device, &carol_app)
        .unwrap();
    assert_eq!(again, crate::scoped_room::ChannelAppSync::default());
}

/// Final audit 2026-12-10 (ADR 0070): a channel app checkpoint releases its author device's
/// earlier updates on the author and on every member, and later updates follow it.
#[tokio::test]
async fn a_channel_app_checkpoint_releases_the_author_s_earlier_updates_everywhere() {
    let owner = TestAccount::create("s5-cp-owner").await;
    let bob = TestAccount::create("s5-cp-bob").await;
    let (room_id, channel_id) = room_with_members(&owner, &[&bob], 1_000);
    let create = send_app(&owner, room_id, channel_id, 2_000).await;
    let owner_lane = lane(&owner, room_id, channel_id);
    import_scope(&owner, &bob, room_id, owner_lane);
    let owner_app = instance(&owner, room_id, channel_id, create);
    let bob_app = instance(&bob, room_id, channel_id, create);
    let rooms = owner.app.scoped_rooms();
    rooms
        .send_channel_app_update(&owner.device, &owner_app, r#"{"add":"milk"}"#, "", 2_100)
        .unwrap();
    rooms
        .send_channel_app_update(&owner.device, &owner_app, r#"{"add":"eggs"}"#, "", 2_200)
        .unwrap();
    let checkpoint = rooms
        .send_channel_app_checkpoint(
            &owner.device,
            &owner_app,
            r#"{"all":["milk","eggs"]}"#,
            "",
            2_300,
        )
        .unwrap();
    assert_eq!(checkpoint, 3);
    rooms
        .send_channel_app_update(&owner.device, &owner_app, r#"{"add":"tea"}"#, "", 2_400)
        .unwrap();
    import_scope(&owner, &bob, room_id, owner_lane);
    bob.app
        .scoped_rooms()
        .sync_channel_app(&bob.device, &bob_app)
        .unwrap();
    let expected = vec![
        (
            owner.account_id(),
            3,
            r#"{"all":["milk","eggs"]}"#.to_owned(),
        ),
        (owner.account_id(), 4, r#"{"add":"tea"}"#.to_owned()),
    ];
    assert_eq!(updates(&owner, &owner_app), expected);
    assert_eq!(updates(&bob, &bob_app), expected);
}

/// A member who catches the channel up only after the app was used gets
/// every update through the channel's own sync, and its first resolve of
/// the message is all the work it does for the app.
#[tokio::test]
async fn a_late_member_catches_up_on_every_update() {
    let owner = TestAccount::create("s5-late-owner").await;
    let carol = TestAccount::create("s5-late-carol").await;
    let (room_id, channel_id) = room_with_members(&owner, &[&carol], 1_000);
    let create = send_app(&owner, room_id, channel_id, 2_000).await;
    let owner_app = instance(&owner, room_id, channel_id, create);
    for (index, now_ms) in [2_100_u64, 2_200, 2_300].into_iter().enumerate() {
        owner
            .app
            .scoped_rooms()
            .send_channel_app_update(
                &owner.device,
                &owner_app,
                &format!(r#"{{"n":{index}}}"#),
                "",
                now_ms,
            )
            .unwrap();
    }
    import_scope(&owner, &carol, room_id, lane(&owner, room_id, channel_id));
    let carol_app = instance(&carol, room_id, channel_id, create);
    let payloads: Vec<String> = updates(&carol, &carol_app)
        .into_iter()
        .map(|(_, _, payload)| payload)
        .collect();
    assert_eq!(payloads, [r#"{"n":0}"#, r#"{"n":1}"#, r#"{"n":2}"#]);
}

/// A kicked member's update written after the kick has no effect in the
/// channel, so no member's app ever shows it; what it wrote before stays.
#[tokio::test]
async fn a_kick_stops_the_members_later_updates() {
    let owner = TestAccount::create("s5-kick-owner").await;
    let bob = TestAccount::create("s5-kick-bob").await;
    let (room_id, channel_id) = room_with_members(&owner, &[&bob], 1_000);
    let create = send_app(&owner, room_id, channel_id, 2_000).await;
    import_scope(&owner, &bob, room_id, lane(&owner, room_id, channel_id));
    let bob_app = instance(&bob, room_id, channel_id, create);
    bob.app
        .scoped_rooms()
        .send_channel_app_update(&bob.device, &bob_app, r#"{"vote":1}"#, "", 2_100)
        .unwrap();
    let bob_lane = lane(&bob, room_id, channel_id);
    import_scope(&bob, &owner, room_id, bob_lane);
    owner
        .app
        .scoped_rooms()
        .kick_member(&owner.device, room_id, bob.account_id(), 3_000)
        .expect("kick bob");
    bob.app
        .scoped_rooms()
        .send_channel_app_update(&bob.device, &bob_app, r#"{"vote":2}"#, "", 400_000)
        .unwrap();
    import_scope(&bob, &owner, room_id, bob_lane);
    let owner_app = instance(&owner, room_id, channel_id, create);
    let payloads: Vec<String> = updates(&owner, &owner_app)
        .into_iter()
        .map(|(_, _, payload)| payload)
        .collect();
    assert_eq!(payloads, [r#"{"vote":1}"#]);
}

/// HUNT-apps-2: no count bound and no arrival-time bucket judges a channel
/// app's updates: a member's burst reaches every reader exactly as its author
/// holds it, so no member's app forks from another's (the lane's own admission
/// is the flood bound), and the owner's writes are never refused either.
#[tokio::test]
async fn a_members_burst_reaches_every_reader_as_its_author_holds_it() {
    let owner = TestAccount::create("s5-burst-owner").await;
    let bob = TestAccount::create("s5-burst-bob").await;
    let (room_id, channel_id) = room_with_members(&owner, &[&bob], 1_000);
    let create = send_app(&owner, room_id, channel_id, 2_000).await;
    import_scope(&owner, &bob, room_id, lane(&owner, room_id, channel_id));
    let bob_app = instance(&bob, room_id, channel_id, create);
    let burst = hub_core::webxdc_records::APP_UPDATE_PACE.burst as u64;
    for n in 0..burst {
        bob.app
            .scoped_rooms()
            .send_channel_app_update(&bob.device, &bob_app, &format!("{n}"), "", 2_100)
            .unwrap();
    }
    // Contract 4.5: the next one is past the pace every reader judges, so the author's own
    // host refuses it before signing, with the time it has effect again.
    assert!(matches!(
        bob.app
            .scoped_rooms()
            .send_channel_app_update(&bob.device, &bob_app, "\"late\"", "", 2_100),
        Err(ScopedRoomError::SendPaced { retry_at_ms, .. }) if retry_at_ms == 2_100 + 60_000
    ));
    import_scope(&bob, &owner, room_id, lane(&bob, room_id, channel_id));
    let owner_app = owner
        .app
        .scoped_rooms()
        .channel_app_instance(&owner.device, room_id, channel_id, create)
        .unwrap()
        .unwrap();
    let sync = owner
        .app
        .scoped_rooms()
        .sync_channel_app(&owner.device, &owner_app)
        .unwrap();
    assert_eq!((sync.applied as u64, sync.refused), (burst, 0));
    assert_eq!(
        sorted(updates(&owner, &owner_app)),
        sorted(updates(&bob, &bob_app))
    );
    for n in 0..burst {
        owner
            .app
            .scoped_rooms()
            .send_channel_app_update(&owner.device, &owner_app, &format!("{n}"), "", 2_200)
            .unwrap();
    }
    assert_eq!(updates(&owner, &owner_app).len() as u64, 2 * burst);
}

/// Review S5r2: a sync reads only the updates that arrived since the last
/// one, so a second pass with nothing new reads nothing and twice the new
/// updates cost twice the reads.
#[tokio::test]
async fn a_sync_reads_only_what_arrived_since_the_last_one() {
    let owner = TestAccount::create("s5-cost-owner").await;
    let bob = TestAccount::create("s5-cost-bob").await;
    let (room_id, channel_id) = room_with_members(&owner, &[&bob], 1_000);
    let create = send_app(&owner, room_id, channel_id, 2_000).await;
    let owner_lane = lane(&owner, room_id, channel_id);
    import_scope(&owner, &bob, room_id, owner_lane);
    let bob_app = instance(&bob, room_id, channel_id, create);
    let owner_app = instance(&owner, room_id, channel_id, create);
    let mut now_ms = 2_100;
    let mut write = |count: usize| {
        for n in 0..count {
            owner
                .app
                .scoped_rooms()
                .send_channel_app_update(&owner.device, &owner_app, &format!("{n}"), "", now_ms)
                .unwrap();
            now_ms += 10;
        }
        import_scope(&owner, &bob, room_id, owner_lane);
    };
    let sync = |bob: &TestAccount| {
        bob.app
            .scoped_rooms()
            .sync_channel_app(&bob.device, &bob_app)
            .unwrap()
    };
    write(4);
    let first = sync(&bob);
    assert_eq!((first.read, first.applied), (4, 4));
    assert_eq!(sync(&bob).read, 0, "nothing new: nothing read");
    write(8);
    let second = sync(&bob);
    assert_eq!((second.read, second.applied), (8, 8));
    assert_eq!(second.read, 2 * first.read);
    assert_eq!(sync(&bob).read, 0);
}

/// A group `owner` created with `members` in it, its text channel sealed to them, each member
/// holding the owner's group and channel scopes and its lane. Every pair registers the other's
/// account authority first. Consumes `base_ms ..= base_ms + 10 + 40 * members.len()`.
fn group_with_members(
    owner: &TestAccount,
    members: &[&TestAccount],
    base_ms: u64,
) -> (RoomId, RoomChannelId) {
    let group = owner
        .app
        .scoped_rooms()
        .create_group(&owner.device, "Friends", base_ms)
        .expect("create a group");
    let (room_id, channel_id) = (group.room_id, group.text_channel_id);
    let mut everyone: Vec<&TestAccount> = vec![owner];
    everyone.extend(members.iter().copied());
    for a in &everyone {
        for b in &everyone {
            if a.account_id() != b.account_id() {
                a.app.scoped_rooms().register_account_authority(
                    b.app
                        .scoped_rooms()
                        .local_account_authority(room_id)
                        .expect("peer local authority"),
                );
            }
        }
    }
    let mut step_ms = base_ms + 10;
    for member in members {
        let ticket = owner
            .app
            .scoped_rooms()
            .invite(&owner.device, room_id, member.account_id(), step_ms)
            .expect("invite member");
        import_scope(owner, member, room_id, authoring::space_scope(room_id));
        let request = member
            .app
            .scoped_rooms()
            .request_join(&member.device, &ticket, step_ms + 10)
            .expect("build join request");
        let acceptance = member
            .app
            .scoped_rooms()
            .accept_join(&member.device, &ticket, request, step_ms + 20)
            .expect("member accepts the invite");
        let report = owner
            .app
            .scoped_rooms()
            .import_operations(room_id, vec![acceptance.clone()], Vec::new())
            .expect("owner imports the acceptance");
        assert!(
            report.admitted.contains(&acceptance.unsigned.operation_id),
            "{report:?}"
        );
        step_ms += 40;
    }
    owner
        .app
        .scoped_rooms()
        .refresh_channel_epoch(&owner.device, room_id, channel_id, step_ms)
        .expect("seal the group's text channel to its members");
    for member in members {
        import_scope(owner, member, room_id, authoring::space_scope(room_id));
        import_scope(
            owner,
            member,
            room_id,
            authoring::channel_scope(room_id, channel_id),
        );
        share_lanes_of(owner, member, room_id, channel_id, owner.account_id());
    }
    (room_id, channel_id)
}

/// Imports into `to` every writer lane of `channel_id` that `from` holds of `author`.
fn share_lanes_of(
    from: &TestAccount,
    to: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    author: AccountId,
) {
    let lanes = authoring::channel_writer_scopes(&from.app, room_id, channel_id)
        .expect("list the channel's writer lanes");
    for scope in lanes {
        if scope.subject_account_id == Some(author) {
            import_scope(from, to, room_id, scope);
        }
    }
}

/// `updates` sorted, so rows that arrived in another order compare equal.
fn sorted(mut rows: Vec<(AccountId, u64, String)>) -> Vec<(AccountId, u64, String)> {
    rows.sort();
    rows
}

/// Owner decision 2026-11-26: a block only hides. In a group chat Yapp where the owner blocks
/// bob, bob's updates apply on every member's device in either arrival order, so the owner,
/// bob and carol hold the same rows, before and after the unblock.
#[tokio::test]
async fn a_blocked_members_updates_keep_one_state_in_a_group_app() {
    for bob_first in [true, false] {
        let owner = TestAccount::create("yb-group-owner").await;
        let bob = TestAccount::create("yb-group-bob").await;
        let carol = TestAccount::create("yb-group-carol").await;
        let (room_id, channel_id) = group_with_members(&owner, &[&bob, &carol], 1_000);
        let create = send_app(&owner, room_id, channel_id, 2_000).await;
        for member in [&bob, &carol] {
            share_lanes_of(&owner, member, room_id, channel_id, owner.account_id());
        }
        super::super::blocks::set_blocked_for_test(&owner.app, &[bob.account_id()]);
        let owner_app = instance(&owner, room_id, channel_id, create);
        let bob_app = instance(&bob, room_id, channel_id, create);
        let carol_app = instance(&carol, room_id, channel_id, create);
        let write = |account: &TestAccount, record: &hub_store::WebxdcInstance, n: u32| {
            account
                .app
                .scoped_rooms()
                .send_channel_app_update(
                    &account.device,
                    record,
                    &format!(r#"{{"move":{n}}}"#),
                    "",
                    2_100 + u64::from(n) * 10,
                )
                .expect("write an update");
        };
        write(&bob, &bob_app, 1);
        write(&carol, &carol_app, 2);
        write(&bob, &bob_app, 3);
        write(&owner, &owner_app, 4);
        // The owner gets the others' lanes in this pass's order, with a sync between.
        let order = if bob_first {
            [&bob, &carol]
        } else {
            [&carol, &bob]
        };
        for author in order {
            share_lanes_of(author, &owner, room_id, channel_id, author.account_id());
            instance(&owner, room_id, channel_id, create);
        }
        for (from, to) in [
            (&owner, &bob),
            (&carol, &bob),
            (&owner, &carol),
            (&bob, &carol),
        ] {
            share_lanes_of(from, to, room_id, channel_id, from.account_id());
        }
        let rows = |account: &TestAccount| {
            sorted(updates(
                account,
                &instance(account, room_id, channel_id, create),
            ))
        };
        let held = rows(&owner);
        assert_eq!(
            held.len(),
            4,
            "bob's updates apply on the owner's device: {held:?}"
        );
        assert_eq!(held, rows(&bob));
        assert_eq!(held, rows(&carol));
        // The unblock changes nothing and applies nothing twice; bob's next write reaches all.
        super::super::blocks::set_blocked_for_test(&owner.app, &[]);
        write(&bob, &bob_app, 5);
        for to in [&owner, &carol] {
            share_lanes_of(&bob, to, room_id, channel_id, bob.account_id());
        }
        let held = rows(&owner);
        assert_eq!(held.len(), 5, "{held:?}");
        assert_eq!(held, rows(&bob));
        assert_eq!(held, rows(&carol));
    }
}

/// A moderator deleting the instance message ends the app: the instance is
/// gone, a later update of a member is never applied, and the message no
/// longer resolves to an app.
#[tokio::test]
async fn a_moderator_deleting_the_app_message_stops_its_updates() {
    let owner = TestAccount::create("s5-delete-owner").await;
    let bob = TestAccount::create("s5-delete-bob").await;
    let (room_id, channel_id) = room_with_members(&owner, &[&bob], 1_000);
    let create = send_app(&bob, room_id, channel_id, 2_000).await;
    let bob_lane = lane(&bob, room_id, channel_id);
    import_scope(&bob, &owner, room_id, bob_lane);
    let owner_app = instance(&owner, room_id, channel_id, create);
    let bob_app = instance(&bob, room_id, channel_id, create);
    owner
        .app
        .scoped_rooms()
        .delete_message(&owner.device, room_id, channel_id, create, 3_000)
        .expect("the owner deletes bob's app message");
    bob.app
        .scoped_rooms()
        .send_channel_app_update(&bob.device, &bob_app, r#"{"late":1}"#, "", 3_100)
        .unwrap();
    import_scope(&bob, &owner, room_id, bob_lane);
    assert!(matches!(
        owner
            .app
            .scoped_rooms()
            .sync_channel_app(&owner.device, &owner_app),
        Err(ScopedRoomError::AppInstanceNotFound)
    ));
    assert!(
        owner
            .app
            .store()
            .webxdc_state()
            .instance(owner_app.account, &owner_app.instance)
            .unwrap()
            .is_none()
    );
    assert!(
        owner
            .app
            .scoped_rooms()
            .channel_app_instance(&owner.device, room_id, channel_id, create)
            .unwrap()
            .is_none()
    );
}

/// Contract 4.5 (review 5.2): a modified client that floods past the pace reaches no reader
/// with more than the pace's allowance, and every reader holds the same ones, in any arrival
/// order: the verdict reads only the author's own lane, which arrives in order.
#[tokio::test]
async fn a_modified_clients_flood_reaches_no_reader_past_the_pace() {
    let owner = TestAccount::create("yd-flood-owner").await;
    let bob = TestAccount::create("yd-flood-bob").await;
    let carol = TestAccount::create("yd-flood-carol").await;
    let (room_id, channel_id) = room_with_members(&owner, &[&bob, &carol], 1_000);
    let create = send_app(&owner, room_id, channel_id, 2_000).await;
    import_scope(&owner, &bob, room_id, lane(&owner, room_id, channel_id));
    import_scope(&owner, &carol, room_id, lane(&owner, room_id, channel_id));
    let bob_app = instance(&bob, room_id, channel_id, create);
    let burst = hub_core::webxdc_records::APP_UPDATE_PACE.burst;
    crate::scoped_room::pacing::MODIFIED_CLIENT.with(|modified| modified.set(true));
    for n in 0..burst + 40 {
        bob.app
            .scoped_rooms()
            .send_channel_app_update(&bob.device, &bob_app, &format!("{n}"), "", 2_100)
            .expect("the modified client signs past its pace");
    }
    crate::scoped_room::pacing::MODIFIED_CLIENT.with(|modified| modified.set(false));
    // A minute later the window has room again: this one reaches every reader.
    bob.app
        .scoped_rooms()
        .send_channel_app_update(&bob.device, &bob_app, "\"later\"", "", 62_100)
        .expect("a write a window later has effect");
    import_scope(&bob, &owner, room_id, lane(&bob, room_id, channel_id));
    import_scope(&bob, &carol, room_id, lane(&bob, room_id, channel_id));
    let mut held = Vec::new();
    for reader in [&owner, &carol] {
        let app = instance(reader, room_id, channel_id, create);
        let mut payloads: Vec<String> = updates(reader, &app)
            .into_iter()
            .filter(|(author, _, _)| *author == bob.account_id())
            .map(|(_, _, payload)| payload)
            .collect();
        payloads.sort();
        assert_eq!(payloads.len(), burst + 1, "the burst and the later write");
        held.push(payloads);
    }
    assert_eq!(held[0], held[1]);
    assert!(held[0].contains(&"\"later\"".to_owned()));
    assert!(!held[0].contains(&format!("{}", burst)));
}

/// Review 5.7: queued updates materialize a page at a time, every one of them.
#[tokio::test]
async fn queued_updates_materialize_in_pages() {
    let owner = TestAccount::create("yd-pages-owner").await;
    let bob = TestAccount::create("yd-pages-bob").await;
    let (room_id, channel_id) = room_with_members(&owner, &[&bob], 1_000);
    let create = send_app(&owner, room_id, channel_id, 2_000).await;
    import_scope(&owner, &bob, room_id, lane(&owner, room_id, channel_id));
    let bob_app = instance(&bob, room_id, channel_id, create);
    let total = crate::scoped_room::index::APP_QUEUE_PAGE + 20;
    for n in 0..total {
        // One a second: exactly the pace.
        bob.app
            .scoped_rooms()
            .send_channel_app_update(
                &bob.device,
                &bob_app,
                &format!("{n}"),
                "",
                3_000 + n as u64 * 1_000,
            )
            .expect("an update within the pace");
    }
    import_scope(&bob, &owner, room_id, lane(&bob, room_id, channel_id));
    let owner_app = owner
        .app
        .scoped_rooms()
        .channel_app_instance(&owner.device, room_id, channel_id, create)
        .unwrap()
        .unwrap();
    let sync = owner
        .app
        .scoped_rooms()
        .sync_channel_app(&owner.device, &owner_app)
        .unwrap();
    assert_eq!(sync.applied, total);
    assert_eq!(updates(&owner, &owner_app).len(), total);
}

/// Review 5.8: an instance row that is quarantined and built again gets every update back
/// from the lane, and the device's own next sequence never repeats one it signed.
#[tokio::test]
async fn a_quarantined_instance_row_gets_every_update_back() {
    let owner = TestAccount::create("yd-rescan-owner").await;
    let bob = TestAccount::create("yd-rescan-bob").await;
    let (room_id, channel_id) = room_with_members(&owner, &[&bob], 1_000);
    let create = send_app(&owner, room_id, channel_id, 2_000).await;
    import_scope(&owner, &bob, room_id, lane(&owner, room_id, channel_id));
    let bob_app = instance(&bob, room_id, channel_id, create);
    for n in 0..5 {
        bob.app
            .scoped_rooms()
            .send_channel_app_update(&bob.device, &bob_app, &format!("{n}"), "", 2_100 + n)
            .unwrap();
    }
    assert_eq!(updates(&bob, &bob_app).len(), 5);
    // The row goes, as a quarantine of an unreadable row drops it.
    bob.app
        .store()
        .webxdc_state()
        .forget_instance(bob_app.account, &bob_app.instance)
        .unwrap();
    let rebuilt = instance(&bob, room_id, channel_id, create);
    assert_eq!(
        updates(&bob, &rebuilt).len(),
        5,
        "the rescan brought every update back"
    );
    let next = bob
        .app
        .scoped_rooms()
        .send_channel_app_update(&bob.device, &rebuilt, "\"after\"", "", 2_200)
        .unwrap();
    assert!(next > 5, "the sequence {next} is never reused");
}

/// Y7 (review 5.10): an update with a critical field this build does not know stays
/// queued, is never counted as refused, and flags its instance.
#[tokio::test]
async fn an_update_with_an_unknown_critical_field_stays_queued_and_flags_the_instance() {
    let owner = TestAccount::create("yd-unknown-owner").await;
    let bob = TestAccount::create("yd-unknown-bob").await;
    let (room_id, channel_id) = room_with_members(&owner, &[&bob], 1_000);
    let create = send_app(&owner, room_id, channel_id, 2_000).await;
    import_scope(&owner, &bob, room_id, lane(&owner, room_id, channel_id));
    let bob_app = instance(&bob, room_id, channel_id, create);
    // A newer build's update: a known body with an odd (critical) ext field.
    let mut body = hub_core::webxdc::DirectMessageAppUpdate::encode(
        bob_app.instance,
        1,
        b"{\"n\":1}",
        "",
        Vec::new(),
        0,
    )
    .unwrap();
    body.extend_from_slice(&[3, 3, 1, 0]);
    bob.app
        .scoped_rooms()
        .author_app_update(&bob.device, room_id, channel_id, create, &body, 2_100)
        .expect("the newer client signs");
    import_scope(&bob, &owner, room_id, lane(&bob, room_id, channel_id));
    let owner_app = owner
        .app
        .scoped_rooms()
        .channel_app_instance(&owner.device, room_id, channel_id, create)
        .unwrap()
        .unwrap();
    let sync = owner
        .app
        .scoped_rooms()
        .sync_channel_app(&owner.device, &owner_app)
        .unwrap();
    assert_eq!((sync.applied, sync.refused), (0, 0));
    assert!(sync.needs_newer_app);
    assert_eq!(
        crate::scoped_room::index::queued_app_updates(owner.app.store(), create, None, usize::MAX)
            .unwrap()
            .len(),
        1,
        "it stays queued for a build that reads it"
    );
    let held = owner
        .app
        .store()
        .webxdc_state()
        .instance(owner_app.account, &owner_app.instance)
        .unwrap()
        .unwrap();
    assert!(held.mode.needs_newer_app);
}

/// Yapp data cleanup: what `account`'s device holds of `record` -- its instance row, its
/// webview storage row and its hosted mark.
fn held_data(account: &TestAccount, record: &hub_store::WebxdcInstance) -> (bool, bool, bool) {
    let store = account.app.store();
    (
        store
            .webxdc_state()
            .instance(record.account, &record.instance)
            .unwrap()
            .is_some(),
        store
            .webxdc_storage()
            .load(record.account, &record.instance_hex())
            .unwrap()
            .is_some(),
        store
            .webxdc_state()
            .is_hosted(record.account, &record.instance)
            .unwrap(),
    )
}

/// Gives `record` on `account`'s device a webview storage row (and the hosted mark when
/// `hosted`), as opening and sending it there would.
fn with_local_data(account: &TestAccount, record: &hub_store::WebxdcInstance, hosted: bool) {
    let store = account.app.store();
    store
        .webxdc_storage()
        .save(record.account, &record.instance_hex(), &[0x55; 48])
        .unwrap();
    if hosted {
        store
            .webxdc_state()
            .mark_hosted(record.account, &record.instance)
            .unwrap();
    }
}

#[tokio::test]
async fn storage_refresh_drops_a_cleared_yapp_even_while_its_message_is_live() {
    let owner = TestAccount::create("storage-owner").await;
    let (room_id, channel_id) = room_with_members(&owner, &[], 1_000);
    let create = send_app(&owner, room_id, channel_id, 2_000).await;
    let record = instance(&owner, room_id, channel_id, create);
    with_local_data(&owner, &record, true);
    let snapshot = || {
        crate::storage_snapshot(&owner.app, &owner.device, owner.account_id(), 3_000).unwrap()
    };
    let before = snapshot();
    assert_eq!(before.yapps.len(), 1);
    assert!(before.yapps[0].web_storage_bytes > 0);
    assert!(before.yapps[0].hosted);

    let cleared = owner
        .app
        .store()
        .webxdc_state()
        .clear_local_data(record.account, &record.instance)
        .unwrap();
    assert_eq!(cleared.freed_bytes, before.yapps[0].web_storage_bytes);
    assert_eq!(held_data(&owner, &record), (true, false, true));
    let after = snapshot();
    assert!(after.yapps.is_empty());
    assert!(
        after
            .by_kind
            .iter()
            .all(|row| row.kind != crate::StorageKind::YappState)
    );
    assert_eq!(before.total_bytes, after.total_bytes + cleared.freed_bytes);
}

/// One whole cleanup pass without the stale part: what a deletion triggers.
fn gone_pass(account: &TestAccount) -> crate::scoped_room::YappCleanupPage {
    account
        .app
        .scoped_rooms()
        .yapp_cleanup_page(None, crate::scoped_room::YAPP_CLEANUP_PAGE, None, false, 0)
        .expect("a cleanup page")
}

/// A Space channel app deleted by its author: every device that held it loses its instance,
/// webview storage and hosted mark on the next pass, without the app being opened again.
#[tokio::test]
async fn an_authors_delete_takes_the_yapp_data_on_every_device() {
    let owner = TestAccount::create("yc-author-owner").await;
    let bob = TestAccount::create("yc-author-bob").await;
    let (room_id, channel_id) = room_with_members(&owner, &[&bob], 1_000);
    let create = send_app(&bob, room_id, channel_id, 2_000).await;
    let bob_lane = lane(&bob, room_id, channel_id);
    import_scope(&bob, &owner, room_id, bob_lane);
    let owner_app = instance(&owner, room_id, channel_id, create);
    let bob_app = instance(&bob, room_id, channel_id, create);
    with_local_data(&owner, &owner_app, false);
    with_local_data(&bob, &bob_app, true);
    assert_eq!(gone_pass(&owner).gone, 0, "a live Yapp stays");
    assert_eq!(held_data(&owner, &owner_app), (true, true, false));

    bob.app
        .scoped_rooms()
        .delete_message(&bob.device, room_id, channel_id, create, 3_000)
        .expect("bob deletes his app message");
    import_scope(&bob, &owner, room_id, bob_lane);
    for (account, record) in [(&bob, &bob_app), (&owner, &owner_app)] {
        let page = gone_pass(account);
        assert_eq!(page.gone, 1);
        assert!(page.freed_bytes > 0);
        assert_eq!(held_data(account, record), (false, false, false));
    }
}

/// A moderator's delete of a member's app message: the member's device and the moderator's
/// both drop the Yapp's data on their next pass.
#[tokio::test]
async fn a_moderators_delete_takes_the_yapp_data_on_every_device() {
    let owner = TestAccount::create("yc-mod-owner").await;
    let bob = TestAccount::create("yc-mod-bob").await;
    let (room_id, channel_id) = room_with_members(&owner, &[&bob], 1_000);
    let create = send_app(&bob, room_id, channel_id, 2_000).await;
    let bob_lane = lane(&bob, room_id, channel_id);
    import_scope(&bob, &owner, room_id, bob_lane);
    let owner_app = instance(&owner, room_id, channel_id, create);
    let bob_app = instance(&bob, room_id, channel_id, create);
    with_local_data(&owner, &owner_app, false);
    with_local_data(&bob, &bob_app, true);
    owner
        .app
        .scoped_rooms()
        .delete_message(&owner.device, room_id, channel_id, create, 3_000)
        .expect("the owner deletes bob's app message");
    import_scope(&owner, &bob, room_id, lane(&owner, room_id, channel_id));
    for (account, record) in [(&owner, &owner_app), (&bob, &bob_app)] {
        assert_eq!(gone_pass(account).gone, 1);
        assert_eq!(held_data(account, record), (false, false, false));
    }
}

/// A Yapp sent into a thread goes with its deleted thread message.
#[tokio::test]
async fn a_deleted_thread_yapp_takes_its_data() {
    let owner = TestAccount::create("yc-thread-owner").await;
    let bob = TestAccount::create("yc-thread-bob").await;
    let (room_id, channel_id) = room_with_members(&owner, &[&bob], 1_000);
    let rooms = owner.app.scoped_rooms();
    let anchor = rooms
        .send_text(&owner.device, room_id, channel_id, "anchor", 1_900)
        .expect("the thread's anchor")
        .operation_id;
    rooms
        .create_thread(&owner.device, room_id, channel_id, anchor, "Games", 1_950)
        .expect("start a thread");
    let create = send_app_into(&owner, room_id, channel_id, Some(anchor), 2_000).await;
    let owner_app = instance(&owner, room_id, channel_id, create);
    with_local_data(&owner, &owner_app, true);
    assert_eq!(gone_pass(&owner).gone, 0);
    rooms
        .delete_message(&owner.device, room_id, channel_id, create, 3_000)
        .expect("delete the thread Yapp");
    assert_eq!(gone_pass(&owner).gone, 1);
    assert_eq!(held_data(&owner, &owner_app), (false, false, false));
}

/// A group's app message deleted by its author: the other member's device drops the data.
#[tokio::test]
async fn a_deleted_group_yapp_takes_its_data() {
    let owner = TestAccount::create("yc-group-owner").await;
    let bob = TestAccount::create("yc-group-bob").await;
    let (room_id, channel_id) = group_with_members(&owner, &[&bob], 1_000);
    let create = send_app(&owner, room_id, channel_id, 2_000).await;
    share_lanes_of(&owner, &bob, room_id, channel_id, owner.account_id());
    let bob_app = instance(&bob, room_id, channel_id, create);
    with_local_data(&bob, &bob_app, false);
    owner
        .app
        .scoped_rooms()
        .delete_message(&owner.device, room_id, channel_id, create, 3_000)
        .expect("the owner deletes the group Yapp");
    share_lanes_of(&owner, &bob, room_id, channel_id, owner.account_id());
    assert_eq!(gone_pass(&bob).gone, 1);
    assert_eq!(held_data(&bob, &bob_app), (false, false, false));
}

/// The schedule: the first turn runs a full pass, the next finds nothing due, and a message
/// that stopped showing makes the next turn look for gone Yapps. A pass reads at most one page
/// per turn.
#[tokio::test]
async fn the_cleanup_runs_at_start_then_on_a_delete_one_page_a_turn() {
    use crate::scoped_room::yapp_cleanup::{note_gone, run_due};
    let owner = TestAccount::create("yc-schedule-owner").await;
    let bob = TestAccount::create("yc-schedule-bob").await;
    let (room_id, channel_id) = room_with_members(&owner, &[&bob], 1_000);
    let mut creates = Vec::new();
    for n in 0..(crate::scoped_room::YAPP_CLEANUP_PAGE as u64 + 3) {
        creates.push(send_app(&owner, room_id, channel_id, 2_000 + n * 10).await);
    }
    let first = instance(&owner, room_id, channel_id, creates[0]);
    with_local_data(&owner, &first, false);
    for create in &creates[1..] {
        instance(&owner, room_id, channel_id, *create);
    }
    // The start pass: two pages, one a turn.
    assert!(run_due(&owner.app, 5_000), "a second page waits");
    assert!(
        !run_due(&owner.app, 5_000),
        "the pass ends on its second page"
    );
    assert!(!run_due(&owner.app, 5_000), "nothing is due");
    owner
        .app
        .scoped_rooms()
        .delete_message(&owner.device, room_id, channel_id, creates[0], 6_000)
        .unwrap();
    note_gone(&owner.app, room_id);
    while run_due(&owner.app, 6_100) {}
    let status = crate::scoped_room::yapp_cleanup_status(&owner.app);
    assert_eq!(status.cleaned, 1);
    assert!(status.freed_bytes > 0);
    assert!(status.last_pass_at_ms.is_some());
    assert_eq!(
        owner
            .app
            .store()
            .webxdc_state()
            .instances(owner.account_id())
            .unwrap()
            .len(),
        creates.len() - 1
    );
}
