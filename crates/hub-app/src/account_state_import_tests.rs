use super::*;
use crate::InitialVaultProtector;
use hub_core::{
    bounded::{BoundedString, BoundedVec},
    codec::OpaqueExtensions,
};
use hub_crypto::{OsEntropy, VaultPassword, VaultRecordKind};
use hub_store::VaultKey;

const WORDS: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

fn preferences(theme: &str) -> ExportPreferences {
    ExportPreferences {
        language: BoundedString::new("tr".to_owned()).unwrap(),
        theme: BoundedString::new(theme.to_owned()).unwrap(),
        requests_with_code: None,
        requests_from_spaces: None,
        protect_trusted_friends: None,
        nicknames: BoundedVec::new(Vec::new()).unwrap(),
        spaces: BoundedVec::new(Vec::new()).unwrap(),
        desktop_documents: BoundedVec::new(Vec::new()).unwrap(),
        ext: OpaqueExtensions::default(),
    }
}

fn unlock_root(app: &HubApp, password: &VaultPassword) -> RootVaultSession {
    let identity = app.store().local_identity().unwrap().unwrap();
    app.store()
        .vault()
        .unlock_root_password(
            VaultKey::new(identity.account_id(), VaultRecordKind::Root),
            password,
            1000,
        )
        .unwrap()
}

fn set_profile(app: &HubApp, password: &VaultPassword, name: &str, now_ms: u64) {
    let device = app.unlock_local_device_password(password, now_ms).unwrap();
    app.profile_authoring()
        .set(
            device.signing_device(),
            crate::ProfileUpdate {
                display_name: BoundedString::new(name.to_owned()).unwrap(),
                about: None,
                status: None,
                avatar: crate::ProfileAvatarUpdate::Remove,
                banner: crate::ProfileBannerUpdate::Remove,
                automated: None,
            },
            now_ms,
        )
        .unwrap();
}

#[test]
fn own_backup_adoption_is_idempotent_and_journal_waits_for_finish() {
    let dir = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(dir.path())).unwrap();
    let password = VaultPassword::new("adopt-own-backup");
    app.create_account(InitialVaultProtector::Password(&password))
        .unwrap();
    set_profile(&app, &password, "Backed up", 1001);
    let identity = app.store().local_identity().unwrap().unwrap();
    let root = unlock_root(&app, &password);
    let pending = app
        .export_account_state(Some(&root), preferences("dark"), &mut OsEntropy)
        .unwrap();
    let frontier = app
        .store()
        .governance()
        .frontier(identity.account_id())
        .unwrap();
    let (adoption, decision) = app
        .adopt_settings_account_backup(&root, pending.bytes())
        .unwrap();
    assert_eq!(adoption.owner, identity.account_id());
    assert_eq!(adoption.relation, AccountBackupVersionRelation::Current);
    // Every record is this device's own and already held: nothing new, nothing left out.
    assert_eq!(adoption.account_records_merged, 0);
    assert_eq!(adoption.account_records_left, 0);
    assert_eq!(adoption.preferences, Some(preferences("dark")));
    let journal = app.pending_account_backup_adoption().unwrap().unwrap();
    assert_eq!(journal.blob(), pending.bytes());
    assert_eq!(journal.ciphertext_hash, adoption.ciphertext_hash);
    let (again, replay) = app.resume_account_backup(&root, pending.bytes()).unwrap();
    assert_eq!(replay.as_ref(), Some(&decision));
    assert_eq!(again.account_records_merged, 0);
    assert!(
        !app.finish_account_backup_adoption(adoption.ciphertext_hash)
            .unwrap()
    );
    assert!(app.finish_account_backup_reviewed(&decision).unwrap());
    assert!(app.pending_account_backup_adoption().unwrap().is_none());
    let view = app.current_checkpoint(identity.account_id()).unwrap();
    assert_eq!(
        view.snapshot.id_body.profile.unwrap().display_name.as_str(),
        "Backed up"
    );
    // No authority was created or changed by the backup.
    assert_eq!(app.store().local_identity().unwrap(), Some(identity));
    assert_eq!(
        app.store()
            .governance()
            .frontier(identity.account_id())
            .unwrap(),
        frontier
    );
    assert!(matches!(
        app.adopt_account_backup(None, pending.bytes()),
        Err(AccountBackupImportError::WaitingForUnlock)
    ));
}

#[test]
fn older_files_keep_preferences_and_floor_and_conflicts_are_refused_unjournaled() {
    let dir = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(dir.path())).unwrap();
    let password = VaultPassword::new("adopt-older-backup");
    app.create_account(InitialVaultProtector::Password(&password))
        .unwrap();
    let identity = app.store().local_identity().unwrap().unwrap();
    let root = unlock_root(&app, &password);
    let first = app
        .export_account_state(Some(&root), preferences("light"), &mut OsEntropy)
        .unwrap();
    let second = app
        .export_account_state(Some(&root), preferences("dark"), &mut OsEntropy)
        .unwrap();
    let floor = app
        .store()
        .own_account_backup_versions()
        .state(identity.account_id())
        .unwrap();
    let (older, decision) = app
        .adopt_settings_account_backup(&root, first.bytes())
        .unwrap();
    assert_eq!(older.relation, AccountBackupVersionRelation::Older);
    assert_eq!(older.preferences, None);
    assert_eq!(
        app.store()
            .own_account_backup_versions()
            .state(identity.account_id())
            .unwrap(),
        floor
    );
    assert!(app.finish_account_backup_reviewed(&decision).unwrap());
    // The same signed version sealed again under a fresh nonce is a conflicting copy.
    let plaintext = root.open_account_backup(second.bytes()).unwrap();
    let conflicting = root
        .seal_account_backup(
            floor.signed_floor.unwrap().version,
            ACCOUNT_STATE_EXPORT_SCHEMA,
            &plaintext,
            &mut OsEntropy,
        )
        .unwrap();
    assert!(matches!(
        app.adopt_account_backup(Some(&root), &conflicting),
        Err(AccountBackupImportError::Conflict)
    ));
    assert!(app.pending_account_backup_adoption().unwrap().is_none());
    let mut tampered = second.bytes().to_vec();
    let last = tampered.len() - 1;
    tampered[last] ^= 1;
    assert!(app.adopt_account_backup(Some(&root), &tampered).is_err());
    let unsupported = root
        .seal_account_backup(
            floor.signed_floor.unwrap().version,
            999,
            b"unsupported",
            &mut OsEntropy,
        )
        .unwrap();
    assert!(matches!(
        app.adopt_account_backup(Some(&root), &unsupported),
        Err(AccountBackupImportError::Unsupported)
    ));
    assert!(matches!(
        app.adopt_account_backup(Some(&root), &vec![0; MAX_ACCOUNT_BACKUP_BYTES + 1]),
        Err(AccountBackupImportError::TooLarge)
    ));
    assert!(app.pending_account_backup_adoption().unwrap().is_none());
    assert_eq!(
        app.store()
            .own_account_backup_versions()
            .state(identity.account_id())
            .unwrap(),
        floor
    );
}

#[test]
fn another_accounts_valid_backup_is_an_owner_mismatch_and_damaged_files_stay_invalid() {
    let source_dir = tempfile::tempdir().unwrap();
    let target_dir = tempfile::tempdir().unwrap();
    let password = VaultPassword::new("another-account-file");
    let source = HubApp::open(Some(source_dir.path())).unwrap();
    source
        .create_seeded_account_fixture(WORDS, InitialVaultProtector::Password(&password))
        .unwrap();
    let source_root = unlock_root(&source, &password);
    let backup = source
        .export_account_state(Some(&source_root), preferences("dark"), &mut OsEntropy)
        .unwrap()
        .bytes()
        .to_vec();
    let target = HubApp::open(Some(target_dir.path())).unwrap();
    target
        .create_account(InitialVaultProtector::Password(&password))
        .unwrap();
    let identity = target.store().local_identity().unwrap().unwrap();
    let target_root = unlock_root(&target, &password);
    let own = target
        .export_account_state(Some(&target_root), preferences("dark"), &mut OsEntropy)
        .unwrap()
        .bytes()
        .to_vec();
    let floor = target
        .store()
        .own_account_backup_versions()
        .state(identity.account_id())
        .unwrap();
    assert!(matches!(
        target.adopt_account_backup(Some(&target_root), &backup),
        Err(AccountBackupImportError::OwnerMismatch)
    ));
    let mut flipped = own.clone();
    let index = flipped.len() / 2;
    flipped[index] ^= 1;
    for damaged in [&own[..own.len() / 2], flipped.as_slice()] {
        let result = target.adopt_account_backup(Some(&target_root), damaged);
        assert!(
            matches!(
                result,
                Err(AccountBackupImportError::Malformed | AccountBackupImportError::Crypto(_))
            ),
            "{result:?}"
        );
    }
    assert!(target.pending_account_backup_adoption().unwrap().is_none());
    assert_eq!(target.store().local_identity().unwrap(), Some(identity));
    assert_eq!(
        target
            .store()
            .own_account_backup_versions()
            .state(identity.account_id())
            .unwrap(),
        floor
    );
}

#[test]
fn records_of_a_device_this_account_never_authorized_are_not_merged() {
    // Two independent seeded setups of the same words share the account id and root, but
    // neither governance authorizes the other's device.
    let source_dir = tempfile::tempdir().unwrap();
    let target_dir = tempfile::tempdir().unwrap();
    let source = HubApp::open(Some(source_dir.path())).unwrap();
    let target = HubApp::open(Some(target_dir.path())).unwrap();
    let password = VaultPassword::new("competing-seeded-device");
    source
        .create_seeded_account_fixture(WORDS, InitialVaultProtector::Password(&password))
        .unwrap();
    target
        .create_seeded_account_fixture(WORDS, InitialVaultProtector::Password(&password))
        .unwrap();
    set_profile(&source, &password, "Other device", 1001);
    let source_root = unlock_root(&source, &password);
    let backup = source
        .export_account_state(Some(&source_root), preferences("dark"), &mut OsEntropy)
        .unwrap();
    let identity = target.store().local_identity().unwrap().unwrap();
    let frontier = target
        .store()
        .governance()
        .frontier(identity.account_id())
        .unwrap();
    let target_root = unlock_root(&target, &password);
    let adoption = target
        .adopt_account_backup(Some(&target_root), backup.bytes())
        .unwrap();
    assert_eq!(adoption.account_records_merged, 0);
    assert!(adoption.account_records_left > 0);
    let view = target.current_checkpoint(identity.account_id()).unwrap();
    assert!(
        view.snapshot
            .id_body
            .profile
            .is_none_or(|profile| profile.display_name.as_str() != "Other device")
    );
    assert_eq!(target.store().local_identity().unwrap(), Some(identity));
    assert_eq!(
        target
            .store()
            .governance()
            .frontier(identity.account_id())
            .unwrap(),
        frontier
    );
}

#[test]
fn interrupted_adoption_resumes_from_the_journal_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let password = VaultPassword::new("resume-adoption");
    let (backup, hash) = {
        let app = HubApp::open(Some(dir.path())).unwrap();
        app.create_account(InitialVaultProtector::Password(&password))
            .unwrap();
        let root = unlock_root(&app, &password);
        let backup = app
            .export_account_state(Some(&root), preferences("dark"), &mut OsEntropy)
            .unwrap()
            .bytes()
            .to_vec();
        let adoption = app.adopt_account_backup(Some(&root), &backup).unwrap();
        root.lock();
        // The preferences were never installed: the process stops before finish.
        (backup, adoption.ciphertext_hash)
    };
    let app = HubApp::open(Some(dir.path())).unwrap();
    let pending = app.pending_account_backup_adoption().unwrap().unwrap();
    assert_eq!(pending.blob(), backup.as_slice());
    assert_eq!(pending.ciphertext_hash, hash);
    let root = unlock_root(&app, &password);
    let (resumed, decision) = app.resume_account_backup(&root, pending.blob()).unwrap();
    assert_eq!(resumed.relation, AccountBackupVersionRelation::Current);
    assert!(resumed.preferences.is_some());
    assert!(
        app.finish_account_backup_reviewed(&decision.unwrap())
            .unwrap()
    );
    assert!(app.pending_account_backup_adoption().unwrap().is_none());
}

#[test]
fn a_file_reads_part_by_part_and_a_cut_or_padded_file_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(dir.path())).unwrap();
    let password = VaultPassword::new("file-read-test");
    app.create_account(InitialVaultProtector::Password(&password))
        .unwrap();
    let root = unlock_root(&app, &password);
    let state = app
        .export_account_state(Some(&root), preferences("dark"), &mut OsEntropy)
        .unwrap();
    let files = tempfile::tempdir().unwrap();
    let path = files.path().join("backup.yabk");
    // A state part and two more parts back to back read as the file they are.
    let mut whole = state.bytes().to_vec();
    whole.extend_from_slice(state.bytes());
    whole.extend_from_slice(state.bytes());
    std::fs::write(&path, &whole).unwrap();
    let file = read_account_backup_file(&path).unwrap();
    assert_eq!(file.state, state.bytes());
    assert_eq!(file.history.len(), 2);
    assert_eq!(AccountBackupFile::parse(&whole).unwrap(), file);
    // A cut part, or bytes past the last part, is never a file.
    std::fs::write(&path, &whole[..whole.len() - 1]).unwrap();
    assert!(matches!(
        read_account_backup_file(&path),
        Err(AccountBackupImportError::Changed)
    ));
    let mut padded = whole.clone();
    padded.extend_from_slice(&[0; 16]);
    std::fs::write(&path, &padded).unwrap();
    assert!(read_account_backup_file(&path).is_err());
    assert!(AccountBackupFile::parse(&padded).is_err());
    // A history part must be a history part of this account.
    assert!(matches!(
        app.stage_account_backup_history(&[state.bytes().to_vec()]),
        Err(AccountBackupImportError::Malformed)
    ));
}

#[test]
fn a_file_picked_during_restore_is_journaled_unread_for_the_restoring_account_only() {
    let source_dir = tempfile::tempdir().unwrap();
    let other_dir = tempfile::tempdir().unwrap();
    let restore_dir = tempfile::tempdir().unwrap();
    let password = VaultPassword::new("stage-during-restore");
    let source = HubApp::open(Some(source_dir.path())).unwrap();
    source
        .create_seeded_account_fixture(WORDS, InitialVaultProtector::Password(&password))
        .unwrap();
    let source_root = unlock_root(&source, &password);
    let backup = source
        .export_account_state(Some(&source_root), preferences("dark"), &mut OsEntropy)
        .unwrap();
    let other = HubApp::open(Some(other_dir.path())).unwrap();
    other
        .create_account(InitialVaultProtector::Password(&password))
        .unwrap();
    let other_root = unlock_root(&other, &password);
    let foreign = other
        .export_account_state(Some(&other_root), preferences("dark"), &mut OsEntropy)
        .unwrap();
    let restoring = HubApp::open(Some(restore_dir.path())).unwrap();
    assert!(matches!(
        restoring.stage_account_backup_for_restore(backup.bytes()),
        Err(AccountBackupImportError::NoAccount)
    ));
    let status = restoring
        .import_account(WORDS, InitialVaultProtector::Password(&password))
        .unwrap()
        .pending()
        .unwrap()
        .clone();
    assert!(matches!(
        restoring.stage_account_backup_for_restore(foreign.bytes()),
        Err(AccountBackupImportError::OwnerMismatch)
    ));
    let staged = restoring
        .stage_account_backup_for_restore(backup.bytes())
        .unwrap();
    assert_eq!(staged.blob(), backup.bytes());
    // Nothing is decrypted, merged or authorized before the restore installs the account.
    assert!(restoring.store().local_identity().unwrap().is_none());
    assert!(
        restoring
            .store()
            .governance()
            .frontier(status.account_id)
            .unwrap()
            .is_empty()
    );
    drop(restoring);
    let reopened = HubApp::open(Some(restore_dir.path())).unwrap();
    assert_eq!(
        reopened
            .store()
            .account_backup_adoptions()
            .pending(status.account_id)
            .unwrap(),
        Some(staged)
    );
}

/// A device restoring from recovery words, and two exports of that account: older, then newer.
struct RestoreOffers {
    restoring: HubApp,
    source_root: RootVaultSession,
    owner: AccountId,
    older: Vec<u8>,
    newer: Vec<u8>,
    restore_dir: std::path::PathBuf,
    // Last: the directories outlive the apps open in them.
    _dirs: [tempfile::TempDir; 2],
}

fn restore_offers(password: &VaultPassword) -> RestoreOffers {
    let source_dir = tempfile::tempdir().unwrap();
    let restore_dir = tempfile::tempdir().unwrap();
    let source = HubApp::open(Some(source_dir.path())).unwrap();
    source
        .create_seeded_account_fixture(WORDS, InitialVaultProtector::Password(password))
        .unwrap();
    let source_root = unlock_root(&source, password);
    let older = source
        .export_account_state(Some(&source_root), preferences("light"), &mut OsEntropy)
        .unwrap();
    let newer = source
        .export_account_state(Some(&source_root), preferences("dark"), &mut OsEntropy)
        .unwrap();
    let restoring = HubApp::open(Some(restore_dir.path())).unwrap();
    let owner = restoring
        .import_account(WORDS, InitialVaultProtector::Password(password))
        .unwrap()
        .pending()
        .unwrap()
        .account_id;
    drop(source);
    RestoreOffers {
        restoring,
        source_root,
        owner,
        older: older.bytes().to_vec(),
        newer: newer.bytes().to_vec(),
        restore_dir: restore_dir.path().to_path_buf(),
        _dirs: [source_dir, restore_dir],
    }
}

fn held_restore_backup(app: &HubApp, owner: AccountId) -> Option<Vec<u8>> {
    app.store()
        .account_backup_adoptions()
        .pending(owner)
        .unwrap()
        .map(|pending| pending.blob().to_vec())
}

/// BE-08: friend retrieval tasks offer their copies concurrently while a device restores. Both
/// offers pass every check before either writes; the newer one commits first and the older one
/// last. The journal keeps the newer copy, after a reopen too.
#[test]
fn concurrent_restore_offers_keep_the_newest_backup_whatever_order_they_commit_in() {
    let password = VaultPassword::new("concurrent-restore-offers");
    let offers = restore_offers(&password);
    let restoring = &offers.restoring;
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (newer_go, newer_wait) = std::sync::mpsc::channel::<()>();
    let (older_go, older_wait) = std::sync::mpsc::channel::<()>();
    let (newer_kept, older_kept) = std::thread::scope(|scope| {
        let ready = ready_tx.clone();
        let newer_offer = scope.spawn(|| {
            restoring.offer_retrieved_backup_for_restore_with(&offers.newer, move || {
                ready.send(()).unwrap();
                newer_wait
                    .recv_timeout(std::time::Duration::from_secs(5))
                    .expect("newer offer must be released within the bounded test");
            })
        });
        let ready = ready_tx.clone();
        let older_offer = scope.spawn(|| {
            restoring.offer_retrieved_backup_for_restore_with(&offers.older, move || {
                ready.send(()).unwrap();
                older_wait
                    .recv_timeout(std::time::Duration::from_secs(5))
                    .expect("older offer must be released within the bounded test");
            })
        });
        // Both offers passed every check; neither has journaled its copy yet.
        ready_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("first offer must reach the checked-before-commit boundary");
        ready_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("second offer must reach the checked-before-commit boundary");
        newer_go.send(()).unwrap();
        let newer_kept = newer_offer.join().unwrap().unwrap();
        older_go.send(()).unwrap();
        let older_kept = older_offer.join().unwrap().unwrap();
        (newer_kept, older_kept)
    });
    let held = held_restore_backup(restoring, offers.owner);
    assert!(newer_kept.unwrap().journaled());
    assert!(
        held.as_deref() == Some(offers.newer.as_slice()),
        "the older copy committed last replaced the newer one (older kept: {older_kept:?})"
    );
    assert_eq!(older_kept, Some(hub_store::AccountBackupOffer::HeldNewer));
    let RestoreOffers {
        restoring,
        owner,
        newer,
        restore_dir,
        _dirs,
        ..
    } = offers;
    drop(restoring);
    let reopened = HubApp::open(Some(&restore_dir)).unwrap();
    assert_eq!(held_restore_backup(&reopened, owner), Some(newer));
}

/// BE-08: a served copy replaces only an older one: the same copy again, a copy of the same
/// version under another ciphertext and an older copy are each kept out, and another account's
/// copy is refused. An older file the person picks and confirms past the warning stands for
/// the restore: a newer served copy no longer replaces it.
#[test]
fn restore_offers_keep_equal_conflicting_older_and_foreign_copies_out() {
    let password = VaultPassword::new("restore-offer-cases");
    let offers = restore_offers(&password);
    let restoring = &offers.restoring;
    let owner = offers.owner;
    let newer_version = verify_account_backup(&offers.newer, owner)
        .unwrap()
        .envelope()
        .unsigned
        .metadata
        .backup_version;
    let plaintext = offers
        .source_root
        .open_account_backup(&offers.newer)
        .unwrap();
    let conflicting = offers
        .source_root
        .seal_account_backup(
            newer_version,
            ACCOUNT_STATE_EXPORT_SCHEMA,
            &plaintext,
            &mut OsEntropy,
        )
        .unwrap();
    assert_ne!(conflicting, offers.newer);

    assert!(
        restoring
            .offer_retrieved_backup_for_restore(&offers.newer)
            .unwrap()
    );
    assert!(
        !restoring
            .offer_retrieved_backup_for_restore(&offers.newer)
            .unwrap()
    );
    assert!(
        !restoring
            .offer_retrieved_backup_for_restore(&conflicting)
            .unwrap()
    );
    assert!(
        !restoring
            .offer_retrieved_backup_for_restore(&offers.older)
            .unwrap()
    );
    assert_eq!(
        held_restore_backup(restoring, owner).as_deref(),
        Some(offers.newer.as_slice())
    );

    let other_dir = tempfile::tempdir().unwrap();
    let other = HubApp::open(Some(other_dir.path())).unwrap();
    other
        .create_account(InitialVaultProtector::Password(&password))
        .unwrap();
    let other_root = unlock_root(&other, &password);
    let foreign = other
        .export_account_state(Some(&other_root), preferences("dark"), &mut OsEntropy)
        .unwrap();
    assert!(matches!(
        restoring.offer_retrieved_backup_for_restore(foreign.bytes()),
        Err(AccountBackupImportError::OwnerMismatch)
    ));
    assert_eq!(
        held_restore_backup(restoring, owner).as_deref(),
        Some(offers.newer.as_slice())
    );

    let picked = restoring
        .review_account_backup_file_for_restore(&offers.older, &[])
        .unwrap();
    assert_eq!(picked.intent(), BackupDecisionIntent::ConfirmOlder);
    assert_eq!(
        held_restore_backup(restoring, owner),
        Some(offers.newer.clone())
    );
    let confirmed = restoring
        .select_account_backup_reviewed(&picked, &offers.older, &[])
        .unwrap();
    assert_eq!(confirmed.blob(), offers.older.as_slice());
    // The journal now holds an older copy, but its known higher signed floor still binds
    // that version's exact ciphertext. A conflicting higher offer cannot replace the pick.
    assert!(
        !restoring
            .offer_retrieved_backup_for_restore(&conflicting)
            .unwrap()
    );
    assert!(matches!(
        restoring.stage_account_backup_for_restore(&conflicting),
        Err(AccountBackupImportError::Conflict)
    ));
    assert_eq!(
        held_restore_backup(restoring, owner),
        Some(offers.older.clone())
    );
    assert!(
        !restoring
            .offer_retrieved_backup_for_restore(&offers.newer)
            .unwrap()
    );
    assert_eq!(
        held_restore_backup(restoring, owner),
        Some(offers.older.clone())
    );
}

#[test]
fn older_restore_confirmation_is_exact_and_keeps_the_newest_settings_floor() {
    let password = VaultPassword::new("restore-choice-floor");
    let offers = restore_offers(&password);
    let restoring = &offers.restoring;
    let newest = restoring
        .stage_account_backup_for_restore(&offers.newer)
        .unwrap();
    let picked = restoring
        .review_older_account_backup_for_restore(&offers.older, &[], newest.ciphertext_hash)
        .unwrap();
    assert_eq!(picked.intent(), BackupDecisionIntent::ConfirmOlder);
    assert!(matches!(
        restoring.review_older_account_backup_for_restore(&offers.older, &[], [0; 32]),
        Err(AccountBackupImportError::Changed)
    ));
    assert_eq!(
        held_restore_backup(restoring, offers.owner),
        Some(offers.newer.clone())
    );
    let floor = restoring
        .store()
        .own_account_backup_versions()
        .state(offers.owner)
        .unwrap()
        .signed_floor
        .unwrap();
    assert_eq!(floor.version, newest.backup_version);
    restoring
        .select_account_backup_reviewed(&picked, &offers.older, &[])
        .unwrap();
    assert_eq!(
        held_restore_backup(restoring, offers.owner),
        Some(offers.older.clone())
    );
    assert_eq!(
        restoring
            .store()
            .own_account_backup_versions()
            .state(offers.owner)
            .unwrap()
            .signed_floor,
        Some(floor)
    );

    // The confirmed choice stands for this restore: friends serving the newest copy again, or
    // a still newer one, never replace it, after a reopen too.
    let latest = next_backup_version(&offers, &newest);
    for served in [&offers.newer, &latest] {
        assert!(
            !restoring
                .offer_retrieved_backup_for_restore(served)
                .unwrap()
        );
    }
    assert_eq!(
        held_restore_backup(restoring, offers.owner),
        Some(offers.older.clone())
    );
    let latest_floor = restoring
        .store()
        .own_account_backup_versions()
        .state(offers.owner)
        .unwrap()
        .signed_floor;
    let RestoreOffers {
        restoring,
        restore_dir,
        owner,
        older,
        _dirs,
        ..
    } = offers;
    drop(restoring);
    let reopened = HubApp::open(Some(&restore_dir)).unwrap();
    assert_eq!(held_restore_backup(&reopened, owner), Some(older.clone()));
    assert!(
        !reopened
            .offer_retrieved_backup_for_restore(&latest)
            .unwrap()
    );
    assert_eq!(held_restore_backup(&reopened, owner), Some(older));
    assert_eq!(
        reopened
            .store()
            .own_account_backup_versions()
            .state(owner)
            .unwrap()
            .signed_floor,
        latest_floor
    );
}

/// A copy one version above `newest`, sealed by the source account's root.
fn next_backup_version(offers: &RestoreOffers, newest: &PendingAccountBackupAdoption) -> Vec<u8> {
    let plaintext = offers
        .source_root
        .open_account_backup(&offers.newer)
        .unwrap();
    offers
        .source_root
        .seal_account_backup(
            hub_core::account_backup::AccountBackupVersion {
                counter: newest.backup_version.counter + 1,
                author_device_id: newest.backup_version.author_device_id,
            },
            ACCOUNT_STATE_EXPORT_SCHEMA,
            &plaintext,
            &mut OsEntropy,
        )
        .unwrap()
}

/// A newer copy served while the older-file warning is shown invalidates that warning: the
/// confirmation names the copy it was shown against, and never overwrites an unseen offer.
#[test]
fn a_newer_arrival_invalidates_an_unconfirmed_older_warning() {
    let password = VaultPassword::new("restore-choice-warning");
    let offers = restore_offers(&password);
    let restoring = &offers.restoring;
    // An unselected incoming offer is replaceable. A selected file is covered
    // separately by cutoff_003_older_warning_expires_when_only_the_floor_changes.
    assert!(
        restoring
            .offer_retrieved_backup_for_restore(&offers.newer)
            .unwrap()
    );
    let newest = restoring
        .store()
        .account_backup_adoptions()
        .pending(offers.owner)
        .unwrap()
        .unwrap();
    let picked = restoring
        .review_older_account_backup_for_restore(&offers.older, &[], newest.ciphertext_hash)
        .unwrap();
    assert_eq!(picked.intent(), BackupDecisionIntent::ConfirmOlder);
    assert_eq!(
        held_restore_backup(restoring, offers.owner),
        Some(offers.newer.clone())
    );
    let latest = next_backup_version(&offers, &newest);
    assert!(
        restoring
            .offer_retrieved_backup_for_restore(&latest)
            .unwrap()
    );
    assert!(matches!(
        restoring.select_account_backup_reviewed(&picked, &offers.older, &[]),
        Err(AccountBackupImportError::Changed)
    ));
    assert_eq!(
        held_restore_backup(restoring, offers.owner),
        Some(latest.clone())
    );
    let latest_floor = restoring
        .store()
        .own_account_backup_versions()
        .state(offers.owner)
        .unwrap()
        .signed_floor;
    let RestoreOffers {
        restoring,
        restore_dir,
        owner,
        _dirs,
        ..
    } = offers;
    drop(restoring);
    let reopened = HubApp::open(Some(&restore_dir)).unwrap();
    assert_eq!(held_restore_backup(&reopened, owner), Some(latest));
    assert_eq!(
        reopened
            .store()
            .own_account_backup_versions()
            .state(owner)
            .unwrap()
            .signed_floor,
        latest_floor
    );
}

#[test]
fn a_known_newer_restore_copy_prevents_older_preferences_after_explicit_selection() {
    let password = VaultPassword::new("restore-choice-preferences");
    let offers = restore_offers(&password);
    let directory = tempfile::tempdir().unwrap();
    let target = HubApp::open(Some(directory.path())).unwrap();
    target
        .create_seeded_account_fixture(WORDS, InitialVaultProtector::Password(&password))
        .unwrap();
    assert!(target.open_restore_backup_search(hub_core::time::unix_now_ms_saturating()));
    let newest = target
        .stage_account_backup_for_restore(&offers.newer)
        .unwrap();
    let review = target
        .review_older_account_backup_for_restore(&offers.older, &[], newest.ciphertext_hash)
        .unwrap();
    let selected = target
        .select_account_backup_reviewed(&review, &offers.older, &[])
        .unwrap();
    let root = unlock_root(&target, &password);
    let (adopted, decision) = target
        .adopt_restore_account_backup(&root, &offers.older, selected.ciphertext_hash)
        .unwrap();
    assert_eq!(adopted.relation, AccountBackupVersionRelation::Older);
    assert_eq!(adopted.preferences, None);
    let floor = target
        .store()
        .own_account_backup_versions()
        .state(offers.owner)
        .unwrap()
        .signed_floor
        .unwrap();
    assert_eq!(floor.version, newest.backup_version);
    assert!(target.finish_account_backup_reviewed(&decision).unwrap());
}

#[test]
fn unsupported_or_unverified_restore_files_never_replace_a_valid_newest_copy() {
    let password = VaultPassword::new("restore-choice-admission");
    let offers = restore_offers(&password);
    let newest = offers
        .restoring
        .stage_account_backup_for_restore(&offers.newer)
        .unwrap();
    let unsupported = offers
        .source_root
        .seal_account_backup(
            hub_core::account_backup::AccountBackupVersion {
                counter: newest.backup_version.counter + 1,
                author_device_id: newest.backup_version.author_device_id,
            },
            999,
            b"unsupported schema",
            &mut OsEntropy,
        )
        .unwrap();
    assert!(matches!(
        offers
            .restoring
            .stage_account_backup_for_restore(&unsupported),
        Err(AccountBackupImportError::Unsupported)
    ));
    let mut tampered = offers.newer.clone();
    let last = tampered.len() - 1;
    tampered[last] ^= 1;
    assert!(
        offers
            .restoring
            .stage_account_backup_for_restore(&tampered)
            .is_err()
    );
    assert_eq!(
        held_restore_backup(&offers.restoring, offers.owner),
        Some(offers.newer)
    );
}

/// The production backup record-ingress path, not a mock verifier.
#[test]
fn stored_rebuild_trusts_corruption_but_record_ingress_rejects_without_writes() {
    let dir = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(dir.path())).unwrap();
    let password = VaultPassword::new("w3-ingress-boundary");
    app.create_account(InitialVaultProtector::Password(&password))
        .unwrap();
    set_profile(&app, &password, "Admitted profile", 1001);
    let identity = app.store().local_identity().unwrap().unwrap();
    let owner = identity.account_id();
    let selector = hub_store::SourceSelector {
        account_id: owner,
        device_id: identity.device_id(),
        device_generation: identity.device_generation(),
    };
    let head = app.store().local_sources().head(selector).unwrap().unwrap();
    let chain = app.store().local_sources().load_chain(selector).unwrap();
    let mut unsigned = chain.last().unwrap().unsigned.clone();
    unsigned.id_body.source_seq = head.source_seq + 1;
    unsigned.id_body.previous_operation_id = Some(head.operation_id);
    unsigned.id_body.created_at_ms += 1;
    unsigned.operation_id = hub_core::governance::derive_operation_id(&unsigned.id_body).unwrap();
    let device = app.unlock_local_device_password(&password, 1002).unwrap();
    let mut corrupted = device.signing_device().sign_operation(unsigned).unwrap();
    let mut signature = corrupted.device_signature.into_bytes();
    signature[0] ^= 1;
    corrupted.device_signature = hub_core::wire::Ed25519Signature::from_bytes(signature);
    let root = unlock_root(&app, &password);
    let backup = app
        .export_account_state(Some(&root), preferences("dark"), &mut OsEntropy)
        .unwrap();
    let mut snapshot: AccountStateExport =
        decode_canonical_body(&root.open_account_backup(backup.bytes()).unwrap()).unwrap();
    snapshot.account_carry = BoundedVec::new(vec![corrupted.clone()]).unwrap();
    let evidence = app.backup_adoption_evidence(owner).unwrap();
    let merge = || {
        let (merged, left) = app.merge_backup_account_records(identity, &snapshot, Some(&evidence));
        (merged, left.values().sum::<usize>())
    };
    let before = app.store().persisted_rows_fingerprint().unwrap();
    // This is exactly the record-admission method called by adopt_account_backup;
    // the outer encrypted-file journal is outside the record acceptance boundary.
    assert_eq!(merge(), (0, 1));
    assert_eq!(app.store().persisted_rows_fingerprint().unwrap(), before);
    let descriptor = AccountDocumentDescriptor::account_core_generation(owner, 1).unwrap();
    let verified = crate::rebuild_account_from_store_with_evidence(
        app.store(),
        owner,
        std::slice::from_ref(&descriptor.body),
        std::slice::from_ref(&corrupted),
    )
    .unwrap();
    assert!(
        verified
            .sources
            .iter()
            .flat_map(|s| s.rejected())
            .any(|rejected| {
                rejected.operation_id == corrupted.unsigned.operation_id
                    && rejected.reason == hub_viewbase::SourceRejectionReason::InvalidSignature
            })
    );
    assert_eq!(app.store().persisted_rows_fingerprint().unwrap(), before);
    // Simulate corruption of already-admitted journal bytes; append is not an ingress API.
    app.store()
        .local_sources()
        .append(&corrupted, Some(head))
        .unwrap();
    let before_rebuild = app.store().persisted_rows_fingerprint().unwrap();
    let stored = crate::rebuild_account_from_store(
        app.store(),
        owner,
        std::slice::from_ref(&descriptor.body),
    )
    .unwrap();
    assert!(
        stored
            .sources
            .iter()
            .flat_map(|s| s.accepted())
            .any(|accepted| accepted.operation() == &corrupted)
    );
    assert_eq!(
        app.store().persisted_rows_fingerprint().unwrap(),
        before_rebuild
    );
    // Even the same now-held bytes must not turn a fresh external record into trusted input.
    assert_eq!(merge(), (0, 1));
    assert_eq!(
        app.store().persisted_rows_fingerprint().unwrap(),
        before_rebuild
    );
}
