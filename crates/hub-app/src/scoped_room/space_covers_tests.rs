//! 2026-11-29 covers: a channel's cover and the Space's banner, authored,
//! custodied, listed and read through [`super::ScopedRoomUseCases`] with a
//! real [`FilesystemBlobStore`]; no network session (the fetch over a
//! session is the avatar's own path, `fetch_and_keep`, unchanged).

use std::sync::Arc;

use hub_core::ids::{AccountId, RoomId};
use hub_crypto::{CoverSlot, DeviceKeyBundle, VaultPassword};
use hub_net::FilesystemBlobStore;
use hub_store::{LocalIdentity, PhysicalBlobKey};
use image::{ExtendedColorType, ImageEncoder, codecs::jpeg::JpegEncoder};

use crate::{HubApp, InitialVaultProtector, UnlockedLocalDevice};

use super::{ScopedRoomError, authoring};

struct TestAccount {
    _dir: tempfile::TempDir,
    staging: tempfile::TempDir,
    app: Arc<HubApp>,
    identity: LocalIdentity,
    unlocked: UnlockedLocalDevice,
    blobs: FilesystemBlobStore,
}

impl TestAccount {
    async fn create(password: &str) -> Self {
        let dir = tempfile::tempdir().expect("data directory");
        let app = Arc::new(HubApp::open(Some(dir.path())).expect("open app"));
        let vault_password = VaultPassword::new(password);
        let outcome = app
            .create_account(InitialVaultProtector::Password(&vault_password))
            .expect("create account");
        let identity = outcome.account().identity();
        let unlocked = app
            .unlock_local_device_password(&vault_password, 1)
            .expect("unlock device");
        let blobs = FilesystemBlobStore::load(dir.path().join("blobs"))
            .await
            .expect("blob store");
        Self {
            _dir: dir,
            staging: tempfile::tempdir().expect("staging"),
            app,
            identity,
            unlocked,
            blobs,
        }
    }

    fn device(&self) -> &DeviceKeyBundle {
        self.unlocked.signing_device()
    }

    fn account_id(&self) -> AccountId {
        self.identity.account_id()
    }

    async fn set(
        &self,
        room_id: RoomId,
        slot: CoverSlot,
        encoded: Option<Vec<u8>>,
        focal: (u8, u8),
        now_ms: u64,
    ) -> Result<hub_core::ids::RoomOperationId, ScopedRoomError> {
        self.app
            .scoped_rooms()
            .set_cover(
                self.device(),
                &self.blobs,
                room_id,
                slot,
                encoded,
                focal.0,
                focal.1,
                self.staging.path(),
                now_ms,
            )
            .await
    }
}

/// A clean 1600x400 JPEG, told apart by `marker`.
fn cover_jpeg(marker: u8) -> Vec<u8> {
    let pixels = vec![marker; 1600 * 400 * 3];
    let mut encoded = Vec::new();
    JpegEncoder::new_with_quality(&mut encoded, 60)
        .write_image(&pixels, 1600, 400, ExtendedColorType::Rgb8)
        .expect("encode cover");
    encoded
}

fn sync_scope(
    from: &TestAccount,
    into: &TestAccount,
    room_id: RoomId,
    scope: hub_core::room_scope::RoomScopeIdBody,
) {
    let report = into
        .app
        .scoped_rooms()
        .import_operations(
            room_id,
            authoring::fetch_scope_operations(from.app.store(), scope).unwrap(),
            Vec::new(),
        )
        .unwrap();
    assert!(report.rejected.is_empty(), "sync rejected: {report:?}");
}

/// `owner`'s Space with `member` admitted (the avatar tests' own setup).
fn setup_membership(owner: &TestAccount, member: &TestAccount, base_ms: u64) -> RoomId {
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", base_ms)
        .unwrap()
        .room_id;
    member.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    owner.app.scoped_rooms().register_account_authority(
        member
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room_id, member.account_id(), base_ms + 10)
        .unwrap();
    sync_scope(owner, member, room_id, authoring::space_scope(room_id));
    let request = member
        .app
        .scoped_rooms()
        .request_join(member.device(), &ticket, base_ms + 20)
        .unwrap();
    let accept = member
        .app
        .scoped_rooms()
        .accept_join(member.device(), &ticket, request, base_ms + 30)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![accept], Vec::new())
        .unwrap();
    room_id
}

#[tokio::test]
async fn the_owner_sets_a_banner_and_a_cover_and_reads_them_back() {
    let owner = TestAccount::create("covers-owner-1").await;
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap()
        .room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "lounge", 1_050)
        .unwrap();

    let banner_source = cover_jpeg(40);
    let banner = owner
        .set(
            room_id,
            CoverSlot::SpaceBanner,
            Some(banner_source.clone()),
            (20, 30),
            1_100,
        )
        .await
        .expect("banner");
    let cover_source = cover_jpeg(90);
    let cover = owner
        .set(
            room_id,
            CoverSlot::Channel(channel_id),
            Some(cover_source.clone()),
            (70, 10),
            1_200,
        )
        .await
        .expect("cover");

    let spaces = owner.app.scoped_rooms().list_spaces().unwrap();
    let summary = spaces.iter().find(|s| s.room_id == room_id).unwrap();
    let listed = summary.banner.as_ref().expect("banner listed");
    assert_eq!(listed.operation_id, banner);
    assert_eq!((listed.focal_x, listed.focal_y), (20, 30));
    assert_eq!((listed.pixel_width, listed.pixel_height), (1600, 400));
    assert!(listed.available);
    assert_eq!(listed.media_type, "image/jpeg");

    let channels = owner.app.scoped_rooms().channels(room_id).unwrap();
    let channel = channels
        .iter()
        .find(|c| c.channel_id == channel_id)
        .unwrap();
    let listed = channel.cover.as_ref().expect("cover listed");
    assert_eq!(listed.operation_id, cover);
    assert_eq!((listed.focal_x, listed.focal_y), (70, 10));
    // Another channel has none.
    assert!(
        channels
            .iter()
            .filter(|c| c.channel_id != channel_id)
            .all(|c| c.cover.is_none())
    );

    let rooms = owner.app.scoped_rooms();
    let read = rooms
        .cover_image(&owner.blobs, room_id, CoverSlot::SpaceBanner)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(read.encoded, banner_source);
    let read = rooms
        .cover_image(&owner.blobs, room_id, CoverSlot::Channel(channel_id))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(read.encoded, cover_source);
}

#[tokio::test]
async fn moving_the_focal_point_keeps_the_image_and_a_clear_releases_it() {
    let owner = TestAccount::create("covers-owner-2").await;
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap()
        .room_id;
    let slot = CoverSlot::SpaceBanner;
    // Nothing to keep yet.
    assert!(matches!(
        owner.set(room_id, slot, None, (1, 1), 1_050).await,
        Err(ScopedRoomError::NoCover { .. })
    ));
    owner
        .set(room_id, slot, Some(cover_jpeg(5)), (10, 10), 1_100)
        .await
        .unwrap();
    let rooms = owner.app.scoped_rooms();
    let first = rooms
        .current_cover_reference(room_id, slot)
        .unwrap()
        .unwrap();
    let moved = owner
        .set(room_id, slot, None, (80, 90), 1_200)
        .await
        .unwrap();
    let after = rooms
        .current_cover_reference(room_id, slot)
        .unwrap()
        .unwrap();
    assert_eq!(after.operation_id, moved);
    assert_eq!(after.ciphertext_blob_hash, first.ciphertext_blob_hash);
    // The same image again is reused, not encrypted afresh.
    owner
        .set(room_id, slot, Some(cover_jpeg(5)), (80, 90), 1_300)
        .await
        .unwrap();
    let again = rooms
        .current_cover_reference(room_id, slot)
        .unwrap()
        .unwrap();
    assert_eq!(again.ciphertext_blob_hash, first.ciphertext_blob_hash);
    let key = PhysicalBlobKey::from_bytes(*first.ciphertext_blob_hash.as_bytes());
    assert!(owner.app.store().physical_blobs().is_held(key).unwrap());

    rooms
        .clear_cover(owner.device(), room_id, slot, 1_400)
        .unwrap();
    assert!(
        rooms
            .current_cover_reference(room_id, slot)
            .unwrap()
            .is_none()
    );
    assert!(
        rooms
            .cover_image(&owner.blobs, room_id, slot)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        owner
            .app
            .store()
            .physical_blobs()
            .owners(key, 4)
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn a_cover_with_metadata_or_past_its_bounds_is_refused_before_anything_is_signed() {
    let owner = TestAccount::create("covers-owner-3").await;
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap()
        .room_id;
    let mut exif = cover_jpeg(3);
    exif.splice(2..2, [0xff, 0xe1, 0, 8, b'E', b'x', b'i', b'f', 0, 0]);
    let result = owner
        .set(room_id, CoverSlot::SpaceBanner, Some(exif), (0, 0), 1_100)
        .await;
    assert!(
        matches!(result, Err(ScopedRoomError::SpaceAvatarImage(_))),
        "{result:?}"
    );
    let result = owner
        .set(
            room_id,
            CoverSlot::SpaceBanner,
            Some(cover_jpeg(3)),
            (101, 0),
            1_200,
        )
        .await;
    assert!(
        matches!(result, Err(ScopedRoomError::ControlShape(_))),
        "{result:?}"
    );
    assert!(
        owner
            .app
            .scoped_rooms()
            .list_spaces()
            .unwrap()
            .iter()
            .all(|space| space.banner.is_none())
    );
}

#[tokio::test]
async fn a_member_sees_a_cover_unavailable_until_fetched_and_may_not_set_one() {
    let owner = TestAccount::create("covers-owner-4").await;
    let member = TestAccount::create("covers-member-4").await;
    let room_id = setup_membership(&owner, &member, 1_000);
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "lounge", 1_100)
        .unwrap();
    owner
        .set(
            room_id,
            CoverSlot::Channel(channel_id),
            Some(cover_jpeg(7)),
            (50, 50),
            1_200,
        )
        .await
        .unwrap();
    owner
        .set(
            room_id,
            CoverSlot::SpaceBanner,
            Some(cover_jpeg(8)),
            (50, 50),
            1_300,
        )
        .await
        .unwrap();
    sync_scope(&owner, &member, room_id, authoring::space_scope(room_id));
    sync_scope(
        &owner,
        &member,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );

    let rooms = member.app.scoped_rooms();
    let banner = rooms
        .list_spaces()
        .unwrap()
        .into_iter()
        .find(|space| space.room_id == room_id)
        .and_then(|space| space.banner)
        .expect("banner listed");
    assert!(!banner.available);
    let cover = rooms
        .channels(room_id)
        .unwrap()
        .into_iter()
        .find(|channel| channel.channel_id == channel_id)
        .and_then(|channel| channel.cover)
        .expect("cover listed");
    assert!(!cover.available);
    // Never brick: the image is simply not here yet; the channel reads on.
    for slot in [CoverSlot::SpaceBanner, CoverSlot::Channel(channel_id)] {
        assert!(matches!(
            rooms.cover_image(&member.blobs, room_id, slot).await,
            Err(ScopedRoomError::CoverNotDownloaded { .. })
        ));
        let reference = rooms
            .current_cover_reference(room_id, slot)
            .unwrap()
            .unwrap();
        assert!(!reference.available);
        assert_eq!(reference.author_account_id, Some(owner.account_id()));
    }
    assert!(
        rooms
            .channels(room_id)
            .unwrap()
            .iter()
            .any(|c| c.channel_id == channel_id)
    );

    // The owner serves both to the member on a session permit, named by the
    // record that set each; a stale record names nothing it serves.
    let owner_rooms = owner.app.scoped_rooms();
    for slot in [CoverSlot::SpaceBanner, CoverSlot::Channel(channel_id)] {
        let reference = owner_rooms
            .current_cover_reference(room_id, slot)
            .unwrap()
            .unwrap();
        let outcome = owner_rooms
            .resolve_scoped_attachment_permit(
                room_id,
                member.account_id(),
                reference.operation_id,
                None,
            )
            .unwrap();
        assert_eq!(
            outcome,
            super::attachment_permit::ScopedAttachmentPermitOutcome::Granted {
                channel_id: match slot {
                    CoverSlot::SpaceBanner => None,
                    CoverSlot::Channel(channel_id) => Some(channel_id),
                },
                content_id: reference.content_id,
                ciphertext_blob_hash: reference.ciphertext_blob_hash,
                ciphertext_bytes: reference.ciphertext_bytes,
            }
        );
    }
    let stale = owner_rooms
        .current_cover_reference(room_id, CoverSlot::Channel(channel_id))
        .unwrap()
        .unwrap()
        .operation_id;
    owner
        .set(
            room_id,
            CoverSlot::Channel(channel_id),
            Some(cover_jpeg(11)),
            (50, 50),
            1_350,
        )
        .await
        .unwrap();
    assert!(!matches!(
        owner_rooms
            .resolve_scoped_attachment_permit(room_id, member.account_id(), stale, None)
            .unwrap(),
        super::attachment_permit::ScopedAttachmentPermitOutcome::Granted { .. }
    ));

    // The default member mask holds neither edit_info nor manage_space.
    let refused = member
        .set(
            room_id,
            CoverSlot::SpaceBanner,
            Some(cover_jpeg(9)),
            (0, 0),
            1_400,
        )
        .await;
    assert!(
        matches!(refused, Err(ScopedRoomError::Rejected(_))),
        "{refused:?}"
    );
}
