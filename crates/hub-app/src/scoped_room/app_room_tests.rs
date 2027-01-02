//! Webxdc S6: Space app rooms (`super::super::app_room`), on this file's
//! members fixture: the pin's authority, the bundle published in the room and
//! checked against the pin, shared state, an upgrade keeping it and a new
//! epoch resetting it, a late member and a kick.

use hub_core::content::ContentFileName;

use super::*;
use crate::scoped_room::{ChannelAppPinRequest, ScopedOutgoingAttachment, app_bundle_hash};

/// Yapps lane 2: catch-up of app rooms by windowed members and mirrors.
#[path = "app_mirror_tests.rs"]
mod app_mirror_tests;

/// The bundle stand-in of version `version`: different bytes per version.
fn bundle_bytes(version: u8) -> Vec<u8> {
    let mut bytes = b"PK\x05\x06 an app room bundle v".to_vec();
    bytes.push(b'0' + version);
    bytes
}

/// A bundle `author` published: the blob store it was staged from (so the
/// author can read it back) and the message that carries it.
struct Published {
    _dir: tempfile::TempDir,
    blobs: hub_net::FilesystemBlobStore,
    message: RoomOperationId,
}

/// `author` publishes `bytes` as a `.xdc` attachment message in the room.
async fn publish_bundle(
    author: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    bytes: &[u8],
    now_ms: u64,
) -> Published {
    let dir = tempfile::tempdir().expect("create blob directory");
    let blobs = hub_net::FilesystemBlobStore::load(dir.path().join("blobs"))
        .await
        .expect("load blob store");
    let source = dir.path().join("game.xdc");
    std::fs::write(&source, bytes).expect("write bundle");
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
                file_name: ContentFileName::new("game.xdc".to_owned()).unwrap(),
                media_type: hub_core::wire::ContentType::new("application/zip".to_owned()).unwrap(),
            }],
            now_ms,
            None,
        )
        .await
        .expect("stage the bundle");
    let message = author
        .app
        .scoped_rooms()
        .commit_staged_attachments(&author.device, &mut staged, "", &[], None, now_ms + 1)
        .expect("publish the bundle")
        .operation_id;
    Published {
        _dir: dir,
        blobs,
        message,
    }
}

fn pin_request(bytes: &[u8], published: &Published, reset_state: bool) -> ChannelAppPinRequest {
    ChannelAppPinRequest {
        bundle_hash: app_bundle_hash(bytes),
        bundle_message: published.message,
        size: bytes.len() as u64,
        name: "Game".to_owned(),
        icon_hash: None,
        reset_state,
        carry: None,
        replaces: None,
    }
}

fn pin(
    author: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    request: &ChannelAppPinRequest,
    now_ms: u64,
) -> Result<RoomOperationId, ScopedRoomError> {
    author
        .app
        .scoped_rooms()
        .set_channel_app(&author.device, room_id, channel_id, request, now_ms)
}

fn lane(account: &TestAccount, room_id: RoomId, channel_id: RoomChannelId) -> RoomScopeIdBody {
    let membership = current_lane(account, room_id, channel_id, account.account_id());
    authoring::writer_scope(room_id, channel_id, account.account_id(), membership)
}

/// What `to` needs of `from` to see the room's pin and bundle: the channel's
/// governance scope and `from`'s lane.
fn share_room(from: &TestAccount, to: &TestAccount, room_id: RoomId, channel_id: RoomChannelId) {
    import_scope(
        from,
        to,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
    import_scope(from, to, room_id, lane(from, room_id, channel_id));
}

/// `account`'s instance of the room's current pin, synced.
fn room_app(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> hub_store::WebxdcInstance {
    let record = account
        .app
        .scoped_rooms()
        .app_room_instance(&account.device, room_id, channel_id, 9_000)
        .expect("resolve the room's app")
        .expect("the room runs an app");
    account
        .app
        .scoped_rooms()
        .sync_channel_app(&account.device, &record)
        .expect("sync the room's app");
    account
        .app
        .store()
        .webxdc_state()
        .instance(record.account, &record.instance)
        .unwrap()
        .expect("the synced row")
}

fn payloads(account: &TestAccount, record: &hub_store::WebxdcInstance) -> Vec<String> {
    let key = hub_crypto::WebxdcStorageKey::for_device(&account.device);
    account
        .app
        .store()
        .webxdc_state()
        .updates(&key, record.account, &record.instance, 0, 1_000)
        .expect("read the app's updates")
        .into_iter()
        .map(|update| String::from_utf8(update.payload).unwrap())
        .collect()
}

fn write(account: &TestAccount, record: &hub_store::WebxdcInstance, payload: &str, now_ms: u64) {
    account
        .app
        .scoped_rooms()
        .send_channel_app_update(&account.device, record, payload, "", now_ms)
        .expect("write an update");
}

/// Only an `install_app` holder pins, and only in an app room: a plain
/// member is refused before anything is signed, the owner is not, and a
/// text channel takes no pin.
#[tokio::test]
async fn a_pin_needs_install_app_and_an_app_room() {
    let owner = TestAccount::create("s6-auth-owner").await;
    let bob = TestAccount::create("s6-auth-bob").await;
    let (room_id, channel_id) = room_with_members_in(&owner, &[&bob], 1_000, RoomChannelType::APP);
    let bytes = bundle_bytes(1);
    let published = publish_bundle(&bob, room_id, channel_id, &bytes, 2_000).await;
    assert!(!bob.app.scoped_rooms().can_install_app(room_id).unwrap());
    assert!(matches!(
        pin(
            &bob,
            room_id,
            channel_id,
            &pin_request(&bytes, &published, false),
            2_100
        ),
        Err(ScopedRoomError::Rejected(
            ScopedRejectReason::InstallAppPermissionDenied
        ))
    ));
    assert!(owner.app.scoped_rooms().can_install_app(room_id).unwrap());
    pin(
        &owner,
        room_id,
        channel_id,
        &pin_request(&bytes, &published, false),
        2_200,
    )
    .expect("the owner pins");
    let current = owner
        .app
        .scoped_rooms()
        .channel_app_pin(room_id, channel_id)
        .unwrap()
        .expect("a current pin");
    assert_eq!(current.pinned_by, owner.account_id());
    assert_eq!(current.state_epoch, 1);
    assert_eq!(current.bundle_hash, app_bundle_hash(&bytes));

    let (text_room, text_channel) = room_with_members(&owner, &[], 5_000);
    assert!(matches!(
        pin(
            &owner,
            text_room,
            text_channel,
            &pin_request(&bytes, &published, false),
            6_000
        ),
        Err(ScopedRoomError::Rejected(
            ScopedRejectReason::NotAnAppChannel
        ))
    ));
}

/// The pinner's bundle and pin reach a member, who resolves the same
/// instance and bundle file, and shares the room's state
/// both ways through the lanes; the bundle the owner reads back matches its
/// pin.
#[tokio::test]
async fn members_run_the_pinned_app_and_share_its_state() {
    let owner = TestAccount::create("s6-share-owner").await;
    let bob = TestAccount::create("s6-share-bob").await;
    let (room_id, channel_id) = room_with_members_in(&owner, &[&bob], 1_000, RoomChannelType::APP);
    let bytes = bundle_bytes(1);
    let published = publish_bundle(&owner, room_id, channel_id, &bytes, 2_000).await;
    assert!(
        owner
            .app
            .scoped_rooms()
            .app_room_instance(&owner.device, room_id, channel_id, 2_050)
            .unwrap()
            .is_none(),
        "no pin, no app"
    );
    pin(
        &owner,
        room_id,
        channel_id,
        &pin_request(&bytes, &published, false),
        2_100,
    )
    .unwrap();
    let owner_app = room_app(&owner, room_id, channel_id);
    assert_eq!(
        owner
            .app
            .scoped_rooms()
            .channel_app_bundle(&owner.device, &published.blobs, &owner_app)
            .await
            .expect("the pinned bundle"),
        bytes
    );
    write(&owner, &owner_app, r#"{"move":"e4"}"#, 2_200);
    share_room(&owner, &bob, room_id, channel_id);
    let bob_app = room_app(&bob, room_id, channel_id);
    assert_eq!(bob_app.instance, owner_app.instance);
    assert_eq!(bob_app.created_by, owner.account_id());
    assert_eq!(bob_app.bundle, owner_app.bundle);
    write(&bob, &bob_app, r#"{"move":"e5"}"#, 2_300);
    import_scope(&bob, &owner, room_id, lane(&bob, room_id, channel_id));
    let owner_app = room_app(&owner, room_id, channel_id);
    let expected = [r#"{"move":"e4"}"#, r#"{"move":"e5"}"#];
    assert_eq!(payloads(&owner, &owner_app), expected);
    assert_eq!(
        payloads(&bob, &room_app(&bob, room_id, channel_id)),
        expected
    );
}

/// A bundle whose bytes do not match the pin's hash never runs: reading it
/// is refused.
#[tokio::test]
async fn a_bundle_that_does_not_match_its_pin_never_runs() {
    let owner = TestAccount::create("s6-hash-owner").await;
    let (room_id, channel_id) = room_with_members_in(&owner, &[], 1_000, RoomChannelType::APP);
    let bytes = bundle_bytes(1);
    let published = publish_bundle(&owner, room_id, channel_id, &bytes, 2_000).await;
    // The pin names the published message but the hash of other bytes: the hash refuses it.
    let mut forged = pin_request(&bytes, &published, false);
    forged.bundle_hash = app_bundle_hash(&bundle_bytes(2));
    pin(&owner, room_id, channel_id, &forged, 2_100).unwrap();
    let record = room_app(&owner, room_id, channel_id);
    assert!(matches!(
        owner
            .app
            .scoped_rooms()
            .channel_app_bundle(&owner.device, &published.blobs, &record)
            .await,
        Err(ScopedRoomError::AppBundleMismatch)
    ));
}

/// A new pin with the same state epoch (a version upgrade) keeps the room's
/// state and runs the new bundle; a pin that starts a new epoch resets it,
/// and the old epoch's row goes.
#[tokio::test]
async fn an_upgrade_keeps_state_and_a_new_epoch_resets_it() {
    let owner = TestAccount::create("s6-epoch-owner").await;
    let bob = TestAccount::create("s6-epoch-bob").await;
    let (room_id, channel_id) = room_with_members_in(&owner, &[&bob], 1_000, RoomChannelType::APP);
    let first = bundle_bytes(1);
    let v1_bundle = publish_bundle(&owner, room_id, channel_id, &first, 2_000).await;
    pin(
        &owner,
        room_id,
        channel_id,
        &pin_request(&first, &v1_bundle, false),
        2_100,
    )
    .unwrap();
    let v1 = room_app(&owner, room_id, channel_id);
    write(&owner, &v1, r#"{"score":1}"#, 2_200);

    let mut second = bundle_bytes(2);
    second.extend_from_slice(b" grown");
    let v2_bundle = publish_bundle(&owner, room_id, channel_id, &second, 3_000).await;
    pin(
        &owner,
        room_id,
        channel_id,
        &pin_request(&second, &v2_bundle, false),
        3_100,
    )
    .unwrap();
    share_room(&owner, &bob, room_id, channel_id);
    for account in [&owner, &bob] {
        let upgraded = room_app(account, room_id, channel_id);
        assert_eq!(
            upgraded.instance, v1.instance,
            "the same epoch, the same app"
        );
        assert_ne!(
            upgraded.bundle, v1.bundle,
            "the upgrade runs the new bundle"
        );
        assert_eq!(payloads(account, &upgraded), [r#"{"score":1}"#]);
    }
    let upgraded = room_app(&owner, room_id, channel_id);
    assert_eq!(
        owner
            .app
            .scoped_rooms()
            .channel_app_bundle(&owner.device, &v2_bundle.blobs, &upgraded)
            .await
            .unwrap(),
        second
    );

    pin(
        &owner,
        room_id,
        channel_id,
        &pin_request(&second, &v2_bundle, true),
        4_000,
    )
    .unwrap();
    share_room(&owner, &bob, room_id, channel_id);
    for account in [&owner, &bob] {
        let reset = room_app(account, room_id, channel_id);
        assert_ne!(reset.instance, v1.instance);
        assert!(
            payloads(account, &reset).is_empty(),
            "a new epoch starts empty"
        );
        assert!(
            account
                .app
                .store()
                .webxdc_state()
                .instance(account.account_id(), &v1.instance)
                .unwrap()
                .is_none(),
            "the old epoch's row is gone"
        );
    }
    // An update the old epoch's row still names is not applied any more.
    assert!(matches!(
        owner
            .app
            .scoped_rooms()
            .sync_channel_app(&owner.device, &v1),
        Err(ScopedRoomError::AppInstanceNotFound)
    ));
}

/// A member who catches up only after the room was used resolves the pinned
/// bundle's message and every update of the epoch on first open.
#[tokio::test]
async fn a_late_member_gets_the_bundle_and_the_state() {
    let owner = TestAccount::create("s6-late-owner").await;
    let carol = TestAccount::create("s6-late-carol").await;
    let (room_id, channel_id) =
        room_with_members_in(&owner, &[&carol], 1_000, RoomChannelType::APP);
    let bytes = bundle_bytes(1);
    let published = publish_bundle(&owner, room_id, channel_id, &bytes, 2_000).await;
    pin(
        &owner,
        room_id,
        channel_id,
        &pin_request(&bytes, &published, false),
        2_100,
    )
    .unwrap();
    let owner_app = room_app(&owner, room_id, channel_id);
    for (n, now_ms) in [2_200_u64, 2_300, 2_400].into_iter().enumerate() {
        write(&owner, &owner_app, &format!(r#"{{"n":{n}}}"#), now_ms);
    }
    share_room(&owner, &carol, room_id, channel_id);
    let carol_app = room_app(&carol, room_id, channel_id);
    assert_eq!(carol_app.bundle, owner_app.bundle);
    assert_eq!(
        payloads(&carol, &carol_app),
        [r#"{"n":0}"#, r#"{"n":1}"#, r#"{"n":2}"#]
    );
}

/// A kicked member's update written after the kick has no effect; what it
/// wrote before stays.
#[tokio::test]
async fn a_kicked_members_later_writes_stop() {
    let owner = TestAccount::create("s6-kick-owner").await;
    let bob = TestAccount::create("s6-kick-bob").await;
    let (room_id, channel_id) = room_with_members_in(&owner, &[&bob], 1_000, RoomChannelType::APP);
    let bytes = bundle_bytes(1);
    let published = publish_bundle(&owner, room_id, channel_id, &bytes, 2_000).await;
    pin(
        &owner,
        room_id,
        channel_id,
        &pin_request(&bytes, &published, false),
        2_100,
    )
    .unwrap();
    share_room(&owner, &bob, room_id, channel_id);
    let bob_app = room_app(&bob, room_id, channel_id);
    write(&bob, &bob_app, r#"{"vote":1}"#, 2_200);
    let bob_lane = lane(&bob, room_id, channel_id);
    import_scope(&bob, &owner, room_id, bob_lane);
    owner
        .app
        .scoped_rooms()
        .kick_member(&owner.device, room_id, bob.account_id(), 3_000)
        .expect("kick bob");
    write(&bob, &bob_app, r#"{"vote":2}"#, 400_000);
    import_scope(&bob, &owner, room_id, bob_lane);
    let owner_app = room_app(&owner, room_id, channel_id);
    assert_eq!(payloads(&owner, &owner_app), [r#"{"vote":1}"#]);
}

/// Each update a reader delivers carries its author's verified address, never one the
/// update claims.
#[tokio::test]
async fn a_reader_delivers_the_verified_sender() {
    let owner = TestAccount::create("s6-sender-owner").await;
    let bob = TestAccount::create("s6-sender-bob").await;
    let (room_id, channel_id) = room_with_members_in(&owner, &[&bob], 1_000, RoomChannelType::APP);
    let bytes = bundle_bytes(1);
    let published = publish_bundle(&owner, room_id, channel_id, &bytes, 2_000).await;
    pin(
        &owner,
        room_id,
        channel_id,
        &pin_request(&bytes, &published, false),
        2_100,
    )
    .unwrap();
    share_room(&owner, &bob, room_id, channel_id);
    let bob_app = room_app(&bob, room_id, channel_id);
    write(
        &bob,
        &bob_app,
        r#"{"points":5,"yappers":{"sender":"owner"}}"#,
        2_200,
    );
    import_scope(&bob, &owner, room_id, lane(&bob, room_id, channel_id));
    let owner_app = room_app(&owner, room_id, channel_id);
    let key = hub_crypto::WebxdcStorageKey::for_device(&owner.device);
    let delivered = owner
        .app
        .webxdc()
        .updates(&key, &owner_app, 0, 100)
        .unwrap();
    assert_eq!(delivered.len(), 1);
    assert!(!delivered[0].carry);
    let address = hub_crypto::WebxdcAddressKey::for_instance_salt(&owner_app.salt);
    assert_eq!(
        delivered[0].sender.addr,
        address.account_addr(bob.account_id())
    );
}

/// Decision 2026-11-26: a block only hides. In an app room where the owner blocks bob,
/// bob's updates apply on every member's device in either arrival order, so the owner, bob and
/// carol hold the same rows, before and after the unblock.
#[tokio::test]
async fn a_blocked_members_updates_keep_one_state_in_an_app_room() {
    for bob_first in [true, false] {
        let owner = TestAccount::create("yb-room-owner").await;
        let bob = TestAccount::create("yb-room-bob").await;
        let carol = TestAccount::create("yb-room-carol").await;
        let (room_id, channel_id) =
            room_with_members_in(&owner, &[&bob, &carol], 1_000, RoomChannelType::APP);
        let bytes = bundle_bytes(1);
        let published = publish_bundle(&owner, room_id, channel_id, &bytes, 2_000).await;
        pin(
            &owner,
            room_id,
            channel_id,
            &pin_request(&bytes, &published, false),
            2_100,
        )
        .unwrap();
        share_room(&owner, &bob, room_id, channel_id);
        share_room(&owner, &carol, room_id, channel_id);
        crate::scoped_room::blocks::set_blocked_for_test(&owner.app, &[bob.account_id()]);
        let owner_app = room_app(&owner, room_id, channel_id);
        let bob_app = room_app(&bob, room_id, channel_id);
        let carol_app = room_app(&carol, room_id, channel_id);
        write(&bob, &bob_app, r#"{"move":1}"#, 2_200);
        write(&carol, &carol_app, r#"{"move":2}"#, 2_300);
        write(&bob, &bob_app, r#"{"move":3}"#, 2_400);
        write(&owner, &owner_app, r#"{"move":4}"#, 2_500);
        // The owner gets the others' lanes in this pass's order, with a sync between.
        let order = if bob_first {
            [&bob, &carol]
        } else {
            [&carol, &bob]
        };
        for author in order {
            import_scope(author, &owner, room_id, lane(author, room_id, channel_id));
            room_app(&owner, room_id, channel_id);
        }
        for (from, to) in [
            (&owner, &bob),
            (&carol, &bob),
            (&owner, &carol),
            (&bob, &carol),
        ] {
            import_scope(from, to, room_id, lane(from, room_id, channel_id));
        }
        let rows = |account: &TestAccount| {
            let mut rows = held_updates(account, &room_app(account, room_id, channel_id));
            rows.sort();
            rows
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
        crate::scoped_room::blocks::set_blocked_for_test(&owner.app, &[]);
        write(&bob, &bob_app, r#"{"move":5}"#, 2_600);
        for to in [&owner, &carol] {
            import_scope(&bob, to, room_id, lane(&bob, room_id, channel_id));
        }
        let held = rows(&owner);
        assert_eq!(held.len(), 5, "{held:?}");
        assert_eq!(held, rows(&bob));
        assert_eq!(held, rows(&carol));
    }
}

/// Decision 2026-11-26: a blocked author's update applies but raises no summary line on
/// the card; the line comes back on the unblock.
#[tokio::test]
async fn a_blocked_authors_update_applies_but_shows_no_summary() {
    let owner = TestAccount::create("yb-addrs-owner").await;
    let bob = TestAccount::create("yb-addrs-bob").await;
    let (room_id, channel_id) = room_with_members_in(&owner, &[&bob], 1_000, RoomChannelType::APP);
    let bytes = bundle_bytes(1);
    let published = publish_bundle(&owner, room_id, channel_id, &bytes, 2_000).await;
    pin(
        &owner,
        room_id,
        channel_id,
        &pin_request(&bytes, &published, false),
        2_100,
    )
    .unwrap();
    share_room(&owner, &bob, room_id, channel_id);
    let bob_app = room_app(&bob, room_id, channel_id);
    bob.app
        .scoped_rooms()
        .send_channel_app_update(&bob.device, &bob_app, r#"{"move":1}"#, "bob moved", 2_200)
        .expect("write an update");
    import_scope(&bob, &owner, room_id, lane(&bob, room_id, channel_id));
    crate::scoped_room::blocks::set_blocked_for_test(&owner.app, &[bob.account_id()]);
    let owner_app = room_app(&owner, room_id, channel_id);
    assert_eq!(
        payloads(&owner, &owner_app),
        [r#"{"move":1}"#],
        "the app's state is not filtered"
    );
    let key = hub_crypto::WebxdcStorageKey::for_device(&owner.device);
    assert_eq!(
        owner.app.webxdc().latest_summary(&key, &owner_app).unwrap(),
        None,
        "no notice from a blocked author"
    );
    let bob_key = hub_crypto::WebxdcStorageKey::for_device(&bob.device);
    assert_eq!(
        bob.app
            .webxdc()
            .latest_summary(&bob_key, &room_app(&bob, room_id, channel_id))
            .unwrap(),
        Some("bob moved".to_owned())
    );
    crate::scoped_room::blocks::set_blocked_for_test(&owner.app, &[]);
    assert_eq!(
        owner.app.webxdc().latest_summary(&key, &owner_app).unwrap(),
        Some("bob moved".to_owned())
    );
}

/// The room's held updates on `account`: (author, sequence, carry, payload), in serial order.
fn held_updates(
    account: &TestAccount,
    record: &hub_store::WebxdcInstance,
) -> Vec<(AccountId, u64, bool, Vec<u8>)> {
    account
        .app
        .store()
        .webxdc_state()
        .updates(
            &hub_crypto::WebxdcStorageKey::for_device(&account.device),
            record.account,
            &record.instance,
            0,
            1_000,
        )
        .unwrap()
        .into_iter()
        .map(|update| {
            (
                update.author_account,
                update.author_serial,
                update.carry,
                update.payload,
            )
        })
        .collect()
}

/// The owner publishes `state` in the room and pins the same bundle in the next epoch with a
/// carry naming it (what the desktop's compaction does).
async fn compact(
    owner: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    (bytes, bundle): (&[u8], &Published),
    state: &[u8],
    now_ms: u64,
) -> Published {
    let carried = publish_bundle(owner, room_id, channel_id, state, now_ms).await;
    let mut request = pin_request(bytes, bundle, false);
    request.carry = Some(hub_core::webxdc_records::AppCarry {
        message: carried.message,
        hash: *blake3::hash(state).as_bytes(),
        size: state.len() as u64,
    });
    pin(owner, room_id, channel_id, &request, now_ms + 10).expect("the compaction pin");
    carried
}

/// `account`'s instance of the current pin, its carried state loaded and synced.
async fn carried_app(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    carried: &Published,
) -> hub_store::WebxdcInstance {
    let scoped = account.app.scoped_rooms();
    let record = scoped
        .app_room_instance(&account.device, room_id, channel_id, 9_000)
        .unwrap()
        .expect("the room runs an app");
    assert!(record.mode.waiting_for_state(), "nothing before the carry");
    assert!(
        scoped
            .sync_channel_app(&account.device, &record)
            .unwrap()
            .waiting_for_state
    );
    // Rank 61: the files a host fetches before the load reads them (the load reads only
    // local blobs).
    match scoped
        .channel_app_carry_files(&account.device, &record)
        .unwrap()
    {
        crate::ChannelAppCarryFiles::Files {
            room_id: room,
            channel_id: channel,
            message,
            files,
        } => {
            assert_eq!(
                (room, channel, message),
                (room_id, channel_id, carried.message)
            );
            assert_eq!(files.len(), 1, "the carry message holds its one state file");
        }
        other => panic!("the pending carry names no file: {other:?}"),
    }
    assert!(
        scoped
            .load_channel_app_carry(&account.device, &carried.blobs, &record, 9_100)
            .await
            .expect("the carried state loads")
    );
    assert_eq!(
        scoped
            .channel_app_carry_files(&account.device, &record)
            .unwrap(),
        crate::ChannelAppCarryFiles::Ready
    );
    scoped.sync_channel_app(&account.device, &record).unwrap();
    record
}

/// Compaction (review 6.1 C): a carry pin starts every member's new epoch from the same bytes,
/// authored as the pin's author with sequence 0, before anything else.
#[tokio::test]
async fn a_carry_pin_starts_every_member_from_the_same_state() {
    let owner = TestAccount::create("yd-carry-owner").await;
    let bob = TestAccount::create("yd-carry-bob").await;
    let (room_id, channel_id) = room_with_members_in(&owner, &[&bob], 1_000, RoomChannelType::APP);
    let bytes = bundle_bytes(1);
    let bundle = publish_bundle(&owner, room_id, channel_id, &bytes, 2_000).await;
    pin(
        &owner,
        room_id,
        channel_id,
        &pin_request(&bytes, &bundle, false),
        2_100,
    )
    .unwrap();
    let owner_app = room_app(&owner, room_id, channel_id);
    write(&owner, &owner_app, r#"{"n":1}"#, 2_200);
    let state = br#"{"board":[1,2,3]}"#;
    let carried = compact(&owner, room_id, channel_id, (&bytes, &bundle), state, 2_300).await;
    share_room(&owner, &bob, room_id, channel_id);
    let mut held = Vec::new();
    for account in [&owner, &bob] {
        let record = carried_app(account, room_id, channel_id, &carried).await;
        held.push(held_updates(account, &record));
    }
    assert_eq!(held[0], held[1]);
    assert_eq!(held[0], vec![(owner.account_id(), 0, true, state.to_vec())]);
}

/// A member who opens the room for the first time after a compaction and a later upgrade starts
/// from the same carried state as one who was there, by the same author.
#[tokio::test]
async fn a_first_open_after_an_upgrade_starts_from_the_epochs_carried_state() {
    let owner = TestAccount::create("yd-upcarry-owner").await;
    let bob = TestAccount::create("yd-upcarry-bob").await;
    let carol = TestAccount::create("yd-upcarry-carol").await;
    let (room_id, channel_id) =
        room_with_members_in(&owner, &[&bob, &carol], 1_000, RoomChannelType::APP);
    let bytes = bundle_bytes(1);
    let bundle = publish_bundle(&owner, room_id, channel_id, &bytes, 2_000).await;
    pin(
        &owner,
        room_id,
        channel_id,
        &pin_request(&bytes, &bundle, false),
        2_100,
    )
    .unwrap();
    let state = br#"{"board":[1,2,3]}"#;
    let carried = compact(&owner, room_id, channel_id, (&bytes, &bundle), state, 2_300).await;
    share_room(&owner, &bob, room_id, channel_id);
    let bob_app = carried_app(&bob, room_id, channel_id, &carried).await;
    let second = bundle_bytes(2);
    let upgrade = publish_bundle(&owner, room_id, channel_id, &second, 3_000).await;
    pin(
        &owner,
        room_id,
        channel_id,
        &pin_request(&second, &upgrade, false),
        3_100,
    )
    .unwrap();
    write(&bob, &bob_app, r#"{"after":1}"#, 3_200);
    share_room(&bob, &owner, room_id, channel_id);
    share_room(&owner, &bob, room_id, channel_id);
    share_room(&owner, &carol, room_id, channel_id);
    // Bob's update is here before the carried state, and waits for it.
    import_scope(&bob, &carol, room_id, lane(&bob, room_id, channel_id));

    let carol_app = carried_app(&carol, room_id, channel_id, &carried).await;
    let bob_app = room_app(&bob, room_id, channel_id);
    assert_eq!(carol_app.instance, bob_app.instance);
    assert_eq!(carol_app.bundle_hash, app_bundle_hash(&second));
    bob.app
        .scoped_rooms()
        .sync_channel_app(&bob.device, &bob_app)
        .unwrap();
    assert_eq!(
        held_updates(&carol, &carol_app),
        held_updates(&bob, &bob_app)
    );
    assert_eq!(
        held_updates(&carol, &carol_app)[0],
        (owner.account_id(), 0, true, state.to_vec())
    );
}

/// Compaction: an update signed in the old epoch, even after the state was exported, has no
/// effect in the new one; a write in the new epoch reaches every member after the carry.
#[tokio::test]
async fn an_update_signed_in_the_old_epoch_has_no_effect_after_a_carry() {
    let owner = TestAccount::create("yd-oldepoch-owner").await;
    let bob = TestAccount::create("yd-oldepoch-bob").await;
    let (room_id, channel_id) = room_with_members_in(&owner, &[&bob], 1_000, RoomChannelType::APP);
    let bytes = bundle_bytes(1);
    let bundle = publish_bundle(&owner, room_id, channel_id, &bytes, 2_000).await;
    pin(
        &owner,
        room_id,
        channel_id,
        &pin_request(&bytes, &bundle, false),
        2_100,
    )
    .unwrap();
    share_room(&owner, &bob, room_id, channel_id);
    let bob_old = room_app(&bob, room_id, channel_id);
    let state = br#"{"board":[]}"#;
    let carried = compact(&owner, room_id, channel_id, (&bytes, &bundle), state, 2_300).await;
    // Bob, not yet holding the new pin, writes into the old epoch.
    write(&bob, &bob_old, r#"{"late":true}"#, 2_400);
    share_room(&bob, &owner, room_id, channel_id);
    share_room(&owner, &bob, room_id, channel_id);
    let owner_app = carried_app(&owner, room_id, channel_id, &carried).await;
    let bob_app = carried_app(&bob, room_id, channel_id, &carried).await;
    write(&bob, &bob_app, r#"{"after":true}"#, 2_500);
    share_room(&bob, &owner, room_id, channel_id);
    owner
        .app
        .scoped_rooms()
        .sync_channel_app(&owner.device, &owner_app)
        .unwrap();
    let held = held_updates(&owner, &owner_app);
    assert_eq!(
        held.len(),
        2,
        "the carry and the new epoch's write: {held:?}"
    );
    assert!(held[0].2);
    assert_eq!(held[1].3, br#"{"after":true}"#.to_vec());
}

/// Fills one stand-in author device's share of `record`'s materialized store on `account`.
fn fill_to_quota(account: &TestAccount, record: &hub_store::WebxdcInstance) {
    let key = hub_crypto::WebxdcStorageKey::for_device(&account.device);
    let mut serial = 0_u64;
    // Large rows first, then small ones, until not even a small row fits.
    for filler in [format!("\"{}\"", "x".repeat(15_000)), "1".to_owned()] {
        fill_with(account, record, &key, &filler, &mut serial);
    }
}

fn fill_with(
    account: &TestAccount,
    record: &hub_store::WebxdcInstance,
    key: &hub_crypto::WebxdcStorageKey,
    filler: &str,
    serial: &mut u64,
) {
    loop {
        let batch: Vec<_> = (0..256)
            .map(|_| {
                *serial += 1;
                let body = hub_core::webxdc::DirectMessageAppUpdate::encode(
                    record.instance,
                    *serial,
                    filler.as_bytes(),
                    "",
                    Vec::new(),
                    0,
                )
                .unwrap();
                hub_store::WebxdcLaneUpdate {
                    author_account: account.account_id(),
                    author_device: hub_core::ids::DeviceId::from_bytes([0x77; 32]),
                    update: hub_core::codec::decode_canonical_body(&body).unwrap(),
                    signed_at_ms: 2_150,
                }
            })
            .collect();
        let outcomes = account
            .app
            .store()
            .webxdc_state()
            .apply_lane_updates(key, record.account, &record.instance, &batch)
            .unwrap();
        if outcomes.contains(&hub_store::WebxdcUpdateOutcome::Full) {
            return;
        }
    }
}

/// Hostile audit YI-2: one author device past its share fills the app for nobody else --
/// another member's update still applies; a compaction then gives the room a new epoch, where
/// writes apply after the carry.
#[tokio::test]
async fn a_full_share_never_blocks_another_member_and_writes_apply_after_a_carry() {
    let owner = TestAccount::create("yd-full-owner").await;
    let bob = TestAccount::create("yd-full-bob").await;
    let (room_id, channel_id) = room_with_members_in(&owner, &[&bob], 1_000, RoomChannelType::APP);
    let bytes = bundle_bytes(1);
    let bundle = publish_bundle(&owner, room_id, channel_id, &bytes, 2_000).await;
    pin(
        &owner,
        room_id,
        channel_id,
        &pin_request(&bytes, &bundle, false),
        2_100,
    )
    .unwrap();
    share_room(&owner, &bob, room_id, channel_id);
    let owner_app = room_app(&owner, room_id, channel_id);
    let bob_app = room_app(&bob, room_id, channel_id);
    fill_to_quota(&owner, &owner_app);
    write(&bob, &bob_app, r#"{"queued":true}"#, 2_200);
    share_room(&bob, &owner, room_id, channel_id);
    let sync = owner
        .app
        .scoped_rooms()
        .sync_channel_app(&owner.device, &owner_app)
        .unwrap();
    assert!(
        !sync.full,
        "another device's full share fills nothing for Bob"
    );
    assert_eq!((sync.applied, sync.refused), (1, 0));
    let state = br#"{"compacted":true}"#;
    let carried = compact(&owner, room_id, channel_id, (&bytes, &bundle), state, 2_300).await;
    share_room(&owner, &bob, room_id, channel_id);
    let owner_new = carried_app(&owner, room_id, channel_id, &carried).await;
    let bob_new = carried_app(&bob, room_id, channel_id, &carried).await;
    write(&bob, &bob_new, r#"{"after":true}"#, 2_400);
    share_room(&bob, &owner, room_id, channel_id);
    let sync = owner
        .app
        .scoped_rooms()
        .sync_channel_app(&owner.device, &owner_new)
        .unwrap();
    assert_eq!(sync.applied, 1);
    assert!(!sync.full);
    assert_eq!(held_updates(&owner, &owner_new).len(), 2);
}

/// Fills `author_device` of `author_account`'s share of `record` on `account` with stand-in
/// rows, serials from 1; returns the serial that was first refused.
fn fill_share_as(
    account: &TestAccount,
    record: &hub_store::WebxdcInstance,
    author_account: AccountId,
    author_device: hub_core::ids::DeviceId,
) -> u64 {
    let key = hub_crypto::WebxdcStorageKey::for_device(&account.device);
    let filler = format!("\"{}\"", "x".repeat(15_000));
    let mut serial = 0_u64;
    loop {
        serial += 1;
        let body = hub_core::webxdc::DirectMessageAppUpdate::encode(
            record.instance,
            serial,
            filler.as_bytes(),
            "",
            Vec::new(),
            0,
        )
        .unwrap();
        let outcomes = account
            .app
            .store()
            .webxdc_state()
            .apply_lane_updates(
                &key,
                record.account,
                &record.instance,
                &[hub_store::WebxdcLaneUpdate {
                    author_account,
                    author_device,
                    update: hub_core::codec::decode_canonical_body(&body).unwrap(),
                    signed_at_ms: 2_150,
                }],
            )
            .unwrap();
        if outcomes == [hub_store::WebxdcUpdateOutcome::Full] {
            return serial;
        }
    }
}

/// YI-2: an update past its author device's share is final for the instance, so it leaves
/// the queue (counted as full, not refused) instead of being judged again on every pass.
#[tokio::test]
async fn an_update_past_its_share_leaves_the_queue() {
    let owner = TestAccount::create("yi2-dequeue-owner").await;
    let bob = TestAccount::create("yi2-dequeue-bob").await;
    let (room_id, channel_id) = room_with_members_in(&owner, &[&bob], 1_000, RoomChannelType::APP);
    let bytes = bundle_bytes(1);
    let bundle = publish_bundle(&owner, room_id, channel_id, &bytes, 2_000).await;
    pin(
        &owner,
        room_id,
        channel_id,
        &pin_request(&bytes, &bundle, false),
        2_100,
    )
    .unwrap();
    share_room(&owner, &bob, room_id, channel_id);
    let owner_app = room_app(&owner, room_id, channel_id);
    let bob_app = room_app(&bob, room_id, channel_id);
    // Bob's device already filled its share on the owner's device, at serials below the one
    // its next real update takes.
    let edge = fill_share_as(&owner, &owner_app, bob.account_id(), bob.device.device_id());
    for _ in 0..edge {
        bob.app
            .store()
            .webxdc_state()
            .take_lane_sequence(
                bob_app.account,
                &bob_app.instance,
                bob.device.device_id(),
                None,
            )
            .unwrap();
    }
    write(&bob, &bob_app, r#"{"past":true}"#, 2_200);
    share_room(&bob, &owner, room_id, channel_id);
    let sync = owner
        .app
        .scoped_rooms()
        .sync_channel_app(&owner.device, &owner_app)
        .unwrap();
    assert!(sync.full);
    assert_eq!((sync.applied, sync.refused), (0, 0));
    let hub_store::WebxdcPlace::AppRoom { lane_id, .. } = owner_app.place else {
        unreachable!("an app room's instance");
    };
    assert!(
        crate::scoped_room::index::queued_app_updates(owner.app.store(), lane_id, None, usize::MAX)
            .unwrap()
            .is_empty(),
        "the update past the share left the queue"
    );
}

/// YI-2 moderation: a Space member purge removes the purged author's app updates signed within
/// its window, and a re-delivery of them is refused; the author's newer update is admitted;
/// the owner's void of the purge brings the removed updates back.
#[tokio::test]
async fn a_member_purge_removes_its_app_updates_until_the_owner_voids_it() {
    let owner = TestAccount::create("yi2-purge-owner").await;
    let bob = TestAccount::create("yi2-purge-bob").await;
    let (room_id, channel_id) = room_with_members_in(&owner, &[&bob], 1_000, RoomChannelType::APP);
    let bytes = bundle_bytes(1);
    let bundle = publish_bundle(&owner, room_id, channel_id, &bytes, 2_000).await;
    pin(
        &owner,
        room_id,
        channel_id,
        &pin_request(&bytes, &bundle, false),
        2_100,
    )
    .unwrap();
    share_room(&owner, &bob, room_id, channel_id);
    let owner_app = room_app(&owner, room_id, channel_id);
    let bob_app = room_app(&bob, room_id, channel_id);
    write(&bob, &bob_app, r#"{"one":1}"#, 2_200);
    write(&bob, &bob_app, r#"{"two":2}"#, 2_210);
    share_room(&bob, &owner, room_id, channel_id);
    // Honest devices keep a purge's content for the grace, so a void restores it from what
    // is held (GV-1); the test build's grace is 0 unless set.
    crate::scoped_room::purge::DELETION_GRACE_LIMIT
        .with(|grace| grace.set(crate::scoped_room::purge::DELETION_GRACE_MS));
    let rooms = owner.app.scoped_rooms();
    let sync = rooms.sync_channel_app(&owner.device, &owner_app).unwrap();
    assert_eq!(sync.applied, 2);
    let bobs = |held: Vec<(AccountId, u64, bool, Vec<u8>)>| {
        held.into_iter()
            .filter(|update| update.0 == bob.account_id())
            .count()
    };
    assert_eq!(bobs(held_updates(&owner, &owner_app)), 2);

    let purge = rooms
        .purge_member_messages(
            &owner.device,
            room_id,
            bob.account_id(),
            crate::scoped_room::ScopedPurgeWindow::LastWeek,
            2_300,
        )
        .expect("purge bob");
    rooms.sync_channel_app(&owner.device, &owner_app).unwrap();
    assert_eq!(
        bobs(held_updates(&owner, &owner_app)),
        0,
        "the purge removes them"
    );
    // Delivered again (a rescan queues the whole log): refused, not re-admitted.
    let again = rooms
        .rebuild_channel_app(&owner.device, &owner_app)
        .unwrap();
    assert_eq!(again.applied, 0);
    assert_eq!(
        bobs(held_updates(&owner, &owner_app)),
        0,
        "a re-delivery stays out"
    );

    write(&bob, &bob_app, r#"{"three":3}"#, 2_400);
    share_room(&bob, &owner, room_id, channel_id);
    let sync = rooms.sync_channel_app(&owner.device, &owner_app).unwrap();
    assert_eq!(
        sync.applied, 1,
        "an update signed after the purge is admitted"
    );
    assert_eq!(bobs(held_updates(&owner, &owner_app)), 1);

    rooms
        .void_loss(&owner.device, room_id, purge, 2_500)
        .expect("the owner voids the purge");
    // The void settles the permission index before the log can be read again.
    crate::scoped_room::test_support::finish_deferred_index(&owner.app, room_id);
    rooms.sync_channel_app(&owner.device, &owner_app).unwrap();
    assert_eq!(
        bobs(held_updates(&owner, &owner_app)),
        3,
        "the void brings the purged updates back"
    );
    crate::scoped_room::purge::DELETION_GRACE_LIMIT.with(|grace| grace.set(0));
}

/// YI-2 (review): a void restores the purged member's app updates even after the purge's
/// deletion ran (no grace): the deletion reclaims the member's covered messages
/// (`Reclaim::Moderated`), never the app-update objects the instance's log replays.
#[tokio::test]
async fn a_void_after_the_purge_deletion_ran_restores_the_app_updates() {
    let owner = TestAccount::create("yi2-void-owner").await;
    let bob = TestAccount::create("yi2-void-bob").await;
    let (room_id, channel_id) = room_with_members_in(&owner, &[&bob], 1_000, RoomChannelType::APP);
    let bytes = bundle_bytes(1);
    let bundle = publish_bundle(&owner, room_id, channel_id, &bytes, 2_000).await;
    pin(
        &owner,
        room_id,
        channel_id,
        &pin_request(&bytes, &bundle, false),
        2_100,
    )
    .unwrap();
    share_room(&owner, &bob, room_id, channel_id);
    let owner_app = room_app(&owner, room_id, channel_id);
    let bob_app = room_app(&bob, room_id, channel_id);
    write(&bob, &bob_app, r#"{"one":1}"#, 2_200);
    write(&bob, &bob_app, r#"{"two":2}"#, 2_210);
    share_room(&bob, &owner, room_id, channel_id);
    let rooms = owner.app.scoped_rooms();
    assert_eq!(
        rooms
            .sync_channel_app(&owner.device, &owner_app)
            .unwrap()
            .applied,
        2
    );
    let bobs = |held: Vec<(AccountId, u64, bool, Vec<u8>)>| {
        held.into_iter()
            .filter(|update| update.0 == bob.account_id())
            .count()
    };
    // The test build's deletion grace is 0: the deletion runs at once.
    let purge = rooms
        .purge_member_messages(
            &owner.device,
            room_id,
            bob.account_id(),
            crate::scoped_room::ScopedPurgeWindow::LastWeek,
            2_300,
        )
        .expect("purge bob");
    crate::scoped_room::purge::continue_moderation_deletion(&owner.app, room_id);
    rooms.sync_channel_app(&owner.device, &owner_app).unwrap();
    assert_eq!(
        bobs(held_updates(&owner, &owner_app)),
        0,
        "the purge removes them"
    );
    rooms
        .void_loss(&owner.device, room_id, purge, 2_500)
        .expect("the owner voids the purge");
    crate::scoped_room::test_support::finish_deferred_index(&owner.app, room_id);
    rooms.sync_channel_app(&owner.device, &owner_app).unwrap();
    assert_eq!(
        bobs(held_updates(&owner, &owner_app)),
        2,
        "the void brings the purged updates back after the deletion"
    );
}

/// Imports `from`'s lane in the room's channel into `to`, with its channel objects, and
/// returns what `to` admitted and refused (nothing is required of it).
fn import_lane_report(
    from: &TestAccount,
    to: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> ScopedAdmissionReport {
    let operations =
        authoring::fetch_scope_operations(from.app.store(), lane(from, room_id, channel_id))
            .expect("read the lane");
    let mut objects = Vec::new();
    for operation in &operations {
        if operation.unsigned.id_body.operation_kind != RoomOperationKind::MESSAGE {
            continue;
        }
        let publication =
            hub_core::channel_publication::decode_scoped_channel_publication(operation)
                .expect("decode publication");
        let object_id = hub_core::channel_object::derive_channel_object_commitment_digest(
            &publication.commitment,
        )
        .expect("derive channel object id");
        if let Some(object) = from
            .app
            .store()
            .room_scoped_object(object_id)
            .expect("read channel object")
        {
            objects.push(object);
        }
    }
    to.app
        .scoped_rooms()
        .import_operations(room_id, operations, objects)
        .expect("import the lane")
}

/// YI-2 (review): an app update dated past this device's clock plus the allowed skew is
/// held without its object until its time (`ContentStanding::NotDue`),
/// so it never takes effect early nor stands through a purge made before its time. Delivered
/// again once due, it takes effect as an update made after the purge.
#[tokio::test]
async fn an_app_update_dated_ahead_never_takes_effect_before_its_time() {
    const CLOCK_MS: u64 = 10_000;
    let owner = TestAccount::create("yi2-ahead-owner").await;
    let bob = TestAccount::create("yi2-ahead-bob").await;
    let (room_id, channel_id) = room_with_members_in(&owner, &[&bob], 1_000, RoomChannelType::APP);
    let bytes = bundle_bytes(1);
    let bundle = publish_bundle(&owner, room_id, channel_id, &bytes, 2_000).await;
    pin(
        &owner,
        room_id,
        channel_id,
        &pin_request(&bytes, &bundle, false),
        2_100,
    )
    .unwrap();
    share_room(&owner, &bob, room_id, channel_id);
    let owner_app = room_app(&owner, room_id, channel_id);
    let bob_app = room_app(&bob, room_id, channel_id);
    let ahead = CLOCK_MS + hub_core::limits::ALLOWED_CLOCK_SKEW_MS + 1_000;
    write(&bob, &bob_app, r#"{"now":1}"#, 2_200);
    write(&bob, &bob_app, r#"{"ahead":1}"#, ahead);
    crate::scoped_room::governance::set_admission_clock(&owner.app, CLOCK_MS);
    crate::scoped_room::governance::reload(&owner.app, room_id);
    import_scope(
        &bob,
        &owner,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
    let report = import_lane_report(&bob, &owner, room_id, channel_id);
    assert!(report.rejected.is_empty(), "{report:?}");
    let rooms = owner.app.scoped_rooms();
    let bobs = |held: Vec<(AccountId, u64, bool, Vec<u8>)>| {
        held.into_iter()
            .filter(|update| update.0 == bob.account_id())
            .count()
    };
    assert_eq!(
        rooms
            .sync_channel_app(&owner.device, &owner_app)
            .unwrap()
            .applied,
        1
    );
    rooms
        .purge_member_messages(
            &owner.device,
            room_id,
            bob.account_id(),
            crate::scoped_room::ScopedPurgeWindow::LastWeek,
            2_300,
        )
        .expect("purge bob");
    rooms.sync_channel_app(&owner.device, &owner_app).unwrap();
    assert_eq!(
        bobs(held_updates(&owner, &owner_app)),
        0,
        "nothing of bob's stands through the purge, the update dated ahead included"
    );
    crate::scoped_room::governance::set_admission_clock(&owner.app, ahead);
    crate::scoped_room::governance::reload(&owner.app, room_id);
    let report = import_lane_report(&bob, &owner, room_id, channel_id);
    assert!(report.rejected.is_empty(), "{report:?}");
    crate::scoped_room::test_support::finish_deferred_index(&owner.app, room_id);
    rooms.sync_channel_app(&owner.device, &owner_app).unwrap();
    assert_eq!(
        bobs(held_updates(&owner, &owner_app)),
        1,
        "once due it takes effect, as an update made after the purge"
    );
}

/// Hostile review of YI-2: two short purges of one member far apart remove the app updates
/// each covers and nothing between them. One window from the earliest purge's start to the
/// latest purge's signed time removed the update written between the two.
#[tokio::test]
async fn two_purges_far_apart_keep_the_app_updates_between_them() {
    const DAY_MS: u64 = 24 * 60 * 60 * 1_000;
    let owner = TestAccount::create("yi2-windows-owner").await;
    let bob = TestAccount::create("yi2-windows-bob").await;
    let (room_id, channel_id) = room_with_members_in(&owner, &[&bob], 1_000, RoomChannelType::APP);
    let bytes = bundle_bytes(1);
    let bundle = publish_bundle(&owner, room_id, channel_id, &bytes, 2_000).await;
    pin(
        &owner,
        room_id,
        channel_id,
        &pin_request(&bytes, &bundle, false),
        2_100,
    )
    .unwrap();
    share_room(&owner, &bob, room_id, channel_id);
    let owner_app = room_app(&owner, room_id, channel_id);
    let bob_app = room_app(&bob, room_id, channel_id);
    let rooms = owner.app.scoped_rooms();
    let start = 10 * DAY_MS;
    let purge_last_hour = |now_ms: u64| {
        rooms
            .purge_member_messages(
                &owner.device,
                room_id,
                bob.account_id(),
                crate::scoped_room::ScopedPurgeWindow::LastHour,
                now_ms,
            )
            .expect("purge bob's last hour")
    };

    write(&bob, &bob_app, r#"{"one":1}"#, start);
    share_room(&bob, &owner, room_id, channel_id);
    purge_last_hour(start + 10 * 60 * 1_000);
    write(&bob, &bob_app, r#"{"two":2}"#, start + 2 * DAY_MS);
    write(&bob, &bob_app, r#"{"three":3}"#, start + 4 * DAY_MS);
    share_room(&bob, &owner, room_id, channel_id);
    purge_last_hour(start + 4 * DAY_MS + 10 * 60 * 1_000);
    crate::scoped_room::test_support::finish_deferred_index(&owner.app, room_id);
    rooms.sync_channel_app(&owner.device, &owner_app).unwrap();
    let bobs: Vec<Vec<u8>> = held_updates(&owner, &owner_app)
        .into_iter()
        .filter(|update| update.0 == bob.account_id())
        .map(|update| update.3)
        .collect();
    assert_eq!(
        bobs,
        vec![br#"{"two":2}"#.to_vec()],
        "each purge removes its own hour, not the days between"
    );
}
