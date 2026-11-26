//! Webxdc S6: Space app rooms (`super::super::app_room`), on this file's
//! members fixture: the pin's authority, the bundle published in the room and
//! checked against the pin, shared state, an upgrade keeping it and a new
//! epoch resetting it, a late member, a kick, and ledger mode.

use hub_core::content::ContentFileName;

use super::*;
use crate::scoped_room::{ChannelAppPinRequest, ScopedOutgoingAttachment, app_bundle_hash};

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

fn pin_request(
    bytes: &[u8],
    published: &Published,
    reset_state: bool,
    ledger: bool,
) -> ChannelAppPinRequest {
    ChannelAppPinRequest {
        bundle_hash: app_bundle_hash(bytes),
        bundle_message: published.message,
        size: bytes.len() as u64,
        name: "Game".to_owned(),
        icon_hash: None,
        reset_state,
        flags: if ledger {
            hub_core::room_app_controls::RoomChannelAppFlags::LEDGER
        } else {
            hub_core::room_app_controls::RoomChannelAppFlags::OFF
        },
        host_key: ledger.then_some([9; 32]),
        delegates: Vec::new(),
        carry: None,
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
            &pin_request(&bytes, &published, false, false),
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
        &pin_request(&bytes, &published, false, false),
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
            &pin_request(&bytes, &published, false, false),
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
        &pin_request(&bytes, &published, false, false),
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
    let mut forged = pin_request(&bytes, &published, false, false);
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
        &pin_request(&first, &v1_bundle, false, false),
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
        &pin_request(&second, &v2_bundle, false, false),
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
        &pin_request(&second, &v2_bundle, true, false),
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
        &pin_request(&bytes, &published, false, false),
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
        &pin_request(&bytes, &published, false, false),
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
    write(&bob, &bob_app, r#"{"vote":2}"#, 3_100);
    import_scope(&bob, &owner, room_id, bob_lane);
    let owner_app = room_app(&owner, room_id, channel_id);
    assert_eq!(payloads(&owner, &owner_app), [r#"{"vote":1}"#]);
}

/// Ledger mode: a new epoch is refused; the host refuses an update that
/// claims its own `yappers` field, on the author's device and on every
/// reader even when a modified client signs one; and each update a reader
/// delivers carries the verified sender and the signed time that orders it.
#[tokio::test]
async fn ledger_order_and_sender_cannot_be_forged() {
    let owner = TestAccount::create("s6-ledger-owner").await;
    let bob = TestAccount::create("s6-ledger-bob").await;
    let (room_id, channel_id) = room_with_members_in(&owner, &[&bob], 1_000, RoomChannelType::APP);
    let bytes = bundle_bytes(1);
    let published = publish_bundle(&owner, room_id, channel_id, &bytes, 2_000).await;
    pin(
        &owner,
        room_id,
        channel_id,
        &pin_request(&bytes, &published, false, true),
        2_100,
    )
    .unwrap();
    assert!(matches!(
        pin(
            &owner,
            room_id,
            channel_id,
            &pin_request(&bytes, &published, true, true),
            2_150
        ),
        Err(ScopedRoomError::Rejected(
            ScopedRejectReason::LedgerModeEpochDenied
        ))
    ));
    share_room(&owner, &bob, room_id, channel_id);
    let bob_app = room_app(&bob, room_id, channel_id);
    assert!(bob_app.is_ledger());
    write(&bob, &bob_app, r#"{"points":5}"#, 2_200);
    assert!(matches!(
        bob.app.scoped_rooms().send_channel_app_update(
            &bob.device,
            &bob_app,
            r#"{"points":99,"yappers":{"sender":"owner"}}"#,
            "",
            2_300,
        ),
        Err(ScopedRoomError::InvalidAppUpdate)
    ));
    // A modified client signs the forged update anyway.
    let hub_store::WebxdcPlace::AppRoom { lane_id, .. } = bob_app.place else {
        panic!("an app room row");
    };
    let forged = hub_core::webxdc::DirectMessageAppUpdate::encode(
        bob_app.instance,
        99,
        br#"{"yappers":{"sender":"owner"}}"#,
        "",
        Vec::new(),
    )
    .unwrap();
    bob.app
        .scoped_rooms()
        .author_app_object(
            &bob.device,
            room_id,
            channel_id,
            lane_id,
            hub_core::channel_publication::ChannelPublicationKind::APP_UPDATE,
            &forged,
            2_400,
        )
        .expect("the modified client signs");
    import_scope(&bob, &owner, room_id, lane(&bob, room_id, channel_id));
    let owner_app = owner
        .app
        .scoped_rooms()
        .app_room_instance(&owner.device, room_id, channel_id, 9_000)
        .unwrap()
        .unwrap();
    let sync = owner
        .app
        .scoped_rooms()
        .sync_channel_app(&owner.device, &owner_app)
        .unwrap();
    assert_eq!((sync.applied, sync.refused), (1, 1));
    let key = hub_crypto::WebxdcStorageKey::for_device(&owner.device);
    let delivered = owner
        .app
        .webxdc()
        .updates(&key, &owner_app, 0, 100)
        .unwrap();
    assert_eq!(delivered.len(), 1);
    assert_eq!(delivered[0].payload, br#"{"points":5}"#);
    assert!(!delivered[0].carry);
    let address = hub_crypto::WebxdcAddressKey::for_instance_salt(&owner_app.salt);
    assert_eq!(
        delivered[0].sender.addr,
        address.account_addr(bob.account_id())
    );
}
