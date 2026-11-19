//! In-process tests for sticker authoring and the Space pack (test round 1,
//! GIFs, design slice D8): a sticker message is one attachment and a marker,
//! a second send in the same channel and epoch reuses the origin, the pack
//! lists and removes items, a member without `manage_expressions` is refused,
//! and the Space's GIPHY rating round-trips through the reducer.

use std::sync::Arc;

use hub_core::{
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    giphy::GiphyRating,
    ids::{RoomChannelId, RoomId},
    room_operation::RoomOperationKind,
    room_scope::RoomScopeIdBody,
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_net::FilesystemBlobStore;
use hub_store::LocalIdentity;
use image::{DynamicImage, Rgba, RgbaImage, codecs::png::PngEncoder};
use image::{ExtendedColorType, ImageEncoder};

use crate::{HubApp, InitialVaultProtector, UnlockedLocalDevice, import_sticker};

use super::{
    ScopedMessageContent, ScopedMessagePageRequest, ScopedRoomError, authoring, governance,
};

struct TestAccount {
    _dir: tempfile::TempDir,
    app: Arc<HubApp>,
    identity: LocalIdentity,
    unlocked: UnlockedLocalDevice,
    blobs: FilesystemBlobStore,
}

impl TestAccount {
    async fn create(password: &str) -> Self {
        let dir = tempfile::tempdir().expect("create test data directory");
        let app = Arc::new(HubApp::open(Some(dir.path())).expect("open app"));
        let vault_password = VaultPassword::new(password);
        app.create_account(InitialVaultProtector::Password(&vault_password))
            .expect("create account");
        let identity = app
            .store()
            .local_identity()
            .expect("read local identity")
            .expect("an account exists");
        let unlocked = app
            .unlock_local_device_password(&vault_password, 1)
            .expect("unlock device");
        let blobs = FilesystemBlobStore::load(dir.path().join("blobs"))
            .await
            .expect("load blob store");
        Self {
            _dir: dir,
            app,
            identity,
            unlocked,
            blobs,
        }
    }

    fn device(&self) -> &DeviceKeyBundle {
        self.unlocked.signing_device()
    }

    fn account_id(&self) -> hub_core::ids::AccountId {
        self.identity.account_id()
    }
}

fn setup_owned_channels(
    owner: &TestAccount,
    base_ms: u64,
) -> (RoomId, RoomChannelId, RoomChannelId) {
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(owner.device(), "Sticker Space", base_ms)
        .expect("create space")
        .room_id;
    let channel_id = rooms
        .create_channel(owner.device(), room_id, "general", base_ms + 10)
        .expect("create channel");
    let expressions = rooms
        .create_expressions_channel(owner.device(), room_id, base_ms + 20)
        .expect("create expressions channel");
    rooms
        .ensure_writer_lane(owner.device(), room_id, channel_id, base_ms + 30)
        .expect("open lane");
    (room_id, channel_id, expressions)
}

fn sticker_png() -> Vec<u8> {
    let mut image = RgbaImage::new(64, 64);
    for (x, y, pixel) in image.enumerate_pixels_mut() {
        *pixel = Rgba([x as u8, y as u8, 0x40, 0xff]);
    }
    let mut bytes = Vec::new();
    PngEncoder::new(&mut bytes)
        .write_image(
            DynamicImage::ImageRgba8(image).to_rgba8().as_raw(),
            64,
            64,
            ExtendedColorType::Rgba8,
        )
        .unwrap();
    bytes
}

fn sticker() -> crate::ImportedSticker {
    import_sticker(&sticker_png(), "wave").expect("a valid sticker")
}

#[tokio::test]
async fn a_space_sticker_is_one_attachment_with_the_marker() {
    let owner = TestAccount::create("sticker-owner").await;
    let (room_id, channel_id, _) = setup_owned_channels(&owner, 1_000);
    let sticker = sticker();
    let marker = hub_core::sticker::StickerMarker {
        title: sticker.title.clone(),
        width: sticker.width,
        height: sticker.height,
        sticker_id: sticker.sticker_id,
        pack_item: None,
    };
    let sent = owner
        .app
        .scoped_rooms()
        .send_sticker(
            owner.device(),
            &owner.blobs,
            room_id,
            channel_id,
            sticker.bytes,
            marker,
            None,
            1_100,
        )
        .await
        .expect("send the sticker");
    let page = owner
        .app
        .scoped_rooms()
        .messages(
            owner.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .expect("read the channel");
    let view = page
        .messages
        .iter()
        .find(|view| view.create_operation_id == sent.operation_id)
        .expect("the sticker message is listed");
    let ScopedMessageContent::Available {
        text,
        attachments,
        sticker: marker,
        gif,
        ..
    } = &view.content
    else {
        panic!("the sticker message carries content: {:?}", view.content);
    };
    assert!(text.is_none());
    assert!(gif.is_none());
    assert_eq!(attachments.len(), 1);
    assert_eq!(attachments[0].file_name, "sticker.webp");
    assert_eq!(attachments[0].media_type, "image/webp");
    assert_eq!(marker.as_ref().unwrap().title.as_str(), "wave");
}

#[tokio::test]
async fn a_second_send_in_the_same_channel_reuses_the_attachment_origin() {
    let owner = TestAccount::create("sticker-reuse").await;
    let (room_id, channel_id, _) = setup_owned_channels(&owner, 1_000);
    let sticker = sticker();
    let marker = || hub_core::sticker::StickerMarker {
        title: sticker.title.clone(),
        width: sticker.width,
        height: sticker.height,
        sticker_id: sticker.sticker_id,
        pack_item: None,
    };
    let rooms = owner.app.scoped_rooms();
    let first = rooms
        .send_sticker(
            owner.device(),
            &owner.blobs,
            room_id,
            channel_id,
            sticker.bytes.clone(),
            marker(),
            None,
            1_100,
        )
        .await
        .expect("first send");
    let second = rooms
        .send_sticker(
            owner.device(),
            &owner.blobs,
            room_id,
            channel_id,
            sticker.bytes.clone(),
            marker(),
            None,
            1_200,
        )
        .await
        .expect("second send");
    let page = rooms
        .messages(
            owner.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .expect("read the channel");
    let origin = |operation_id| {
        let view = page
            .messages
            .iter()
            .find(|view| view.create_operation_id == operation_id)
            .expect("both messages are listed");
        let ScopedMessageContent::Available { attachments, .. } = &view.content else {
            panic!("a sticker message carries content");
        };
        attachments[0].origin_operation_id
    };
    assert_eq!(origin(first.operation_id), origin(second.operation_id));
}

#[tokio::test]
async fn the_space_pack_adds_lists_and_removes_items() {
    let owner = TestAccount::create("sticker-pack").await;
    let (room_id, _, expressions) = setup_owned_channels(&owner, 1_000);
    let sticker = sticker();
    let marker = hub_core::sticker::StickerMarker {
        title: sticker.title.clone(),
        width: sticker.width,
        height: sticker.height,
        sticker_id: sticker.sticker_id,
        pack_item: None,
    };
    let rooms = owner.app.scoped_rooms();
    let added = rooms
        .expressions_add_sticker(
            owner.device(),
            &owner.blobs,
            room_id,
            sticker.bytes,
            marker,
            1_100,
        )
        .await
        .expect("add the pack item");
    let pack = rooms
        .expressions_pack(owner.device(), room_id)
        .expect("list the pack");
    assert_eq!(pack.len(), 1);
    assert_eq!(pack[0].create_operation_id, added.operation_id);
    assert_eq!(pack[0].title, "wave");
    assert_eq!(
        rooms.expressions_channel(room_id).unwrap(),
        Some(expressions)
    );
    rooms
        .expressions_remove_sticker(owner.device(), room_id, added.operation_id, 1_200)
        .expect("remove the pack item");
    assert!(
        rooms
            .expressions_pack(owner.device(), room_id)
            .expect("list the pack")
            .is_empty()
    );
}

#[tokio::test]
async fn a_member_without_manage_expressions_cannot_add_a_pack_item() {
    let owner = TestAccount::create("sticker-owner-two").await;
    let member = TestAccount::create("sticker-member").await;
    let (room_id, _, _) = setup_owned_channels(&owner, 1_000);
    join(&owner, &member, room_id, 2_000).await;
    let sticker = sticker();
    let marker = hub_core::sticker::StickerMarker {
        title: sticker.title.clone(),
        width: sticker.width,
        height: sticker.height,
        sticker_id: sticker.sticker_id,
        pack_item: None,
    };
    let error = member
        .app
        .scoped_rooms()
        .expressions_add_sticker(
            member.device(),
            &member.blobs,
            room_id,
            sticker.bytes,
            marker,
            3_000,
        )
        .await
        .expect_err("a member without manage_expressions cannot add");
    assert!(matches!(
        error,
        ScopedRoomError::ExpressionsPermission { .. }
    ));
}

#[tokio::test]
async fn the_space_giphy_rating_round_trips() {
    let owner = TestAccount::create("sticker-rating").await;
    let (room_id, _, _) = setup_owned_channels(&owner, 1_000);
    let rooms = owner.app.scoped_rooms();
    assert_eq!(
        rooms.giphy_rating(room_id).expect("default rating"),
        GiphyRating::PG_13
    );
    rooms
        .set_giphy_rating(owner.device(), room_id, GiphyRating::G, 1_100)
        .expect("set the rating");
    assert_eq!(
        rooms.giphy_rating(room_id).expect("the new rating"),
        GiphyRating::G
    );
}

/// Imports the whole Space scope of `from` into `to`.
fn import_scope(from: &TestAccount, to: &TestAccount, room_id: RoomId, scope: RoomScopeIdBody) {
    let operations = authoring::fetch_scope_operations(from.app.store(), scope)
        .expect("read the source scope's operations");
    let mut objects = Vec::new();
    for operation in &operations {
        if operation.unsigned.id_body.operation_kind != RoomOperationKind::MESSAGE {
            continue;
        }
        let publication = decode_scoped_channel_publication(operation).expect("decode publication");
        let object_id = derive_channel_object_commitment_digest(&publication.commitment)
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
    let report = to
        .app
        .scoped_rooms()
        .import_operations(room_id, operations, objects)
        .expect("import the scope");
    assert!(report.rejected.is_empty(), "import rejected: {report:?}");
}

/// Admits `member` into `owner`'s Space and gives it the Space scope.
async fn join(owner: &TestAccount, member: &TestAccount, room_id: RoomId, at_ms: u64) {
    let owner_rooms = owner.app.scoped_rooms();
    let member_rooms = member.app.scoped_rooms();
    owner_rooms.register_account_authority(
        member_rooms
            .local_account_authority(room_id)
            .expect("member authority"),
    );
    member_rooms.register_account_authority(
        owner_rooms
            .local_account_authority(room_id)
            .expect("owner authority"),
    );
    let ticket = owner_rooms
        .invite(owner.device(), room_id, member.account_id(), at_ms)
        .expect("invite member");
    import_scope(owner, member, room_id, authoring::space_scope(room_id));
    let request = member_rooms
        .request_join(member.device(), &ticket, at_ms + 10)
        .expect("build join request");
    let acceptance = member_rooms
        .accept_join(member.device(), &ticket, request, at_ms + 20)
        .expect("member accepts");
    let report = owner_rooms
        .import_operations(room_id, vec![acceptance], Vec::new())
        .expect("owner imports the acceptance");
    assert!(report.rejected.is_empty(), "{report:?}");
    import_scope(owner, member, room_id, authoring::space_scope(room_id));
    let state = governance::state(&member.app, room_id).expect("member governance");
    assert!(state.is_member(member.account_id()));
}
