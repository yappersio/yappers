use super::*;
use crate::account_backup_test_vectors::{BASE, NEXT, hex_blob, owner};
use hub_core::governance::GovernanceRefs;
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, IrohEndpointSecret, OsEntropy, VaultPassword, VaultRecord,
};

fn install_test_identity(store: &Store) {
    let mnemonic = AccountMnemonic::import(
        "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
    ).unwrap();
    let root = mnemonic.derive_root_signing_key().unwrap();
    assert_eq!(root.account_id(), owner());
    let device = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    let endpoint = IrohEndpointSecret::from_bytes([42; 32]);
    let authorization = root
        .authorize_device(
            &device,
            endpoint.endpoint_id(),
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    let password = VaultPassword::new("test-restore-decision");
    let root = VaultRecord::seal_root_password(&mnemonic, &password, &mut OsEntropy).unwrap();
    let device =
        VaultRecord::seal_device_password(owner(), &device, &endpoint, &password, &mut OsEntropy)
            .unwrap();
    store
        .install_initial_identity(
            &crate::InitialIdentity::new(root, device, authorization).unwrap(),
        )
        .unwrap();
}

#[test]
fn decision_003_skip_or_changed_copy_beats_begin() {
    let dir = tempfile::tempdir().unwrap();
    let base = hex_blob(BASE);
    let next = hex_blob(NEXT);
    {
        let store = Store::open(Some(dir.path())).unwrap();
        let journal = store.account_backup_adoptions();
        let begun = journal.begin(owner(), &base).unwrap();
        assert!(!journal.offer(owner(), &next).unwrap().journaled());
        assert_eq!(journal.pending(owner()).unwrap(), Some(begun));
    }
    let store = Store::open(Some(dir.path())).unwrap();
    let journal = store.account_backup_adoptions();
    assert_eq!(journal.pending(owner()).unwrap().unwrap().blob(), base);
    let resumed = journal.resume_decision(owner()).unwrap().unwrap();
    assert_eq!(resumed.settings, BackupSettingsDisposition::KeepLocal);
    assert!(resumed.history.is_empty());
    assert!(resumed.review.is_none());
    assert_eq!(store.found_restore_copies().unwrap().len(), 1);
}

#[test]
fn decision_003_rechecks_copy_floors_and_skip_then_reopens_matching_history() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    install_test_identity(&store);
    let journal = store.account_backup_adoptions();
    let window = RestoreBackupSearchWindow {
        opened_ms: 1,
        until_ms: 100,
        skipped: false,
        started_empty: false,
    };
    let source = RestoreAttemptSource::File;
    store.write_restore_backup_search_window(window).unwrap();
    store
        .write_restore_attempt(RestoreAttempt {
            opened_ms: 1,
            source: Some(source),
            settled: false,
        })
        .unwrap();
    let mode = BackupDecisionMode::Restore {
        source,
        defer: false,
    };
    let base = hex_blob(BASE);
    let next = hex_blob(NEXT);
    let a = vec![vec![1]];
    let b = vec![vec![2], vec![3]];
    let review = |blob: &[u8], history: &[Vec<u8>], mode| {
        journal
            .review_decision(
                owner(),
                blob,
                history,
                mode,
                BackupDecisionIntent::Current,
                BackupSettingsDisposition::ApplyReviewed,
            )
            .unwrap()
    };
    let preview_a = review(&base, &a, mode);
    journal.select_reviewed(&preview_a, &base, &a, 2).unwrap();
    assert_eq!(journal.reviewed_history(&preview_a).unwrap().unwrap(), a);
    let preview_a_again = review(&base, &a, mode);
    let preview_b = review(&next, &b, mode);
    assert!(matches!(
        journal.select_reviewed(&preview_b, &next, &a, 2),
        Err(AccountBackupAdoptionError::Changed)
    ));
    assert_eq!(journal.reviewed_history(&preview_a).unwrap().unwrap(), a);
    FAIL_BEFORE_DECISION_COMMIT.with(|fail| fail.set(true));
    assert!(journal.select_reviewed(&preview_b, &next, &b, 2).is_err());
    assert_eq!(journal.pending(owner()).unwrap().unwrap().blob(), base);
    assert_eq!(journal.reviewed_history(&preview_a).unwrap().unwrap(), a);
    journal.select_reviewed(&preview_b, &next, &b, 2).unwrap();
    assert!(matches!(
        journal.begin_reviewed(&preview_a_again, &base, &a, 2),
        Err(AccountBackupAdoptionError::Changed)
    ));
    assert!(journal.reviewed_history(&preview_a).unwrap().is_none());
    let before_local_floor = review(&next, &b, mode);
    let verified = verify_account_backup(&base, owner()).unwrap();
    store
        .own_account_backup_versions()
        .observe_signed_floor(owner(), &verified)
        .unwrap();
    assert!(matches!(
        journal.begin_reviewed(&before_local_floor, &next, &b, 2),
        Err(AccountBackupAdoptionError::Changed)
    ));
    let before_external_anchor = review(&next, &b, mode);
    journal
        .raise_decision_anchor(&before_external_anchor, before_external_anchor.version())
        .unwrap();
    assert!(matches!(
        journal.begin_reviewed(&before_external_anchor, &next, &b, 2),
        Err(AccountBackupAdoptionError::Changed)
    ));
    let before_skip = review(&next, &b, mode);
    store
        .write_restore_backup_search_window(RestoreBackupSearchWindow {
            skipped: true,
            ..window
        })
        .unwrap();
    assert!(matches!(
        journal.begin_reviewed(&before_skip, &next, &b, 2),
        Err(AccountBackupAdoptionError::Changed)
    ));
    let manual = review(&next, &b, BackupDecisionMode::Settings);
    journal.begin_reviewed(&manual, &next, &b, 2).unwrap();
    drop(store);
    let store = Store::open(Some(dir.path())).unwrap();
    let journal = store.account_backup_adoptions();
    let resumed = journal.resume_decision(owner()).unwrap().unwrap();
    assert_eq!(resumed.pending.blob(), next);
    assert_eq!(resumed.history, b);
    assert_eq!(resumed.settings, BackupSettingsDisposition::ApplyReviewed);
    assert!(
        !journal
            .finish(owner(), resumed.pending.ciphertext_hash)
            .unwrap()
    );
    assert!(journal.finish_reviewed(&resumed.review.unwrap()).unwrap());
}
