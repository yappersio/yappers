//! Hunt lane `apps` (2026-11-21): the findings against mini apps in channels
//! and app rooms, on `denial_tests`' members fixture, each a test that failed
//! before its fix.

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
            .start_app("Game", None, app_bundle_hash(bytes))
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
        flags: hub_core::room_app_controls::RoomChannelAppFlags::OFF,
        host_key: None,
        delegates: Vec::new(),
        carry: None,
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

/// The app room's instance id of `epoch`: any member of the Space can
/// compute it from the room and channel ids.
fn derived_room_instance(room_id: RoomId, channel_id: RoomChannelId, epoch: u32) -> [u8; 16] {
    hub_core::webxdc::app_room_instance_id(room_id, channel_id, epoch)
}

/// Pins `bytes` (already published as `message`) in the app room as `author`.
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

/// Signs and commits a `CHANNEL_APP_SET` exactly as `action` says, as a
/// modified client (or a concurrent pinner whose rule was not this one) would:
/// only the fold judges it.
fn sign_pin_as_is(
    author: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    action: &hub_core::room_app_controls::RoomChannelAppSetAction,
    now_ms: u64,
) -> Result<(), ScopedRoomError> {
    let control =
        hub_core::room_scoped_control::RoomScopedControlAction::channel_app_set(action).unwrap();
    let authority = author
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .unwrap();
    let operation = governance::sign(
        &author.app,
        &author.device,
        authoring::channel_scope(room_id, channel_id),
        &authority,
        &control,
        &[],
        now_ms,
    )?;
    let mut authorities = std::collections::BTreeMap::new();
    authorities.insert((room_id, author.account_id()), authority);
    author.app.scoped_rooms().commit_one(
        room_id,
        operation,
        Vec::new(),
        &authorities,
        vec![crate::StateInvalidationScope::Space { room_id }],
    )
}

fn pin_action(
    bytes: &[u8],
    message: RoomOperationId,
    state_epoch: u32,
    ledger: bool,
) -> hub_core::room_app_controls::RoomChannelAppSetAction {
    hub_core::room_app_controls::RoomChannelAppSetAction {
        version: hub_core::wire::WireVersion::new(),
        bundle: hub_core::ids::CiphertextBlobHash::from_bytes(app_bundle_hash(bytes)),
        size: bytes.len() as u64,
        state_epoch,
        flags: if ledger {
            hub_core::room_app_controls::RoomChannelAppFlags::LEDGER
        } else {
            hub_core::room_app_controls::RoomChannelAppFlags::OFF
        },
        name: hub_core::room_channel::RoomChannelName::new("Game".to_owned()).unwrap(),
        icon_hash: None,
        ext: hub_core::room_app_controls::RoomChannelAppSetExt {
            bundle_message: Some(message),
            host_key: ledger.then_some([9; 32]),
            ..Default::default()
        },
    }
}

/// HUNT-apps-6: an instance id is bound to its place. A friend's DM app
/// naming an app room's derived id (any Space member can compute it, for
/// this epoch or a future one) is never written, so the room still opens.
#[tokio::test]
async fn a_dm_app_reusing_the_rooms_instance_id_cannot_brick_the_room() {
    let owner = TestAccount::create("hunt6-owner").await;
    let bob = TestAccount::create("hunt6-bob").await;
    let (room_id, channel_id) = room_with_members_in(&owner, &[&bob], 1_000, RoomChannelType::APP);
    let bytes = b"PK\x05\x06 an app room bundle".to_vec();
    let message = post_bundle(&owner, room_id, channel_id, &bytes, false, 2_000).await;
    pin(
        &owner,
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
        bundle_hash: [0x6b; 32],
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
        dropped_updates: 0,
        last_seen_serial: 0,
        created_at_ms: 1,
        mode: Default::default(),
    };
    assert!(
        !bob.app
            .store()
            .webxdc_state()
            .insert_instance(
                &hub_crypto::WebxdcStorageKey::for_device(&bob.device),
                &squatted
            )
            .unwrap(),
        "an id its place does not derive is never written"
    );
    let opened = open_room(&bob, room_id, channel_id);
    assert!(
        matches!(&opened, Ok(Some(record)) if matches!(record.place, hub_store::WebxdcPlace::AppRoom { .. })),
        "the app room no longer opens for bob: {opened:?}"
    );
}

/// HUNT-apps-7: the pinned state epoch never moves back. A pin of an epoch
/// below the current one (a modified client's, or a concurrent pinner's that
/// had seen the later epoch) is refused by the fold, so a device that opened
/// the later epoch never sees an earlier one come back to an emptied row.
/// (Concurrent pins: of two pins neither had seen, the higher epoch is
/// current on every reducer -- `hub_room` tests.)
#[tokio::test]
async fn a_pin_never_moves_the_epoch_back() {
    let owner = TestAccount::create("hunt7-owner").await;
    let bob = TestAccount::create("hunt7-bob").await;
    let (room_id, channel_id) = room_with_members_in(&owner, &[&bob], 1_000, RoomChannelType::APP);
    let bytes = b"PK the epoch app room bundle".to_vec();
    let message = post_bundle(&owner, room_id, channel_id, &bytes, false, 2_000).await;
    pin(
        &owner,
        room_id,
        channel_id,
        &pin_request(&bytes, message, false),
        2_100,
    )
    .unwrap();
    let epoch_one = open_room(&owner, room_id, channel_id).unwrap().unwrap();
    owner
        .app
        .scoped_rooms()
        .send_channel_app_update(&owner.device, &epoch_one, r#"{"score":1}"#, "", 2_200)
        .unwrap();
    pin(
        &owner,
        room_id,
        channel_id,
        &pin_request(&bytes, message, true),
        3_000,
    )
    .unwrap();
    share_room(&owner, &bob, room_id, channel_id);
    let bob_two = open_room(&bob, room_id, channel_id).unwrap().unwrap();
    bob.app
        .scoped_rooms()
        .send_channel_app_update(&bob.device, &bob_two, r#"{"bob":1}"#, "", 3_100)
        .unwrap();

    let back = sign_pin_as_is(
        &owner,
        room_id,
        channel_id,
        &pin_action(&bytes, message, 1, false),
        4_000,
    );
    assert!(
        matches!(
            back,
            Err(ScopedRoomError::Rejected(
                ScopedRejectReason::AppEpochMovesBack
            ))
        ),
        "a pin back to epoch 1 is admitted: {back:?}"
    );
    for account in [&owner, &bob] {
        let pinned = account
            .app
            .scoped_rooms()
            .channel_app_pin(room_id, channel_id)
            .unwrap()
            .unwrap();
        assert_eq!(pinned.state_epoch, 2);
    }
    import_scope(&bob, &owner, room_id, lane(&bob, room_id, channel_id));
    let owner_two = open_room(&owner, room_id, channel_id).unwrap().unwrap();
    assert_eq!(owner_two.instance, bob_two.instance);
    assert_eq!(payloads(&owner, &owner_two), [r#"{"bob":1}"#]);
}

/// HUNT-apps-8: deleting a text channel's app message drops its update queue,
/// and an update still naming the dead create is never queued again.
#[tokio::test]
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
        .channel_app_instance(&bob.device, room_id, channel_id, create)
        .unwrap()
        .unwrap();
    let owner_app = owner
        .app
        .scoped_rooms()
        .channel_app_instance(&owner.device, room_id, channel_id, create)
        .unwrap()
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .delete_message(&owner.device, room_id, channel_id, create, 3_000)
        .expect("the owner deletes bob's app message");
    let write = |from: u64| {
        for (n, now_ms) in [from, from + 100, from + 200].into_iter().enumerate() {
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
    };
    write(3_100);
    assert!(matches!(
        owner
            .app
            .scoped_rooms()
            .sync_channel_app(&owner.device, &owner_app),
        Err(ScopedRoomError::AppInstanceNotFound)
    ));
    let queued = |account: &TestAccount| {
        super::super::index::queued_app_updates(account.app.store(), create, None, usize::MAX)
            .unwrap()
            .len()
    };
    assert_eq!(queued(&owner), 0, "the deleted app's queue is dropped");
    write(4_100);
    assert_eq!(
        queued(&owner),
        0,
        "an update naming the dead app is never queued"
    );
}

/// HUNT-apps-10: ledger mode is fixed for the life of its epoch, and a ledger
/// epoch never ends: the two-step bypass (the same epoch with ledger off, then
/// a reset) is refused at its first step, by the client and by the fold.
#[tokio::test]
async fn a_ledger_room_cannot_be_reset_by_turning_ledger_off_first() {
    let owner = TestAccount::create("hunt10-owner").await;
    let (room_id, channel_id) = room_with_members_in(&owner, &[], 1_000, RoomChannelType::APP);
    let bytes = b"PK the ledger app room bundle".to_vec();
    let message = post_bundle(&owner, room_id, channel_id, &bytes, false, 2_000).await;
    let mut request = pin_request(&bytes, message, false);
    request.flags = hub_core::room_app_controls::RoomChannelAppFlags::LEDGER;
    request.host_key = Some([9; 32]);
    pin(&owner, room_id, channel_id, &request, 2_100).expect("pin in ledger mode");
    let ledger = open_room(&owner, room_id, channel_id).unwrap().unwrap();
    owner
        .app
        .scoped_rooms()
        .send_channel_app_update(&owner.device, &ledger, r#"{"vote":"a"}"#, "", 2_200)
        .unwrap();
    request.flags = hub_core::room_app_controls::RoomChannelAppFlags::OFF;
    request.host_key = None;
    assert!(matches!(
        pin(&owner, room_id, channel_id, &request, 2_300),
        Err(ScopedRoomError::Rejected(
            ScopedRejectReason::LedgerModeChangeDenied
        ))
    ));
    assert!(matches!(
        sign_pin_as_is(
            &owner,
            room_id,
            channel_id,
            &pin_action(&bytes, message, 1, false),
            2_350
        ),
        Err(ScopedRoomError::Rejected(
            ScopedRejectReason::LedgerModeChangeDenied
        ))
    ));
    request.reset_state = true;
    assert!(matches!(
        pin(&owner, room_id, channel_id, &request, 2_400),
        Err(ScopedRoomError::Rejected(
            ScopedRejectReason::LedgerModeEpochDenied
        ))
    ));
    let kept = open_room(&owner, room_id, channel_id).unwrap().unwrap();
    assert!(kept.is_ledger());
    assert_eq!(payloads(&owner, &kept), [r#"{"vote":"a"}"#]);
}

/// HUNT-apps-11: ledger mode turns on only with a new epoch, so whether an
/// update counts never depends on when a member opened the room: a same-epoch
/// pin switching it on is refused, and the switch with a reset starts the
/// ledger empty on every member.
#[tokio::test]
async fn members_agree_on_the_ledger_after_it_is_switched_on() {
    let owner = TestAccount::create("hunt11-owner").await;
    let bob = TestAccount::create("hunt11-bob").await;
    let carol = TestAccount::create("hunt11-carol").await;
    let (room_id, channel_id) =
        room_with_members_in(&owner, &[&bob, &carol], 1_000, RoomChannelType::APP);
    let bytes = b"PK the switched app room bundle".to_vec();
    let message = post_bundle(&owner, room_id, channel_id, &bytes, false, 2_000).await;
    let mut request = pin_request(&bytes, message, false);
    pin(&owner, room_id, channel_id, &request, 2_100).expect("pin without ledger");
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
    assert_eq!(
        payloads(
            &owner,
            &open_room(&owner, room_id, channel_id).unwrap().unwrap()
        )
        .len(),
        1
    );

    request.flags = hub_core::room_app_controls::RoomChannelAppFlags::LEDGER;
    request.host_key = Some([9; 32]);
    assert!(matches!(
        pin(&owner, room_id, channel_id, &request, 2_300),
        Err(ScopedRoomError::Rejected(
            ScopedRejectReason::LedgerModeChangeDenied
        ))
    ));
    assert!(matches!(
        sign_pin_as_is(
            &owner,
            room_id,
            channel_id,
            &pin_action(&bytes, message, 1, true),
            2_350
        ),
        Err(ScopedRoomError::Rejected(
            ScopedRejectReason::LedgerModeChangeDenied
        ))
    ));
    request.reset_state = true;
    pin(&owner, room_id, channel_id, &request, 2_400).expect("ledger mode with a new epoch");
    share_room(&owner, &carol, room_id, channel_id);
    import_scope(&bob, &carol, room_id, bob_lane);
    let owner_app = open_room(&owner, room_id, channel_id).unwrap().unwrap();
    let carol_app = open_room(&carol, room_id, channel_id).unwrap().unwrap();
    assert!(owner_app.is_ledger() && carol_app.is_ledger());
    assert!(payloads(&owner, &owner_app).is_empty());
    assert_eq!(payloads(&owner, &owner_app), payloads(&carol, &carol_app));
}

/// Unproven item (hunt 2026-11-21): a moderator deleting the pinned bundle's
/// message stops the app on every member, the ones that already opened it
/// included.
#[tokio::test]
async fn deleting_the_pinned_bundle_message_stops_the_room_for_everyone() {
    let owner = TestAccount::create("hunt12-owner").await;
    let bob = TestAccount::create("hunt12-bob").await;
    let (room_id, channel_id) = room_with_members_in(&owner, &[&bob], 1_000, RoomChannelType::APP);
    let bytes = b"PK the deleted bundle".to_vec();
    let message = post_bundle(&owner, room_id, channel_id, &bytes, false, 2_000).await;
    pin(
        &owner,
        room_id,
        channel_id,
        &pin_request(&bytes, message, false),
        2_100,
    )
    .unwrap();
    share_room(&owner, &bob, room_id, channel_id);
    assert!(open_room(&bob, room_id, channel_id).unwrap().is_some());
    owner
        .app
        .scoped_rooms()
        .delete_message(&owner.device, room_id, channel_id, message, 3_000)
        .expect("the owner deletes the bundle message");
    share_room(&owner, &bob, room_id, channel_id);
    assert!(open_room(&owner, room_id, channel_id).unwrap().is_none());
    assert!(
        open_room(&bob, room_id, channel_id).unwrap().is_none(),
        "a member that already opened the room still runs the deleted bundle"
    );
}

/// Unproven item (hunt 2026-11-21): a bundle over the 10 MB the host reads is
/// refused at the pin, with its own error, before anything is signed.
#[tokio::test]
async fn a_pin_naming_a_bundle_over_ten_megabytes_is_refused() {
    let owner = TestAccount::create("hunt13-owner").await;
    let (room_id, channel_id) = room_with_members_in(&owner, &[], 1_000, RoomChannelType::APP);
    let bytes = b"PK small".to_vec();
    let message = post_bundle(&owner, room_id, channel_id, &bytes, false, 2_000).await;
    let mut request = pin_request(&bytes, message, false);
    request.size = crate::webxdc::MAX_BUNDLE_BYTES + 1;
    assert!(matches!(
        pin(&owner, room_id, channel_id, &request, 2_100),
        Err(ScopedRoomError::AppBundleTooLarge)
    ));
    assert!(
        owner
            .app
            .scoped_rooms()
            .channel_app_pin(room_id, channel_id)
            .unwrap()
            .is_none()
    );
}
