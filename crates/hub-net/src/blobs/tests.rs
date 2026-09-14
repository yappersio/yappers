use super::*;
use image::{ExtendedColorType, ImageEncoder, codecs::png::PngEncoder};

#[tokio::test]
async fn stalled_space_blob_get_hits_idle_deadline() {
    let progress = n0_future::stream::pending::<GetProgressItem>();
    let error = await_space_blob_get(progress, Duration::from_millis(10))
        .await
        .expect_err("stalled GET must not retain resources forever");
    assert!(matches!(error, BlobStoreError::SpaceBlobFetchIdleTimeout));
}

#[tokio::test]
async fn load_rejects_non_directory_root_without_hanging() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("blobs");
    std::fs::write(&root, b"not a directory").unwrap();

    let error = tokio::time::timeout(Duration::from_secs(5), FilesystemBlobStore::load(&root))
        .await
        .expect("an unusable blob root must fail promptly")
        .expect_err("a file cannot be a blob store root");
    assert!(matches!(
        error,
        BlobStoreError::Upstream {
            operation: "root",
            ..
        }
    ));
}

#[test]
fn pin_names_are_fixed_and_do_not_contain_user_metadata() {
    let name = content_pin_name(ContentId::from_bytes([7; 32]));
    assert_eq!(&name[..CONTENT_PIN_PREFIX.len()], CONTENT_PIN_PREFIX);
    assert_eq!(&name[CONTENT_PIN_PREFIX.len()..], &[7; 32]);
}

#[tokio::test]
async fn ciphertext_inventory_includes_untagged_blobs() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("inventory.bin");
    std::fs::write(&source, [6; 32]).unwrap();
    let store = FilesystemBlobStore::load(directory.path().join("inventory-blobs"))
        .await
        .unwrap();
    let content_id = ContentId::from_bytes([7; 32]);
    let stored = store
        .import_pinned_ciphertext(&source, content_id)
        .await
        .unwrap();
    assert!(store.unpin(content_id).await.unwrap());

    assert_eq!(store.list_ciphertext_hashes().await.unwrap(), [stored.hash]);
    store.shutdown().await.unwrap();
}

#[tokio::test]
async fn ciphertext_lease_holds_exact_temporary_tag() {
    let directory = tempfile::tempdir().unwrap();
    let store = FilesystemBlobStore::load(directory.path()).await.unwrap();
    let hash = CiphertextBlobHash::from_bytes([8; 32]);

    let lease = store.acquire_ciphertext_lease(hash).await.unwrap();
    {
        let tags = store.inner.tags().list_temp_tags().await.unwrap();
        tokio::pin!(tags);
        assert_eq!(tags.next().await.unwrap().hash, Hash::from_bytes([8; 32]));
        assert!(tags.next().await.is_none());
    }

    drop(lease);
    let tags = store.inner.tags().list_temp_tags().await.unwrap();
    tokio::pin!(tags);
    assert!(tags.next().await.is_none());
    store.shutdown().await.unwrap();
}

#[tokio::test]
async fn exact_collection_preserves_every_other_blob_and_active_lease() {
    let directory = tempfile::tempdir().unwrap();
    let target_path = directory.path().join("target.bin");
    let protected_path = directory.path().join("protected.bin");
    let cancelled_path = directory.path().join("cancelled.bin");
    std::fs::write(&target_path, [1; 32]).unwrap();
    std::fs::write(&protected_path, [2; 32]).unwrap();
    std::fs::write(&cancelled_path, [5; 32]).unwrap();
    let store = FilesystemBlobStore::load(directory.path().join("blobs"))
        .await
        .unwrap();
    let target_id = ContentId::from_bytes([3; 32]);
    let protected_id = ContentId::from_bytes([4; 32]);
    let target = store
        .import_pinned_ciphertext(&target_path, target_id)
        .await
        .unwrap();
    let protected = store
        .import_pinned_ciphertext(&protected_path, protected_id)
        .await
        .unwrap();
    let cancelled_id = ContentId::from_bytes([6; 32]);
    let cancelled = store
        .import_pinned_ciphertext(&cancelled_path, cancelled_id)
        .await
        .unwrap();
    let lease = store.acquire_ciphertext_lease(target.hash).await.unwrap();
    assert!(
        store
            .remove_content_pin_if_hash(ContentPin {
                content_id: target_id,
                hash: target.hash,
            })
            .await
            .unwrap()
    );

    let collection_store = store.clone();
    let collection = tokio::spawn(async move {
        collection_store
            .collect_exact_unpinned_ciphertext(target.hash)
            .await
    });
    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    assert!(!collection.is_finished());
    drop(lease);
    tokio::time::timeout(std::time::Duration::from_secs(2), collection)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(
        store.ciphertext_status(target.hash).await.unwrap(),
        CiphertextBlobStatus::Missing
    );
    assert_eq!(
        store.ciphertext_status(protected.hash).await.unwrap(),
        CiphertextBlobStatus::Complete { size: 32 }
    );

    assert!(
        store
            .remove_content_pin_if_hash(ContentPin {
                content_id: cancelled_id,
                hash: cancelled.hash,
            })
            .await
            .unwrap()
    );
    let cancelled_store = store.clone();
    let cancelled_collection = tokio::spawn(async move {
        cancelled_store
            .collect_exact_unpinned_ciphertext(cancelled.hash)
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        while !store.gc.is_active() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    cancelled_collection.abort();
    assert!(cancelled_collection.await.unwrap_err().is_cancelled());
    assert_eq!(
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            store.ciphertext_status(cancelled.hash)
        )
        .await
        .unwrap()
        .unwrap(),
        CiphertextBlobStatus::Missing
    );
    store.shutdown().await.unwrap();
}

#[tokio::test]
async fn physical_collection_requires_and_removes_every_alias_pin() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("shared.bin");
    let unrelated_source = directory.path().join("unrelated.bin");
    std::fs::write(&source, [31; 32]).unwrap();
    std::fs::write(&unrelated_source, [34; 32]).unwrap();
    let store = FilesystemBlobStore::load(directory.path().join("physical-blobs"))
        .await
        .unwrap();
    let first_id = ContentId::from_bytes([32; 32]);
    let second_id = ContentId::from_bytes([33; 32]);
    let first = store
        .import_pinned_ciphertext(&source, first_id)
        .await
        .unwrap();
    let second = store
        .import_pinned_ciphertext(&source, second_id)
        .await
        .unwrap();
    let unrelated_id = ContentId::from_bytes([35; 32]);
    let unrelated = store
        .import_pinned_ciphertext(&unrelated_source, unrelated_id)
        .await
        .unwrap();
    assert_eq!(first.hash, second.hash);
    let target = PhysicalBlobHash::from_bytes(first.hash.into_bytes());
    assert_eq!(
        store.physical_pins_for_hash(target).await.unwrap(),
        vec![
            PhysicalBlobPin::Content(first_id),
            PhysicalBlobPin::Content(second_id),
        ]
    );

    assert!(matches!(
        store
            .collect_exact_physical_blob(target, vec![PhysicalBlobPin::Content(first_id)])
            .await,
        Err(BlobStoreError::PhysicalPinSetIncomplete)
    ));
    assert_eq!(store.list_content_pins().await.unwrap().len(), 3);
    assert!(matches!(
        store
            .collect_exact_physical_blob(
                target,
                vec![
                    PhysicalBlobPin::Content(second_id),
                    PhysicalBlobPin::Content(second_id),
                ],
            )
            .await,
        Err(BlobStoreError::DuplicatePhysicalPin)
    ));
    assert_eq!(store.list_content_pins().await.unwrap().len(), 3);

    assert!(
        store
            .remove_content_pin_if_hash(ContentPin {
                content_id: first_id,
                hash: first.hash,
            })
            .await
            .unwrap()
    );
    store
        .collect_exact_physical_blob(
            target,
            vec![
                PhysicalBlobPin::Content(first_id),
                PhysicalBlobPin::Content(second_id),
            ],
        )
        .await
        .unwrap();
    assert_eq!(
        store.list_content_pins().await.unwrap(),
        vec![ContentPin {
            content_id: unrelated_id,
            hash: unrelated.hash,
        }]
    );
    assert_eq!(
        store.ciphertext_status(first.hash).await.unwrap(),
        CiphertextBlobStatus::Missing
    );
    assert_eq!(
        store.ciphertext_status(unrelated.hash).await.unwrap(),
        CiphertextBlobStatus::Complete { size: 32 }
    );
    store.shutdown().await.unwrap();
}

#[tokio::test]
async fn ensure_room_branding_pin_repins_complete_blob_without_named_tag() {
    let directory = tempfile::tempdir().unwrap();
    let store = FilesystemBlobStore::load(directory.path()).await.unwrap();
    let avatar = crate::validate_room_avatar(test_png()).unwrap();
    let reference = avatar.reference().clone();
    let _temp = store
        .inner
        .blobs()
        .add_bytes(avatar.encoded().to_vec())
        .temp_tag()
        .await
        .unwrap();
    assert!(store.list_room_branding_pins().await.unwrap().is_empty());

    store.ensure_room_branding_pin(&reference).await.unwrap();

    assert_eq!(
        store.list_room_branding_pins().await.unwrap(),
        [RoomBrandingPin {
            branding_id: reference.branding_id,
            hash: reference.blob_hash,
        }]
    );
    store.shutdown().await.unwrap();
}

#[tokio::test]
async fn ensure_room_branding_pin_is_idempotent_for_exact_named_tag() {
    let directory = tempfile::tempdir().unwrap();
    let store = FilesystemBlobStore::load(directory.path()).await.unwrap();
    let avatar = crate::validate_room_avatar(test_png()).unwrap();
    let reference = avatar.reference().clone();
    store.import_pinned_room_branding(&avatar).await.unwrap();

    store.ensure_room_branding_pin(&reference).await.unwrap();
    store.ensure_room_branding_pin(&reference).await.unwrap();

    assert_eq!(
        store.list_room_branding_pins().await.unwrap(),
        [RoomBrandingPin {
            branding_id: reference.branding_id,
            hash: reference.blob_hash,
        }]
    );
    store.shutdown().await.unwrap();
}

#[tokio::test]
async fn ensure_room_branding_pin_rejects_conflicting_named_tag_without_overwrite() {
    let directory = tempfile::tempdir().unwrap();
    let store = FilesystemBlobStore::load(directory.path()).await.unwrap();
    let avatar = crate::validate_room_avatar(test_png()).unwrap();
    let reference = avatar.reference().clone();
    store.import_pinned_room_branding(&avatar).await.unwrap();
    let wrong_hash = Hash::from_bytes([0x77; 32]);
    {
        let _operation = store.operations.write().await;
        store
            .inner
            .tags()
            .set(
                room_branding_pin_name(reference.branding_id),
                HashAndFormat::raw(wrong_hash),
            )
            .await
            .unwrap();
    }

    assert!(matches!(
        store.ensure_room_branding_pin(&reference).await,
        Err(BlobStoreError::RoomBrandingPinConflict(id)) if id == reference.branding_id
    ));
    let wrong_tag = store
        .inner
        .tags()
        .get(room_branding_pin_name(reference.branding_id))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(wrong_tag.format, BlobFormat::Raw);
    assert_eq!(wrong_tag.hash, wrong_hash);

    let expected_hash = Hash::from_bytes(reference.blob_hash.into_bytes());
    {
        let _operation = store.operations.write().await;
        store
            .inner
            .tags()
            .set(
                room_branding_pin_name(reference.branding_id),
                HashAndFormat::hash_seq(expected_hash),
            )
            .await
            .unwrap();
    }
    assert!(matches!(
        store.ensure_room_branding_pin(&reference).await,
        Err(BlobStoreError::RoomBrandingPinConflict(id)) if id == reference.branding_id
    ));
    let non_raw_tag = store
        .inner
        .tags()
        .get(room_branding_pin_name(reference.branding_id))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(non_raw_tag.format, BlobFormat::HashSeq);
    assert_eq!(non_raw_tag.hash, expected_hash);
    store.shutdown().await.unwrap();
}

#[tokio::test]
async fn ensure_room_branding_pin_rejects_incomplete_blob_without_creating_tag() {
    let directory = tempfile::tempdir().unwrap();
    let store = FilesystemBlobStore::load(directory.path()).await.unwrap();
    let avatar = crate::validate_room_avatar(test_png()).unwrap();
    let reference = avatar.reference().clone();

    assert!(matches!(
        store.ensure_room_branding_pin(&reference).await,
        Err(BlobStoreError::IncompleteRoomBranding)
    ));
    assert!(store.list_room_branding_pins().await.unwrap().is_empty());
    store.shutdown().await.unwrap();
}

#[tokio::test]
async fn space_attachment_import_requires_exact_hash_and_size() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("attachment.bin");
    std::fs::write(&source, [43; 64]).unwrap();
    let store = FilesystemBlobStore::load(directory.path().join("blobs"))
        .await
        .unwrap();
    let attachment_id = RoomAttachmentId::from_bytes([44; 32]);
    let source_file = std::fs::File::open(&source).unwrap();
    let preflight = store
        .hash_space_attachment_ciphertext_file(source_file)
        .await
        .unwrap();
    assert_eq!(preflight.ciphertext_size, 64);
    let imported = store
        .inner
        .blobs()
        .add_path(&source)
        .temp_tag()
        .await
        .unwrap();
    let expected_hash = CiphertextBlobHash::from_bytes(*imported.hash().as_bytes());
    assert_eq!(preflight.hash, expected_hash);

    let stored = store
        .import_pinned_space_attachment_ciphertext(&source, attachment_id, expected_hash, 64)
        .await
        .unwrap();
    assert_eq!(stored.hash, expected_hash);
    std::fs::write(&source, [99; 64]).unwrap();
    assert_eq!(
        store.ciphertext_status(expected_hash).await.unwrap(),
        CiphertextBlobStatus::Complete { size: 64 }
    );
    assert_eq!(
        store.list_space_attachment_pins().await.unwrap(),
        [SpaceAttachmentPin {
            attachment_id,
            hash: expected_hash,
        }]
    );

    let wrong_id = RoomAttachmentId::from_bytes([45; 32]);
    assert!(matches!(
        store
            .import_pinned_space_attachment_ciphertext(
                &source,
                wrong_id,
                CiphertextBlobHash::from_bytes([46; 32]),
                64,
            )
            .await,
        Err(BlobStoreError::SpaceAttachmentHashMismatch(id)) if id == wrong_id
    ));
    assert!(matches!(
        store
            .import_pinned_space_attachment_ciphertext(
                &source,
                wrong_id,
                expected_hash,
                63,
            )
            .await,
        Err(BlobStoreError::SpaceAttachmentSizeMismatch(id)) if id == wrong_id
    ));
    assert_eq!(store.list_space_attachment_pins().await.unwrap().len(), 1);
    store.shutdown().await.unwrap();
}

#[tokio::test]
async fn concurrent_space_attachment_promotion_never_overwrites_the_winner() {
    let directory = tempfile::tempdir().unwrap();
    let first_source = directory.path().join("first-attachment.bin");
    let second_source = directory.path().join("second-attachment.bin");
    std::fs::write(&first_source, [47; 64]).unwrap();
    std::fs::write(&second_source, [48; 64]).unwrap();
    let store = FilesystemBlobStore::load(directory.path().join("blobs"))
        .await
        .unwrap();
    let first = store
        .inner
        .blobs()
        .add_path(&first_source)
        .temp_tag()
        .await
        .unwrap();
    let second = store
        .inner
        .blobs()
        .add_path(&second_source)
        .temp_tag()
        .await
        .unwrap();
    let attachment_id = RoomAttachmentId::from_bytes([49; 32]);
    let first_pin = SpaceAttachmentPin {
        attachment_id,
        hash: CiphertextBlobHash::from_bytes(*first.hash().as_bytes()),
    };
    let second_pin = SpaceAttachmentPin {
        attachment_id,
        hash: CiphertextBlobHash::from_bytes(*second.hash().as_bytes()),
    };
    let first_store = store.clone();
    let second_store = store.clone();
    let (first_result, second_result) = tokio::join!(
        first_store.ensure_space_attachment_pin(first_pin, 64),
        second_store.ensure_space_attachment_pin(second_pin, 64),
    );

    assert!(first_result.is_ok() ^ second_result.is_ok());
    assert!(matches!(
        first_result.as_ref().err().or(second_result.as_ref().err()),
        Some(BlobStoreError::SpaceAttachmentPinConflict(id)) if *id == attachment_id
    ));
    let pins = store.list_space_attachment_pins().await.unwrap();
    assert_eq!(pins.len(), 1);
    assert!(pins[0] == first_pin || pins[0] == second_pin);
    store.shutdown().await.unwrap();
}

#[tokio::test]
async fn verified_fetch_installs_recoverable_space_attachment_pin() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("downloaded-attachment.bin");
    std::fs::write(&source, [52; 64]).unwrap();
    let store = FilesystemBlobStore::load(directory.path().join("blobs"))
        .await
        .unwrap();
    let imported = store
        .inner
        .blobs()
        .add_path(&source)
        .temp_tag()
        .await
        .unwrap();
    let hash = CiphertextBlobHash::from_bytes(*imported.hash().as_bytes());
    let SpaceBlobFetchPreparation::Local(verified) =
        store.prepare_space_blob_fetch(hash, 64).await.unwrap()
    else {
        panic!("complete local ciphertext must verify without a network fetch");
    };
    let pin = SpaceAttachmentPin {
        attachment_id: RoomAttachmentId::from_bytes([53; 32]),
        hash,
    };

    assert_eq!(
        store
            .install_verified_space_attachment_pin(&verified, pin)
            .await
            .unwrap(),
        SpaceAttachmentPinInstall::Inserted
    );
    assert_eq!(
        store
            .install_verified_space_attachment_pin(&verified, pin)
            .await
            .unwrap(),
        SpaceAttachmentPinInstall::Existing
    );
    assert_eq!(store.list_space_attachment_pins().await.unwrap(), [pin]);
    assert!(
        store
            .remove_space_attachment_pin_if_hash(pin)
            .await
            .unwrap()
    );
    store.shutdown().await.unwrap();
}

#[tokio::test]
async fn verified_space_attachment_lease_holds_exact_live_pin() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("leased-attachment.bin");
    std::fs::write(&source, [50; 64]).unwrap();
    let store = FilesystemBlobStore::load(directory.path().join("blobs"))
        .await
        .unwrap();
    let attachment_id = RoomAttachmentId::from_bytes([51; 32]);
    let imported = store
        .inner
        .blobs()
        .add_path(&source)
        .temp_tag()
        .await
        .unwrap();
    let pin = SpaceAttachmentPin {
        attachment_id,
        hash: CiphertextBlobHash::from_bytes(*imported.hash().as_bytes()),
    };
    store.ensure_space_attachment_pin(pin, 64).await.unwrap();

    assert!(matches!(
        store.acquire_verified_space_attachment_lease(pin, 63).await,
        Err(BlobStoreError::SpaceAttachmentSizeMismatch(id)) if id == attachment_id
    ));
    let lease = store
        .acquire_verified_space_attachment_lease(pin, 64)
        .await
        .unwrap();
    let mut removing = {
        let store = store.clone();
        tokio::spawn(async move { store.remove_space_attachment_pin_if_hash(pin).await })
    };
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(20), &mut removing)
            .await
            .is_err()
    );
    drop(lease);
    assert!(removing.await.unwrap().unwrap());
    assert!(matches!(
        store.acquire_verified_space_attachment_lease(pin, 64).await,
        Err(BlobStoreError::IncompleteSpaceAttachment)
    ));
    store.shutdown().await.unwrap();
}

#[tokio::test]
async fn prepare_room_branding_fetch_locally_validates_exact_avatar_without_pinning() {
    let directory = tempfile::tempdir().unwrap();
    let store = FilesystemBlobStore::load(directory.path().join("blobs"))
        .await
        .unwrap();
    let avatar = crate::validate_room_avatar(test_png()).unwrap();
    let reference = avatar.reference().clone();
    let source = store
        .inner
        .blobs()
        .add_bytes(avatar.encoded().to_vec())
        .temp_tag()
        .await
        .unwrap();
    drop(source);

    let RoomBrandingFetchPreparation::Local(verified) =
        store.prepare_room_branding_fetch(&reference).await.unwrap()
    else {
        panic!("complete local branding must not require a network fetch");
    };
    assert_eq!(
        verified.stored(),
        StoredRoomBrandingBlob::from_reference(&reference)
    );
    assert!(store.list_room_branding_pins().await.unwrap().is_empty());
    let tags = store.inner.tags().list_temp_tags().await.unwrap();
    tokio::pin!(tags);
    assert_eq!(
        tags.next().await.unwrap().hash,
        Hash::from_bytes(reference.blob_hash.into_bytes())
    );
    assert!(tags.next().await.is_none());
    drop(verified);
    store.shutdown().await.unwrap();
}

#[tokio::test]
async fn prepare_room_branding_fetch_requires_full_matching_avatar_reference() {
    let directory = tempfile::tempdir().unwrap();
    let store = FilesystemBlobStore::load(directory.path().join("blobs"))
        .await
        .unwrap();
    let avatar = crate::validate_room_avatar(test_png()).unwrap();
    let source = store
        .inner
        .blobs()
        .add_bytes(avatar.encoded().to_vec())
        .temp_tag()
        .await
        .unwrap();
    drop(source);

    let mut wrong_dimensions = avatar.reference().clone();
    wrong_dimensions.pixel_width = 3;
    assert!(matches!(
        store.prepare_room_branding_fetch(&wrong_dimensions).await,
        Err(BlobStoreError::RoomBrandingReferenceMismatch)
    ));
    let mut wrong_media = avatar.reference().clone();
    wrong_media.media_type = hub_core::room_metadata::RoomAvatarMediaType::JPEG;
    assert!(matches!(
        store.prepare_room_branding_fetch(&wrong_media).await,
        Err(BlobStoreError::RoomBrandingReferenceMismatch)
    ));
    assert!(store.list_room_branding_pins().await.unwrap().is_empty());
    store.shutdown().await.unwrap();
}

#[tokio::test]
async fn prepare_room_branding_fetch_rejects_size_and_hash_failures_without_pinning() {
    let directory = tempfile::tempdir().unwrap();
    let store = FilesystemBlobStore::load(directory.path().join("blobs"))
        .await
        .unwrap();
    let avatar = crate::validate_room_avatar(test_png()).unwrap();
    let source = store
        .inner
        .blobs()
        .add_bytes(avatar.encoded().to_vec())
        .temp_tag()
        .await
        .unwrap();
    drop(source);

    let mut wrong_size = avatar.reference().clone();
    wrong_size.encoded_bytes += 1;
    assert!(matches!(
        store.prepare_room_branding_fetch(&wrong_size).await,
        Err(BlobStoreError::RoomBrandingSizeMismatch { .. })
    ));
    let mut zero_hash = avatar.reference().clone();
    zero_hash.blob_hash = RoomBrandingBlobHash::from_bytes([0; 32]);
    assert!(matches!(
        store.prepare_room_branding_fetch(&zero_hash).await,
        Err(BlobStoreError::InvalidRoomBrandingReference)
    ));
    assert!(store.list_room_branding_pins().await.unwrap().is_empty());
    store.shutdown().await.unwrap();
}

#[tokio::test]
async fn prepare_room_branding_fetch_missing_blob_prepares_bounded_remote_get_without_tag() {
    let directory = tempfile::tempdir().unwrap();
    let store = FilesystemBlobStore::load(directory.path().join("blobs"))
        .await
        .unwrap();
    let reference = crate::validate_room_avatar(test_png())
        .unwrap()
        .reference()
        .clone();

    assert!(matches!(
        store.prepare_room_branding_fetch(&reference).await.unwrap(),
        RoomBrandingFetchPreparation::Remote(_)
    ));
    assert!(store.list_room_branding_pins().await.unwrap().is_empty());
    let tags = store.inner.tags().list_temp_tags().await.unwrap();
    tokio::pin!(tags);
    assert!(tags.next().await.is_none());
    store.shutdown().await.unwrap();
}

fn test_png() -> Vec<u8> {
    let mut encoded = Vec::new();
    PngEncoder::new(&mut encoded)
        .write_image(&[0; 24], 2, 3, ExtendedColorType::Rgba8)
        .unwrap();
    encoded
}

#[tokio::test]
async fn physical_collection_rejects_an_expected_alias_moved_to_another_hash() {
    let directory = tempfile::tempdir().unwrap();
    let first_source = directory.path().join("first-shared.bin");
    let changed_source = directory.path().join("changed-alias.bin");
    std::fs::write(&first_source, [40; 32]).unwrap();
    std::fs::write(&changed_source, [41; 32]).unwrap();
    let store = FilesystemBlobStore::load(directory.path().join("changed-physical-blobs"))
        .await
        .unwrap();
    let first_id = ContentId::from_bytes([42; 32]);
    let second_id = ContentId::from_bytes([43; 32]);
    let first = store
        .import_pinned_ciphertext(&first_source, first_id)
        .await
        .unwrap();
    store
        .import_pinned_ciphertext(&first_source, second_id)
        .await
        .unwrap();
    store
        .remove_content_pin_if_hash(ContentPin {
            content_id: first_id,
            hash: first.hash,
        })
        .await
        .unwrap();
    let changed = store
        .import_pinned_ciphertext(&changed_source, first_id)
        .await
        .unwrap();
    assert_ne!(changed.hash, first.hash);

    assert!(matches!(
        store
            .collect_exact_physical_blob(
                PhysicalBlobHash::from_bytes(first.hash.into_bytes()),
                vec![
                    PhysicalBlobPin::Content(first_id),
                    PhysicalBlobPin::Content(second_id),
                ],
            )
            .await,
        Err(BlobStoreError::ContentPinChanged(id)) if id == first_id
    ));
    assert_eq!(store.list_content_pins().await.unwrap().len(), 2);
    assert_eq!(
        store.ciphertext_status(first.hash).await.unwrap(),
        CiphertextBlobStatus::Complete { size: 32 }
    );
    store.shutdown().await.unwrap();
}

#[tokio::test]
async fn legacy_content_collection_fails_closed_on_an_alias() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("legacy-shared.bin");
    std::fs::write(&source, [34; 32]).unwrap();
    let store = FilesystemBlobStore::load(directory.path().join("legacy-physical-blobs"))
        .await
        .unwrap();
    let first_id = ContentId::from_bytes([35; 32]);
    let second_id = ContentId::from_bytes([36; 32]);
    let first = store
        .import_pinned_ciphertext(&source, first_id)
        .await
        .unwrap();
    store
        .import_pinned_ciphertext(&source, second_id)
        .await
        .unwrap();

    assert!(matches!(
        store
            .collect_exact_content_pin(ContentPin {
                content_id: first_id,
                hash: first.hash,
            })
            .await,
        Err(BlobStoreError::PhysicalPinSetIncomplete)
    ));
    assert_eq!(store.list_content_pins().await.unwrap().len(), 2);
    assert_eq!(
        store.ciphertext_status(first.hash).await.unwrap(),
        CiphertextBlobStatus::Complete { size: 32 }
    );
    store.shutdown().await.unwrap();
}

#[tokio::test]
async fn physical_collection_requires_every_persistent_namespace() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("cross-class.bin");
    std::fs::write(&source, [37; 32]).unwrap();
    let store = FilesystemBlobStore::load(directory.path().join("cross-class-blobs"))
        .await
        .unwrap();
    let content_id = ContentId::from_bytes([38; 32]);
    let branding_id = RoomBrandingId::from_bytes([39; 32]);
    let attachment_id = RoomAttachmentId::from_bytes([40; 32]);
    let stored = store
        .import_pinned_ciphertext(&source, content_id)
        .await
        .unwrap();
    {
        let _operation = store.operations.write().await;
        store
            .pin_room_branding_hash_owned(branding_id, Hash::from_bytes(stored.hash.into_bytes()))
            .await
            .unwrap();
        store
            .pin_space_attachment_hash_owned(
                attachment_id,
                Hash::from_bytes(stored.hash.into_bytes()),
            )
            .await
            .unwrap();
    }
    let target = PhysicalBlobHash::from_bytes(stored.hash.into_bytes());
    assert_eq!(
        store.physical_pins_for_hash(target).await.unwrap(),
        vec![
            PhysicalBlobPin::Content(content_id),
            PhysicalBlobPin::RoomBranding(branding_id),
            PhysicalBlobPin::SpaceAttachment(attachment_id),
        ]
    );

    assert!(matches!(
        store
            .collect_exact_physical_blob(target, vec![PhysicalBlobPin::Content(content_id)])
            .await,
        Err(BlobStoreError::PhysicalPinSetIncomplete)
    ));
    assert_eq!(store.list_content_pins().await.unwrap().len(), 1);
    assert_eq!(store.list_room_branding_pins().await.unwrap().len(), 1);
    assert_eq!(store.list_space_attachment_pins().await.unwrap().len(), 1);

    store
        .collect_exact_physical_blob(
            target,
            vec![
                PhysicalBlobPin::Content(content_id),
                PhysicalBlobPin::RoomBranding(branding_id),
                PhysicalBlobPin::SpaceAttachment(attachment_id),
            ],
        )
        .await
        .unwrap();
    assert!(store.list_content_pins().await.unwrap().is_empty());
    assert!(store.list_room_branding_pins().await.unwrap().is_empty());
    assert!(store.list_space_attachment_pins().await.unwrap().is_empty());
    assert_eq!(
        store.ciphertext_status(stored.hash).await.unwrap(),
        CiphertextBlobStatus::Missing
    );
    store.shutdown().await.unwrap();
}

#[tokio::test]
async fn verified_reader_blocks_collection_until_drop() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("reader.bin");
    std::fs::write(&source, [7; 32]).unwrap();
    let store = FilesystemBlobStore::load(directory.path().join("reader-blobs"))
        .await
        .unwrap();
    let content_id = ContentId::from_bytes([8; 32]);
    let stored = store
        .import_pinned_ciphertext(&source, content_id)
        .await
        .unwrap();
    let (_, reader) = store.open_verified_ciphertext(stored.hash).await.unwrap();
    assert!(
        store
            .remove_content_pin_if_hash(ContentPin {
                content_id,
                hash: stored.hash,
            })
            .await
            .unwrap()
    );
    let collection_store = store.clone();
    let collection = tokio::spawn(async move {
        collection_store
            .collect_exact_unpinned_ciphertext(stored.hash)
            .await
    });
    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    assert!(!collection.is_finished());
    drop(reader);

    tokio::time::timeout(std::time::Duration::from_secs(2), collection)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(
        store.ciphertext_status(stored.hash).await.unwrap(),
        CiphertextBlobStatus::Missing
    );
    store.shutdown().await.unwrap();
}

#[tokio::test]
async fn exact_pin_collection_blocks_repin_until_completion_guard_drops() {
    let directory = tempfile::tempdir().unwrap();
    let first_path = directory.path().join("first.bin");
    let second_path = directory.path().join("second.bin");
    std::fs::write(&first_path, [9; 32]).unwrap();
    std::fs::write(&second_path, [10; 32]).unwrap();
    let store = FilesystemBlobStore::load(directory.path().join("repin-blobs"))
        .await
        .unwrap();
    let content_id = ContentId::from_bytes([11; 32]);
    let first = store
        .import_pinned_ciphertext(&first_path, content_id)
        .await
        .unwrap();

    let completion = store
        .collect_exact_content_pin(ContentPin {
            content_id,
            hash: first.hash,
        })
        .await
        .unwrap();
    let repin_store = store.clone();
    let repin = tokio::spawn(async move {
        repin_store
            .import_pinned_ciphertext(&second_path, content_id)
            .await
    });
    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    assert!(!repin.is_finished());
    drop(completion);

    let second = tokio::time::timeout(std::time::Duration::from_secs(2), repin)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_ne!(first.hash, second.hash);
    assert_eq!(
        store.ciphertext_status(first.hash).await.unwrap(),
        CiphertextBlobStatus::Missing
    );
    assert_eq!(
        store.ciphertext_status(second.hash).await.unwrap(),
        CiphertextBlobStatus::Complete { size: 32 }
    );
    store.shutdown().await.unwrap();
}
