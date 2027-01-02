//! P6-S4 on one device: what a deleted message's file release keeps and
//! drops (`super::super::attachment_release`). The author, downloader and
//! mirror cases end to end over real Iroh are
//! `crate::scoped_attachment_fetch_tests`'s deleted release tests.

use hub_store::{
    PhysicalBlobKey, PhysicalBlobLeaseInput, PhysicalBlobLeaseKind, PhysicalBlobLeaseScope,
    PhysicalBlobLeaseToken, PhysicalBlobOwnerKind, RoomScopedIndexTable,
};

use super::*;
use crate::scoped_room::attachment_release::release_deleted_attachments;

/// The clock every release and collection here runs at: after every write.
const RELEASE_MS: u64 = 5_000;
/// When a file released at [`RELEASE_MS`] may be collected.
const COLLECT_MS: u64 = RELEASE_MS + hub_store::PHYSICAL_BLOB_GC_GRACE_MS;

async fn send_file(
    owner: &TestAccount,
    room: RoomId,
    channel: RoomChannelId,
    bytes: &[u8],
    now_ms: u64,
) -> (RoomOperationId, ScopedMessageAttachmentReference) {
    let source = tempfile::tempdir().unwrap();
    let sent = owner
        .app
        .scoped_rooms()
        .send_with_attachments(
            owner.device(),
            &owner.blobs,
            room,
            channel,
            "",
            vec![outgoing_attachment(
                source.path(),
                "file.bin",
                "application/octet-stream",
                bytes,
            )],
            now_ms,
        )
        .await
        .unwrap();
    let reference = message_reference(owner, room, channel, sent.operation_id);
    (sent.operation_id, reference)
}

fn blob(reference: &ScopedMessageAttachmentReference) -> PhysicalBlobKey {
    PhysicalBlobKey::from_bytes(*reference.ciphertext_blob_hash.as_bytes())
}

fn owners(owner: &TestAccount, key: PhysicalBlobKey) -> Vec<PhysicalBlobOwnerKind> {
    owner
        .app
        .store()
        .physical_blobs()
        .owners(key, hub_store::MAX_PHYSICAL_BLOB_OWNERS)
        .unwrap()
        .into_iter()
        .map(|owner| owner.kind)
        .collect()
}

/// Every release row `room` holds.
fn release_rows(owner: &TestAccount, room: RoomId) -> usize {
    let (start, end) = derived::release_range(room);
    owner
        .app
        .store()
        .room_scoped_index_range(RoomScopedIndexTable::DecryptQueue, &start, &end, usize::MAX)
        .unwrap()
        .len()
}

/// Reads the channel, which derives what the decrypt worker has queued.
fn read(owner: &TestAccount, room: RoomId, channel: RoomChannelId) {
    owner
        .app
        .scoped_rooms()
        .messages(
            owner.device(),
            room,
            channel,
            ScopedMessagePageRequest {
                before: None,
                limit: 20,
            },
        )
        .unwrap();
}

fn delete(owner: &TestAccount, room: RoomId, channel: RoomChannelId, create: RoomOperationId) {
    owner
        .app
        .scoped_rooms()
        .delete_message(owner.device(), room, channel, create, 3_000)
        .unwrap();
}

/// A second message of `owner` referencing `reference`'s origin.
fn reference_again(
    owner: &TestAccount,
    room: RoomId,
    channel: RoomChannelId,
    reference: &ScopedMessageAttachmentReference,
    now_ms: u64,
) -> RoomOperationId {
    let (create, object) = build_message_revision_with_attachment_reference(
        owner, room, channel, reference, None, now_ms,
    );
    let create_id = create.unsigned.operation_id;
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room, vec![create], vec![object])
        .unwrap();
    assert!(report.admitted.contains(&create_id), "{report:?}");
    read(owner, room, channel);
    create_id
}

async fn collect(owner: &TestAccount) -> usize {
    let mut collected = 0;
    while crate::collect_next_content_gc(&owner.app, &owner.blobs, COLLECT_MS)
        .await
        .unwrap()
        .is_some()
    {
        collected += 1;
    }
    collected
}

async fn on_disk(owner: &TestAccount, reference: &ScopedMessageAttachmentReference) -> bool {
    !matches!(
        owner
            .blobs
            .ciphertext_status(reference.ciphertext_blob_hash)
            .await
            .unwrap(),
        hub_net::CiphertextBlobStatus::Missing
    )
}

/// Review scoped-room-rest: when content admission is unavailable the worker
/// keeps the room noted instead of dropping it until the six-hour sweep.
#[tokio::test]
async fn an_unavailable_content_operation_keeps_the_release_noted() {
    let owner = TestAccount::create("p6s4-busy-release").await;
    let (room, channel) = setup_owned_channel(&owner, 1_000);
    let (create, _reference) = send_file(&owner, room, channel, &[42; 4_096], 1_100).await;
    delete(&owner, room, channel, create);
    assert_eq!(release_rows(&owner, room), 1);

    owner.app.close_content_operations();
    assert_eq!(
        release_deleted_attachments(&owner.app, RELEASE_MS)
            .await
            .unwrap(),
        0,
        "closed content admission releases nothing"
    );
    assert_eq!(release_rows(&owner, room), 1, "the row still waits");
    assert!(
        owner
            .app
            .scoped_room_runtime
            .attachment_releases
            .pending_rooms_for_test()
            .contains(&room),
        "the room stays noted for the next pass"
    );
}

/// The author deletes its message: the release drops its own upload's owner
/// and its row, the file is no longer held, and once the grace is over a
/// collection pass removes the ciphertext from the disk.
#[tokio::test]
async fn deleting_a_message_releases_the_authors_upload_and_collection_removes_it() {
    let owner = TestAccount::create("p6s4-author").await;
    let (room, channel) = setup_owned_channel(&owner, 1_000);
    let (create, reference) = send_file(&owner, room, channel, &[41; 4_096], 1_100).await;
    let key = blob(&reference);
    assert_eq!(
        owners(&owner, key),
        vec![PhysicalBlobOwnerKind::ScopedAttachment(
            reference.content_id
        )]
    );
    assert_eq!(
        release_deleted_attachments(&owner.app, RELEASE_MS)
            .await
            .unwrap(),
        0,
        "a shown message's file stays"
    );

    delete(&owner, room, channel, create);
    assert_eq!(release_rows(&owner, room), 1, "the drop wrote its row");
    assert_eq!(
        release_deleted_attachments(&owner.app, RELEASE_MS)
            .await
            .unwrap(),
        1
    );
    assert!(owners(&owner, key).is_empty());
    assert_eq!(release_rows(&owner, room), 0);
    assert!(!owner.app.store().physical_blobs().is_held(key).unwrap());
    assert!(
        on_disk(&owner, &reference).await,
        "the grace keeps the bytes"
    );
    assert_eq!(
        crate::collect_next_content_gc(&owner.app, &owner.blobs, COLLECT_MS - 1)
            .await
            .unwrap(),
        None,
        "nothing is collected inside the grace"
    );

    assert_eq!(collect(&owner).await, 1);
    assert!(
        !on_disk(&owner, &reference).await,
        "the ciphertext left the disk"
    );
    assert!(
        owner
            .app
            .store()
            .physical_blobs()
            .get(key)
            .unwrap()
            .is_none()
    );
}

/// Two messages reference one origin: deleting one keeps the file, deleting
/// both releases it. Undone inside the grace -- a message references it
/// again -- the bytes are still here, so a fetch keeps them again without
/// the network.
#[tokio::test]
async fn a_file_another_message_references_stays_until_both_are_deleted() {
    let owner = TestAccount::create("p6s4-two-references").await;
    let (room, channel) = setup_owned_channel(&owner, 1_000);
    let (first, reference) = send_file(&owner, room, channel, &[42; 4_096], 1_100).await;
    let second = reference_again(&owner, room, channel, &reference, 1_200);
    let key = blob(&reference);
    let topic = index::channel_topic(room, channel).unwrap();
    assert_eq!(
        derived::referencing_creates(owner.app.store(), topic, reference.origin_operation_id)
            .unwrap()
            .len(),
        2
    );

    delete(&owner, room, channel, first);
    assert_eq!(
        release_deleted_attachments(&owner.app, RELEASE_MS)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        owners(&owner, key),
        vec![PhysicalBlobOwnerKind::ScopedAttachment(
            reference.content_id
        )],
        "the other message still shows it"
    );
    assert_eq!(release_rows(&owner, room), 0, "the row was only dropped");

    delete(&owner, room, channel, second);
    assert_eq!(
        release_deleted_attachments(&owner.app, RELEASE_MS)
            .await
            .unwrap(),
        1
    );
    assert!(owners(&owner, key).is_empty());

    // Referenced again inside the grace: the bytes wait on this device.
    let third = reference_again(&owner, room, channel, &reference, 1_300);
    let shown = message_reference(&owner, room, channel, third);
    assert_eq!(shown.origin_operation_id, reference.origin_operation_id);
    assert!(matches!(
        owner
            .blobs
            .prepare_space_blob_fetch(reference.ciphertext_blob_hash, reference.ciphertext_bytes)
            .await
            .unwrap(),
        hub_net::SpaceBlobFetchPreparation::Local(_)
    ));
}

/// An edit drops its message's references until its revision is derived:
/// the release waits for that and never releases the file.
#[tokio::test]
async fn an_edit_never_releases_its_messages_file() {
    let owner = TestAccount::create("p6s4-edit").await;
    let (room, channel) = setup_owned_channel(&owner, 1_000);
    let (create, reference) = send_file(&owner, room, channel, &[43; 4_096], 1_100).await;
    let key = blob(&reference);
    owner
        .app
        .scoped_rooms()
        .edit_text(owner.device(), room, channel, create, "edited", &[], 1_200)
        .unwrap();
    // Before and after the worker derives the edit.
    release_deleted_attachments(&owner.app, RELEASE_MS)
        .await
        .unwrap();
    assert_eq!(
        owners(&owner, key),
        vec![PhysicalBlobOwnerKind::ScopedAttachment(
            reference.content_id
        )]
    );
    read(&owner, room, channel);
    assert_eq!(
        release_deleted_attachments(&owner.app, RELEASE_MS)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        owners(&owner, key),
        vec![PhysicalBlobOwnerKind::ScopedAttachment(
            reference.content_id
        )]
    );
    assert_eq!(release_rows(&owner, room), 0);
    assert_eq!(collect(&owner).await, 0);
    assert!(on_disk(&owner, &reference).await);
}

/// A transfer serving the file when its message is deleted holds its lease:
/// the release drops the owner, but the collection waits until the lease
/// ends. (That the transfer itself stops is the serve-time revalidation's,
/// `crate::content_serve`'s deleted attachment tests.)
#[tokio::test]
async fn the_collection_waits_for_a_transfer_lease_on_a_released_file() {
    let owner = TestAccount::create("p6s4-lease").await;
    let (room, channel) = setup_owned_channel(&owner, 1_000);
    let (create, reference) = send_file(&owner, room, channel, &[44; 4_096], 1_100).await;
    let key = blob(&reference);
    let token = PhysicalBlobLeaseToken::from_bytes([3; 16]);
    owner
        .app
        .store()
        .physical_blobs()
        .acquire_lease(PhysicalBlobLeaseInput {
            key,
            exact_bytes: reference.ciphertext_bytes,
            token,
            scope: PhysicalBlobLeaseScope::ScopedAttachment(reference.content_id),
            kind: PhysicalBlobLeaseKind::Serve,
            now_ms: 1_400,
            ttl_ms: 60_000,
        })
        .unwrap();

    delete(&owner, room, channel, create);
    assert_eq!(
        release_deleted_attachments(&owner.app, RELEASE_MS)
            .await
            .unwrap(),
        1
    );
    assert!(owners(&owner, key).is_empty());
    assert_eq!(collect(&owner).await, 0, "the lease keeps the bytes");
    assert!(on_disk(&owner, &reference).await);

    owner
        .app
        .store()
        .physical_blobs()
        .release_lease(token, RELEASE_MS)
        .unwrap();
    assert_eq!(collect(&owner).await, 1);
    assert!(!on_disk(&owner, &reference).await);
}

/// The release row is written with the delete: a process that ends before
/// releasing leaves it, and the first pass after the next start releases
/// the file.
#[tokio::test]
async fn a_release_lost_to_a_crash_is_done_after_the_next_start() {
    let password = "p6s4-restart";
    let owner = TestAccount::create(password).await;
    let (room, channel) = setup_owned_channel(&owner, 1_000);
    let (create, reference) = send_file(&owner, room, channel, &[45; 4_096], 1_100).await;
    let key = blob(&reference);
    delete(&owner, room, channel, create);
    assert_eq!(release_rows(&owner, room), 1);

    let TestAccount {
        _dir: dir,
        _staging_dir: staging,
        app,
        unlocked,
        blobs,
        ..
    } = owner;
    drop(unlocked);
    drop(app);
    blobs.shutdown().await.unwrap();
    let blobs = FilesystemBlobStore::load(dir.path().join("blobs"))
        .await
        .expect("load the blob store again");
    let app = Arc::new(HubApp::open(Some(dir.path())).expect("open the store again"));
    let reopened = TestAccount {
        _identity: app.store().local_identity().unwrap().unwrap(),
        unlocked: app
            .unlock_local_device_password(&VaultPassword::new(password), 3)
            .expect("unlock the device again"),
        app,
        _dir: dir,
        _staging_dir: staging,
        blobs,
    };
    crate::content_reconcile::observe_pin_changes(&reopened.app, &reopened.blobs);
    assert_eq!(
        owners(&reopened, key),
        vec![PhysicalBlobOwnerKind::ScopedAttachment(
            reference.content_id
        )]
    );
    assert_eq!(
        release_deleted_attachments(&reopened.app, RELEASE_MS)
            .await
            .unwrap(),
        1,
        "the first pass after a start reads every room"
    );
    assert!(owners(&reopened, key).is_empty());
    assert_eq!(release_rows(&reopened, room), 0);
    assert_eq!(collect(&reopened).await, 1);
}

/// The release drops only the deleted origin's own owners: the Space
/// avatar's upload stays. (DM files are `Content` owners, which the release
/// never selects.)
#[tokio::test]
async fn a_release_never_touches_the_space_avatar() {
    let owner = TestAccount::create("p6s4-untouched").await;
    let (room, channel) = setup_owned_channel(&owner, 1_000);
    let mut png = Vec::new();
    image::ImageEncoder::write_image(
        image::codecs::png::PngEncoder::new(&mut png),
        &[7; 24],
        2,
        3,
        image::ExtendedColorType::Rgba8,
    )
    .unwrap();
    owner
        .app
        .scoped_rooms()
        .set_space_avatar(
            owner.device(),
            &owner.blobs,
            room,
            png,
            owner.staging_dir(),
            1_050,
        )
        .await
        .unwrap();
    let avatars = owner
        .app
        .store()
        .physical_blobs()
        .custody()
        .unwrap()
        .into_iter()
        .map(|custody| (custody.record.key, custody.owners))
        .collect::<Vec<_>>();
    assert_eq!(avatars.len(), 1, "the avatar's own upload");

    let (create, reference) = send_file(&owner, room, channel, &[46; 4_096], 1_100).await;
    let key = blob(&reference);
    delete(&owner, room, channel, create);
    assert_eq!(
        release_deleted_attachments(&owner.app, RELEASE_MS)
            .await
            .unwrap(),
        1
    );
    assert!(owners(&owner, key).is_empty());
    for (avatar, kept) in avatars {
        assert_eq!(owners(&owner, avatar), kept, "the avatar's owners stay");
    }
    assert_eq!(collect(&owner).await, 1, "the deleted file alone");
    assert!(!on_disk(&owner, &reference).await);
}

/// Gives up what holds `reference`'s file here but leaves its bytes, so the next download of it
/// finds them and has only the keeping left to do.
async fn unhold(owner: &TestAccount, reference: &ScopedMessageAttachmentReference) {
    let key = blob(reference);
    owner
        .app
        .store()
        .physical_blobs()
        .remove_owners(&[hub_store::PhysicalBlobOwnerRemoval {
            key,
            exact_bytes: reference.ciphertext_bytes,
            owners: owners(owner, key)
                .into_iter()
                .map(|kind| hub_store::PhysicalBlobOwner { kind })
                .collect(),
            now_ms: 2_000,
        }])
        .unwrap();
    assert!(drop_pin(owner, reference).await);
}

/// Removes the pin of `reference`'s file: whether there was one.
async fn drop_pin(owner: &TestAccount, reference: &ScopedMessageAttachmentReference) -> bool {
    owner
        .blobs
        .remove_scoped_attachment_pin_if_hash(hub_net::ScopedAttachmentPin {
            content_id: reference.content_id,
            hash: reference.ciphertext_blob_hash,
        })
        .await
        .unwrap()
}

/// Downloads `reference`'s file of the message `create` through the real fetch.
async fn download(
    owner: &TestAccount,
    room: RoomId,
    channel: RoomChannelId,
    create: RoomOperationId,
    reference: &ScopedMessageAttachmentReference,
) -> Result<crate::ScopedAttachmentFetchOutcome, ScopedAttachmentFetchError> {
    let endpoint = hub_net::EndpointConfig::new(
        iroh::SecretKey::from_bytes(&[78; 32]),
        hub_net::EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let result = crate::scoped_attachment_fetch::fetch_scoped_attachment_ciphertext(
        Arc::clone(&owner.app),
        &endpoint,
        &owner.blobs,
        &crate::scoped_room::ScopedRoomSessionClient::disconnected(&owner.app),
        &crate::scoped_attachment_fetch::ScopedAttachmentFetchGuards::default(),
        owner.device(),
        room,
        channel,
        create,
        reference.origin_operation_id,
        &AttachmentFetchIntent::manual(AttachmentFetchMetadata::from(reference)),
    )
    .await;
    endpoint.close().await;
    result
}

/// A download whose last message is deleted after its last byte and before it is kept installs
/// no owner, leaves no pin and says the message is deleted, and the release finds nothing left
/// to do.
#[tokio::test]
async fn a_download_finished_after_its_message_was_deleted_keeps_nothing() {
    let owner = Arc::new(TestAccount::create("late-download-deleted").await);
    let (room, channel) = setup_owned_channel(&owner, 1_000);
    let (message, reference) = send_file(&owner, room, channel, &[51; 4_096], 1_100).await;
    unhold(&owner, &reference).await;
    let deleting = Arc::clone(&owner);
    let _hook = crate::custody_hook::set(Box::new(move |_: &HubApp, _, _| {
        delete(&deleting, room, channel, message);
    }));

    let result = download(&owner, room, channel, message, &reference).await;

    assert!(
        matches!(result, Err(ScopedAttachmentFetchError::MessageDeleted)),
        "{result:?}"
    );
    assert!(owners(&owner, blob(&reference)).is_empty());
    assert!(!drop_pin(&owner, &reference).await);
    assert_eq!(
        release_deleted_attachments(&owner.app, RELEASE_MS)
            .await
            .unwrap(),
        0
    );
}

/// The same download is kept while another shown message references the file, and the release of
/// the deleted one leaves it.
#[tokio::test]
async fn a_download_finished_after_one_of_two_messages_was_deleted_is_kept() {
    let owner = Arc::new(TestAccount::create("late-download-shared").await);
    let (room, channel) = setup_owned_channel(&owner, 1_000);
    let (message, reference) = send_file(&owner, room, channel, &[52; 4_096], 1_100).await;
    reference_again(&owner, room, channel, &reference, 1_200);
    unhold(&owner, &reference).await;
    let deleting = Arc::clone(&owner);
    let _hook = crate::custody_hook::set(Box::new(move |_: &HubApp, _, _| {
        delete(&deleting, room, channel, message);
    }));

    download(&owner, room, channel, message, &reference)
        .await
        .expect("the other message still shows the file");

    release_deleted_attachments(&owner.app, RELEASE_MS)
        .await
        .unwrap();
    assert_eq!(
        owners(&owner, blob(&reference)),
        [PhysicalBlobOwnerKind::ScopedAttachment(
            reference.content_id
        )]
    );
    assert!(drop_pin(&owner, &reference).await);
}

/// A refused late download takes away nothing another owner holds: a mirror's copy keeps its
/// owner and its pin.
#[tokio::test]
async fn a_refused_late_download_leaves_a_mirrors_copy() {
    let owner = Arc::new(TestAccount::create("late-download-mirror").await);
    let (room, channel) = setup_owned_channel(&owner, 1_000);
    let (message, reference) = send_file(&owner, room, channel, &[53; 4_096], 1_100).await;
    unhold(&owner, &reference).await;
    let hub_net::SpaceBlobFetchPreparation::Local(verified) = owner
        .blobs
        .prepare_space_blob_fetch(reference.ciphertext_blob_hash, reference.ciphertext_bytes)
        .await
        .unwrap()
    else {
        panic!("the bytes are here");
    };
    owner
        .blobs
        .install_verified_scoped_attachment_pin(
            &verified,
            hub_net::ScopedAttachmentPin {
                content_id: reference.content_id,
                hash: reference.ciphertext_blob_hash,
            },
        )
        .await
        .unwrap();
    let mirror = PhysicalBlobOwnerKind::ScopedAttachmentMirror(reference.content_id);
    let deleting = Arc::clone(&owner);
    let kind = mirror.clone();
    let _hook = crate::custody_hook::set(Box::new(move |app: &HubApp, key, bytes| {
        app.store()
            .physical_blobs()
            .add_owner(
                key,
                bytes,
                hub_store::PhysicalBlobOwner { kind: kind.clone() },
                2_500,
            )
            .unwrap();
        delete(&deleting, room, channel, message);
    }));

    let result = download(&owner, room, channel, message, &reference).await;

    assert!(
        matches!(result, Err(ScopedAttachmentFetchError::MessageDeleted)),
        "{result:?}"
    );
    assert_eq!(owners(&owner, blob(&reference)), [mirror]);
    assert!(drop_pin(&owner, &reference).await);
}

/// A download that ends once this account can no longer read the channel -- it was deleted
/// here, as after leaving or being removed -- keeps nothing either.
#[tokio::test]
async fn a_download_finished_after_its_channel_was_closed_keeps_nothing() {
    let owner = Arc::new(TestAccount::create("late-download-closed").await);
    let (room, channel) = setup_owned_channel(&owner, 1_000);
    let (message, reference) = send_file(&owner, room, channel, &[54; 4_096], 1_100).await;
    unhold(&owner, &reference).await;
    let closing = Arc::clone(&owner);
    let _hook = crate::custody_hook::set(Box::new(move |_: &HubApp, _, _| {
        closing
            .app
            .scoped_rooms()
            .archive_channel(closing.device(), room, channel, 3_000)
            .unwrap();
    }));

    let result = download(&owner, room, channel, message, &reference).await;

    assert!(
        matches!(result, Err(ScopedAttachmentFetchError::Projection(_))),
        "{result:?}"
    );
    assert!(owners(&owner, blob(&reference)).is_empty());
    assert!(!drop_pin(&owner, &reference).await);
}
