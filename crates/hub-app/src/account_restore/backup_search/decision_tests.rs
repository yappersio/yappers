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
    app.store().keep_found_restore_copy(hash, blob).unwrap();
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
    app.install_found_restore_backup(&session).unwrap();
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
        if after_apply {
            app.merge_account_backup(&session, &extra).unwrap();
        }
        drop(app);
        let app = HubApp::open(Some(dir.path())).unwrap();
        assert!(!matches!(
            app.restore_backup_search_status(),
            Some(RestoreBackupSearchStatus::Found { .. })
        ));
        app.install_found_restore_backup(&session).unwrap();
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
    app.install_found_restore_backup(&session).unwrap();
    assert!(app.pending_account_backup_adoption().unwrap().is_none());
    let conflict = seal(&session, &body, 10, 80);
    keep(&app, &conflict);
    assert!(app.install_found_restore_backup(&session).is_err());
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
    assert!(app.install_found_restore_backup(&session).is_err());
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
    // The existing bytes cannot be overwritten. This exercises an actual store error.
    app.store()
        .keep_found_restore_copy(held.ciphertext_hash, b"damaged")
        .unwrap();
    app.keep_found_restore_copy(held.ciphertext_hash, held.blob().to_vec());
    assert_eq!(app.found_restore_copies_in_memory_for_test(), 0);
    assert_eq!(app.store().found_restore_copies().unwrap()[0].1, b"damaged");
}

#[test]
fn search_003_signed_floor_and_changed_preview_require_review_even_after_reopen() {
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
    let app = HubApp::open(Some(dir.path())).unwrap();
    assert!(matches!(
        app.restore_backup_search_status(),
        Some(RestoreBackupSearchStatus::ConfirmInstall {
            newer_known: Some(8),
            ..
        })
    ));
    keep(&app, &next);
    assert!(matches!(
        app.install_found_restore_backup(&session),
        Err(crate::AccountBackupImportError::Changed)
    ));
    assert!(
        !app.pending_account_backup_adoption()
            .unwrap()
            .unwrap()
            .begun()
    );
}
