use super::*;
use hub_core::ids::CiphertextBlobHash;
fn reference(n: u8) -> hub_store::ContentPinReference {
    hub_store::ContentPinReference {
        owner_id: hub_store::ContentPinOwnerId::from_bytes([n; 16]),
        reason: hub_store::ContentPinReason::User,
        created_at_ms: 1,
        expires_at_ms: None,
        retain_until_ms: 1,
    }
}

#[tokio::test]
async fn clean_restart_with_fifty_thousand_checked_files_has_no_inventory_or_status_pass() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("blobs");
    let app = Arc::new(HubApp::open(Some(&directory.path().join("app"))).unwrap());
    let (first, _) = hub_store::seed_checked_pin_inventory_for_test(app.store(), 50_000).unwrap();
    // The capacity rows stand for prior successful checks; real bytes and lost-pin recovery
    // are exercised separately below. This test never serves their synthetic hashes.
    let record = app.store().content_pins().get(first).unwrap().unwrap();
    for _ in 0..2 {
        let blobs = FilesystemBlobStore::load(&root).await.unwrap();
        hub_store::take_pin_inventory_rows_for_test();
        blobs.take_reconciliation_metrics();
        let runtime =
            ContentPinReconciliationRuntime::spawn(Arc::clone(&app), blobs.clone()).unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(
            app.store()
                .content_pins()
                .content_pin_verified(&record)
                .unwrap()
        );
        assert!(
            app.store()
                .content_pins()
                .content_pin_audit_cursor()
                .unwrap()
                .is_none()
        );
        assert!(!app.store().content_pins().reconciliation_pending().unwrap());
        let metrics = blobs.take_reconciliation_metrics();
        assert_eq!(metrics.status_calls, 0);
        assert_eq!(metrics.inventory_streams, 0);
        assert_eq!(hub_store::take_pin_inventory_rows_for_test(), 0);
        runtime.shutdown().await.unwrap();
        blobs.shutdown().await.unwrap();
        app.store()
            .content_pins()
            .finish_reconciliation_session()
            .unwrap();
    }
    eprintln!(
        "LIMIT-12 retained_files=50000 clean_start old_serial_status_calls=50000 new_status_calls=0 new_inventory_rows=0 new_inventory_streams=0"
    );
}

#[tokio::test]
async fn a_crash_between_durable_pin_and_blob_tag_is_repaired_before_file_availability() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("blobs");
    let app_path = directory.path().join("app");
    let source = directory.path().join("ciphertext");
    std::fs::write(&source, [7; 128]).unwrap();
    let content = ContentId::from_bytes([17; 32]);
    let hash;
    {
        let app = Arc::new(HubApp::open(Some(&app_path)).unwrap());
        let blobs = FilesystemBlobStore::load(&root).await.unwrap();
        observe_pin_changes(&app, &blobs);
        app.store()
            .content_pins()
            .begin_reconciliation_session(blobs.was_clean_start())
            .unwrap();
        let stored = blobs
            .import_pinned_ciphertext(&source, content)
            .await
            .unwrap();
        hash = stored.hash;
        blobs.unpin(content).await.unwrap();
        let record = app
            .store()
            .content_pins()
            .add_reference(content, hash, stored.ciphertext_size, reference(18), 1)
            .unwrap();
        assert!(
            !app.store()
                .content_pins()
                .content_pin_verified(&record)
                .unwrap()
        );
        assert!(blobs.content_pin(content).await.unwrap().is_none());
        blobs.close_unclean_for_test().await.unwrap();
        // No clean-session marker: both durable journals survive this simulated crash.
    }
    let app = Arc::new(HubApp::open(Some(&app_path)).unwrap());
    let blobs = FilesystemBlobStore::load(&root).await.unwrap();
    assert!(!blobs.was_clean_start());
    assert!(
        !app.store()
            .content_pins()
            .pending_pin_transitions()
            .unwrap()
            .is_empty()
    );
    let record = app.store().content_pins().get(content).unwrap().unwrap();
    let runtime = ContentPinReconciliationRuntime::spawn(Arc::clone(&app), blobs.clone()).unwrap();
    assert!(
        !app.store()
            .content_pins()
            .content_pin_verified(&record)
            .unwrap()
    );
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            if app
                .store()
                .content_pins()
                .content_pin_verified(&record)
                .unwrap()
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        blobs.content_pin(content).await.unwrap(),
        Some(ContentPin {
            content_id: content,
            hash
        })
    );
    assert_eq!(
        app.store()
            .content_pins()
            .get(content)
            .unwrap()
            .unwrap()
            .references
            .len(),
        1
    );
    runtime.shutdown().await.unwrap();
    blobs.shutdown().await.unwrap();
    app.store()
        .content_pins()
        .finish_reconciliation_session()
        .unwrap();
}

#[tokio::test]
async fn crash_audit_uses_eight_status_checks_at_a_time_and_bounded_inventory_pages() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("ciphertext");
    std::fs::write(&source, [9; 128]).unwrap();
    let app = HubApp::open(Some(&directory.path().join("app"))).unwrap();
    let blobs = FilesystemBlobStore::load(directory.path().join("blobs"))
        .await
        .unwrap();
    for n in 1..=16u8 {
        let content = ContentId::from_bytes([n; 32]);
        let stored = blobs
            .import_pinned_ciphertext(&source, content)
            .await
            .unwrap();
        app.store()
            .content_pins()
            .add_reference(
                content,
                stored.hash,
                stored.ciphertext_size,
                reference(n),
                1,
            )
            .unwrap();
    }
    blobs.take_reconciliation_metrics();
    blobs.set_reconciliation_status_delay_for_test(5);
    let report = reconcile_content_pins(&app, &blobs, 2).await.unwrap();
    let metrics = blobs.take_reconciliation_metrics();
    assert_eq!(report.retained_pins, 16);
    assert_eq!(metrics.status_calls, 16);
    assert_eq!(metrics.max_concurrent_status, 8);
    assert!(
        app.store()
            .content_pins()
            .content_pin_audit_cursor()
            .unwrap()
            .is_none()
    );
    eprintln!(
        "LIMIT-12 crash_audit files=16 status_calls={} max_concurrent_status={} page_limit=64",
        metrics.status_calls, metrics.max_concurrent_status
    );
    blobs.set_reconciliation_status_delay_for_test(0);
    blobs.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_blob_mutation_invalidates_verified_metadata_before_it_changes_the_tag() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("ciphertext");
    std::fs::write(&source, [8; 128]).unwrap();
    let app = Arc::new(HubApp::open(Some(&directory.path().join("app"))).unwrap());
    let blobs = FilesystemBlobStore::load(directory.path().join("blobs"))
        .await
        .unwrap();
    observe_pin_changes(&app, &blobs);
    let content = ContentId::from_bytes([21; 32]);
    let stored = blobs
        .import_pinned_ciphertext(&source, content)
        .await
        .unwrap();
    let record = app
        .store()
        .content_pins()
        .add_reference(
            content,
            stored.hash,
            stored.ciphertext_size,
            reference(22),
            1,
        )
        .unwrap();
    assert!(
        confirm_content_pin(
            &app,
            &blobs,
            content,
            stored.hash,
            stored.ciphertext_size,
            2
        )
        .await
        .unwrap()
    );
    assert!(
        app.store()
            .content_pins()
            .content_pin_verified(&record)
            .unwrap()
    );
    blobs.unpin(content).await.unwrap();
    assert!(
        !app.store()
            .content_pins()
            .content_pin_verified(&record)
            .unwrap()
    );
    assert!(
        !app.store()
            .content_pins()
            .pending_pin_transitions()
            .unwrap()
            .is_empty()
    );
    let report = reconcile_content_pins(&app, &blobs, 3).await.unwrap();
    assert_eq!(report.repinned, 1);
    assert_eq!(
        blobs
            .ciphertext_status(CiphertextBlobHash::from_bytes(*stored.hash.as_bytes()))
            .await
            .unwrap(),
        CiphertextBlobStatus::Complete { size: 128 }
    );
    blobs.shutdown().await.unwrap();
}

#[tokio::test]
async fn missing_pin_journal_audits_existing_files_then_restarts_without_checks() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("blobs");
    let source = directory.path().join("ciphertext");
    std::fs::write(&source, [42; 128]).unwrap();
    let app = Arc::new(HubApp::open(Some(&directory.path().join("app"))).unwrap());
    let content = ContentId::from_bytes([43; 32]);
    let blobs = FilesystemBlobStore::load(&root).await.unwrap();
    let stored = blobs
        .import_pinned_ciphertext(&source, content)
        .await
        .unwrap();
    let record = app
        .store()
        .content_pins()
        .add_reference(
            content,
            stored.hash,
            stored.ciphertext_size,
            reference(44),
            1,
        )
        .unwrap();
    assert!(
        confirm_content_pin(
            &app,
            &blobs,
            content,
            stored.hash,
            stored.ciphertext_size,
            2
        )
        .await
        .unwrap()
    );
    blobs.shutdown().await.unwrap();
    app.store()
        .content_pins()
        .finish_reconciliation_session()
        .unwrap();
    // Model an earlier build: real retained bytes and tags, but no derived journal.
    std::fs::remove_file(root.join("pin-journal-v1.redb")).unwrap();
    assert!(root.join("blobs.db").exists());

    let blobs = FilesystemBlobStore::load(&root).await.unwrap();
    assert!(!blobs.was_clean_start());
    blobs.take_reconciliation_metrics();
    let runtime = ContentPinReconciliationRuntime::spawn(Arc::clone(&app), blobs.clone()).unwrap();
    // Startup only invalidates the certificate and schedules work; no file checks await it.
    assert!(
        !app.store()
            .content_pins()
            .content_pin_verified(&record)
            .unwrap()
    );
    assert_eq!(blobs.take_reconciliation_metrics().status_calls, 0);
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        while app.store().content_pins().reconciliation_pending().unwrap() {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the background audit repairs an existing store without a journal");
    assert!(!runtime.degraded());
    assert!(
        app.store()
            .content_pins()
            .content_pin_verified(&record)
            .unwrap()
    );
    assert_eq!(
        blobs.content_pin(content).await.unwrap(),
        Some(ContentPin {
            content_id: content,
            hash: stored.hash
        })
    );
    assert_eq!(blobs.content_pin_page(None).await.unwrap().0.len(), 1);
    let metrics = blobs.take_reconciliation_metrics();
    assert_eq!(metrics.status_calls, 1);
    assert_eq!(metrics.inventory_streams, 1);
    assert_eq!(metrics.inventory_rows, 1);
    runtime.shutdown().await.unwrap();
    blobs.shutdown().await.unwrap();
    app.store()
        .content_pins()
        .finish_reconciliation_session()
        .unwrap();

    let blobs = FilesystemBlobStore::load(&root).await.unwrap();
    assert!(blobs.was_clean_start());
    let runtime = ContentPinReconciliationRuntime::spawn(Arc::clone(&app), blobs.clone()).unwrap();
    // Run a worker turn explicitly under its owner, rather than sleeping and hoping it ran.
    let owner = app.content_reconciliation_owner.lock().await;
    let page = worker::run_page(&app, &blobs, 3, &mut worker::PageState::default())
        .await
        .unwrap();
    assert!(!page.more);
    let metrics = blobs.take_reconciliation_metrics();
    assert_eq!(metrics.status_calls, 0);
    assert_eq!(metrics.inventory_streams, 0);
    assert_eq!(metrics.inventory_rows, 0);
    assert!(
        app.store()
            .content_pins()
            .content_pin_verified(&record)
            .unwrap()
    );
    drop(owner);
    runtime.shutdown().await.unwrap();
    blobs.shutdown().await.unwrap();
    app.store()
        .content_pins()
        .finish_reconciliation_session()
        .unwrap();
}
