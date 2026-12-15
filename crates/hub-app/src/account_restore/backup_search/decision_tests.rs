//! These tests use sealed state and the real adoption and search tables.
use super::*;
use hub_core::account_backup::AccountBackupVersion;
use hub_core::account_state_export::ACCOUNT_STATE_EXPORT_SCHEMA;
use hub_crypto::{OsEntropy, VaultPassword};

fn root(app: &HubApp, password: &VaultPassword) -> RootVaultSession {
    let identity = app.store().local_identity().unwrap().unwrap();
    app.store()
        .vault()
        .unlock_root_password(
            VaultKey::new(identity.account_id(), VaultRecordKind::Root),
            password,
            1,
        )
        .unwrap()
}

fn seal(root: &RootVaultSession, body: &[u8], counter: u64, author: u8) -> Vec<u8> {
    root.seal_account_backup(
        AccountBackupVersion {
            counter,
            author_device_id: DeviceId::from_bytes([author; 32]),
        },
        ACCOUNT_STATE_EXPORT_SCHEMA,
        body,
        &mut OsEntropy,
    )
    .unwrap()
}

fn keep(app: &HubApp, blob: &[u8]) -> [u8; 32] {
    let hash = hub_core::account_backup::decode_account_backup(blob)
        .unwrap()
        .envelope
        .unsigned
        .ciphertext_hash;
    app.offer_retrieved_backup_for_restore(blob).unwrap();
    hash
}

#[test]
fn search_003_late_merge_never_installs_on_restart() {
    let (dir, app, _, password) = tests::journaled_search();
    let session = root(&app, &password);
    let owner = session.root().account_id();
    let body = session
        .open_account_backup(
            app.pending_account_backup_adoption()
                .unwrap()
                .unwrap()
                .blob(),
        )
        .unwrap();
    let first = seal(&session, &body, 10, 80);
    let installed_hash = keep(&app, &first);
    app.apply_search_candidate_for_test(&session).unwrap();
    let journal = app.store().account_backup_adoptions();
    let begun = journal.resume_decision(owner).unwrap().unwrap();
    assert_eq!(begun.pending.ciphertext_hash, installed_hash);
    assert!(
        app.finish_account_backup_reviewed(&begun.review.unwrap())
            .unwrap()
    );
    drop(app);

    // A crash with the extra branch still queued, including the gap between
    // the last additive write and retirement. Neither can become a settings install.
    for (counter, author, after_apply) in [(9, 60, false), (10, 90, true)] {
        let app = HubApp::open(Some(dir.path())).unwrap();
        let extra = seal(&session, &body, counter, author);
        let hash = keep(&app, &extra);
        let installed = app.installed_restore().unwrap().unwrap();
        app.store()
            .account_backup_adoptions()
            .record_restore_merge(installed.key, &extra, RestoreBranchState::Merging)
            .unwrap();
        if after_apply {
            app.merge_account_backup(&session, &extra).unwrap();
        }
        drop(app);
        let app = HubApp::open(Some(dir.path())).unwrap();
        assert!(!matches!(
            app.restore_backup_search_status(),
            Some(RestoreBackupSearchStatus::Found { .. })
        ));
        app.apply_search_candidate_for_test(&session).unwrap();
        assert!(app.restore_backup_preferences().is_none());
        assert!(app.pending_account_backup_adoption().unwrap().is_none());
        assert!(
            !app.store()
                .found_restore_copies()
                .unwrap()
                .iter()
                .any(|(h, _)| *h == hash)
        );
        assert!(matches!(
            app.restore_backup_search_status(),
            Some(RestoreBackupSearchStatus::Installed { version: 10, .. })
        ));
    }
    let app = HubApp::open(Some(dir.path())).unwrap();
    keep(&app, &first);
    app.apply_search_candidate_for_test(&session).unwrap();
    assert!(app.pending_account_backup_adoption().unwrap().is_none());
    let conflict = seal(&session, &body, 10, 80);
    keep(&app, &conflict);
    assert!(app.apply_search_candidate_for_test(&session).is_err());
    assert!(app.restore_backup_preferences().is_none());
    let higher = seal(&session, &body, 11, 70);
    keep(&app, &higher);
    drop(app);
    let app = HubApp::open(Some(dir.path())).unwrap();
    assert!(matches!(
        app.restore_backup_search_status(),
        Some(RestoreBackupSearchStatus::ConfirmInstall { version: 11, .. })
    ));
}

#[test]
fn search_003_corrupt_window_is_not_an_acknowledged_skip_or_a_new_search() {
    let dir = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(dir.path())).unwrap();
    app.store()
        .write_raw_restore_backup_search_window(&[0; 3])
        .unwrap();
    assert!(!app.skip_restore_backup_search());
    app.open_restore_backup_search(unix_now_ms_saturating());
    assert!(app.store().restore_backup_search_window().is_err());
    assert!(app.restore_backup_search_status().is_none());
}

#[test]
fn search_003_unreadable_legacy_anchor_blocks_admission_without_losing_the_file() {
    let (dir, app, _, password) = tests::journaled_search();
    let path = dir.path().join("restore-backup-anchor.bin");
    std::fs::write(&path, b"damaged").unwrap();
    let session = root(&app, &password);
    assert!(app.apply_search_candidate_for_test(&session).is_err());
    assert!(
        !app.pending_account_backup_adoption()
            .unwrap()
            .unwrap()
            .begun()
    );
    assert_eq!(std::fs::read(path).unwrap(), b"damaged");
}

#[test]
fn search_003_durable_keep_failure_cannot_succeed_in_memory() {
    let (_dir, app, _, _) = tests::journaled_search();
    let held = app.pending_account_backup_adoption().unwrap().unwrap();
    app.account_restore.search.found().dirty.clear();
    app.store()
        .drop_found_restore_copy(held.ciphertext_hash)
        .unwrap();
    // The existing bytes cannot be overwritten. This exercises an actual store error.
    app.store()
        .keep_found_restore_copy(held.ciphertext_hash, b"damaged")
        .unwrap();
    assert!(app.offer_retrieved_backup_for_restore(held.blob()).is_err());
    assert!(app.account_restore.search.found().dirty.is_empty());
    assert_eq!(app.store().found_restore_copies().unwrap()[0].1, b"damaged");
}

#[tokio::test]
async fn search_003_signed_floor_and_changed_preview_require_review_even_after_reopen() {
    let (dir, app, _, password) = tests::journaled_search();
    let session = root(&app, &password);
    let held = app.pending_account_backup_adoption().unwrap().unwrap();
    let body = session.open_account_backup(held.blob()).unwrap();
    let next = seal(&session, &body, 8, 60);
    let owner = session.root().account_id();
    let verified = hub_crypto::account_backup::verify_account_backup(&next, owner).unwrap();
    app.store()
        .own_account_backup_versions()
        .observe_signed_floor(owner, &verified)
        .unwrap();
    drop(app);
    let app = Arc::new(HubApp::open(Some(dir.path())).unwrap());
    assert!(matches!(
        app.restore_backup_search_status(),
        Some(RestoreBackupSearchStatus::ConfirmInstall {
            newer_known: Some(8),
            ..
        })
    ));
    let identity = app.store().local_identity().unwrap().unwrap();
    assert_eq!(drive(&app, identity, None).await, SearchResult::Review);
    let Some(RestoreBackupAction::Review { token, .. }) = app.restore_backup_action() else {
        panic!("the reviewed offer needs its own token");
    };
    assert!(app.restore_backup_review_current(token));
    // Replace the exact reviewed row with a picked file, without raising the floor again.
    app.stage_account_backup_for_restore(&next).unwrap();
    assert!(!app.restore_backup_review_current(token));
    assert!(matches!(
        app.install_reviewed_restore_backup(&session, token),
        Err(crate::AccountBackupImportError::Changed)
    ));
    assert!(
        !app.pending_account_backup_adoption()
            .unwrap()
            .unwrap()
            .begun()
    );
}

#[tokio::test]
async fn search_003_legacy_anchor_migrates_once_and_an_older_review_keeps_settings() {
    let (dir, app, _, password) = tests::journaled_search();
    let identity = app.store().local_identity().unwrap().unwrap();
    let owner = identity.account_id();
    let session = root(&app, &password);
    let held = app.pending_account_backup_adoption().unwrap().unwrap();
    let body = session.open_account_backup(held.blob()).unwrap();
    let older = seal(&session, &body, 7, 43);
    keep(&app, &older);
    let floor = AccountBackupVersion {
        counter: 8,
        author_device_id: DeviceId::from_bytes([3; 32]),
    };
    let file = "restore-backup-anchor.bin";
    hub_store::data_key::write_document(dir.path(), file, &postcard::to_allocvec(&floor).unwrap())
        .unwrap();
    // A lower discovery floor already in J1 is not proof that the old file
    // has been considered.
    let journal = app.store().account_backup_adoptions();
    journal
        .raise_restore_anchor(
            journal.restore_identity(owner).unwrap(),
            held.backup_version,
        )
        .unwrap();
    drop(app);
    let app = Arc::new(HubApp::open(Some(dir.path())).unwrap());
    assert_eq!(app.store().found_restore_hashes().unwrap().len(), 2);
    assert_eq!(drive(&app, identity, None).await, SearchResult::Review);
    let journal = app.store().account_backup_adoptions();
    let attempt = journal.restore_identity(owner).unwrap();
    assert_eq!(journal.restore_anchor(attempt).unwrap(), Some(floor));
    app.account_restore
        .backup_anchor
        .raise(app.store(), owner, held.backup_version)
        .unwrap();
    assert_eq!(journal.restore_anchor(attempt).unwrap(), Some(floor));
    drop(app);
    // Even damage to the retired writer's file cannot undo the committed cutover.
    std::fs::write(dir.path().join(file), b"retired").unwrap();
    let app = Arc::new(HubApp::open(Some(dir.path())).unwrap());
    assert_eq!(drive(&app, identity, None).await, SearchResult::Review);
    let Some(RestoreBackupAction::Review { token, key }) = app.restore_backup_action() else {
        panic!("no usable review");
    };
    assert!(
        app.install_reviewed_restore_backup(&session, token)
            .unwrap()
    );
    assert_eq!(app.installed_restore_backup().unwrap().key, key);
    assert!(app.restore_backup_preferences().is_none());
    assert!(app.finish_installed_restore_backup(key).unwrap());
    assert!(app.store().restore_attempt().unwrap().unwrap().settled);
    assert_eq!(std::fs::read(dir.path().join(file)).unwrap(), b"retired");
}

#[tokio::test]
async fn search_003_skip_defers_across_restart_and_floor_change_invalidates_unlock() {
    let (dir, app, _, password) = tests::journaled_search();
    let identity = app.store().local_identity().unwrap().unwrap();
    let session = root(&app, &password);
    assert!(app.skip_restore_backup_search());
    assert_eq!(drive(&app, identity, None).await, SearchResult::Review);
    let Some(RestoreBackupAction::Review { token, key }) = app.restore_backup_action() else {
        panic!("a skipped offer has to wait");
    };
    let newer = AccountBackupVersion {
        counter: key.version.counter + 1,
        ..key.version
    };
    app.account_restore
        .backup_anchor
        .raise(app.store(), identity.account_id(), newer)
        .unwrap();
    assert!(!app.restore_backup_review_current(token));
    assert!(matches!(
        app.install_reviewed_restore_backup(&session, token),
        Err(ImportError::Changed)
    ));
    assert_eq!(
        app.restore_backup_action(),
        Some(RestoreBackupAction::Changed)
    );
    drop(app);
    let app = Arc::new(HubApp::open(Some(dir.path())).unwrap());
    assert_eq!(drive(&app, identity, None).await, SearchResult::Review);
    let Some(RestoreBackupAction::Review { token: fresh, .. }) = app.restore_backup_action() else {
        panic!("the changed decision needs a new review");
    };
    assert_ne!(token, fresh);
    assert!(
        app.install_reviewed_restore_backup(&session, fresh)
            .unwrap()
    );
    assert!(app.restore_backup_preferences().is_none());
    assert!(app.finish_installed_restore_backup(key).unwrap());
}

#[tokio::test]
async fn search_003_unlock_to_fetch_never_installs_a_journal_row() {
    let (_dir, app, _, password) = tests::journaled_search();
    let identity = app.store().local_identity().unwrap().unwrap();
    let session = root(&app, &password);
    let held = app.pending_account_backup_adoption().unwrap().unwrap();
    let target = AccountId::from_bytes([3; 32]);
    let addr = IrohEndpointAddr::new(iroh::SecretKey::from_bytes(&[9; 32]).public());
    app.account_restore.clear_credentials();
    app.needs_fetch(identity, target, addr);
    assert_eq!(
        app.restore_backup_action(),
        Some(RestoreBackupAction::NeedsFetchUnlock { target })
    );
    assert!(matches!(
        app.install_found_restore_backup(&session),
        Err(ImportError::Changed)
    ));
    assert_eq!(
        app.pending_account_backup_adoption().unwrap().unwrap(),
        held
    );
    assert_eq!(
        drive(&app, identity, None).await,
        SearchResult::NeedsInstallUnlock
    );
    let Some(RestoreBackupAction::NeedsInstallUnlock { token, key }) = app.restore_backup_action()
    else {
        panic!("expected a distinct install unlock");
    };
    assert_eq!(key.ciphertext_hash, held.ciphertext_hash);
    assert!(
        app.install_reviewed_restore_backup(&session, token)
            .unwrap()
    );
    assert!(app.finish_installed_restore_backup(key).unwrap());
}

#[tokio::test]
async fn search_003_begun_replay_and_late_replacement_have_separate_decisions() {
    let (dir, app, _, password) = tests::journaled_search();
    let identity = app.store().local_identity().unwrap().unwrap();
    let session = root(&app, &password);
    let held = app.pending_account_backup_adoption().unwrap().unwrap();
    let body = session.open_account_backup(held.blob()).unwrap();
    // Crash after J2 applied state and before the search published anything.
    let (_, original) = app
        .adopt_restore_account_backup(&session, held.blob(), held.ciphertext_hash)
        .unwrap();
    let later = seal(&session, &body, 12, 44);
    let hash = keep(&app, &later);
    drop(app);
    let app = Arc::new(HubApp::open(Some(dir.path())).unwrap());
    assert!(app.apply_search_candidate_for_test(&session).unwrap());
    assert_eq!(
        app.installed_restore_backup().unwrap().key.ciphertext_hash,
        held.ciphertext_hash
    );
    assert!(app.restore_backup_preferences().is_none());
    assert!(app.finish_account_backup_reviewed(&original).unwrap());
    assert!(app.store().found_restore_copy(hash).unwrap().is_some());
    assert_eq!(drive(&app, identity, None).await, SearchResult::Review);
    let Some(RestoreBackupAction::Review { token, key }) = app.restore_backup_action() else {
        panic!("a later settings install needs its own review");
    };
    assert_eq!(key.ciphertext_hash, hash);
    assert!(
        app.install_reviewed_restore_backup(&session, token)
            .unwrap()
    );
    assert!(!app.finish_account_backup_reviewed(&original).unwrap());
    assert_eq!(app.restore_backup_preferences().unwrap().0, hash);
    assert!(app.finish_installed_restore_backup(key).unwrap());
}

#[test]
fn search_003_found_snapshot_is_linear_then_visits_only_new_arrivals() {
    for n in [12u8, 24] {
        let dir = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(dir.path())).unwrap();
        for i in 0..n {
            app.store()
                .keep_found_restore_copy([i; 32], &[i; 128])
                .unwrap();
        }
        let hashes = app.take_found().unwrap();
        assert_eq!(hashes.len(), usize::from(n));
        let mut bytes = 0;
        for hash in hashes {
            bytes += app.store().found_restore_copy(hash).unwrap().unwrap().len();
        }
        assert_eq!(bytes, usize::from(n) * 128);
        assert!(app.take_found().unwrap().is_empty());
        app.account_restore.search.found().dirty.insert([1; 32]);
        assert_eq!(app.take_found().unwrap().len(), 1);
    }
}

#[test]
fn search_003_incomplete_install_and_merge_keep_both_sources_across_reopen() {
    let (dir, app, _, password) = tests::journaled_search();
    let session = root(&app, &password);
    let held = app.pending_account_backup_adoption().unwrap().unwrap();
    let mut snapshot: hub_core::account_state_export::AccountStateExport =
        hub_core::codec::decode_canonical_body(&session.open_account_backup(held.blob()).unwrap())
            .unwrap();
    snapshot.omitted.account_records = 1;
    let body = hub_core::codec::encode_canonical_body(&snapshot).unwrap();
    let first = seal(&session, &body, 15, 22);
    let second = seal(&session, &body, 14, 33);
    keep(&app, &first);
    keep(&app, &second);
    assert!(app.apply_search_candidate_for_test(&session).unwrap());
    let installed = app.installed_restore_backup().unwrap();
    assert!(app.finish_installed_restore_backup(installed.key).unwrap());
    drop(app);
    let app = HubApp::open(Some(dir.path())).unwrap();
    assert_eq!(app.installed_restore().unwrap(), Some(installed));
    for blob in [first, second] {
        let key = RestoreCopyKey::verify(installed.key.owner, &blob).unwrap();
        assert_eq!(
            app.store()
                .account_backup_adoptions()
                .restore_branch(key)
                .unwrap(),
            Some(RestoreBranchState::Incomplete)
        );
        assert_eq!(
            app.store().found_restore_copy(key.ciphertext_hash).unwrap(),
            Some(blob)
        );
    }
    app.stage_next_branch(installed).unwrap();
    assert!(app.pending_account_backup_adoption().unwrap().is_none());
}

#[test]
fn search_003_empty_fetch_does_not_skip_or_claim_installation() {
    let (dir, app, _, _) = tests::journaled_search();
    let identity = app.store().local_identity().unwrap().unwrap();
    let held = app.pending_account_backup_adoption().unwrap().unwrap();
    let journal = app.store().account_backup_adoptions();
    assert!(
        journal
            .retire_unusable_offer(identity.account_id(), held.blob())
            .unwrap()
    );
    app.set_search_status(Some(RestoreBackupSearchStatus::Found {
        version: held.backup_version.counter,
    }));
    app.rest_search(None);
    assert_eq!(
        app.restore_backup_search_status(),
        Some(RestoreBackupSearchStatus::Ended { installed: false })
    );
    drop(app);
    let app = HubApp::open(Some(dir.path())).unwrap();
    assert!(!chose_fresh_start(&app));
    assert_eq!(app.installed_restore().unwrap(), None);
    assert!(
        app.store()
            .restore_backup_search_window()
            .unwrap()
            .unwrap()
            .until_ms
            > 0
    );
}
