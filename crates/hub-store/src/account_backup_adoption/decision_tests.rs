use super::*;
use crate::account_backup_test_vectors::{BASE, NEXT, hex_blob, owner};
use hub_core::governance::GovernanceRefs;
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, IrohEndpointSecret, OsEntropy, VaultPassword, VaultRecord,
};

fn install_test_identity(store: &Store) {
    test_identity(store, false);
}

fn test_identity(store: &Store, pending: bool) {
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
    let device_id = device.device_id();
    let root = VaultRecord::seal_root_password(&mnemonic, &password, &mut OsEntropy).unwrap();
    let device =
        VaultRecord::seal_device_password(owner(), &device, &endpoint, &password, &mut OsEntropy)
            .unwrap();
    if pending {
        let pending = crate::PendingAccountRestore::new(
            root, device, owner(), device_id, 1, endpoint.endpoint_id(), [17; 32],
        ).unwrap();
        store.stage_account_restore(&pending).unwrap();
    } else {
        store.install_initial_identity(
            &crate::InitialIdentity::new(root, device, authorization).unwrap(),
        ).unwrap();
    }
}

const WINDOW: RestoreBackupSearchWindow = RestoreBackupSearchWindow {
    opened_ms: 1, until_ms: 100, skipped: false, started_empty: false,
};

fn file_review(store: &Store, blob: &[u8], history: &[Vec<u8>], defer: bool) -> ReviewedBackupDecision {
    store.account_backup_adoptions().review_decision(
        owner(), blob, history,
        BackupDecisionMode::Restore { source: RestoreAttemptSource::File, defer },
        BackupDecisionIntent::Current, BackupSettingsDisposition::KeepLocal,
    ).unwrap()
}

#[test]
fn decision_003_pending_pick_reopens_before_window_and_empty_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let base = hex_blob(BASE);
    let next = hex_blob(NEXT);
    let parts = vec![vec![7], vec![8]];
    let store = Store::open(Some(dir.path())).unwrap();
    test_identity(&store, true);
    let picked = file_review(&store, &base, &parts, true);
    let journal = store.account_backup_adoptions();
    let attempt = journal.restore_identity(owner()).unwrap();
    assert!(journal.select_reviewed(&picked, &base, &parts, 0).unwrap().chosen());
    drop(store);
    let store = Store::open(Some(dir.path())).unwrap();
    let journal = store.account_backup_adoptions();
    let saved = journal.selected_decision(attempt).unwrap().unwrap();
    assert_eq!(saved.history, parts);
    assert_eq!(saved.review.unwrap(), picked);
    let replacement = file_review(&store, &next, &[], false);
    journal.select_reviewed(&replacement, &next, &[], 0).unwrap();
    drop(store);
    let store = Store::open(Some(dir.path())).unwrap();
    let saved = store.account_backup_adoptions().selected_decision(attempt).unwrap().unwrap();
    assert_eq!(saved.pending.blob(), next);
    assert!(saved.history.is_empty());
}

#[test]
fn decision_003_discovery_anchor_survives_retry_window_reopen_and_scoped_abandon() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    test_identity(&store, true);
    let journal = store.account_backup_adoptions();
    let next = hex_blob(NEXT);
    let base = hex_blob(BASE);
    let floor = prepare(owner(), &next, NEWEST_ROW_KIND).unwrap().0.backup_version;
    let attempt = journal.restore_identity(owner()).unwrap();
    journal.raise_restore_anchor(attempt, floor).unwrap();
    store.update_account_restore(1, crate::AccountRestoreJournalPhase::FetchingHistory, None, None, true).unwrap();
    store.write_restore_backup_search_window(WINDOW).unwrap();
    drop(store);
    let store = Store::open(Some(dir.path())).unwrap();
    let stale = file_review(&store, &base, &[], false);
    assert_eq!(stale.newest_known(), Some(floor));
    let journal = store.account_backup_adoptions();
    assert!(journal.select_reviewed(&stale, &base, &[], 2).is_err());
    let picked = file_review(&store, &next, &[vec![4]], false);
    journal.select_reviewed(&picked, &next, &[vec![4]], 2).unwrap();
    store.keep_found_restore_copy([9; 32], b"unreadable").unwrap();
    store.keep_found_restore_copy(stale.ciphertext_hash(), &base).unwrap();
    let other = AccountId::from_bytes([5; 32]);
    let write = crate::durable_write(&store.database()).unwrap();
    write.open_table(schema::RESTORE_BACKUP_SEARCH).unwrap()
        .insert(active_key(other).as_slice(), b"unrelated".as_slice()).unwrap();
    write.commit().unwrap();
    store.abandon_account_restore().unwrap();
    assert!(journal.reviewed_history(&picked).unwrap().is_none());
    assert!(store.restore_backup_search_window().unwrap().is_none());
    assert_eq!(store.found_restore_copies().unwrap(), vec![([9; 32], b"unreadable".to_vec())]);
    let read = store.database().begin_read().unwrap();
    let table = read.open_table(schema::RESTORE_BACKUP_SEARCH).unwrap();
    assert_eq!(table.get(active_key(other).as_slice()).unwrap().unwrap().value(), b"unrelated");
    assert!(table.get(attempt.anchor_key().as_slice()).unwrap().is_none());
}

#[test]
fn decision_003_file_history_and_discovery_floor_survive_ready() {
    use hub_core::{
        friend_recovery::{RecoveryReadSnapshot, RecoveryRoutes},
        governance::{DeviceActivatedPayload, DeviceAuthorizedPayload, derive_device_restore_install_hash},
        hub_card::HubCardUnsigned, ids::IrohEndpointId,
        manifest_authority::ManifestAuthorityCommitment, wire::WireVersion,
    };
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    test_identity(&store, true);
    let account = owner();
    let journal = store.account_backup_adoptions();
    let attempt = journal.restore_identity(account).unwrap();
    let next = hex_blob(NEXT);
    let floor = prepare(account, &next, NEWEST_ROW_KIND).unwrap().0.backup_version;
    journal.raise_restore_anchor(attempt, floor).unwrap();
    let parts = vec![vec![1], vec![2]];
    let pick = file_review(&store, &next, &parts, false);
    journal.select_reviewed(&pick, &next, &parts, 0).unwrap();
    let retry = store.update_account_restore(
        1, crate::AccountRestoreJournalPhase::FetchingHistory, None, None, false,
    ).unwrap();
    let opened = store.vault().unlock_device_password(
        crate::VaultKey::new(account, hub_crypto::VaultRecordKind::Device),
        &VaultPassword::new("test-restore-decision"), 100,
    ).unwrap();
    let device = opened.device();
    let root = crate::account_backup_test_vectors::owner_root();
    let old = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    let endpoint = IrohEndpointId::from_bytes([181; 32]);
    let mut ops = vec![root.authorize_device(&old, endpoint, GovernanceRefs::new(vec![]).unwrap(), 0).unwrap()];
    let authority = hub_viewbase::validate_complete_governance(account, &ops).unwrap();
    let manifest = authority.authority_snapshot().unwrap().manifest().clone();
    let mut card = HubCardUnsigned {
        version: WireVersion::new(), account_id: account, rotation_epoch: 1,
        signer_device_id: old.device_id(), signer_device_generation: 1,
        signer_public_key: old.signing_key().public_key(), iroh_endpoint_id: endpoint,
        route: None, manifest_id: manifest.manifest_id, manifest_generation: manifest.id_body.generation,
        inline_manifest_proof: None, ext: Default::default(),
    };
    let snapshot = RecoveryReadSnapshot {
        version: WireVersion::new(), request_id: [185; 16], account_id: account,
        service_endpoint_id: IrohEndpointId::from_bytes([182; 32]),
        claimant_endpoint_id: retry.endpoint_id, nonce: attempt.nonce,
        commitment: ManifestAuthorityCommitment::from_manifest_and_envelopes(&manifest, &ops).unwrap(),
        manifest, card: old.sign_hub_card(card.clone()).unwrap(),
        routes: RecoveryRoutes::new(vec![]).unwrap(), ext: Default::default(),
    };
    let history = store.prepare_account_restore_history(&snapshot, &ops).unwrap();
    let child = root.authorize_pending_device_payload(DeviceAuthorizedPayload {
        version: WireVersion::new(), device_id: device.device_id(), device_generation: 1,
        signing_public_key: device.signing_key().public_key(),
        encryption_public_key: device.encryption_key().public_key(),
        iroh_endpoint_id: retry.endpoint_id, ext: Default::default(),
    }, snapshot.manifest.id_body.governance_heads.clone(), 1).unwrap();
    let activation = device.signing_key().activate_device(DeviceActivatedPayload {
        version: WireVersion::new(), account_id: account, device_id: device.device_id(),
        device_generation: 1, authorization_op_id: child.unsigned.governance_op_id,
        bootstrap_hash: derive_device_restore_install_hash(&child, &snapshot.commitment).unwrap(),
        ext: Default::default(),
    }, GovernanceRefs::new(vec![child.unsigned.governance_op_id]).unwrap(), 2).unwrap();
    let installed = store.finalize_account_restore(retry.attempt_generation, &history,
        &child, &activation, opened.opened_binding().unwrap(), 100).unwrap();
    let manifest = store.manifests().get_trusted(account, installed.identity.manifest_id()).unwrap().unwrap();
    card.signer_device_id = device.device_id();
    card.signer_public_key = device.signing_key().public_key();
    card.iroh_endpoint_id = retry.endpoint_id;
    card.manifest_id = manifest.manifest_id;
    card.manifest_generation = manifest.id_body.generation;
    let card = device.sign_hub_card(card).unwrap();
    ops.extend([child, activation]);
    let mut catalog = hub_viewbase::ManifestCatalog::new();
    catalog.validate_and_insert(&manifest, &ops).unwrap();
    let trusted = catalog.validated_manifest(manifest.manifest_id).unwrap();
    let card = hub_crypto::verify_hub_card(&card, &hub_crypto::TestValidatedManifest(&manifest)).unwrap();
    store.hub_cards().put_current_local_route(&trusted, &card).unwrap();
    store.write_restore_backup_search_window(WINDOW).unwrap();
    store.complete_account_restore(installed.status.attempt_generation).unwrap();
    drop(store);
    let store = Store::open(Some(dir.path())).unwrap();
    let journal = store.account_backup_adoptions();
    assert_eq!(journal.restore_identity(account).unwrap(), attempt);
    let saved = journal.selected_decision(attempt).unwrap().unwrap();
    assert_eq!(saved.history, parts);
    let fresh = file_review(&store, &next, &saved.history, false);
    assert_eq!(fresh.context.anchor, Some(floor));
    assert!(journal.begin_reviewed(&pick, &next, &parts, 2).is_err());
    journal.begin_reviewed(&fresh, &next, &parts, 2).unwrap();
    assert!(journal.finish_reviewed(&fresh).unwrap());
    assert!(store.restore_attempt().unwrap().unwrap().settled);
}

#[test]
fn decision_003_deferred_file_needs_confirmation_and_begin_beats_skip() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    install_test_identity(&store);
    store.write_restore_backup_search_window(WINDOW).unwrap();
    store.write_restore_attempt(RestoreAttempt { opened_ms: 0, settled: true, ..Default::default() }).unwrap();
    let journal = store.account_backup_adoptions();
    let base = hex_blob(BASE);
    let next = hex_blob(NEXT);
    let parts = vec![vec![1], vec![2], vec![3]];
    let pick = file_review(&store, &base, &parts, true);
    journal.select_reviewed(&pick, &base, &parts, 2).unwrap();
    let friend = journal.review_decision(owner(), &next, &[],
        BackupDecisionMode::Restore { source: RestoreAttemptSource::Friend, defer: false },
        BackupDecisionIntent::Current, BackupSettingsDisposition::KeepLocal).unwrap();
    assert!(journal.begin_reviewed(&friend, &next, &[], 2).is_err());
    assert_eq!(store.found_restore_copies().unwrap().len(), 1);
    let fresh = file_review(&store, &base, &parts, false);
    assert!(journal.begin_reviewed(&fresh, &base, &parts, 2).is_err());
    journal.confirm_reviewed(&fresh, &base, &parts, 2).unwrap();
    assert!(store.write_restore_backup_search_window(RestoreBackupSearchWindow {
        skipped: true, ..WINDOW
    }).is_err());
    assert!(matches!(journal.pick(owner(), &next), Err(AccountBackupAdoptionError::Changed)));
    assert_eq!(journal.resume_decision(owner()).unwrap().unwrap().history, parts);
    let write = crate::durable_write(&store.database()).unwrap();
    let middle = [b"decision-history/1/".as_slice(), &fresh.key(), &1u32.to_be_bytes()].concat();
    write.open_table(schema::RESTORE_BACKUP_SEARCH).unwrap().remove(middle.as_slice()).unwrap();
    write.commit().unwrap();
    assert!(journal.finish_reviewed(&fresh).is_err());
    assert!(journal.pending(owner()).unwrap().unwrap().begun());
}

#[test]
fn decision_003_finish_rejects_changed_source_and_damaged_companion() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    install_test_identity(&store);
    store.write_restore_backup_search_window(WINDOW).unwrap();
    let journal = store.account_backup_adoptions();
    let base = hex_blob(BASE);
    let review = file_review(&store, &base, &[], false);
    journal.begin_reviewed(&review, &base, &[], 2).unwrap();
    store.write_restore_attempt(RestoreAttempt {
        opened_ms: 1, source: Some(RestoreAttemptSource::Friend), settled: false,
    }).unwrap();
    assert!(!journal.finish_reviewed(&review).unwrap());
    store.write_restore_backup_search_window(RestoreBackupSearchWindow { opened_ms: 3, ..WINDOW }).unwrap();
    store.write_restore_backup_search_window(WINDOW).unwrap();
    assert!(!journal.finish_reviewed(&review).unwrap());
    let write = crate::durable_write(&store.database()).unwrap();
    write.open_table(schema::RESTORE_BACKUP_SEARCH).unwrap()
        .insert(review.key().as_slice(), b"bad".as_slice()).unwrap();
    write.commit().unwrap();
    assert!(journal.resume_decision(owner()).is_err());
    assert!(journal.finish_reviewed(&review).is_err());
    assert_eq!(journal.pending(owner()).unwrap().unwrap().blob(), base);
}

#[test]
fn decision_003_retire_only_the_exact_unbegun_offer() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let journal = store.account_backup_adoptions();
    let base = hex_blob(BASE);
    let next = hex_blob(NEXT);
    journal.offer(owner(), &next).unwrap();
    let held = journal.pending(owner()).unwrap().unwrap();
    assert!(!journal.finish(owner(), held.ciphertext_hash).unwrap());
    assert!(!journal.retire_unusable_offer(owner(), &base).unwrap());
    assert!(journal.retire_unusable_offer(owner(), &next).unwrap());
    journal.begin(owner(), &base).unwrap();
    assert!(!journal.retire_unusable_offer(owner(), &base).unwrap());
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
        store.stage_backup_history(&[vec![42]]).unwrap();
        assert!(matches!(journal.pick(owner(), &next), Err(AccountBackupAdoptionError::Changed)));
        assert_eq!(store.staged_backup_history().unwrap(), vec![vec![42]]);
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
        .raise_restore_anchor(journal.restore_identity(owner()).unwrap(), before_external_anchor.version())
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
