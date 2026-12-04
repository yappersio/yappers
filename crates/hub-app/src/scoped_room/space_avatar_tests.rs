//! In-process tests for ADR 0055 plan slice S24b, owner decision 22: the
//! members-only Space avatar's local path -- authoring, local custody and
//! projection -- exercised purely through [`super::ScopedRoomUseCases`] and
//! a real [`FilesystemBlobStore`] on a temp directory, the same way
//! [`super::attachment_tests`] builds one. No network session anywhere in
//! this file.
//!
//! `TestAccount`/`setup_space`/`setup_space_membership` are trimmed,
//! independent copies of `attachment_tests`'s/`projection_tests`'s own
//! same-named helpers -- see `attachment_tests`'s own doc comment for why
//! sibling test modules in this crate each keep their own copy.

use std::sync::Arc;

use hub_core::ids::{AccountId, CiphertextBlobHash, RoomId};
use hub_crypto::{DeviceKeyBundle, VaultPassword, derive_space_avatar_content_id};
use hub_net::FilesystemBlobStore;
use hub_room::ScopedRejectReason;
use hub_store::{LocalIdentity, PhysicalBlobKey};
use image::{ExtendedColorType, ImageEncoder, codecs::png::PngEncoder};

use crate::{HubApp, InitialVaultProtector, UnlockedLocalDevice};

use super::{ScopedRoomError, authoring};

struct TestAccount {
    _dir: tempfile::TempDir,
    _staging_dir: tempfile::TempDir,
    app: Arc<HubApp>,
    /// Backs `Self::account_id`, needed by the two-account tests to name
    /// the member being invited/checked.
    identity: LocalIdentity,
    unlocked: UnlockedLocalDevice,
    blobs: FilesystemBlobStore,
}

impl TestAccount {
    async fn create(password: &str) -> Self {
        let dir = tempfile::tempdir().expect("create test data directory");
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
            .expect("load blob store");
        let staging_dir = tempfile::tempdir().expect("create staging directory");
        Self {
            _dir: dir,
            _staging_dir: staging_dir,
            app,
            identity,
            unlocked,
            blobs,
        }
    }

    fn device(&self) -> &DeviceKeyBundle {
        self.unlocked.signing_device()
    }

    fn staging_dir(&self) -> &std::path::Path {
        self._staging_dir.path()
    }

    fn account_id(&self) -> AccountId {
        self.identity.account_id()
    }
}

/// Creates a Space as `owner` alone. Consumes `base_ms`.
fn setup_space(owner: &TestAccount, base_ms: u64) -> RoomId {
    owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", base_ms)
        .unwrap()
        .room_id
}

/// [`setup_space`], plus admits `member`'s accepted join -- the minimal
/// setup a member-visibility test needs, mirroring
/// `super::projection_tests::setup_space_membership`. Consumes
/// `base_ms .. base_ms + 30`.
fn setup_space_membership(owner: &TestAccount, member: &TestAccount, base_ms: u64) -> RoomId {
    let member_account = member.account_id();
    let room_id = setup_space(owner, base_ms);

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
        .invite(owner.device(), room_id, member_account, base_ms + 10)
        .unwrap();
    sync_space_scope(owner, member, room_id);

    let request = member
        .app
        .scoped_rooms()
        .request_join(member.device(), &ticket, base_ms + 20)
        .unwrap();
    let accept_op = member
        .app
        .scoped_rooms()
        .accept_join(member.device(), &ticket, request, base_ms + 30)
        .unwrap();
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![accept_op.clone()], Vec::new())
        .unwrap();
    assert!(report.admitted.contains(&accept_op.unsigned.operation_id));

    room_id
}

/// Syncs `room_id`'s current Space-governance operations from `from` into
/// `into`'s own store -- the manual re-sync a member needs after the owner
/// authors something new post-membership (no network session exists in this
/// file to deliver it live).
fn sync_space_scope(from: &TestAccount, into: &TestAccount, room_id: RoomId) {
    let report = into
        .app
        .scoped_rooms()
        .import_operations(
            room_id,
            authoring::fetch_scope_operations(from.app.store(), authoring::space_scope(room_id))
                .unwrap(),
            Vec::new(),
        )
        .unwrap();
    assert!(
        report.rejected.is_empty(),
        "space sync rejected: {report:?}"
    );
}

/// A deterministic 2x3 RGBA8 PNG, distinct per `marker` -- the same shape
/// `super::attachment_tests`'s sibling files and
/// `crate::account_room_join_tests::autonomous_avatar_png` already use.
fn avatar_png(marker: u8) -> Vec<u8> {
    let mut encoded = Vec::new();
    PngEncoder::new(&mut encoded)
        .write_image(&[marker; 24], 2, 3, ExtendedColorType::Rgba8)
        .expect("encode deterministic avatar png");
    encoded
}

#[tokio::test]
async fn owner_sets_avatar_and_sees_it_available() {
    let owner = TestAccount::create("s24b-owner-1").await;
    let room_id = setup_space(&owner, 1_000);
    let source = avatar_png(7);

    let operation_id = owner
        .app
        .scoped_rooms()
        .set_space_avatar(
            owner.device(),
            &owner.blobs,
            room_id,
            source.clone(),
            owner.staging_dir(),
            1_100,
        )
        .await
        .expect("owner sets the space avatar");

    let spaces = owner.app.scoped_rooms().list_spaces().unwrap();
    let summary = spaces
        .iter()
        .find(|summary| summary.room_id == room_id)
        .expect("space listed");
    let avatar = summary.avatar.as_ref().expect("avatar summary present");
    assert_eq!(avatar.operation_id, operation_id);
    assert!(avatar.available, "{avatar:?}");
    assert_eq!(avatar.media_type, "image/png");
    assert_eq!(avatar.pixel_width, 2);
    assert_eq!(avatar.pixel_height, 3);
    assert_eq!(avatar.encoded_bytes, source.len() as u32);

    let image = owner
        .app
        .scoped_rooms()
        .space_avatar_image(&owner.blobs, room_id)
        .await
        .unwrap()
        .expect("avatar image present");
    assert_eq!(image.encoded, source);
    assert_eq!(image.media_type, "image/png");
    assert_eq!(image.pixel_width, 2);
    assert_eq!(image.pixel_height, 3);
}

#[tokio::test]
async fn member_sees_avatar_not_available_until_fetched() {
    let owner = TestAccount::create("s24b-owner-2").await;
    let member = TestAccount::create("s24b-member-2").await;
    let room_id = setup_space_membership(&owner, &member, 1_000);

    owner
        .app
        .scoped_rooms()
        .set_space_avatar(
            owner.device(),
            &owner.blobs,
            room_id,
            avatar_png(9),
            owner.staging_dir(),
            1_100,
        )
        .await
        .expect("owner sets the space avatar");
    sync_space_scope(&owner, &member, room_id);

    let spaces = member.app.scoped_rooms().list_spaces().unwrap();
    let summary = spaces
        .iter()
        .find(|summary| summary.room_id == room_id)
        .expect("space listed");
    let avatar = summary.avatar.as_ref().expect("avatar summary present");
    assert!(!avatar.available, "{avatar:?}");

    let result = member
        .app
        .scoped_rooms()
        .space_avatar_image(&member.blobs, room_id)
        .await;
    assert!(
        matches!(
            result,
            Err(ScopedRoomError::SpaceAvatarNotDownloaded { room_id: reported })
                if reported == room_id
        ),
        "{result:?}"
    );
}

/// QA 2026-12-04: a member's Space list carries the icon's summary, so a
/// `SPACE_AVATAR_SET` that arrives from the owner wakes the list; before, the
/// member kept showing the old icon.
#[tokio::test]
async fn an_arriving_avatar_wakes_the_member_space_list() {
    let owner = TestAccount::create("s24b-owner-wake").await;
    let member = TestAccount::create("s24b-member-wake").await;
    let room_id = setup_space_membership(&owner, &member, 1_000);
    for (marker, now_ms) in [(5, 1_100), (6, 1_200)] {
        owner
            .app
            .scoped_rooms()
            .set_space_avatar(
                owner.device(),
                &owner.blobs,
                room_id,
                avatar_png(marker),
                owner.staging_dir(),
                now_ms,
            )
            .await
            .expect("owner sets the space avatar");
        let mut invalidations = member.app.subscribe_state_invalidations();
        sync_space_scope(&owner, &member, room_id);
        let mut woke = false;
        while let Ok(event) = invalidations.try_recv() {
            woke |= event
                .scopes
                .as_ref()
                .contains(&crate::StateInvalidationScope::SpaceList);
        }
        assert!(
            woke,
            "the member's Space list was not woken by icon {marker}"
        );
    }
}

#[tokio::test]
async fn member_without_manage_space_is_refused_before_any_blob_work() {
    let owner = TestAccount::create("s24b-owner-3").await;
    let member = TestAccount::create("s24b-member-3").await;
    let room_id = setup_space_membership(&owner, &member, 1_000);

    let hashes_before = member.blobs.list_ciphertext_hashes().await.unwrap();

    let result = member
        .app
        .scoped_rooms()
        .set_space_avatar(
            member.device(),
            &member.blobs,
            room_id,
            avatar_png(3),
            member.staging_dir(),
            1_100,
        )
        .await;
    assert!(
        matches!(
            result,
            Err(ScopedRoomError::Rejected(
                ScopedRejectReason::SpaceAvatarPermissionDenied
            ))
        ),
        "{result:?}"
    );

    // No blob work at all: a refused permission check leaves no orphaned
    // ciphertext behind, not even a durable owner row for one.
    let hashes_after = member.blobs.list_ciphertext_hashes().await.unwrap();
    assert_eq!(
        hashes_before, hashes_after,
        "a refused set_space_avatar must import no ciphertext"
    );

    let spaces = member.app.scoped_rooms().list_spaces().unwrap();
    let summary = spaces
        .iter()
        .find(|summary| summary.room_id == room_id)
        .expect("space listed");
    assert!(summary.avatar.is_none());
}

#[tokio::test]
async fn invalid_image_bytes_are_refused() {
    let owner = TestAccount::create("s24b-owner-4").await;
    let room_id = setup_space(&owner, 1_000);

    let result = owner
        .app
        .scoped_rooms()
        .set_space_avatar(
            owner.device(),
            &owner.blobs,
            room_id,
            b"not an image".to_vec(),
            owner.staging_dir(),
            1_100,
        )
        .await;
    assert!(
        matches!(result, Err(ScopedRoomError::SpaceAvatarImage(_))),
        "{result:?}"
    );

    let spaces = owner.app.scoped_rooms().list_spaces().unwrap();
    let summary = spaces
        .iter()
        .find(|summary| summary.room_id == room_id)
        .expect("space listed");
    assert!(summary.avatar.is_none());
}

#[tokio::test]
async fn clear_space_avatar_removes_it() {
    let owner = TestAccount::create("s24b-owner-5").await;
    let room_id = setup_space(&owner, 1_000);
    owner
        .app
        .scoped_rooms()
        .set_space_avatar(
            owner.device(),
            &owner.blobs,
            room_id,
            avatar_png(1),
            owner.staging_dir(),
            1_100,
        )
        .await
        .expect("owner sets the space avatar");

    owner
        .app
        .scoped_rooms()
        .clear_space_avatar(owner.device(), room_id, 1_200)
        .expect("owner clears the space avatar");

    let spaces = owner.app.scoped_rooms().list_spaces().unwrap();
    let summary = spaces
        .iter()
        .find(|summary| summary.room_id == room_id)
        .expect("space listed");
    assert!(summary.avatar.is_none());

    let image = owner
        .app
        .scoped_rooms()
        .space_avatar_image(&owner.blobs, room_id)
        .await
        .unwrap();
    assert!(image.is_none());
}

#[tokio::test]
async fn replacing_the_avatar_shows_the_new_one() {
    let owner = TestAccount::create("s24b-owner-6").await;
    let room_id = setup_space(&owner, 1_000);
    let first = avatar_png(2);
    let second = avatar_png(4);

    let first_operation_id = owner
        .app
        .scoped_rooms()
        .set_space_avatar(
            owner.device(),
            &owner.blobs,
            room_id,
            first,
            owner.staging_dir(),
            1_100,
        )
        .await
        .expect("owner sets the first avatar");
    let second_operation_id = owner
        .app
        .scoped_rooms()
        .set_space_avatar(
            owner.device(),
            &owner.blobs,
            room_id,
            second.clone(),
            owner.staging_dir(),
            1_200,
        )
        .await
        .expect("owner replaces it with a second avatar");
    assert_ne!(first_operation_id, second_operation_id);

    let spaces = owner.app.scoped_rooms().list_spaces().unwrap();
    let summary = spaces
        .iter()
        .find(|summary| summary.room_id == room_id)
        .expect("space listed");
    let avatar = summary.avatar.as_ref().expect("avatar summary present");
    assert_eq!(avatar.operation_id, second_operation_id);

    let image = owner
        .app
        .scoped_rooms()
        .space_avatar_image(&owner.blobs, room_id)
        .await
        .unwrap()
        .expect("avatar image present");
    assert_eq!(image.encoded, second);
}

/// Owner decision 2026-10-24: the author's replaced and cleared avatars are
/// released; the current one stays.
#[tokio::test]
async fn replaced_and_cleared_avatars_are_released() {
    let owner = TestAccount::create("s24b-owner-release").await;
    let room_id = setup_space(&owner, 1_000);
    let held_hash = |owner: &TestAccount| {
        let state = super::governance::state(&owner.app, room_id).unwrap();
        state
            .space_avatar()
            .map(|current| current.avatar.ciphertext_blob_hash)
    };
    let is_held = |owner: &TestAccount, hash: hub_core::ids::CiphertextBlobHash| {
        owner
            .app
            .store()
            .physical_blobs()
            .is_held(hub_store::PhysicalBlobKey::from_bytes(*hash.as_bytes()))
            .unwrap()
    };
    let mut hashes = Vec::new();
    for (marker, now_ms) in [(2, 1_100), (4, 1_200)] {
        owner
            .app
            .scoped_rooms()
            .set_space_avatar(
                owner.device(),
                &owner.blobs,
                room_id,
                avatar_png(marker),
                owner.staging_dir(),
                now_ms,
            )
            .await
            .expect("owner sets an avatar");
        hashes.push(held_hash(&owner).expect("avatar set"));
    }
    // The uploader's replaced avatar waits until its replacement settles,
    // timed from when the replacement landed here, never from its (here
    // backdated) signed time.
    assert!(
        is_held(&owner, hashes[0]),
        "kept while the replacement settles"
    );
    super::space_covers::release_settled_image_uploads(
        &owner.app,
        super::space_covers_tests::after_the_loss_window(),
    );
    assert!(
        !is_held(&owner, hashes[0]),
        "the replaced avatar is released"
    );
    assert!(is_held(&owner, hashes[1]), "the current avatar stays");

    owner
        .app
        .scoped_rooms()
        .clear_space_avatar(owner.device(), room_id, 1_300)
        .expect("owner clears the avatar");
    assert!(held_hash(&owner).is_none());
    // A clear names no record of its own here, so its landing stands for its
    // time: the upload waits out the loss window (2026-11-30 review).
    assert!(is_held(&owner, hashes[1]), "kept while the clear settles");
    super::space_covers::release_settled_image_uploads(
        &owner.app,
        super::space_covers_tests::after_the_loss_window(),
    );
    assert!(
        !is_held(&owner, hashes[1]),
        "the cleared avatar is released"
    );
}

/// Checks that `owner` lists `room_id` with an avatar whose ciphertext it
/// holds, and returns that avatar's image bytes.
async fn held_avatar(owner: &TestAccount, room_id: RoomId) -> Vec<u8> {
    let spaces = owner.app.scoped_rooms().list_spaces().unwrap();
    let summary = spaces
        .iter()
        .find(|summary| summary.room_id == room_id)
        .expect("space listed");
    let avatar = summary.avatar.as_ref().expect("avatar summary present");
    assert!(avatar.available, "{avatar:?}");
    owner
        .app
        .scoped_rooms()
        .space_avatar_image(&owner.blobs, room_id)
        .await
        .unwrap()
        .expect("avatar image present")
        .encoded
}

/// Test 0.0.1 #23: the avatar's pin wakes content reconciliation, which
/// records a held blob with no owner as an unowned orphan, under the
/// physical-blob barrier and with its own, later clock. The hook does that
/// between the import and the owner's commit whenever the barrier is free,
/// as the worker does; the set holds the barrier there, so the worker waits
/// and the set made right after the Space works at once. Without the barrier
/// the orphan record lands first and the owner is refused as a time
/// regression, surfaced as storage unavailable.
#[tokio::test]
async fn avatar_set_right_after_create_waits_out_reconciliation() {
    let owner = TestAccount::create("t23-owner-race").await;
    let room_id = setup_space(&owner, 1_000);
    let (_hook, ran) = crate::custody_hook::reconciliation_admits_at(1_200);
    let source = avatar_png(9);

    owner
        .app
        .scoped_rooms()
        .set_space_avatar(
            owner.device(),
            &owner.blobs,
            room_id,
            source.clone(),
            owner.staging_dir(),
            1_100,
        )
        .await
        .expect("the avatar set right after the Space is saved");

    assert!(ran.get(), "the custody hook ran");
    assert_eq!(held_avatar(&owner, room_id).await, source);
}

/// Test 0.0.1 #23 and D5: content reconciliation stamped the imported blob as
/// an ownerless orphan with a later clock than the set's own. The owner is
/// still committed -- a content write is stamped at the later of now and the
/// record's last use -- instead of being refused as a time regression, so the
/// first attempt succeeds.
#[tokio::test]
async fn a_set_after_an_orphan_stamped_later_commits_its_owner() {
    let owner = TestAccount::create("t23-owner-orphan").await;
    let room_id = setup_space(&owner, 1_000);
    let mut first = true;
    let _hook = crate::custody_hook::set(Box::new(move |app: &HubApp, key, bytes| {
        if std::mem::take(&mut first) {
            app.store()
                .physical_blobs()
                .admit_unowned(key, bytes, 1_200)
                .expect("admit the blob as an unowned orphan");
        }
    }));
    let source = avatar_png(5);

    owner
        .app
        .scoped_rooms()
        .set_space_avatar(
            owner.device(),
            &owner.blobs,
            room_id,
            source.clone(),
            owner.staging_dir(),
            1_100,
        )
        .await
        .expect("a later orphan stamp does not refuse the owner");
    assert_eq!(held_avatar(&owner, room_id).await, source);
}

/// Test 0.0.1 #23: a set that failed after its import left its pin and
/// orphan blob behind; trying the same image again works at once instead of
/// being refused by that older pin until maintenance clears it.
#[tokio::test]
async fn retrying_an_avatar_after_a_failed_set_works() {
    let owner = TestAccount::create("t23-owner-retry").await;
    let room_id = setup_space(&owner, 1_000);
    let source = avatar_png(5);
    // The exact state a set that failed after its import leaves: a pin at the
    // avatar's content id for ciphertext no owner holds, and the orphan record
    // content reconciliation made of that blob.
    let stale = avatar_png(9);
    let stale_hash = CiphertextBlobHash::from_bytes(
        *hub_core::room_metadata::derive_room_branding_blob_hash(&stale).as_bytes(),
    );
    let content_id = derive_space_avatar_content_id(
        room_id,
        hub_core::room_metadata::derive_room_branding_id(&source),
    );
    let stale_path = owner.staging_dir().join("failed-avatar-ciphertext");
    std::fs::write(&stale_path, &stale).expect("stage the failed set's ciphertext");
    owner
        .blobs
        .import_pinned_scoped_attachment_ciphertext(
            &stale_path,
            content_id,
            stale_hash,
            stale.len() as u64,
        )
        .await
        .expect("leave the failed set's pin");
    owner
        .app
        .store()
        .physical_blobs()
        .admit_unowned(
            PhysicalBlobKey::from_bytes(*stale_hash.as_bytes()),
            stale.len() as u64,
            1_200,
        )
        .expect("leave the failed set's orphan record");

    owner
        .app
        .scoped_rooms()
        .set_space_avatar(
            owner.device(),
            &owner.blobs,
            room_id,
            source.clone(),
            owner.staging_dir(),
            1_300,
        )
        .await
        .expect("the retried avatar is saved");
    assert_eq!(held_avatar(&owner, room_id).await, source);
}

/// Test 0.0.1 #23: an image set before, replaced and not collected yet, can
/// be set again.
#[tokio::test]
async fn an_earlier_avatar_can_be_set_again() {
    let owner = TestAccount::create("t23-owner-again").await;
    let room_id = setup_space(&owner, 1_000);
    for (marker, now_ms) in [(2, 1_100), (4, 1_200), (2, 1_300)] {
        owner
            .app
            .scoped_rooms()
            .set_space_avatar(
                owner.device(),
                &owner.blobs,
                room_id,
                avatar_png(marker),
                owner.staging_dir(),
                now_ms,
            )
            .await
            .expect("owner sets an avatar");
    }
    assert_eq!(held_avatar(&owner, room_id).await, avatar_png(2));
}

/// Setting the image the Space already shows authors nothing.
#[tokio::test]
async fn setting_the_current_avatar_again_changes_nothing() {
    let owner = TestAccount::create("t23-owner-same").await;
    let room_id = setup_space(&owner, 1_000);
    let mut operations = Vec::new();
    for now_ms in [1_100, 1_200] {
        operations.push(
            owner
                .app
                .scoped_rooms()
                .set_space_avatar(
                    owner.device(),
                    &owner.blobs,
                    room_id,
                    avatar_png(6),
                    owner.staging_dir(),
                    now_ms,
                )
                .await
                .expect("owner sets the avatar"),
        );
    }
    assert_eq!(operations[0], operations[1]);
    assert_eq!(held_avatar(&owner, room_id).await, avatar_png(6));
}

/// Owner bug 2026-12-04: the icon the webview's canvas encodes. Edge's JPEG
/// carries an ICC_PROFILE APP2 segment, which the image allow-list refuses;
/// the crop strips it (`apps/desktop/src/shared/ui/photo/imageMetadata.ts`),
/// and those stripped bytes create the Space's icon, read back, and replace
/// it, all on the real canvas output.
#[tokio::test]
async fn the_webview_canvas_icon_sets_reads_back_and_is_replaced() {
    const RAW: &[u8] = include_bytes!("../../../../testdata/images/edge-canvas-a.jpg");
    const FIRST: &[u8] = include_bytes!("../../../../testdata/images/edge-canvas-a-stripped.jpg");
    const SECOND: &[u8] = include_bytes!("../../../../testdata/images/edge-canvas-b-stripped.jpg");
    let owner = TestAccount::create("s24b-owner-canvas").await;
    let room_id = setup_space(&owner, 1_000);

    owner
        .app
        .scoped_rooms()
        .set_space_avatar(
            owner.device(),
            &owner.blobs,
            room_id,
            RAW.to_vec(),
            owner.staging_dir(),
            1_050,
        )
        .await
        .expect_err("the canvas JPEG's ICC profile is outside the allow-list");

    let first_operation_id = owner
        .app
        .scoped_rooms()
        .set_space_avatar(
            owner.device(),
            &owner.blobs,
            room_id,
            FIRST.to_vec(),
            owner.staging_dir(),
            1_100,
        )
        .await
        .expect("the stripped canvas icon is set");
    let image = owner
        .app
        .scoped_rooms()
        .space_avatar_image(&owner.blobs, room_id)
        .await
        .unwrap()
        .expect("avatar image present");
    assert_eq!(image.encoded, FIRST);
    assert_eq!(image.media_type, "image/jpeg");
    assert_eq!((image.pixel_width, image.pixel_height), (32, 32));

    let second_operation_id = owner
        .app
        .scoped_rooms()
        .set_space_avatar(
            owner.device(),
            &owner.blobs,
            room_id,
            SECOND.to_vec(),
            owner.staging_dir(),
            1_200,
        )
        .await
        .expect("the icon is replaced from the settings");
    assert_ne!(first_operation_id, second_operation_id);
    let spaces = owner.app.scoped_rooms().list_spaces().unwrap();
    let avatar = spaces
        .iter()
        .find(|summary| summary.room_id == room_id)
        .and_then(|summary| summary.avatar.as_ref())
        .expect("avatar summary present");
    assert_eq!(avatar.operation_id, second_operation_id);
    assert!(avatar.available);
    let image = owner
        .app
        .scoped_rooms()
        .space_avatar_image(&owner.blobs, room_id)
        .await
        .unwrap()
        .expect("avatar image present");
    assert_eq!(image.encoded, SECOND);
}
