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

    /// The same data directory opened by a fresh `HubApp`: nothing of the
    /// old runtime survives, only what the store and the blob folder hold.
    async fn restart(self, password: &str) -> Self {
        let Self {
            _dir,
            staging,
            app,
            identity,
            unlocked,
            blobs,
        } = self;
        // The blob database is released only once its store shuts down.
        blobs.shutdown().await.expect("shut the blob store down");
        drop((unlocked, blobs, app));
        let app = Arc::new(HubApp::open(Some(_dir.path())).expect("reopen app"));
        let unlocked = app
            .unlock_local_device_password(&VaultPassword::new(password), 2)
            .expect("unlock restarted device");
        let blobs = FilesystemBlobStore::load(_dir.path().join("blobs"))
            .await
            .expect("blob store");
        Self {
            _dir,
            staging,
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

/// A wall-clock time past the loss window of anything signed or landed now:
/// a settle pass at it releases every waiting upload. Not `u64::MAX`, which
/// the physical-blob store refuses as a removal time (its GC grace would
/// overflow).
pub(super) fn after_the_loss_window() -> u64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    now + 2 * hub_core::limits::ALLOWED_CLOCK_SKEW_MS
}

/// A clean 1600x400 JPEG, told apart by `marker`. A flat image's JPEG keeps
/// only its quantized DC level, so markers a few apart can encode to the
/// same bytes (30 and 31 do): use markers far apart.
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
    assert!(
        report.rejected.is_empty() && report.pending.is_empty(),
        "sync left: {report:?}"
    );
}

/// `owner`'s Space with `member` admitted (the avatar tests' own setup).
fn setup_membership(owner: &TestAccount, member: &TestAccount, base_ms: u64) -> RoomId {
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", base_ms)
        .unwrap()
        .room_id;
    admit(owner, member, room_id, base_ms);
    room_id
}

/// Lets `member` into `owner`'s Space `room_id`: an invite, the join, and the
/// acceptance imported back, signed from `base_ms` on.
fn admit(owner: &TestAccount, member: &TestAccount, room_id: RoomId, base_ms: u64) {
    introduce(owner, member, room_id);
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
}

/// Registers each account's authority in `room_id` with the other.
fn introduce(one: &TestAccount, other: &TestAccount, room_id: RoomId) {
    one.app.scoped_rooms().register_account_authority(
        other
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    other.app.scoped_rooms().register_account_authority(
        one.app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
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
    // The clear's upload waits out the loss window (2026-11-30 review).
    super::space_covers::release_settled_image_uploads(&owner.app, after_the_loss_window());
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

/// 2026-11-30 review: a reader validates the bytes it opened. A cover whose
/// record says a 1600x400 JPEG but whose bytes are a 4000x4000 PNG (a
/// decompression bomb past the cover bounds), or a small PNG (another format
/// and size), is refused on read; the channel reads on.
#[tokio::test]
async fn a_cover_whose_bytes_are_not_its_record_is_refused_on_read() {
    use hub_core::room_metadata::{
        RoomAvatarContentRef, RoomAvatarMediaType, derive_room_branding_blob_hash,
        derive_room_branding_id,
    };
    use image::codecs::png::PngEncoder;
    let owner = TestAccount::create("covers-owner-5").await;
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap()
        .room_id;
    let png = |side: u32| {
        let mut encoded = Vec::new();
        PngEncoder::new(&mut encoded)
            .write_image(
                &vec![0; (side * side) as usize],
                side,
                side,
                ExtendedColorType::L8,
            )
            .expect("encode png");
        encoded
    };
    for (index, bytes) in [png(4_000), png(4)].into_iter().enumerate() {
        assert!(bytes.len() <= hub_core::limits::ROOM_COVER_ENCODED_BYTES);
        let claimed = RoomAvatarContentRef {
            version: hub_core::wire::WireVersion::new(),
            branding_id: derive_room_branding_id(&bytes),
            blob_hash: derive_room_branding_blob_hash(&bytes),
            encoded_bytes: bytes.len() as u32,
            media_type: RoomAvatarMediaType::JPEG,
            pixel_width: 1_600,
            pixel_height: 400,
        };
        owner
            .app
            .scoped_rooms()
            .set_cover_unchecked(
                owner.device(),
                &owner.blobs,
                room_id,
                CoverSlot::SpaceBanner,
                claimed,
                bytes,
                owner.staging.path(),
                1_100 + index as u64 * 100,
            )
            .await
            .expect("a hostile client signs it");
        let read = owner
            .app
            .scoped_rooms()
            .cover_image(&owner.blobs, room_id, CoverSlot::SpaceBanner)
            .await;
        assert!(
            matches!(
                read,
                Err(ScopedRoomError::SpaceAvatarImage(_) | ScopedRoomError::ImageMismatch { .. })
            ),
            "{read:?}"
        );
    }
}

/// The avatar's read path runs the same check: bytes that decode as another
/// image than the record names are refused.
#[tokio::test]
async fn an_avatar_whose_bytes_are_not_its_record_is_refused() {
    use hub_core::room_metadata::RoomAvatarMediaType;
    let room_id = RoomId::from_bytes([3; 32]);
    let bytes = cover_jpeg(1);
    let mut claimed = hub_net::validate_room_cover(bytes.clone())
        .unwrap()
        .reference()
        .clone();
    let exact = super::space_avatar::verify_opened_image(
        room_id,
        bytes.clone(),
        &claimed,
        hub_net::validate_room_cover,
    )
    .await
    .unwrap();
    assert_eq!(exact, bytes);
    claimed.media_type = RoomAvatarMediaType::PNG;
    assert!(matches!(
        super::space_avatar::verify_opened_image(
            room_id,
            bytes.clone(),
            &claimed,
            hub_net::validate_room_cover
        )
        .await,
        Err(ScopedRoomError::ImageMismatch { .. })
    ));
    // 1600 wide is past the avatar's own bounds.
    assert!(matches!(
        super::space_avatar::verify_opened_image(
            room_id,
            bytes,
            &claimed,
            hub_net::validate_room_avatar
        )
        .await,
        Err(ScopedRoomError::SpaceAvatarImage(_))
    ));
}

/// 2026-11-30 review: a member that fetched an image keeps no copy of it
/// once a newer record replaces it -- a channel cover, the banner and the
/// avatar alike -- when the newer record lands on its device.
#[tokio::test]
async fn a_member_keeps_no_copy_of_a_replaced_image() {
    use hub_store::{PhysicalBlobOwner, PhysicalBlobOwnerKind};
    let owner = TestAccount::create("covers-owner-6").await;
    let member = TestAccount::create("covers-member-6").await;
    let room_id = setup_membership(&owner, &member, 1_000);
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "lounge", 1_100)
        .unwrap();
    let channel = CoverSlot::Channel(channel_id);
    for (slot, at) in [(channel, 1_200), (CoverSlot::SpaceBanner, 1_300)] {
        owner
            .set(room_id, slot, Some(cover_jpeg(20)), (50, 50), at)
            .await
            .unwrap();
    }
    owner
        .app
        .scoped_rooms()
        .set_space_avatar(
            owner.device(),
            &owner.blobs,
            room_id,
            cover_jpeg_sized(64, 64, 30),
            owner.staging.path(),
            1_400,
        )
        .await
        .unwrap();
    let sync = |into: &TestAccount| {
        sync_scope(&owner, into, room_id, authoring::space_scope(room_id));
        sync_scope(
            &owner,
            into,
            room_id,
            authoring::channel_scope(room_id, channel_id),
        );
    };
    sync(&member);

    // The member holds a fetched copy of each, as the fetcher leaves it.
    let rooms = member.app.scoped_rooms();
    let mut fetched = Vec::new();
    for slot in [channel, CoverSlot::SpaceBanner] {
        let reference = rooms
            .current_cover_reference(room_id, slot)
            .unwrap()
            .unwrap();
        fetched.push((
            reference.content_id,
            reference.ciphertext_blob_hash,
            reference.ciphertext_bytes,
        ));
    }
    let avatar = rooms
        .current_space_avatar_reference(room_id)
        .unwrap()
        .unwrap();
    fetched.push((
        avatar.content_id,
        avatar.ciphertext_blob_hash,
        avatar.ciphertext_bytes,
    ));
    for (content_id, hash, bytes) in &fetched {
        member
            .app
            .store()
            .physical_blobs()
            .add_owner(
                PhysicalBlobKey::from_bytes(*hash.as_bytes()),
                *bytes,
                PhysicalBlobOwner {
                    kind: PhysicalBlobOwnerKind::ScopedAttachmentCopy(*content_id),
                },
                1_450,
            )
            .unwrap();
    }

    // The owner replaces all three with images unlike the first (a uniform
    // shade one step away encodes to the same JPEG); the member's copies go
    // when it lands.
    for (slot, at) in [(channel, 1_500), (CoverSlot::SpaceBanner, 1_600)] {
        owner
            .set(room_id, slot, Some(cover_jpeg(200)), (50, 50), at)
            .await
            .unwrap();
    }
    owner
        .app
        .scoped_rooms()
        .set_space_avatar(
            owner.device(),
            &owner.blobs,
            room_id,
            cover_jpeg_sized(64, 64, 230),
            owner.staging.path(),
            1_700,
        )
        .await
        .unwrap();
    sync(&member);
    let mut kept = Vec::new();
    for (index, (_, hash, _)) in fetched.iter().enumerate() {
        let key = PhysicalBlobKey::from_bytes(*hash.as_bytes());
        let owners = member.app.store().physical_blobs().owners(key, 4).unwrap();
        if !owners.is_empty() {
            kept.push(index);
        }
    }
    assert!(kept.is_empty(), "replaced images {kept:?} kept a copy");
    // 5B-2: only an uploader waits to release its upload; a member notes none.
    assert!(
        member
            .app
            .store()
            .space_image_releases()
            .unwrap()
            .is_empty(),
        "a member that uploaded nothing keeps no release rows"
    );
    // 5B-3: the owner's replaced uploads wait from when the replacements
    // landed here, not from their signed times (backdated to 1970 in this
    // test), so none has settled yet.
    assert_eq!(
        owner.app.store().space_image_releases().unwrap().len(),
        3,
        "a backdated replacement does not settle early"
    );
    super::space_covers::release_settled_image_uploads(&owner.app, after_the_loss_window());
    // Once settled, the owner keeps none of its replaced uploads either.
    for (_, hash, _) in &fetched {
        let key = PhysicalBlobKey::from_bytes(*hash.as_bytes());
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
}

/// A clean JPEG of `width`x`height`, told apart by `marker`.
fn cover_jpeg_sized(width: u32, height: u32, marker: u8) -> Vec<u8> {
    let pixels = vec![marker; (width * height * 3) as usize];
    let mut encoded = Vec::new();
    JpegEncoder::new_with_quality(&mut encoded, 60)
        .write_image(&pixels, width, height, ExtendedColorType::Rgb8)
        .expect("encode jpeg");
    encoded
}

/// 2026-11-30 review: the uploader keeps its own original while the record
/// that replaced it is inside the loss window. Members hold `edit_info`
/// through Everyone; one sets the banner, another replaces it, and the
/// owner's reduction of `edit_info` -- concurrent with the replacement, so
/// not in its causal past, and signed before it by more than the window --
/// reaches the uploader after the replacement. It re-judges the replacement
/// (ADR 0066) and the original shows again: still held, and readable. (A
/// loss whose author had already seen the replacement does not take it,
/// however early it is dated, so the reduction must not be authored after
/// the replacement reached its author.)
#[tokio::test]
async fn an_unsettled_replacement_keeps_the_uploaders_original() {
    use hub_core::{limits::ALLOWED_CLOCK_SKEW_MS, room_permissions::RoomPermissions};
    use hub_room::GovernanceView;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let start = now - 10 * ALLOWED_CLOCK_SKEW_MS;
    let owner = TestAccount::create("covers-owner-7").await;
    let uploader = TestAccount::create("covers-member-7").await;
    let replacer = TestAccount::create("covers-replacer-7").await;
    let room_id = setup_membership(&owner, &uploader, start);
    introduce(&uploader, &replacer, room_id);
    admit(&owner, &replacer, room_id, start + 40);
    let space = authoring::space_scope(room_id);
    let base = super::governance::state(&owner.app, room_id)
        .unwrap()
        .everyone_permissions()
        .standing;
    owner
        .app
        .scoped_rooms()
        .set_everyone_permissions(
            owner.device(),
            room_id,
            base.union(RoomPermissions::EDIT_INFO),
            start + 100,
        )
        .unwrap();
    sync_scope(&owner, &uploader, room_id, space);
    sync_scope(&owner, &replacer, room_id, space);
    let original = cover_jpeg(20);
    uploader
        .set(
            room_id,
            CoverSlot::SpaceBanner,
            Some(original.clone()),
            (50, 50),
            start + 200,
        )
        .await
        .unwrap();
    let held = uploader
        .app
        .scoped_rooms()
        .current_cover_reference(room_id, CoverSlot::SpaceBanner)
        .unwrap()
        .unwrap();
    let key = PhysicalBlobKey::from_bytes(*held.ciphertext_blob_hash.as_bytes());
    sync_scope(&uploader, &replacer, room_id, space);
    sync_scope(&uploader, &owner, room_id, space);

    // The owner takes edit_info back, signed long before the replacement and
    // before it has seen it.
    owner
        .app
        .scoped_rooms()
        .set_everyone_permissions(owner.device(), room_id, base, start + 300)
        .unwrap();

    // The other member, not yet holding the reduction, replaces the banner a
    // moment ago, inside the loss window.
    replacer
        .set(
            room_id,
            CoverSlot::SpaceBanner,
            Some(cover_jpeg(200)),
            (50, 50),
            now - ALLOWED_CLOCK_SKEW_MS / 3,
        )
        .await
        .unwrap();
    sync_scope(&replacer, &uploader, room_id, space);
    let replaced = uploader
        .app
        .scoped_rooms()
        .current_cover_reference(room_id, CoverSlot::SpaceBanner)
        .unwrap()
        .unwrap();
    assert_ne!(replaced.ciphertext_blob_hash, held.ciphertext_blob_hash);
    assert!(
        uploader.app.store().physical_blobs().is_held(key).unwrap(),
        "the original stays while its replacement is unsettled"
    );

    // The reduction reaches the uploader and re-judges the replacement.
    sync_scope(&owner, &uploader, room_id, space);
    let shown = uploader
        .app
        .scoped_rooms()
        .current_cover_reference(room_id, CoverSlot::SpaceBanner)
        .unwrap()
        .unwrap();
    assert_eq!(shown.ciphertext_blob_hash, held.ciphertext_blob_hash);
    super::space_covers::release_settled_image_uploads(&uploader.app, after_the_loss_window());
    assert!(uploader.app.store().physical_blobs().is_held(key).unwrap());
    let image = uploader
        .app
        .scoped_rooms()
        .cover_image(&uploader.blobs, room_id, CoverSlot::SpaceBanner)
        .await
        .unwrap()
        .expect("the original shows again");
    assert_eq!(image.encoded, original);
}

/// 2026-12-02: the wait for a replacement to settle is durable. The owner
/// replaces its own banner, the app restarts inside the loss window, and the
/// fresh runtime still releases the replaced upload once the window passes.
#[tokio::test]
async fn a_restart_inside_the_wait_still_releases_the_replaced_upload() {
    use hub_core::limits::ALLOWED_CLOCK_SKEW_MS;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let owner = TestAccount::create("covers-owner-8").await;
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", now - 1_000)
        .unwrap()
        .room_id;
    let slot = CoverSlot::SpaceBanner;
    owner
        .set(room_id, slot, Some(cover_jpeg(30)), (50, 50), now - 900)
        .await
        .unwrap();
    let first = owner
        .app
        .scoped_rooms()
        .current_cover_reference(room_id, slot)
        .unwrap()
        .unwrap();
    let key = PhysicalBlobKey::from_bytes(*first.ciphertext_blob_hash.as_bytes());
    owner
        .set(room_id, slot, Some(cover_jpeg(130)), (50, 50), now - 800)
        .await
        .unwrap();
    assert!(
        owner.app.store().physical_blobs().is_held(key).unwrap(),
        "kept while the replacement settles"
    );
    assert_eq!(owner.app.store().space_image_releases().unwrap().len(), 1);

    let owner = owner.restart("covers-owner-8").await;
    super::space_covers::release_settled_image_uploads(&owner.app, now);
    assert!(
        owner.app.store().physical_blobs().is_held(key).unwrap(),
        "still inside the window after the restart"
    );
    super::space_covers::release_settled_image_uploads(&owner.app, now + 2 * ALLOWED_CLOCK_SKEW_MS);
    assert!(
        !owner.app.store().physical_blobs().is_held(key).unwrap(),
        "released after the restart"
    );
    assert!(owner.app.store().space_image_releases().unwrap().is_empty());
}
