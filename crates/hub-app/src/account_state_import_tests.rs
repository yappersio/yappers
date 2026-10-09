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
    let adoption = app
        .adopt_account_backup(Some(&root), pending.bytes())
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
    let again = app
        .adopt_account_backup(Some(&root), pending.bytes())
        .unwrap();
    assert_eq!(again.account_records_merged, 0);
    assert!(
        app.finish_account_backup_adoption(adoption.ciphertext_hash)
            .unwrap()
    );
    assert!(app.pending_account_backup_adoption().unwrap().is_none());
    let view = app.current_account_view(identity.account_id()).unwrap();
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
    let older = app
        .adopt_account_backup(Some(&root), first.bytes())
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
    assert!(
        app.finish_account_backup_adoption(older.ciphertext_hash)
            .unwrap()
    );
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
    let view = target.current_account_view(identity.account_id()).unwrap();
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
    let resumed = app
        .adopt_account_backup(Some(&root), pending.blob())
        .unwrap();
    assert_eq!(resumed.relation, AccountBackupVersionRelation::Current);
    assert!(resumed.preferences.is_some());
    assert!(app.finish_account_backup_adoption(hash).unwrap());
    assert!(app.pending_account_backup_adoption().unwrap().is_none());
}

#[test]
fn admitted_file_length_never_grows_the_allocation_and_changed_files_are_refused() {
    let mut exact = std::io::Cursor::new(vec![1, 2, 3]);
    assert_eq!(
        read_exact_admitted_blob(&mut exact, 3).unwrap(),
        vec![1, 2, 3]
    );
    let mut growing = std::io::Cursor::new(vec![1, 2, 3, 4]);
    assert!(matches!(
        read_exact_admitted_blob(&mut growing, 3),
        Err(AccountBackupImportError::Changed)
    ));
    let mut shrinking = std::io::Cursor::new(vec![1, 2]);
    assert!(matches!(
        read_exact_admitted_blob(&mut shrinking, 3),
        Err(AccountBackupImportError::Changed)
    ));
    let mut oversize = std::io::Cursor::new(Vec::<u8>::new());
    assert!(matches!(
        read_exact_admitted_blob(&mut oversize, MAX_ACCOUNT_BACKUP_BYTES + 1),
        Err(AccountBackupImportError::TooLarge)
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
