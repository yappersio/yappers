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
        .send_channel_app_update(&bob.device, &bob_app, r#"{"vote":2}"#, "", 3_100)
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
    let sorted = |mut held: Vec<(AccountId, u64, String)>| {
        held.sort();
        held
    };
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

/// A blocked member's updates wait in the queue, never applied, and apply
/// once the block is lifted.
#[tokio::test]
async fn a_blocked_members_updates_wait_until_the_block_is_lifted() {
    let owner = TestAccount::create("s5-block-owner").await;
    let bob = TestAccount::create("s5-block-bob").await;
    let (room_id, channel_id) = room_with_members(&owner, &[&bob], 1_000);
    let create = send_app(&owner, room_id, channel_id, 2_000).await;
    import_scope(&owner, &bob, room_id, lane(&owner, room_id, channel_id));
    let bob_app = instance(&bob, room_id, channel_id, create);
    bob.app
        .scoped_rooms()
        .send_channel_app_update(&bob.device, &bob_app, r#"{"spam":1}"#, "", 2_100)
        .unwrap();
    import_scope(&bob, &owner, room_id, lane(&bob, room_id, channel_id));
    super::super::blocks::set_blocked_for_test(&owner.app, &[bob.account_id()]);
    let owner_app = owner
        .app
        .scoped_rooms()
        .channel_app_instance(&owner.device, room_id, channel_id, create)
        .unwrap()
        .unwrap();
    let held = owner
        .app
        .scoped_rooms()
        .sync_channel_app(&owner.device, &owner_app)
        .unwrap();
    assert_eq!((held.held, held.applied), (1, 0));
    assert!(updates(&owner, &owner_app).is_empty());
    super::super::blocks::set_blocked_for_test(&owner.app, &[]);
    let lifted = owner
        .app
        .scoped_rooms()
        .sync_channel_app(&owner.device, &owner_app)
        .unwrap();
    assert_eq!((lifted.held, lifted.applied), (0, 1));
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
    )
    .unwrap();
    body.extend_from_slice(&[3, 3, 1, 0]);
    bob.app
        .scoped_rooms()
        .author_app_object(
            &bob.device,
            room_id,
            channel_id,
            create,
            hub_core::channel_publication::ChannelPublicationKind::APP_UPDATE,
            &body,
            2_100,
        )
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

/// Contract 4.3 (review 6.3 item 5): a writer lane holding every Yapps app record kind
/// neither stalls nor drops them: the author's later message still chains and shows on a
/// reader, and the reader holds each record in its instance's queue for its lane.
#[tokio::test]
async fn a_lane_holding_every_app_record_kind_does_not_stall() {
    use hub_core::{
        bounded::{BoundedBytes, BoundedString, BoundedVec},
        channel_publication::ChannelPublicationKind as Kind,
        codec::encode_canonical_body,
        webxdc_records::{
            AppCarry, AppCheckpoint, AppHostKey, AppHostKeyWrap, AppRequest, AppResponse,
            AppSequence, AppSequenceEntry,
        },
        wire::WireVersion,
    };
    let owner = TestAccount::create("yd-records-owner").await;
    let bob = TestAccount::create("yd-records-bob").await;
    let (room_id, channel_id) = room_with_members(&owner, &[&bob], 1_000);
    let create = send_app(&owner, room_id, channel_id, 2_000).await;
    import_scope(&owner, &bob, room_id, lane(&owner, room_id, channel_id));
    let records: Vec<(Kind, Vec<u8>)> = vec![
        (
            Kind::APP_REQUEST,
            encode_canonical_body(&AppRequest {
                version: WireVersion::new(),
                instance: create,
                request_id: [1; 16],
                reply_key: [2; 32],
                sealed: BoundedBytes::new(vec![3; 40]).unwrap(),
                ext: Default::default(),
            })
            .unwrap(),
        ),
        (
            Kind::APP_RESPONSE,
            encode_canonical_body(&AppResponse {
                version: WireVersion::new(),
                instance: create,
                request_id: [1; 16],
                reply: BoundedBytes::new(vec![4; 40]).unwrap(),
                journal: BoundedBytes::new(vec![5; 40]).unwrap(),
                ext: Default::default(),
            })
            .unwrap(),
        ),
        (
            Kind::APP_HOST_KEY,
            encode_canonical_body(&AppHostKey {
                version: WireVersion::new(),
                instance: create,
                host_key: [6; 32],
                wraps: BoundedVec::new(vec![AppHostKeyWrap {
                    account: bob.account_id(),
                    device: bob.device.device_id(),
                    sealed_secret: BoundedBytes::new(vec![7; 80]).unwrap(),
                }])
                .unwrap(),
                ext: Default::default(),
            })
            .unwrap(),
        ),
        (
            Kind::APP_SEQUENCE,
            encode_canonical_body(&AppSequence {
                version: WireVersion::new(),
                instance: create,
                first_index: 1,
                previous: [0; 32],
                entries: BoundedVec::new(vec![AppSequenceEntry {
                    update: RoomOperationId::from_bytes([8; 32]),
                    verdict: 1,
                    result: BoundedString::new("ok".to_owned()).unwrap(),
                }])
                .unwrap(),
                state_hash: [9; 32],
                ext: Default::default(),
            })
            .unwrap(),
        ),
        (
            Kind::APP_CHECKPOINT,
            encode_canonical_body(&AppCheckpoint {
                version: WireVersion::new(),
                instance: create,
                index: 1,
                chain: [10; 32],
                state: AppCarry {
                    message: RoomOperationId::from_bytes([11; 32]),
                    hash: [12; 32],
                    size: 5,
                },
                ext: Default::default(),
            })
            .unwrap(),
        ),
    ];
    for (offset, (kind, body)) in records.iter().enumerate() {
        bob.app
            .scoped_rooms()
            .author_app_object(
                &bob.device,
                room_id,
                channel_id,
                create,
                *kind,
                body,
                2_100 + offset as u64,
            )
            .expect("the lane takes each record");
    }
    bob.app
        .scoped_rooms()
        .send_text(&bob.device, room_id, channel_id, "after the records", 2_200)
        .expect("the author's next message chains after them");
    import_scope(&bob, &owner, room_id, lane(&bob, room_id, channel_id));
    for (kind, _) in &records {
        assert_eq!(
            crate::scoped_room::index::queued_app_records(
                owner.app.store(),
                create,
                *kind,
                usize::MAX
            )
            .unwrap()
            .len(),
            1,
            "{kind:?} waits for its reader"
        );
    }
    // Forward behaviour (item 2): records are never applied as updates.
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
    assert!(updates(&owner, &owner_app).is_empty());
    let page = owner
        .app
        .scoped_rooms()
        .messages(
            &owner.device,
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 5,
            },
        )
        .unwrap();
    assert!(
        page.messages
            .iter()
            .any(|message| message.author_account_id == bob.account_id()),
        "the later message shows"
    );
}
