//! Hunt lane `apps` (2026-11-21): failing proofs against mini apps in
//! channels and app rooms, on `denial_tests`' members fixture. Every test is
//! `#[ignore]`d with its finding id; run one with `--ignored` to see it fail.

use hub_core::content::ContentFileName;

use super::*;
use crate::scoped_room::{ChannelAppPinRequest, ScopedOutgoingAttachment, app_bundle_hash};

/// A blob store of its own for an account that stages a bundle.
async fn blobs() -> (tempfile::TempDir, hub_net::FilesystemBlobStore) {
    let dir = tempfile::tempdir().expect("create blob directory");
    let blobs = hub_net::FilesystemBlobStore::load(dir.path().join("blobs"))
        .await
        .expect("load blob store");
    (dir, blobs)
}

/// `author` posts `bytes` as `name` in `channel_id`; `start_app` makes the
/// message start a channel app. Returns the message's create.
async fn post_bundle(
    author: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    bytes: &[u8],
    start_app: bool,
    now_ms: u64,
) -> RoomOperationId {
    let (dir, blobs) = blobs().await;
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
    if start_app {
        staged
            .start_app("Game", None)
            .expect("the message starts an app");
    }
    author
        .app
        .scoped_rooms()
        .commit_staged_attachments(&author.device, &mut staged, "", &[], None, now_ms + 1)
        .expect("post the bundle")
        .operation_id
}

fn lane(account: &TestAccount, room_id: RoomId, channel_id: RoomChannelId) -> RoomScopeIdBody {
    let membership = current_lane(account, room_id, channel_id, account.account_id());
    authoring::writer_scope(room_id, channel_id, account.account_id(), membership)
}

fn share_room(from: &TestAccount, to: &TestAccount, room_id: RoomId, channel_id: RoomChannelId) {
    import_scope(
        from,
        to,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
    import_scope(from, to, room_id, lane(from, room_id, channel_id));
}

fn pin_request(bytes: &[u8], message: RoomOperationId, reset_state: bool) -> ChannelAppPinRequest {
    ChannelAppPinRequest {
        bundle_hash: app_bundle_hash(bytes),
        bundle_message: message,
        size: bytes.len() as u64,
        name: "Game".to_owned(),
        icon_hash: None,
        reset_state,
        ledger: false,
    }
}

/// `account`'s app room instance for the current pin, synced; `None` when
/// the room runs nothing.
fn open_room(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Result<Option<hub_store::WebxdcInstance>, ScopedRoomError> {
    let Some(record) = account.app.scoped_rooms().app_room_instance(
        &account.device,
        room_id,
        channel_id,
        9_000,
    )?
    else {
        return Ok(None);
    };
    account
        .app
        .scoped_rooms()
        .sync_channel_app(&account.device, &record)?;
    Ok(account
        .app
        .store()
        .webxdc_state()
        .instance(record.account, &record.instance)
        .unwrap())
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

/// The app room's instance id of `epoch`, as `app_room` derives it: any
/// member of the Space can compute it from the room and channel ids.
fn derived_room_instance(room_id: RoomId, channel_id: RoomChannelId, epoch: u32) -> [u8; 16] {
    let mut hasher = blake3::Hasher::new_derive_key("yappers webxdc app room instance v1");
    hasher.update(room_id.as_bytes());
    hasher.update(channel_id.as_bytes());
    hasher.update(&epoch.to_be_bytes());
    let mut instance = [0_u8; 16];
    instance.copy_from_slice(&hasher.finalize().as_bytes()[..16]);
    instance
}

/// HUNT-apps-6: instance ids live in one per-account namespace, and the first
/// row written for an id wins. A DM's (or a text channel message's) app id is
/// the sender's choice, and an app room's id is derived from public ids. A
/// friend who knows the room (any Space member) sends a DM app naming the
/// room's next epoch id; the victim's app room then never opens again:
/// `put_app_room_instance` finds a non-room row and refuses.
#[tokio::test]
#[ignore = "HUNT-apps-6: a DM or channel app that reuses an app room's derived instance id bricks the room for the receiver"]
async fn a_dm_app_reusing_the_rooms_instance_id_cannot_brick_the_room() {
    let owner = TestAccount::create("hunt6-owner").await;
    let bob = TestAccount::create("hunt6-bob").await;
    let (room_id, channel_id) = room_with_members_in(&owner, &[&bob], 1_000, RoomChannelType::APP);
    let bytes = b"PK\x05\x06 an app room bundle".to_vec();
    let message = post_bundle(&owner, room_id, channel_id, &bytes, false, 2_000).await;
    owner
        .app
        .scoped_rooms()
        .set_channel_app(
            &owner.device,
            room_id,
            channel_id,
            &pin_request(&bytes, message, false),
            2_100,
        )
        .expect("pin");
    share_room(&owner, &bob, room_id, channel_id);

    // What the DM admission writes for a friend's app DM whose metadata names
    // this id (`message_archive::admission::apply_webxdc_in_write`).
    let squatted = hub_store::WebxdcInstance {
        account: bob.account_id(),
        instance: derived_room_instance(room_id, channel_id, 1),
        created_by: AccountId::from_bytes([0x66; 32]),
        place: hub_store::WebxdcPlace::Dm {
            peer: AccountId::from_bytes([0x66; 32]),
            message_delivery_id: hub_core::ids::DeliveryId::from_bytes([0x67; 16]),
        },
        salt: [0x68; 32],
        manifest_name: "Totally a game".to_owned(),
        icon_hash: None,
        bundle: hub_store::WebxdcBundleRef {
            content_id: hub_core::ids::ContentId::from_bytes([0x69; 32]),
            ciphertext_blob_hash: hub_core::ids::CiphertextBlobHash::from_bytes([0x6a; 32]),
            ciphertext_bytes: 2,
            plaintext_bytes: 1,
            file_name: "x.xdc".to_owned(),
            media_type: "application/zip".to_owned(),
        },
        next_sequence: 1,
        next_serial: 1,
        stored_updates: 0,
        stored_bytes: 0,
        dropped_updates: 0,
        last_seen_serial: 0,
        created_at_ms: 1,
    };
    assert!(
        bob.app
            .store()
            .webxdc_state()
            .insert_instance(
                &hub_crypto::WebxdcStorageKey::for_device(&bob.device),
                &squatted
            )
            .unwrap()
    );
    let opened = open_room(&bob, room_id, channel_id);
    assert!(
        matches!(&opened, Ok(Some(record)) if matches!(record.place, hub_store::WebxdcPlace::AppRoom { .. })),
        "the app room no longer opens for bob: {opened:?}"
    );
}

/// The room pinned at epoch 1 with one update of the owner and one of bob,
/// then epoch 2 (which bob opens and the owner does not), then epoch 1 again:
/// the case two `install_app` holders' concurrent pins (one upgrading epoch
/// 1, one resetting to epoch 2, the conflict order picking the epoch-1 pin)
/// or a modified client produce; the fold checks epochs only in ledger mode.
/// The epoch-1 pin of the third step is signed here as such a pin would be.
async fn epoch_goes_back(
    tag: &str,
) -> (
    TestAccount,
    TestAccount,
    RoomId,
    RoomChannelId,
    hub_store::WebxdcInstance,
) {
    let owner = TestAccount::create(&format!("{tag}-owner")).await;
    let bob = TestAccount::create(&format!("{tag}-bob")).await;
    let (room_id, channel_id) = room_with_members_in(&owner, &[&bob], 1_000, RoomChannelType::APP);
    let bytes = b"PK the epoch app room bundle".to_vec();
    let message = post_bundle(&owner, room_id, channel_id, &bytes, false, 2_000).await;
    owner
        .app
        .scoped_rooms()
        .set_channel_app(
            &owner.device,
            room_id,
            channel_id,
            &pin_request(&bytes, message, false),
            2_100,
        )
        .expect("pin epoch 1");
    let epoch_one = open_room(&owner, room_id, channel_id).unwrap().unwrap();
    owner
        .app
        .scoped_rooms()
        .send_channel_app_update(&owner.device, &epoch_one, r#"{"score":1}"#, "", 2_200)
        .expect("the owner writes in epoch 1");
    share_room(&owner, &bob, room_id, channel_id);
    let bob_one = open_room(&bob, room_id, channel_id).unwrap().unwrap();
    bob.app
        .scoped_rooms()
        .send_channel_app_update(&bob.device, &bob_one, r#"{"bob":1}"#, "", 2_300)
        .expect("bob writes in epoch 1");
    import_scope(&bob, &owner, room_id, lane(&bob, room_id, channel_id));
    let bob_one = open_room(&bob, room_id, channel_id).unwrap().unwrap();
    assert_eq!(payloads(&bob, &bob_one), [r#"{"score":1}"#, r#"{"bob":1}"#]);

    // Epoch 2: bob opens the room while it is current, the owner does not.
    owner
        .app
        .scoped_rooms()
        .set_channel_app(
            &owner.device,
            room_id,
            channel_id,
            &pin_request(&bytes, message, true),
            3_000,
        )
        .expect("pin epoch 2");
    share_room(&owner, &bob, room_id, channel_id);
    let bob_two = open_room(&bob, room_id, channel_id).unwrap().unwrap();
    assert_ne!(bob_two.instance, bob_one.instance);

    // Epoch 1 is current again.
    let action = hub_core::room_app_controls::RoomChannelAppSetAction {
        version: hub_core::wire::WireVersion::new(),
        bundle: hub_core::ids::CiphertextBlobHash::from_bytes(app_bundle_hash(&bytes)),
        size: bytes.len() as u64,
        state_epoch: 1,
        ledger: hub_core::room_app_controls::RoomChannelAppLedgerFlags::OFF,
        name: hub_core::room_channel::RoomChannelName::new("Game".to_owned()).unwrap(),
        icon_hash: None,
        ext: hub_core::room_app_controls::RoomChannelAppSetExt {
            bundle_message: Some(message),
            ..Default::default()
        },
    };
    let control =
        hub_core::room_scoped_control::RoomScopedControlAction::channel_app_set(&action).unwrap();
    let authority = owner
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .unwrap();
    let operation = governance::sign(
        &owner.app,
        &owner.device,
        authoring::channel_scope(room_id, channel_id),
        &authority,
        &control,
        &[],
        4_000,
    )
    .expect("the fold admits a pin back to epoch 1");
    let mut authorities = std::collections::BTreeMap::new();
    authorities.insert((room_id, owner.account_id()), authority);
    owner
        .app
        .scoped_rooms()
        .commit_one(
            room_id,
            operation,
            Vec::new(),
            &authorities,
            vec![crate::StateInvalidationScope::Space { room_id }],
        )
        .expect("commit the pin");
    share_room(&owner, &bob, room_id, channel_id);
    assert_eq!(
        owner
            .app
            .scoped_rooms()
            .channel_app_pin(room_id, channel_id)
            .unwrap()
            .unwrap()
            .state_epoch,
        1
    );
    // The owner never opened epoch 2: its epoch-1 row is upgraded in place.
    let owner_back = open_room(&owner, room_id, channel_id).unwrap().unwrap();
    assert_eq!(
        payloads(&owner, &owner_back),
        [r#"{"score":1}"#, r#"{"bob":1}"#]
    );
    (owner, bob, room_id, channel_id, bob_one)
}

/// HUNT-apps-7: a device that opened the room while epoch 2 was current
/// forgot epoch 1's rows and dropped its update queue
/// (`drop_app_room_epochs`), so when epoch 1 is current again it shows an
/// empty app, while a member that did not open in between keeps the whole
/// state. The lane objects are still on the device; nothing re-queues them.
#[tokio::test]
#[ignore = "HUNT-apps-7: a device that opened a later epoch loses the earlier epoch's state for good when the pin goes back to it"]
async fn an_epoch_that_comes_back_keeps_its_state_on_every_member() {
    let (_owner, bob, room_id, channel_id, bob_one) = epoch_goes_back("hunt7").await;
    let bob_back = open_room(&bob, room_id, channel_id).unwrap().unwrap();
    assert_eq!(bob_back.instance, bob_one.instance);
    assert_eq!(
        payloads(&bob, &bob_back),
        [r#"{"score":1}"#, r#"{"bob":1}"#],
        "bob's copy of epoch 1 is empty while the owner's is not"
    );
}

/// HUNT-apps-7b: the same device also forgot its own sequence in epoch 1, so
/// its next update reuses sequence 1 and every member that kept epoch 1
/// refuses it as a conflict: bob writes into a room nobody else sees.
#[tokio::test]
#[ignore = "HUNT-apps-7b: after an epoch comes back, the device that opened the later epoch reissues its sequence and every other member refuses its writes"]
async fn writes_after_an_epoch_comes_back_reach_the_other_members() {
    let (owner, bob, room_id, channel_id, _) = epoch_goes_back("hunt7b").await;
    let bob_back = open_room(&bob, room_id, channel_id).unwrap().unwrap();
    bob.app
        .scoped_rooms()
        .send_channel_app_update(&bob.device, &bob_back, r#"{"bob":2}"#, "", 4_500)
        .expect("bob writes after the epoch came back");
    import_scope(&bob, &owner, room_id, lane(&bob, room_id, channel_id));
    let owner_back = open_room(&owner, room_id, channel_id).unwrap().unwrap();
    assert_eq!(
        payloads(&owner, &owner_back),
        [r#"{"score":1}"#, r#"{"bob":1}"#, r#"{"bob":2}"#],
        "bob's new update never reaches the owner"
    );
}

/// HUNT-apps-8: when a text channel's app message is deleted, the instance
/// is forgotten but its update queue is not: every queued update stays, and
/// every update any member still writes naming the dead create adds a queue
/// row on every member's device that no sync ever reads again.
#[tokio::test]
#[ignore = "HUNT-apps-8: a deleted app message's update queue is never dropped and keeps growing"]
async fn a_deleted_app_message_leaves_no_queued_updates_behind() {
    let owner = TestAccount::create("hunt8-owner").await;
    let bob = TestAccount::create("hunt8-bob").await;
    let (room_id, channel_id) = room_with_members(&owner, &[&bob], 1_000);
    let create = post_bundle(&bob, room_id, channel_id, b"PK\x05\x06 x", true, 2_000).await;
    let bob_lane = lane(&bob, room_id, channel_id);
    import_scope(&bob, &owner, room_id, bob_lane);
    let bob_app = bob
        .app
        .scoped_rooms()
        .channel_app_instance(&bob.device, room_id, channel_id, create, 9_000)
        .unwrap()
        .unwrap();
    let owner_app = owner
        .app
        .scoped_rooms()
        .channel_app_instance(&owner.device, room_id, channel_id, create, 9_000)
        .unwrap()
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .delete_message(&owner.device, room_id, channel_id, create, 3_000)
        .expect("the owner deletes bob's app message");
    for (n, now_ms) in [3_100_u64, 3_200, 3_300].into_iter().enumerate() {
        bob.app
            .scoped_rooms()
            .send_channel_app_update(
                &bob.device,
                &bob_app,
                &format!(r#"{{"late":{n}}}"#),
                "",
                now_ms,
            )
            .unwrap();
    }
    import_scope(&bob, &owner, room_id, bob_lane);
    assert!(matches!(
        owner
            .app
            .scoped_rooms()
            .sync_channel_app(&owner.device, &owner_app),
        Err(ScopedRoomError::AppInstanceNotFound)
    ));
    let queued = super::super::index::queued_app_updates(owner.app.store(), create).unwrap();
    assert!(
        queued.is_empty(),
        "{} update queue rows of the deleted app stay for ever",
        queued.len()
    );
}

/// HUNT-apps-10: ledger mode promises that "state_epoch resets are refused"
/// (owner addition 2026-11-17, plan 33) so votes and scoreboards are safe.
/// But a pin that keeps the epoch may turn the mode off, and the very next
/// pin may then reset: one `install_app` holder wipes a ledger in two
/// records, both admitted by the fold.
#[tokio::test]
#[ignore = "HUNT-apps-10: ledger mode's no-reset rule is bypassed by first pinning the same epoch with ledger off"]
async fn a_ledger_room_cannot_be_reset_by_turning_ledger_off_first() {
    let owner = TestAccount::create("hunt10-owner").await;
    let (room_id, channel_id) = room_with_members_in(&owner, &[], 1_000, RoomChannelType::APP);
    let bytes = b"PK the ledger app room bundle".to_vec();
    let message = post_bundle(&owner, room_id, channel_id, &bytes, false, 2_000).await;
    let mut request = pin_request(&bytes, message, false);
    request.ledger = true;
    owner
        .app
        .scoped_rooms()
        .set_channel_app(&owner.device, room_id, channel_id, &request, 2_100)
        .expect("pin in ledger mode");
    let ledger = open_room(&owner, room_id, channel_id).unwrap().unwrap();
    owner
        .app
        .scoped_rooms()
        .send_channel_app_update(&owner.device, &ledger, r#"{"vote":"a"}"#, "", 2_200)
        .unwrap();
    // Step 1: the same epoch, ledger off.
    request.ledger = false;
    owner
        .app
        .scoped_rooms()
        .set_channel_app(&owner.device, room_id, channel_id, &request, 2_300)
        .expect("a same-epoch pin turns ledger mode off");
    // Step 2: the reset ledger mode was meant to refuse.
    request.reset_state = true;
    let reset = owner.app.scoped_rooms().set_channel_app(
        &owner.device,
        room_id,
        channel_id,
        &request,
        2_400,
    );
    let wiped = open_room(&owner, room_id, channel_id).unwrap().unwrap();
    assert!(
        reset.is_err() && payloads(&owner, &wiped) == [r#"{"vote":"a"}"#],
        "the ledger was reset: {reset:?}, now {:?}",
        payloads(&owner, &wiped)
    );
}

/// HUNT-apps-11: ledger mode can be switched on by a same-epoch pin (an
/// upgrade). Whether an update claiming a top-level `yappers` field counts is
/// then decided when each device materializes it: a member that opened the
/// room before the switch keeps it, a member that opens after refuses it. The
/// ledger's "every member agrees on the same strict total order" no longer
/// holds, and nothing reconciles the two.
#[tokio::test]
#[ignore = "HUNT-apps-11: switching ledger mode on within an epoch makes members disagree on which updates the ledger holds"]
async fn members_agree_on_the_ledger_after_it_is_switched_on() {
    let owner = TestAccount::create("hunt11-owner").await;
    let bob = TestAccount::create("hunt11-bob").await;
    let carol = TestAccount::create("hunt11-carol").await;
    let (room_id, channel_id) =
        room_with_members_in(&owner, &[&bob, &carol], 1_000, RoomChannelType::APP);
    let bytes = b"PK the switched app room bundle".to_vec();
    let message = post_bundle(&owner, room_id, channel_id, &bytes, false, 2_000).await;
    let mut request = pin_request(&bytes, message, false);
    owner
        .app
        .scoped_rooms()
        .set_channel_app(&owner.device, room_id, channel_id, &request, 2_100)
        .expect("pin without ledger");
    share_room(&owner, &bob, room_id, channel_id);
    let bob_app = open_room(&bob, room_id, channel_id).unwrap().unwrap();
    bob.app
        .scoped_rooms()
        .send_channel_app_update(
            &bob.device,
            &bob_app,
            r#"{"points":99,"yappers":{"sender":"owner"}}"#,
            "",
            2_200,
        )
        .expect("outside ledger mode the field is the app's");
    let bob_lane = lane(&bob, room_id, channel_id);
    import_scope(&bob, &owner, room_id, bob_lane);
    let owner_app = open_room(&owner, room_id, channel_id).unwrap().unwrap();
    assert_eq!(payloads(&owner, &owner_app).len(), 1);

    request.ledger = true;
    owner
        .app
        .scoped_rooms()
        .set_channel_app(&owner.device, room_id, channel_id, &request, 2_300)
        .expect("a same-epoch pin switches ledger mode on");
    share_room(&owner, &carol, room_id, channel_id);
    import_scope(&bob, &carol, room_id, bob_lane);
    let owner_app = open_room(&owner, room_id, channel_id).unwrap().unwrap();
    let carol_app = open_room(&carol, room_id, channel_id).unwrap().unwrap();
    assert!(owner_app.is_ledger() && carol_app.is_ledger());
    assert_eq!(
        payloads(&owner, &owner_app),
        payloads(&carol, &carol_app),
        "the owner's ledger and carol's ledger differ"
    );
}
