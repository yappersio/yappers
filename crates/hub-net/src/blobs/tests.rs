use super::*;

#[test]
fn pin_names_are_fixed_and_do_not_contain_user_metadata() {
    let name = content_pin_name(ContentId::from_bytes([7; 32]));
    assert_eq!(&name[..CONTENT_PIN_PREFIX.len()], CONTENT_PIN_PREFIX);
    assert_eq!(&name[CONTENT_PIN_PREFIX.len()..], &[7; 32]);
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
