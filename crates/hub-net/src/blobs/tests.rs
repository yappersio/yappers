use super::*;

/// F7: a hash whose unclean-start check reached no verdict is not known good. No new pin may
/// name it while that verdict is missing, so possibly corrupt bytes are never served under it.
#[tokio::test]
async fn an_inconclusive_unclean_check_keeps_the_hash_unpinnable() {
    let directory = tempfile::tempdir().unwrap();
    let store = FilesystemBlobStore::load(directory.path()).await.unwrap();
    let hash = CiphertextBlobHash::from_bytes([233; 32]);
    store.pin_journal.mark_unverified(hash);
    assert!(matches!(
        store.refuse_condemned(hash).await,
        Err(BlobStoreError::CorruptStoredBlob(found)) if found == hash
    ));
    store.shutdown().await.unwrap();
}

#[tokio::test]
async fn stalled_space_blob_get_hits_idle_deadline() {
    let progress = n0_future::stream::pending::<GetProgressItem>();
    let error = await_space_blob_get(progress, Duration::from_millis(10))
        .await
        .expect_err("stalled GET must not retain resources forever");
    assert!(matches!(error, BlobStoreError::SpaceBlobFetchIdleTimeout));
}

/// G-08: the only deadline is the 30 s no-progress one. A GET that advances
/// every 20 s for a minute is slower than the old fixed range deadline and
/// still finishes.
#[tokio::test(start_paused = true)]
async fn a_slow_space_blob_get_that_keeps_progressing_is_not_dropped() {
    let items = std::collections::VecDeque::from([
        GetProgressItem::Progress(100),
        GetProgressItem::Progress(200),
        GetProgressItem::Progress(300),
        GetProgressItem::Done(Default::default()),
    ]);
    let progress = n0_future::stream::unfold(items, |mut items| async move {
        tokio::time::sleep(Duration::from_secs(20)).await;
        items.pop_front().map(|item| (item, items))
    });
    await_space_blob_get(progress, SPACE_BLOB_GET_IDLE_TIMEOUT)
        .await
        .expect("a GET that keeps making progress is never dropped");
}

/// A GET that stops making progress closes its own stream; the shared
/// connection stays open for the next GET.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_idle_get_leaves_the_shared_connection_open() {
    use iroh::protocol::{AcceptError, ProtocolHandler, Router};

    #[derive(Debug)]
    struct StallingBlobs;

    impl ProtocolHandler for StallingBlobs {
        async fn accept(&self, connection: iroh::endpoint::Connection) -> Result<(), AcceptError> {
            while let Ok((send, mut recv)) = connection.accept_bi().await {
                tokio::spawn(async move {
                    let mut scratch = [0_u8; 1024];
                    let _ = recv.read(&mut scratch).await;
                    // Hold the stream open without sending: the fetcher idles.
                    tokio::time::sleep(Duration::from_secs(60)).await;
                    drop(send);
                });
            }
            Ok(())
        }
    }

    let directory = tempfile::tempdir().unwrap();
    let receiver = FilesystemBlobStore::load(directory.path().join("receiver"))
        .await
        .unwrap();
    let provider_endpoint = crate::EndpointConfig::new(
        iroh::SecretKey::from_bytes(&[0xa1; 32]),
        crate::EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let router = Router::builder(provider_endpoint.clone())
        .accept(iroh_blobs::ALPN, StallingBlobs)
        .spawn();
    let fetcher = crate::EndpointConfig::new(
        iroh::SecretKey::from_bytes(&[0xa2; 32]),
        crate::EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let connection =
        crate::peer_protocol::connect_alpn(&fetcher, provider_endpoint.addr(), iroh_blobs::ALPN)
            .await
            .unwrap();
    let hash = CiphertextBlobHash::from_bytes([0xa3; 32]);
    let bytes = 2 * 1024 * 1024;
    let idle = Duration::from_millis(50);

    for attempt in 0..2 {
        let SpaceBlobSpanPreparation::Remote(span) = receiver
            .prepare_space_blob_span(hash, bytes, 1024 * 1024, &[])
            .await
            .unwrap()
        else {
            panic!("the ciphertext is missing");
        };
        let error = receiver
            .execute_space_blob_range_with_idle_timeout(connection.clone(), span.range, idle)
            .await
            .unwrap_err();
        assert!(matches!(error, BlobStoreError::SpaceBlobFetchIdleTimeout));
        assert!(
            connection.close_reason().is_none(),
            "attempt {attempt} closed the shared connection"
        );
    }

    // The holder quits between two GETs: the next one is interrupted, not a fault of this store,
    // so its download waits for a holder instead of failing for good.
    router.shutdown().await.unwrap();
    connection.closed().await;
    let SpaceBlobSpanPreparation::Remote(span) = receiver
        .prepare_space_blob_span(hash, bytes, 1024 * 1024, &[])
        .await
        .unwrap()
    else {
        panic!("the ciphertext is missing");
    };
    let error = receiver
        .execute_space_blob_range(connection, span.range)
        .await
        .unwrap_err();
    assert!(
        matches!(
            error,
            BlobStoreError::SpaceBlobFetchInterrupted(BlobFetchInterruption::Broken)
        ),
        "{error:?}"
    );
    fetcher.close().await;
    receiver.shutdown().await.unwrap();
}

/// P7 5.6: an import that finishes but is dropped before its record (a crash
/// between import and record) has no pin to name it, so collection can take
/// it; nothing records it as an owned single-owner blob.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_streamed_import_dropped_before_record_names_no_pin() {
    use std::io::Write as _;

    let directory = tempfile::tempdir().unwrap();
    let store = FilesystemBlobStore::load(directory.path().join("blobs"))
        .await
        .unwrap();
    let content_id = ContentId::from_bytes([0x31; 32]);
    let ciphertext = vec![0x32_u8; 256 * 1024];
    let (mut sink, import) = store.stream_scoped_attachment_import(content_id).unwrap();
    let written = ciphertext.clone();
    tokio::task::spawn_blocking(move || sink.write_all(&written).unwrap())
        .await
        .unwrap();
    let imported = import.complete().await.unwrap();
    assert_eq!(imported.ciphertext_size, ciphertext.len() as u64);
    let hash = imported.hash;
    drop(imported);

    assert!(
        store
            .physical_pins_for_hash(PhysicalBlobHash::from_bytes(*hash.as_bytes()))
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(store.scoped_attachment_pin(content_id).await.unwrap(), None);
    assert!(
        store.dirty_blob_page(None).await.unwrap().0.is_empty(),
        "a dropped import leaves no journal entry"
    );
}

/// P7 5.6: a DM's streaming import that is dropped before its record (a crash
/// between import and pin) names no content pin and leaves no journal entry.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dropped_dm_streamed_import_names_no_pin_or_journal() {
    use std::io::Write as _;

    let directory = tempfile::tempdir().unwrap();
    let store = FilesystemBlobStore::load(directory.path().join("blobs"))
        .await
        .unwrap();
    let ciphertext = vec![0x42_u8; 256 * 1024];
    let (mut sink, import) = store.stream_ciphertext_import().unwrap();
    let written = ciphertext.clone();
    tokio::task::spawn_blocking(move || sink.write_all(&written).unwrap())
        .await
        .unwrap();
    let imported = import.complete().await.unwrap();
    let hash = imported.hash;
    drop(imported);

    assert!(
        store
            .physical_pins_for_hash(PhysicalBlobHash::from_bytes(*hash.as_bytes()))
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        store.dirty_blob_page(None).await.unwrap().0.is_empty(),
        "a dropped import leaves no journal entry"
    );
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
    // The GC loop runs on iroh-blobs' own runtime and real clock, a poll a second: a collection
    // ends within about two polls, so these waits allow five seconds.
    tokio::time::timeout(std::time::Duration::from_secs(5), collection)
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
            std::time::Duration::from_secs(5),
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
async fn verified_fetch_installs_recoverable_scoped_attachment_pin() {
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
    let pin = ScopedAttachmentPin {
        content_id: ContentId::from_bytes([53; 32]),
        hash,
    };

    assert_eq!(
        store
            .install_verified_scoped_attachment_pin(&verified, pin)
            .await
            .unwrap(),
        SpaceAttachmentPinInstall::Inserted
    );
    assert_eq!(
        store
            .install_verified_scoped_attachment_pin(&verified, pin)
            .await
            .unwrap(),
        SpaceAttachmentPinInstall::Existing
    );
    assert_eq!(
        store.list_scoped_attachment_pins_owned().await.unwrap(),
        [pin]
    );
    assert!(
        store
            .remove_scoped_attachment_pin_if_hash(pin)
            .await
            .unwrap()
    );
    store.shutdown().await.unwrap();
}

#[tokio::test]
async fn verified_scoped_attachment_lease_holds_exact_live_pin() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("leased-attachment.bin");
    std::fs::write(&source, [50; 64]).unwrap();
    let store = FilesystemBlobStore::load(directory.path().join("blobs"))
        .await
        .unwrap();
    let content_id = ContentId::from_bytes([51; 32]);
    let imported = store
        .inner
        .blobs()
        .add_path(&source)
        .temp_tag()
        .await
        .unwrap();
    let hash = CiphertextBlobHash::from_bytes(*imported.hash().as_bytes());
    let pin = ScopedAttachmentPin { content_id, hash };
    store
        .import_pinned_scoped_attachment_ciphertext(&source, content_id, hash, 64)
        .await
        .unwrap();

    assert!(matches!(
        store.acquire_verified_scoped_attachment_lease(pin, 63).await,
        Err(BlobStoreError::ScopedAttachmentSizeMismatch(id)) if id == content_id
    ));
    let lease = store
        .acquire_verified_scoped_attachment_lease(pin, 64)
        .await
        .unwrap();
    // A pin change never waits for a lease (a serve can last as long as its
    // transfer); the lease keeps the leased bytes themselves, which no
    // collection removes while it is held.
    assert!(
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            store.remove_scoped_attachment_pin_if_hash(pin)
        )
        .await
        .expect("a pin removal must not wait for a lease")
        .unwrap()
    );
    assert!(matches!(
        store.collect_exact_unpinned_ciphertext(hash).await,
        Err(BlobStoreError::GcContentInUse)
    ));
    assert_eq!(
        store.ciphertext_status(hash).await.unwrap(),
        CiphertextBlobStatus::Complete { size: 64 }
    );
    drop(lease);
    assert!(matches!(
        store
            .acquire_verified_scoped_attachment_lease(pin, 64)
            .await,
        Err(BlobStoreError::IncompleteScopedAttachment)
    ));
    store.shutdown().await.unwrap();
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
async fn physical_collection_requires_every_persistent_namespace() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("cross-class.bin");
    std::fs::write(&source, [37; 32]).unwrap();
    let store = FilesystemBlobStore::load(directory.path().join("cross-class-blobs"))
        .await
        .unwrap();
    let content_id = ContentId::from_bytes([38; 32]);
    let attachment_id = ContentId::from_bytes([40; 32]);
    let stored = store
        .import_pinned_ciphertext(&source, content_id)
        .await
        .unwrap();
    store
        .import_pinned_scoped_attachment_ciphertext(&source, attachment_id, stored.hash, 32)
        .await
        .unwrap();
    let target = PhysicalBlobHash::from_bytes(stored.hash.into_bytes());
    assert_eq!(
        store.physical_pins_for_hash(target).await.unwrap(),
        vec![
            PhysicalBlobPin::Content(content_id),
            PhysicalBlobPin::ScopedAttachment(attachment_id),
        ]
    );

    assert!(matches!(
        store
            .collect_exact_physical_blob(target, vec![PhysicalBlobPin::Content(content_id)])
            .await,
        Err(BlobStoreError::PhysicalPinSetIncomplete)
    ));
    assert_eq!(store.list_content_pins().await.unwrap().len(), 1);
    assert_eq!(
        store
            .list_scoped_attachment_pins_owned()
            .await
            .unwrap()
            .len(),
        1
    );

    store
        .collect_exact_physical_blob(
            target,
            vec![
                PhysicalBlobPin::Content(content_id),
                PhysicalBlobPin::ScopedAttachment(attachment_id),
            ],
        )
        .await
        .unwrap();
    assert!(store.list_content_pins().await.unwrap().is_empty());
    assert!(
        store
            .list_scoped_attachment_pins_owned()
            .await
            .unwrap()
            .is_empty()
    );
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

    tokio::time::timeout(std::time::Duration::from_secs(5), collection)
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
        .collect_exact_physical_blob(
            PhysicalBlobHash::from_bytes(first.hash.into_bytes()),
            vec![PhysicalBlobPin::Content(content_id)],
        )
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

    let second = tokio::time::timeout(std::time::Duration::from_secs(5), repin)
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

#[tokio::test]
async fn pin_changes_do_not_wait_for_a_lease_in_flight() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("leased.bin");
    std::fs::write(&source, [12; 32]).unwrap();
    let store = FilesystemBlobStore::load(directory.path().join("leased-blobs"))
        .await
        .unwrap();
    let stored = store
        .import_pinned_ciphertext(&source, ContentId::from_bytes([13; 32]))
        .await
        .unwrap();
    let SpaceBlobFetchPreparation::Local(verified) = store
        .prepare_space_blob_fetch(stored.hash, stored.ciphertext_size)
        .await
        .unwrap()
    else {
        panic!("an imported blob is complete locally");
    };
    // A serve holds its lease for its whole transfer.
    let lease = store.acquire_ciphertext_lease(stored.hash).await.unwrap();
    let wait = std::time::Duration::from_secs(2);

    let content = ContentId::from_bytes([14; 32]);
    let scoped = ScopedAttachmentPin {
        content_id: ContentId::from_bytes([15; 32]),
        hash: stored.hash,
    };
    assert!(
        tokio::time::timeout(wait, store.install_verified_content_pin(&verified, content))
            .await
            .expect("a content pin install must not wait for a serve")
            .unwrap()
    );
    assert_eq!(
        tokio::time::timeout(
            wait,
            store.install_verified_scoped_attachment_pin(&verified, scoped)
        )
        .await
        .expect("a scoped pin install must not wait for a serve")
        .unwrap(),
        SpaceAttachmentPinInstall::Inserted
    );
    assert!(
        tokio::time::timeout(wait, store.remove_scoped_attachment_pin_if_hash(scoped))
            .await
            .expect("a pin removal must not wait for a serve")
            .unwrap()
    );
    drop(lease);
    store.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_collection_gives_way_to_content_in_use_without_holding_reads_back() {
    let directory = tempfile::tempdir().unwrap();
    let target_path = directory.path().join("in-use.bin");
    std::fs::write(&target_path, [16; 32]).unwrap();
    let store = FilesystemBlobStore::load(directory.path().join("in-use-blobs"))
        .await
        .unwrap();
    let target_id = ContentId::from_bytes([17; 32]);
    let target = store
        .import_pinned_ciphertext(&target_path, target_id)
        .await
        .unwrap();
    assert!(store.unpin(target_id).await.unwrap());
    let lease = store.acquire_ciphertext_lease(target.hash).await.unwrap();

    let collection_store = store.clone();
    let collection = tokio::spawn(async move {
        collection_store
            .collect_exact_unpinned_ciphertext(target.hash)
            .await
    });
    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    // A waiting collection is no queued writer: a new read still goes through.
    tokio::time::timeout(
        std::time::Duration::from_millis(500),
        store.ciphertext_status(target.hash),
    )
    .await
    .expect("a read must not queue behind a waiting collection")
    .unwrap();
    let error = tokio::time::timeout(std::time::Duration::from_secs(5), collection)
        .await
        .expect("a collection waits a bounded time")
        .unwrap()
        .expect_err("the blob is still being served");
    assert!(matches!(error, BlobStoreError::GcContentInUse));
    assert!(error.is_physical_gc_preflight_conflict());
    assert_eq!(
        store.ciphertext_status(target.hash).await.unwrap(),
        CiphertextBlobStatus::Complete { size: 32 }
    );
    drop(lease);
    store.shutdown().await.unwrap();
}

#[tokio::test]
async fn misleading_descriptor_does_not_remove_a_shared_complete_blob() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("shared.bin");
    std::fs::write(&source, vec![7; 64 * 1024]).unwrap();
    let store = FilesystemBlobStore::load(directory.path().join("blobs"))
        .await
        .unwrap();
    let content_id = ContentId::from_bytes([0x81; 32]);
    let stored = store
        .import_pinned_ciphertext(&source, content_id)
        .await
        .unwrap();
    assert!(matches!(
        store.prepare_space_blob_fetch(stored.hash, 1024).await,
        Err(BlobStoreError::SpaceBlobFetchSizeMismatch { .. })
    ));
    assert!(matches!(
        store
            .prepare_space_blob_ranges(stored.hash, 1024, 256 * 1024)
            .await,
        Err(BlobStoreError::SpaceBlobFetchSizeMismatch { .. })
    ));
    assert_eq!(
        store.ciphertext_status(stored.hash).await.unwrap(),
        CiphertextBlobStatus::Complete {
            size: stored.ciphertext_size
        }
    );
    assert!(
        store
            .list_content_pins()
            .await
            .unwrap()
            .iter()
            .any(|pin| pin.content_id == content_id)
    );
    store.shutdown().await.unwrap();
}

/// A cancelled Space fetch's partial is removed at once, its resume lease
/// ended; a complete blob, and a partial a pin names, stay.
#[tokio::test]
async fn a_cancelled_download_discards_its_partial_and_never_a_complete_blob() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("payload");
    std::fs::write(&path, vec![19; 128 * 1024]).unwrap();
    let source = FilesystemBlobStore::load(directory.path().join("source"))
        .await
        .unwrap();
    let stored = source
        .import_pinned_ciphertext(&path, ContentId::from_bytes([234; 32]))
        .await
        .unwrap();
    assert!(
        !source
            .discard_partial_space_blob(stored.hash)
            .await
            .unwrap()
    );
    assert!(matches!(
        source.ciphertext_status(stored.hash).await.unwrap(),
        CiphertextBlobStatus::Complete { .. }
    ));

    let store = FilesystemBlobStore::load(directory.path().join("partial"))
        .await
        .unwrap();
    store
        .import_partial_for_test(&source, stored.hash, stored.ciphertext_size)
        .await
        .unwrap();
    assert!(store.discard_partial_space_blob(stored.hash).await.unwrap());
    assert_eq!(
        store.ciphertext_status(stored.hash).await.unwrap(),
        CiphertextBlobStatus::Missing
    );
    assert!(
        !matches!(store.download_lease(stored.hash).await.unwrap(), Some((_, until)) if until > 0),
        "the resume lease ended"
    );
    assert!(!store.discard_partial_space_blob(stored.hash).await.unwrap());

    store
        .import_partial_for_test(&source, stored.hash, stored.ciphertext_size)
        .await
        .unwrap();
    store
        .restore_content_pin(ContentId::from_bytes([235; 32]), stored.hash)
        .await
        .unwrap();
    assert!(!store.discard_partial_space_blob(stored.hash).await.unwrap());
    assert!(matches!(
        store.ciphertext_status(stored.hash).await.unwrap(),
        CiphertextBlobStatus::Partial { .. }
    ));
    store.shutdown().await.unwrap();
    source.shutdown().await.unwrap();
}

/// The bytes a download that goes on may count on: the verified ones of a partial, kept from
/// collection by a renewed lease; none of a blob nothing is stored of, which records no lease,
/// nor of one whose stored bytes went unchecked.
#[tokio::test]
async fn a_resumed_download_counts_only_on_verified_bytes_it_keeps() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("payload");
    std::fs::write(&path, vec![23; 128 * 1024]).unwrap();
    let source = FilesystemBlobStore::load(directory.path().join("source"))
        .await
        .unwrap();
    let stored = source
        .import_pinned_ciphertext(&path, ContentId::from_bytes([236; 32]))
        .await
        .unwrap();
    let (hash, bytes) = (stored.hash, stored.ciphertext_size);
    let store = FilesystemBlobStore::load(directory.path().join("partial"))
        .await
        .unwrap();
    assert_eq!(store.resume_space_blob(hash, bytes).await, 0);
    assert!(store.download_lease(hash).await.unwrap().is_none());

    store
        .import_partial_for_test(&source, hash, bytes)
        .await
        .unwrap();
    store.expire_download_for_test(hash).await.unwrap();
    assert_eq!(store.resume_space_blob(hash, bytes).await, 16 * 1024);
    assert!(store.download_lease(hash).await.unwrap().unwrap().1 > 0);
    assert!(matches!(
        store.collect_exact_unpinned_ciphertext(hash).await,
        Err(BlobStoreError::GcContentInUse)
    ));

    store.pin_journal.mark_unverified(hash);
    assert_eq!(store.resume_space_blob(hash, bytes).await, 0);
    store.shutdown().await.unwrap();
    source.shutdown().await.unwrap();
}

/// #213: the ranges of one download share the lease the first recorded rather than each writing
/// it again; a lease that ended, or one for fewer bytes, is still recorded afresh.
#[tokio::test]
async fn a_fresh_download_lease_is_reused_and_an_ended_one_recorded_again() {
    let directory = tempfile::tempdir().unwrap();
    let hash = CiphertextBlobHash::from_bytes([232; 32]);
    let store = FilesystemBlobStore::load(directory.path()).await.unwrap();
    store.begin_download(hash, 1024).await.unwrap();
    let (bytes, until) = store.download_lease(hash).await.unwrap().unwrap();
    assert_eq!(bytes, 1024);
    assert!(store.pin_journal.lease_is_fresh(hash, 1024));
    store.begin_download(hash, 512).await.unwrap();
    assert_eq!(
        store.download_lease(hash).await.unwrap(),
        Some((1024, until)),
        "a range of the same download writes nothing"
    );
    store.begin_download(hash, 4096).await.unwrap();
    assert_eq!(store.download_lease(hash).await.unwrap().unwrap().0, 4096);

    store.expire_download_for_test(hash).await.unwrap();
    assert!(!store.pin_journal.lease_is_fresh(hash, 1));
    assert_eq!(store.download_lease(hash).await.unwrap().unwrap().1, 0);
    store.begin_download(hash, 4096).await.unwrap();
    assert!(
        store.download_lease(hash).await.unwrap().unwrap().1 > 0,
        "an ended lease is recorded again"
    );
    store.shutdown().await.unwrap();
}

#[tokio::test]
async fn download_intent_is_durable_and_protects_live_resumes() {
    let directory = tempfile::tempdir().unwrap();
    let hash = CiphertextBlobHash::from_bytes([231; 32]);
    let store = FilesystemBlobStore::load(directory.path()).await.unwrap();
    store.begin_download(hash, 1024).await.unwrap();
    let before = store.download_lease(hash).await.unwrap().unwrap();
    store.shutdown().await.unwrap();
    let store = FilesystemBlobStore::load(directory.path()).await.unwrap();
    assert_eq!(store.download_lease(hash).await.unwrap(), Some(before));
    assert!(store.dirty_blob_page(None).await.unwrap().0.contains(&hash));
    assert!(matches!(
        store.collect_exact_unpinned_ciphertext(hash).await,
        Err(BlobStoreError::GcContentInUse)
    ));
    store.expire_download_for_test(hash).await.unwrap();
    let checked = store.checked_ciphertext(hash).await.unwrap();
    // A nonexistent payload costs no physical owner; a real partial uses its
    // bounded expected allocation once the persisted resume window expires.
    assert_eq!(checked.expired_partial_bytes(u64::MAX), None);
    drop(checked);
    store.acknowledge_blob_transition(hash).await.unwrap();
    assert!(store.download_lease(hash).await.unwrap().is_none());
    store.shutdown().await.unwrap();
}

/// S10: an unsupported pin journal version is data a newer app wrote, not damage that warrants
/// moving the whole content store aside; only a typed damage error classifies, never a message.
#[tokio::test]
async fn corruption_classification_ignores_an_unknown_journal_version() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("blobs");
    FilesystemBlobStore::load(&root)
        .await
        .unwrap()
        .shutdown()
        .await
        .unwrap();
    {
        let database = super::open_encrypted_database(
            &root.join("pin-journal-v1.redb"),
            super::test_data_key(),
            "pin-journal-v1.redb",
            None,
        )
        .unwrap();
        let write = database.begin_write().unwrap();
        write
            .open_table(redb::TableDefinition::<&str, u64>::new("meta"))
            .unwrap()
            .insert("version", 2)
            .unwrap();
        write.commit().unwrap();
    }
    let error = FilesystemBlobStore::load(&root).await.unwrap_err();
    assert!(!error.is_corruption(), "{error}");
    assert!(
        !BlobStoreError::upstream("open the pin journal", "pin journal is corrupt: bad page")
            .is_corruption()
    );
    assert!(
        BlobStoreError::DamagedStore {
            file: "pin-journal-v1.redb",
            detail: "bad page".to_owned(),
        }
        .is_corruption()
    );
}

/// E1: an import flushes at least one real blob file to disk before the pin that names it.
#[tokio::test]
async fn imports_sync_their_blob_before_naming_a_pin() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("sync.bin");
    std::fs::write(&source, vec![7_u8; 64 * 1024]).unwrap();
    let store = FilesystemBlobStore::load(directory.path().join("sync-blobs"))
        .await
        .unwrap();
    let stored = store
        .import_pinned_ciphertext(&source, ContentId::from_bytes([8; 32]))
        .await
        .unwrap();
    assert!(
        store.import_sync_count_for_test() >= 1,
        "a 64 KiB import has at least one file to flush"
    );
    let data = store
        .paths
        .data_path(&Hash::from_bytes(stored.hash.into_bytes()));
    assert!(data.exists(), "the file-backed import reached the disk");

    let scoped_source = directory.path().join("scoped-sync.bin");
    let scoped_bytes = vec![9_u8; 64 * 1024];
    std::fs::write(&scoped_source, &scoped_bytes).unwrap();
    let scoped_hash = CiphertextBlobHash::from_bytes(*blake3::hash(&scoped_bytes).as_bytes());
    store
        .import_pinned_scoped_attachment_ciphertext(
            &scoped_source,
            ContentId::from_bytes([10; 32]),
            scoped_hash,
            64 * 1024,
        )
        .await
        .unwrap();
    assert!(
        store.import_sync_count_for_test() >= 2,
        "a scoped attachment import syncs before its pin too"
    );
    store.shutdown().await.unwrap();
}

/// E1: after an unclean start, an import whose stored bytes no longer hash to its name is
/// dropped, while the healthy import beside it keeps its pin.
#[tokio::test]
async fn unclean_start_drops_only_an_import_whose_bytes_do_not_hash() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("unclean-blobs");
    let healthy_source = directory.path().join("healthy.bin");
    let bad_source = directory.path().join("bad.bin");
    std::fs::write(&healthy_source, vec![3_u8; 64 * 1024]).unwrap();
    std::fs::write(&bad_source, vec![4_u8; 64 * 1024]).unwrap();
    let store = FilesystemBlobStore::load(&root).await.unwrap();
    let healthy_id = ContentId::from_bytes([11; 32]);
    let bad_id = ContentId::from_bytes([12; 32]);
    store
        .import_pinned_ciphertext(&healthy_source, healthy_id)
        .await
        .unwrap();
    let bad = store
        .import_pinned_ciphertext(&bad_source, bad_id)
        .await
        .unwrap();
    let bad_data = store
        .paths
        .data_path(&Hash::from_bytes(bad.hash.into_bytes()));
    store.close_unclean_for_test().await.unwrap();

    let mut bytes = std::fs::read(&bad_data).unwrap();
    bytes[0] ^= 0xff;
    std::fs::write(&bad_data, bytes).unwrap();

    let reopened = FilesystemBlobStore::load(&root).await.unwrap();
    assert!(
        reopened.content_pin(healthy_id).await.unwrap().is_some(),
        "a verified import keeps its pin"
    );
    assert!(
        reopened.content_pin(bad_id).await.unwrap().is_none(),
        "the failed import names no pin, so its message shows the file unavailable"
    );
    assert!(reopened.download_lease(bad.hash).await.unwrap().is_none());
    assert!(matches!(
        reopened.restore_content_pin(bad_id, bad.hash).await,
        Err(BlobStoreError::CorruptStoredBlob(hash)) if hash == bad.hash
    ));
    reopened.collect_condemned_blobs().await.unwrap();
    assert!(matches!(
        reopened
            .inner
            .blobs()
            .status(Hash::from_bytes(bad.hash.into_bytes()))
            .await
            .unwrap(),
        BlobStatus::NotFound
    ));
    reopened.shutdown().await.unwrap();
}

/// F7: an unclean start whose unacknowledged download never stored a byte does not condemn
/// the hash. It drops the pin and rows, and the same hash downloads again later.
#[tokio::test]
async fn unclean_start_forgets_a_download_that_stored_no_bytes() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("absent-unclean");
    let source = directory.path().join("absent.bin");
    let bytes = vec![8_u8; 32 * 1024];
    std::fs::write(&source, &bytes).unwrap();
    let hash = CiphertextBlobHash::from_bytes(*blake3::hash(&bytes).as_bytes());
    let content_id = ContentId::from_bytes([185; 32]);
    let store = FilesystemBlobStore::load(&root).await.unwrap();
    store
        .begin_download(hash, bytes.len() as u64)
        .await
        .unwrap();
    store.restore_content_pin(content_id, hash).await.unwrap();
    store.close_unclean_for_test().await.unwrap();

    let reopened = FilesystemBlobStore::load(&root).await.unwrap();
    assert!(
        !reopened.pin_journal.is_bad(hash).await.unwrap(),
        "a download with no bytes is not condemned"
    );
    assert!(
        reopened.content_pin(content_id).await.unwrap().is_none(),
        "its pin is dropped"
    );
    let imported = reopened
        .import_pinned_ciphertext(&source, content_id)
        .await
        .unwrap();
    assert_eq!(imported.hash, hash, "the same hash downloads again");
    reopened.shutdown().await.unwrap();
}

/// F7: the unclean-start drop reads content-pin tags from the blob store itself, so a tag
/// the journal index lost is removed and its condemned hash is collected.
#[tokio::test]
async fn unclean_start_drops_a_content_pin_tag_missing_from_the_journal() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("stray-pin-unclean");
    let source = directory.path().join("stray.bin");
    std::fs::write(&source, vec![9_u8; 64 * 1024]).unwrap();
    let content_id = ContentId::from_bytes([186; 32]);
    let store = FilesystemBlobStore::load(&root).await.unwrap();
    let stored = store
        .import_pinned_ciphertext(&source, content_id)
        .await
        .unwrap();
    let data = store
        .paths
        .data_path(&Hash::from_bytes(stored.hash.into_bytes()));
    // The crash left the tag but lost the journal's pin and hash index.
    store.pin_journal.installed(content_id, None).await.unwrap();
    store.close_unclean_for_test().await.unwrap();
    let mut bytes = std::fs::read(&data).unwrap();
    bytes[0] ^= 0xff;
    std::fs::write(&data, bytes).unwrap();

    let reopened = FilesystemBlobStore::load(&root).await.unwrap();
    assert!(
        reopened.content_pin(content_id).await.unwrap().is_none(),
        "the tag missing from the journal is still dropped"
    );
    reopened.collect_condemned_blobs().await.unwrap();
    assert!(matches!(
        reopened
            .inner
            .blobs()
            .status(Hash::from_bytes(stored.hash.into_bytes()))
            .await
            .unwrap(),
        BlobStatus::NotFound
    ));
    reopened.shutdown().await.unwrap();
}

/// F7: once a condemned blob is gone, good bytes for the same hash import and pin again.
#[tokio::test]
async fn a_condemned_blob_can_be_imported_again() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("reimport-condemned");
    let source = directory.path().join("reimport.bin");
    let good = vec![5_u8; 64 * 1024];
    std::fs::write(&source, &good).unwrap();
    let store = FilesystemBlobStore::load(&root).await.unwrap();
    let content_id = ContentId::from_bytes([13; 32]);
    let bad = store
        .import_pinned_ciphertext(&source, content_id)
        .await
        .unwrap();
    let bad_data = store
        .paths
        .data_path(&Hash::from_bytes(bad.hash.into_bytes()));
    store.close_unclean_for_test().await.unwrap();
    std::fs::write(&bad_data, b"wrong").unwrap();

    let reopened = FilesystemBlobStore::load(&root).await.unwrap();
    assert!(reopened.content_pin(content_id).await.unwrap().is_none());
    reopened.collect_condemned_blobs().await.unwrap();
    let retried_id = ContentId::from_bytes([14; 32]);
    let imported = reopened
        .import_pinned_ciphertext(&source, retried_id)
        .await
        .unwrap();
    assert_eq!(imported.hash, bad.hash);
    assert_eq!(
        reopened
            .content_pin(retried_id)
            .await
            .unwrap()
            .unwrap()
            .hash,
        bad.hash
    );
    assert!(matches!(
        reopened
            .inner
            .blobs()
            .status(Hash::from_bytes(bad.hash.into_bytes()))
            .await
            .unwrap(),
        BlobStatus::Complete { .. }
    ));
    reopened.shutdown().await.unwrap();
}

/// F7: one unreadable or truncated import does not stop the rest of the check; both failing
/// files are condemned.
#[tokio::test]
async fn one_unreadable_unclean_import_does_not_stop_the_check() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("two-bad-imports");
    let truncated_source = directory.path().join("truncated.bin");
    let corrupt_source = directory.path().join("corrupt.bin");
    std::fs::write(&truncated_source, vec![6_u8; 64 * 1024]).unwrap();
    std::fs::write(&corrupt_source, vec![7_u8; 64 * 1024]).unwrap();
    let store = FilesystemBlobStore::load(&root).await.unwrap();
    let first_id = ContentId::from_bytes([15; 32]);
    let second_id = ContentId::from_bytes([16; 32]);
    let first = store
        .import_pinned_ciphertext(&truncated_source, first_id)
        .await
        .unwrap();
    let second = store
        .import_pinned_ciphertext(&corrupt_source, second_id)
        .await
        .unwrap();
    let first_data = store
        .paths
        .data_path(&Hash::from_bytes(first.hash.into_bytes()));
    let second_data = store
        .paths
        .data_path(&Hash::from_bytes(second.hash.into_bytes()));
    store.close_unclean_for_test().await.unwrap();

    std::fs::write(&first_data, []).unwrap();
    let mut bytes = std::fs::read(&second_data).unwrap();
    bytes[0] ^= 0xff;
    std::fs::write(&second_data, bytes).unwrap();

    let reopened = FilesystemBlobStore::load(&root).await.unwrap();
    assert!(reopened.content_pin(first_id).await.unwrap().is_none());
    assert!(reopened.content_pin(second_id).await.unwrap().is_none());
    assert!(matches!(
        reopened.restore_content_pin(first_id, first.hash).await,
        Err(BlobStoreError::CorruptStoredBlob(hash)) if hash == first.hash
    ));
    assert!(matches!(
        reopened.restore_content_pin(second_id, second.hash).await,
        Err(BlobStoreError::CorruptStoredBlob(hash)) if hash == second.hash
    ));
    reopened.shutdown().await.unwrap();
}

/// HUNT-sync: damages one content-store database `file` in each way a disk leaves one (torn
/// write, zeroed file, garbage, half a file) and returns every damage the load neither opened
/// nor classified as corruption -- so the desktop's D4 path never moves the folder aside and
/// content storage stays uninitialised on every start.
async fn hunt_sync_unclassified_damage(file: &str) -> Vec<String> {
    let mut unclassified = Vec::new();
    for damage in ["empty", "garbage", "half", "zeroed-header"] {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("blobs");
        {
            let store = FilesystemBlobStore::load(&root).await.unwrap();
            let source = directory.path().join("source.bin");
            std::fs::write(&source, vec![9_u8; 64 * 1024]).unwrap();
            let _ = store
                .import_pinned_ciphertext(&source, ContentId::from_bytes([3; 32]))
                .await;
            store.shutdown().await.unwrap();
        }
        let path = root.join(file);
        let bytes = std::fs::read(&path).unwrap();
        let damaged = match damage {
            "empty" => Vec::new(),
            "garbage" => (0..bytes.len()).map(|i| (i * 31 + 7) as u8).collect(),
            "half" => bytes[..bytes.len() / 2].to_vec(),
            _ => {
                let mut copy = bytes.clone();
                let end = 4096.min(copy.len());
                copy[..end].fill(0);
                copy
            }
        };
        std::fs::write(&path, damaged).unwrap();
        let opened =
            tokio::time::timeout(Duration::from_secs(150), FilesystemBlobStore::load(&root)).await;
        match opened {
            Err(_) => unclassified.push(format!("{file}/{damage}: load hung")),
            Ok(Ok(store)) => {
                let _ = store.shutdown().await;
            }
            Ok(Err(error)) if error.is_corruption() => {}
            Ok(Err(error)) => unclassified.push(format!("{file}/{damage}: {error}")),
        }
    }
    unclassified
}

/// HUNT-sync-1: a damaged `blobs.db` (garbage, half a file, a zeroed header) fails the load as
/// damage instead of hanging it, so D4 moves the store aside.
#[tokio::test]
async fn hunt_sync_a_damaged_blobs_db_fails_the_load_as_corruption() {
    let unclassified = hunt_sync_unclassified_damage("blobs.db").await;
    assert!(
        unclassified.is_empty(),
        "damage neither opened nor classified as corruption: {unclassified:#?}"
    );
}

/// HUNT-sync-2: half a pin journal trips a redb assertion; the caught panic fails the load as
/// damage, so D4 moves the store aside.
#[tokio::test]
async fn hunt_sync_a_truncated_pin_journal_fails_the_load_as_corruption() {
    let unclassified = hunt_sync_unclassified_damage("pin-journal-v1.redb").await;
    assert!(
        unclassified.is_empty(),
        "damage neither opened nor classified as corruption: {unclassified:#?}"
    );
}
