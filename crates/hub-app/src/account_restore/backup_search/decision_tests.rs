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
        app.account_restore
            .search
            .found()
            .interrupt_merge_after_import = Some(after_apply);
        assert!(matches!(
            app.apply_search_candidate_for_test(&session),
            Err(ImportError::Changed)
        ));
        assert!(
            app.account_restore
                .search
                .found()
                .interrupt_merge_after_import
                .is_none()
        );
        let key = RestoreCopyKey::verify(installed.key.owner, &extra).unwrap();
        assert_eq!(
            app.store()
                .account_backup_adoptions()
                .restore_branch(key)
                .unwrap(),
            Some(RestoreBranchState::Merging)
        );
        assert_eq!(app.store().found_restore_copy(hash).unwrap(), Some(extra));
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
    assert!(!app.start_account_restore_empty());
    assert!(!app.account_restore_start_empty_requested());
    app.open_restore_backup_search(unix_now_ms_saturating());
    assert!(app.store().restore_backup_search_window().is_err());
    assert!(app.restore_backup_search_status().is_none());
}

#[tokio::test]
async fn search_003_picked_file_install_survives_a_conflicting_secondary_branch() {
    let (dir, app, _, password) = tests::journaled_search();
    let session = root(&app, &password);
    let identity = app.store().local_identity().unwrap().unwrap();
    let held = app.pending_account_backup_adoption().unwrap().unwrap();
    let body = session.open_account_backup(held.blob()).unwrap();
    let picked = seal(&session, &body, 10, 50);
    let other = seal(&session, &body, 10, 50);
    let key = RestoreCopyKey::verify(identity.account_id(), &other).unwrap();
    let selected = app.stage_account_backup_for_restore(&picked).unwrap();
    assert!(selected.chosen());
    // A verified file queued before the floor was bound, as on a 0.0.3 reopen.
    app.store()
        .keep_found_restore_copy(key.ciphertext_hash, &other)
        .unwrap();
    assert!(app.skip_restore_backup_search());
    assert_eq!(drive(&app, identity, None).await, SearchResult::Review);
    let Some(RestoreBackupAction::Review { token, key: winner }) = app.restore_backup_action()
    else {
        panic!("picked file needs confirmation after Skip");
    };
    assert_eq!(winner.ciphertext_hash, selected.ciphertext_hash);
    assert!(
        app.install_reviewed_restore_backup(&session, token)
            .unwrap()
    );
    assert_eq!(app.restore_backup_action(), None);
    assert_eq!(
        app.restore_attempt_source(),
        Some(RestoreAttemptSource::File)
    );
    assert!(matches!(
        app.restore_backup_search_status(),
        Some(RestoreBackupSearchStatus::Installed { version: 10, .. })
    ));
    assert_eq!(app.installed_restore_backup().unwrap().key, winner);
    assert!(app.finish_installed_restore_backup(winner).unwrap());
    drop(app);
    let app = HubApp::open(Some(dir.path())).unwrap();
    assert_eq!(
        app.store().found_restore_copy(key.ciphertext_hash).unwrap(),
        Some(other)
    );
    assert_eq!(app.installed_restore().unwrap().unwrap().key, winner);
}

#[tokio::test]
async fn search_003_direct_install_succeeds_when_a_secondary_merge_needs_retry() {
    let (_dir, app, _, password) = tests::journaled_search();
    let session = root(&app, &password);
    let identity = app.store().local_identity().unwrap().unwrap();
    let secondary = app.pending_account_backup_adoption().unwrap().unwrap();
    let body = session.open_account_backup(secondary.blob()).unwrap();
    let winner = seal(&session, &body, 10, 50);
    let hash = keep(&app, &winner);
    app.account_restore
        .search
        .found()
        .interrupt_merge_after_import = Some(true);
    let keys = [RestoreCopyKey::verify(identity.account_id(), &winner).unwrap()];
    let outcome = drive(
        &app,
        identity,
        Some(HolderResponse {
            holder: AccountId::from_bytes([3; 32]),
            keys: &keys,
            requested: true,
        }),
    )
    .await;
    assert_eq!(direct_result(outcome), RestoreBackupAskOutcome::Installed);
    assert_eq!(app.restore_backup_action(), None);
    let installed = app.installed_restore_backup().unwrap();
    assert_eq!(installed.key.ciphertext_hash, hash);
    assert!(
        app.account_restore
            .search
            .found()
            .dirty
            .contains(&secondary.ciphertext_hash)
    );
    assert_eq!(
        app.store()
            .found_restore_copy(secondary.ciphertext_hash)
            .unwrap()
            .as_deref(),
        Some(secondary.blob())
    );
    assert!(app.finish_installed_restore_backup(installed.key).unwrap());
    app.merge_found_restore_copies(&session, installed).unwrap();
    assert!(
        app.store()
            .found_restore_copy(secondary.ciphertext_hash)
            .unwrap()
            .is_none()
    );
    assert_eq!(app.installed_restore().unwrap(), Some(installed));
}

#[tokio::test]
async fn search_003_older_pick_keeps_local_settings_when_the_anchor_rises() {
    let (_dir, app, _, password) = tests::journaled_search();
    let session = root(&app, &password);
    let identity = app.store().local_identity().unwrap().unwrap();
    let held = app.pending_account_backup_adoption().unwrap().unwrap();
    app.stage_account_backup_for_restore(held.blob()).unwrap();
    let newer = AccountBackupVersion {
        counter: held.backup_version.counter + 1,
        ..held.backup_version
    };
    app.account_restore
        .backup_anchor
        .raise(app.store(), identity.account_id(), newer)
        .unwrap();
    assert_eq!(drive(&app, identity, None).await, SearchResult::Review);
    let Some(RestoreBackupAction::Review { token, key }) = app.restore_backup_action() else {
        panic!("older pick needs its own review");
    };
    assert!(
        app.install_reviewed_restore_backup(&session, token)
            .unwrap()
    );
    assert_eq!(
        app.restore_attempt_source(),
        Some(RestoreAttemptSource::File)
    );
    assert!(app.restore_backup_preferences().is_none());
    assert!(app.finish_installed_restore_backup(key).unwrap());
}

#[test]
fn search_003_floor_conflict_is_preserved_without_an_offer_even_after_reopen() {
    let (dir, app, _, password) = tests::journaled_search();
    let session = root(&app, &password);
    let held = app.pending_account_backup_adoption().unwrap().unwrap();
    let body = session.open_account_backup(held.blob()).unwrap();
    let original = seal(&session, &body, 10, 50);
    let conflicting = seal(&session, &body, 10, 50);
    let owner = session.root().account_id();
    let verified = hub_crypto::account_backup::verify_account_backup(&original, owner).unwrap();
    app.store()
        .own_account_backup_versions()
        .observe_signed_floor(owner, &verified)
        .unwrap();
    let key = RestoreCopyKey::verify(owner, &conflicting).unwrap();
    assert!(
        !app.offer_retrieved_backup_for_restore(&conflicting)
            .unwrap()
    );
    drop(app);
    let app = HubApp::open(Some(dir.path())).unwrap();
    assert_eq!(
        app.pending_account_backup_adoption().unwrap().unwrap(),
        held
    );
    assert!(
        app.store()
            .has_isolated_restore_copy(key.ciphertext_hash, &conflicting)
            .unwrap()
    );
    assert!(
        app.store()
            .found_restore_copy(key.ciphertext_hash)
            .unwrap()
            .is_none()
    );
    // A newer signed floor must not make that damaged branch eligible again.
    let next = seal(&session, &body, 11, 50);
    let verified = hub_crypto::account_backup::verify_account_backup(&next, owner).unwrap();
    app.store()
        .own_account_backup_versions()
        .observe_signed_floor(owner, &verified)
        .unwrap();
    assert!(
        !app.offer_retrieved_backup_for_restore(&conflicting)
            .unwrap()
    );
    assert_eq!(
        app.pending_account_backup_adoption().unwrap().unwrap(),
        held
    );
}

#[tokio::test]
async fn search_003_failed_discovery_raise_survives_a_lower_observation_and_reopen() {
    let (dir, app, _, _) = tests::journaled_search();
    let identity = app.store().local_identity().unwrap().unwrap();
    let owner = identity.account_id();
    let held = app.pending_account_backup_adoption().unwrap().unwrap();
    let newer = AccountBackupVersion {
        counter: held.backup_version.counter + 5,
        ..held.backup_version
    };
    let anchor = &app.account_restore.backup_anchor;
    anchor.fail_next_raise();
    anchor.observe(app.store(), owner, newer);
    anchor.observe(app.store(), owner, held.backup_version);
    drop(app);
    let app = Arc::new(HubApp::open(Some(dir.path())).unwrap());
    assert_eq!(drive(&app, identity, None).await, SearchResult::Review);
    assert!(matches!(app.restore_backup_search_status(),
        Some(RestoreBackupSearchStatus::ConfirmInstall { newer_known: Some(counter), .. })
        if counter == newer.counter));
}

#[tokio::test]
async fn search_003_failed_pass_keeps_the_offer_visible_and_retryable() {
    let (dir, app, _, _) = tests::journaled_search();
    let identity = app.store().local_identity().unwrap().unwrap();
    let held = app.pending_account_backup_adoption().unwrap().unwrap();
    let file = "restore-backup-anchor.bin";
    std::fs::write(dir.path().join(file), b"damaged").unwrap();
    assert_eq!(drive(&app, identity, None).await, SearchResult::Failed);
    assert_eq!(
        app.restore_backup_action(),
        Some(RestoreBackupAction::Failed)
    );
    assert_eq!(
        app.restore_backup_search_status(),
        Some(RestoreBackupSearchStatus::Found {
            version: held.backup_version.counter,
        })
    );
    // Repair and retry the same offer, without another receive.
    hub_store::data_key::write_document(
        dir.path(),
        file,
        &postcard::to_allocvec(&held.backup_version).unwrap(),
    )
    .unwrap();
    assert_eq!(
        drive(&app, identity, None).await,
        SearchResult::Installed(held.backup_version.counter)
    );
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
    assert_eq!(std::fs::read(&path).unwrap(), b"damaged");
    let archived = app.ignore_damaged_restore_backup_anchor().unwrap().unwrap();
    assert_eq!(std::fs::read(&archived).unwrap(), b"damaged");
    assert!(!path.exists());
    drop(app);
    let app = HubApp::open(Some(dir.path())).unwrap();
    assert!(app.apply_search_candidate_for_test(&session).unwrap());
    assert_eq!(std::fs::read(archived).unwrap(), b"damaged");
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
    // A preview must carry the token published with it, even if the action slot
    // changes before the desktop reads it.
    assert!(matches!(
        app.restore_backup_search_status(),
        Some(RestoreBackupSearchStatus::ConfirmInstall { review_token: Some(shown), .. })
            if shown == token
    ));
    // Replace the exact reviewed row with a picked file, without raising the floor again.
    app.stage_account_backup_for_restore(&next).unwrap();
    assert!(!app.restore_backup_review_current(token));
    assert!(matches!(
        app.install_reviewed_restore_backup(&session, token),
        Err(crate::AccountBackupImportError::Changed)
    ));
    assert_eq!(
        app.restore_backup_action(),
        Some(RestoreBackupAction::Changed)
    );
    assert_eq!(
        app.restore_backup_search_status(),
        Some(RestoreBackupSearchStatus::Found { version: 8 })
    );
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
    assert!(
        app.ignore_damaged_restore_backup_anchor()
            .unwrap()
            .is_none()
    );
    assert!(dir.path().join(file).exists());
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
    assert!(
        !dir.path().join(file).exists(),
        "do not reimport an unbound file into another attempt"
    );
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
async fn fxar_alices_automatic_ten_installs_when_bob_answers_eight() {
    let (_dir, app, _, password) = tests::journaled_search();
    let identity = app.store().local_identity().unwrap().unwrap();
    let session = root(&app, &password);
    let held = app.pending_account_backup_adoption().unwrap().unwrap();
    let body = session.open_account_backup(held.blob()).unwrap();
    let ten = seal(&session, &body, 10, 10);
    let eight = seal(&session, &body, 8, 8);
    let hash = keep(&app, &ten);
    keep(&app, &eight);
    let bob = AccountId::from_bytes([43; 32]);
    let key = RestoreCopyKey::verify(identity.account_id(), &eight).unwrap();
    assert_eq!(
        drive_requested(&app, identity, bob, &[key]).await,
        RestoreBackupAskOutcome::Installed
    );
    let done = app.installed_restore_backup().unwrap();
    assert_eq!(done.key.ciphertext_hash, hash);
    assert_eq!(app.restore_backup_preferences().unwrap().0, hash);
    assert_eq!(
        app.store()
            .account_backup_adoptions()
            .restore_branch(key)
            .unwrap(),
        Some(RestoreBranchState::Complete)
    );
}

#[tokio::test]
async fn fxar_seven_merges_beside_the_installed_nine_and_pending_ten() {
    let (_dir, app, _, password) = tests::journaled_search();
    let identity = app.store().local_identity().unwrap().unwrap();
    let session = root(&app, &password);
    let held = app.pending_account_backup_adoption().unwrap().unwrap();
    let body = session.open_account_backup(held.blob()).unwrap();
    keep(&app, &seal(&session, &body, 9, 9));
    assert!(app.apply_search_candidate_for_test(&session).unwrap());
    let done = app.installed_restore_backup().unwrap();
    assert!(app.finish_installed_restore_backup(done.key).unwrap());
    app.replace_app_password_open_root(Some(root(&app, &password)));
    let ten = keep(&app, &seal(&session, &body, 10, 10));
    assert_eq!(drive(&app, identity, None).await, SearchResult::Review);
    let seven = seal(&session, &body, 7, 7);
    let key = RestoreCopyKey::verify(identity.account_id(), &seven).unwrap();
    keep(&app, &seven);
    let bob = AccountId::from_bytes([43; 32]);
    let result = drive_requested(&app, identity, bob, &[key]).await;
    assert_eq!(result, RestoreBackupAskOutcome::Installed);
    assert_eq!(app.installed_restore().unwrap(), Some(done));
    assert!(app.installed_restore_backup().is_none());
    assert!(app.restore_backup_preferences().is_none());
    assert_eq!(
        app.store()
            .account_backup_adoptions()
            .restore_branch(key)
            .unwrap(),
        Some(RestoreBranchState::Complete)
    );
    assert_eq!(
        app.pending_account_backup_adoption()
            .unwrap()
            .unwrap()
            .ciphertext_hash,
        ten
    );
    assert!(
        matches!(app.restore_backup_search_status(), Some(RestoreBackupSearchStatus::ConfirmInstall {
        version: 10, holder_account: None, review_token: Some(token), ..
    }) if app.restore_backup_review_current(token))
    );
}

#[tokio::test]
async fn fxar_asking_for_an_older_deferred_friend_copy_only_merges_it() {
    merge_previously_deferred(false).await;
}

#[tokio::test]
async fn fxar_an_interrupted_deferred_merge_cannot_resume_as_an_install() {
    merge_previously_deferred(true).await;
}

async fn merge_previously_deferred(interrupt: bool) {
    let (dir, mut app, _, password) = tests::journaled_search();
    let identity = app.store().local_identity().unwrap().unwrap();
    let session = root(&app, &password);
    let held = app.pending_account_backup_adoption().unwrap().unwrap();
    let body = session.open_account_backup(held.blob()).unwrap();
    keep(&app, &seal(&session, &body, 9, 9));
    assert!(app.apply_search_candidate_for_test(&session).unwrap());
    let done = app.installed_restore_backup().unwrap();
    assert!(app.finish_installed_restore_backup(done.key).unwrap());
    app.replace_app_password_open_root(Some(root(&app, &password)));
    // A higher known floor sent this secondary to review before the explicit ask.
    app.account_restore
        .backup_anchor
        .raise(
            app.store(),
            identity.account_id(),
            AccountBackupVersion {
                counter: 10,
                ..done.key.version
            },
        )
        .unwrap();
    let seven = seal(&session, &body, 7, 7);
    keep(&app, &seven);
    assert_eq!(drive(&app, identity, None).await, SearchResult::Review);
    let Some(RestoreBackupAction::Review { key, token }) = app.restore_backup_action() else {
        panic!("missing secondary review");
    };
    assert_eq!(key.version.counter, 7);
    keep(&app, &seven);
    if interrupt {
        app.account_restore
            .search
            .found()
            .interrupt_merge_after_import = Some(false);
    }
    let outcome = drive_requested(&app, identity, AccountId::from_bytes([43; 32]), &[key]).await;
    if interrupt {
        assert_ne!(outcome, RestoreBackupAskOutcome::Installed);
        drop(app);
        app = Arc::new(HubApp::open(Some(dir.path())).unwrap());
        assert_eq!(
            app.store()
                .account_backup_adoptions()
                .restore_branch(key)
                .unwrap(),
            Some(RestoreBranchState::Merging)
        );
        assert_eq!(
            app.store().found_restore_copy(key.ciphertext_hash).unwrap(),
            Some(seven)
        );
        assert!(!app.apply_search_candidate_for_test(&session).unwrap());
    } else {
        assert_eq!(outcome, RestoreBackupAskOutcome::Installed);
    }
    assert_eq!(app.installed_restore().unwrap(), Some(done));
    assert_eq!(
        app.store()
            .account_backup_adoptions()
            .restore_branch(key)
            .unwrap(),
        Some(RestoreBranchState::Complete)
    );
    assert!(!app.restore_backup_review_current(token));
    assert!(app.restore_backup_action().is_none());
    assert!(app.pending_account_backup_adoption().unwrap().is_none());
}

#[tokio::test]
async fn fxa_defer_ten_keeps_its_token_when_five_arrives_in_the_background() {
    defer_ten_with_older_offer(false).await;
}

#[tokio::test]
async fn fxa_defer_ten_keeps_its_token_when_ten_displaced_eight() {
    defer_ten_with_older_offer(true).await;
}

async fn defer_ten_with_older_offer(displaced: bool) {
    let (dir, app, _, password) = tests::journaled_search();
    let identity = app.store().local_identity().unwrap().unwrap();
    let session = root(&app, &password);
    let held = app.pending_account_backup_adoption().unwrap().unwrap();
    let body = session.open_account_backup(held.blob()).unwrap();
    assert!(app.skip_restore_backup_search());
    app.replace_app_password_open_root(Some(root(&app, &password)));
    let older = if displaced {
        let hash = keep(&app, &seal(&session, &body, 8, 8));
        assert_eq!(drive(&app, identity, None).await, SearchResult::Review);
        Some(hash)
    } else {
        None
    };
    let ten = seal(&session, &body, 10, 10);
    let key = RestoreCopyKey::verify(identity.account_id(), &ten).unwrap();
    keep(&app, &ten);
    let carol = AccountId::from_bytes([44; 32]);
    assert_eq!(
        drive_requested(&app, identity, carol, &[key]).await,
        RestoreBackupAskOutcome::NeedsConfirm
    );
    let Some(RestoreBackupAction::Review { key: shown, token }) = app.restore_backup_action()
    else {
        panic!("missing version 10 review");
    };
    assert_eq!(shown, key);
    let status = app.restore_backup_search_status();
    let Some(RestoreBackupSearchStatus::ConfirmInstall {
        version,
        holder_account,
        review_token,
        ..
    }) = &status
    else {
        panic!("missing direct preview");
    };
    assert_eq!(
        (*version, *holder_account, *review_token),
        (10, Some(carol), Some(token))
    );
    let older = older.unwrap_or_else(|| keep(&app, &seal(&session, &body, 5, 5)));
    app.defer_restore_review(key, token).await.unwrap();
    let pending = app.pending_account_backup_adoption().unwrap().unwrap();
    assert_eq!(pending.backup_version, key.version);
    assert_eq!(pending.blob(), ten);
    assert!(app.restore_backup_review_current(token));
    assert_eq!(app.restore_backup_search_status(), status);
    assert!(
        !app.account_restore
            .search
            .found()
            .declined
            .contains(&key.ciphertext_hash)
    );
    assert!(app.store().found_restore_copy(older).unwrap().is_some());
    if !displaced {
        assert!(
            app.account_restore
                .search
                .found()
                .alternatives
                .contains(&older)
        );
    }
    drop(app);
    let reopened = Arc::new(HubApp::open(Some(dir.path())).unwrap());
    assert_eq!(drive(&reopened, identity, None).await, SearchResult::Review);
    let Some(RestoreBackupAction::Review {
        key: pending,
        token: fresh,
    }) = reopened.restore_backup_action()
    else {
        panic!("missing review after reopen");
    };
    assert_eq!(pending, key);
    assert!(reopened.restore_backup_review_current(fresh));
}

#[tokio::test]
async fn fxa_defer_finds_a_higher_offer_behind_a_later_lower_one() {
    let (_dir, app, _, password) = tests::journaled_search();
    let identity = app.store().local_identity().unwrap().unwrap();
    let session = root(&app, &password);
    let held = app.pending_account_backup_adoption().unwrap().unwrap();
    let body = session.open_account_backup(held.blob()).unwrap();
    assert!(app.skip_restore_backup_search());
    app.replace_app_password_open_root(Some(root(&app, &password)));
    keep(&app, &seal(&session, &body, 10, 10));
    assert_eq!(drive(&app, identity, None).await, SearchResult::Review);
    let twelve = keep(&app, &seal(&session, &body, 12, 12));
    // Refresh the warning against the new signed floor before deferring.
    assert_eq!(drive(&app, identity, None).await, SearchResult::Review);
    let Some(RestoreBackupAction::Review { key, token }) = app.restore_backup_action() else {
        panic!("missing version 10 review");
    };
    assert_eq!(key.version.counter, 10);
    let five = keep(&app, &seal(&session, &body, 5, 5));
    app.defer_restore_review(key, token).await.unwrap();
    let Some(RestoreBackupAction::Review { key, token }) = app.restore_backup_action() else {
        panic!("missing version 12 review");
    };
    assert_eq!(key.ciphertext_hash, twelve);
    assert!(app.restore_backup_review_current(token));
    assert!(
        app.account_restore
            .search
            .found()
            .alternatives
            .contains(&five)
    );
}

#[tokio::test]
async fn fxa_defer_eight_presents_the_displaced_ten() {
    let (_dir, app, _, password) = tests::journaled_search();
    let identity = app.store().local_identity().unwrap().unwrap();
    let session = root(&app, &password);
    let held = app.pending_account_backup_adoption().unwrap().unwrap();
    let body = session.open_account_backup(held.blob()).unwrap();
    assert!(app.skip_restore_backup_search());
    app.replace_app_password_open_root(Some(root(&app, &password)));
    let ten = keep(&app, &seal(&session, &body, 10, 10));
    assert_eq!(drive(&app, identity, None).await, SearchResult::Review);
    let eight = seal(&session, &body, 8, 8);
    let key = RestoreCopyKey::verify(identity.account_id(), &eight).unwrap();
    keep(&app, &eight);
    let bob = AccountId::from_bytes([43; 32]);
    assert_eq!(
        drive_requested(&app, identity, bob, &[key]).await,
        RestoreBackupAskOutcome::NeedsConfirm
    );
    let Some(RestoreBackupAction::Review { key: shown, token }) = app.restore_backup_action()
    else {
        panic!("missing review")
    };
    assert_eq!(shown, key);
    app.defer_restore_review(key, token).await.unwrap();
    assert!(!app.restore_backup_review_current(token));
    let Some(RestoreBackupAction::Review { key, token }) = app.restore_backup_action() else {
        panic!("no retained review")
    };
    assert_eq!(key.ciphertext_hash, ten);
    assert!(
        app.install_reviewed_restore_backup(&session, token)
            .unwrap()
    );
    assert_eq!(app.installed_restore_backup().unwrap().key, key);
}

#[tokio::test]
async fn fxar_begun_restore_and_its_delivery_survive_another_ask() {
    let (_dir, app, _, password) = tests::journaled_search();
    let identity = app.store().local_identity().unwrap().unwrap();
    let session = root(&app, &password);
    let held = app.pending_account_backup_adoption().unwrap().unwrap();
    let body = session.open_account_backup(held.blob()).unwrap();
    let nine = seal(&session, &body, 9, 9);
    let nine_hash = keep(&app, &nine);
    app.adopt_restore_account_backup(&session, &nine, nine_hash)
        .unwrap();
    let bob = AccountId::from_bytes([43; 32]);
    for counter in [10, 11] {
        let later = seal(&session, &body, counter, 10);
        let hash = keep(&app, &later);
        let key = RestoreCopyKey::verify(identity.account_id(), &later).unwrap();
        assert_eq!(
            drive_requested(&app, identity, bob, &[key]).await,
            RestoreBackupAskOutcome::Installed
        );
        assert_eq!(
            app.installed_restore_backup().unwrap().key.ciphertext_hash,
            nine_hash
        );
        assert_eq!(app.restore_backup_action(), None);
        assert!(matches!(
            app.restore_backup_search_status(),
            Some(RestoreBackupSearchStatus::Installed { version: 9, .. })
        ));
        assert_eq!(app.store().found_restore_copy(hash).unwrap(), Some(later));
    }
}

#[tokio::test]
async fn fxar_file_selection_and_settings_are_not_replaced_by_a_friend() {
    for settings in [false, true] {
        let (_dir, app, _, password) = tests::journaled_search();
        let identity = app.store().local_identity().unwrap().unwrap();
        let session = root(&app, &password);
        let held = app.pending_account_backup_adoption().unwrap().unwrap();
        let body = session.open_account_backup(held.blob()).unwrap();
        let nine = seal(&session, &body, 9, 9);
        if settings {
            app.adopt_settings_account_backup(&session, &nine).unwrap();
        } else {
            app.stage_account_backup_for_restore(&nine).unwrap();
        }
        let ten = seal(&session, &body, 10, 10);
        let hash = keep(&app, &ten);
        let key = RestoreCopyKey::verify(identity.account_id(), &ten).unwrap();
        let outcome =
            drive_requested(&app, identity, AccountId::from_bytes([43; 32]), &[key]).await;
        assert_eq!(
            outcome,
            if settings {
                RestoreBackupAskOutcome::NoCopy
            } else {
                RestoreBackupAskOutcome::NeedsConfirm
            }
        );
        assert_eq!(
            app.pending_account_backup_adoption()
                .unwrap()
                .unwrap()
                .blob(),
            nine
        );
        assert_eq!(app.store().found_restore_copy(hash).unwrap(), Some(ten));
        if !settings {
            assert!(matches!(
                app.restore_backup_search_status(),
                Some(RestoreBackupSearchStatus::ConfirmInstall {
                    version: 9,
                    holder_account: None,
                    ..
                })
            ));
        }
    }
}

#[tokio::test]
async fn fxa_after_skip_a_background_answer_cannot_relabel_or_replace_a_review() {
    let (_dir, app, _, password) = tests::journaled_search();
    let identity = app.store().local_identity().unwrap().unwrap();
    let session = root(&app, &password);
    let pending = app.pending_account_backup_adoption().unwrap().unwrap();
    let body = session.open_account_backup(pending.blob()).unwrap();
    let five = seal(&session, &body, 5, 15);
    let eight = seal(&session, &body, 8, 18);
    assert!(app.skip_restore_backup_search());
    app.replace_app_password_open_root(Some(root(&app, &password)));
    let alice = AccountId::from_bytes([42; 32]);
    let bob = AccountId::from_bytes([43; 32]);
    keep(&app, &five);
    let alice_keys = [RestoreCopyKey::verify(identity.account_id(), &five).unwrap()];
    let alice_answer = HolderResponse {
        holder: alice,
        keys: &alice_keys,
        requested: false,
    };
    assert_eq!(
        drive(&app, identity, Some(alice_answer)).await,
        SearchResult::Review
    );
    let old = app.restore_backup_action().unwrap();
    keep(&app, &eight);
    let bob_keys = [RestoreCopyKey::verify(identity.account_id(), &eight).unwrap()];
    let bob_answer = HolderResponse {
        holder: bob,
        keys: &bob_keys,
        requested: false,
    };
    assert_eq!(
        drive(&app, identity, Some(bob_answer)).await,
        SearchResult::Review
    );
    let Some(RestoreBackupSearchStatus::ConfirmInstall {
        holder_account,
        version,
        ..
    }) = app.restore_backup_search_status()
    else {
        panic!("missing preview")
    };
    assert_eq!(version, 5);
    assert_ne!(holder_account, Some(bob));
    assert_ne!(app.restore_backup_action(), Some(old), "the floor changed");
    assert_eq!(
        app.pending_account_backup_adoption()
            .unwrap()
            .unwrap()
            .blob(),
        five
    );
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
        app.install_reviewed_restore_backup(&session, [0; 32]),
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
        let (dir, app, _, password) = tests::journaled_search();
        let session = root(&app, &password);
        let held = app.pending_account_backup_adoption().unwrap().unwrap();
        let body = session.open_account_backup(held.blob()).unwrap();
        assert!(app.apply_search_candidate_for_test(&session).unwrap());
        let installed = app.installed_restore_backup().unwrap();
        for i in 0..n {
            keep(&app, &seal(&session, &body, 10 + u64::from(i), 30));
        }
        drop(app);
        let app = HubApp::open(Some(dir.path())).unwrap();
        let pass = || {
            app.merge_found_restore_copies(&session, installed).unwrap();
            app.account_restore.search.found().visits
        };
        assert_eq!(pass(), usize::from(n));
        assert_eq!(pass(), usize::from(n));
        keep(&app, &seal(&session, &body, 100, 31));
        assert_eq!(pass(), usize::from(n) + 1);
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn search_003_empty_fetch_does_not_skip_or_claim_installation() {
    let (dir, app, _, password) = tests::journaled_search();
    let identity = app.store().local_identity().unwrap().unwrap();
    let held = app.pending_account_backup_adoption().unwrap().unwrap();
    let journal = app.store().account_backup_adoptions();
    assert!(
        journal
            .retire_unusable_offer(identity.account_id(), held.blob())
            .unwrap()
    );
    let node = app
        .unlock_local_device_password(&password, 1)
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let (_other_dir, other, _, other_password) = tests::journaled_search();
    let remote = other
        .unlock_local_device_password(&other_password, 1)
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let target = remote.identity().account_id();
    let router = hub_net::HubRouterBuilder::new(remote.endpoint().clone())
        .accept_handler(
            hub_net::HubProtocol::AccountBackup,
            crate::account_backup_buddies::BackupBuddyHandler::new(
                other,
                target,
                remote.identity().iroh_endpoint_id(),
                remote.shared_signing_device(),
            ),
        )
        .unwrap()
        .spawn()
        .unwrap();
    app.needs_fetch(identity, target, remote.endpoint().addr());
    assert_eq!(
        app.retry_restore_backup_fetch(node.endpoint(), target)
            .await
            .unwrap(),
        RestoreBackupAskOutcome::NoCopy
    );
    router.shutdown().await.unwrap();
    remote.shutdown().await;
    node.shutdown().await;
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
